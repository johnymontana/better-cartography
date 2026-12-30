//! The seam provider issues plug into: a runner per stage shape (ADR 0014),
//! and the context it runs its stages in.
//!
//! A runner reads the network and stages files; it never touches the
//! document. It runs the stages up to and including `verify` and returns
//! what it delivered; [`super`] then writes the working copy
//! (`clip_write`) and publishes it (`add_layer`) as one Undo step. Natural
//! Earth (#339) runs on [`PinnedFilesRunner`](super::pinned_files) and
//! Overture (#340) on [`OvertureRunner`](super::overture), listed in
//! [`super::RUNNABLE_PROVIDERS`]; #353 and #352 add runners for their
//! stage shapes.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use carto_catalog::{AcquisitionPlan, Completeness, DatasetDescriptor, ResolvedAsset, Stage};
use carto_data::http::{HttpError, HttpRequest, HttpResponse};

use super::{AcquisitionFailure, AcquisitionLimits, Sleeper};
use crate::{JobHandle, SessionError};

/// One acquisition strategy, chosen by the plan's stage list.
pub(crate) trait AcquisitionRunner: Send + Sync {
    /// The stages it runs, in order, `clip_write` and `add_layer` included
    /// (those two are run for it).
    fn stages(&self) -> &'static [Stage];

    /// Run the stages up to `verify` into [`StageContext::staging`].
    fn run(
        &self,
        plan: &AcquisitionPlan,
        descriptor: &DatasetDescriptor,
        cx: &mut StageContext<'_>,
    ) -> Result<Delivered, SessionError>;
}

/// What a runner delivered: one staged file the working copy is written
/// from, and what identifies it.
pub(crate) struct Delivered {
    pub lookout: Option<carto_catalog::lookout::LookoutDelivery>,
    pub firms: Option<carto_catalog::firms::FirmsDelivery>,
    pub file: PathBuf,
    pub assets: Vec<ResolvedAsset>,
    /// `None` unless the runner measured it (a vector source has none).
    pub delivered_detail: Option<String>,
    /// Features counted in the delivered file, before clipping.
    pub delivered_count: Option<u64>,
    pub duplicate_ids: Vec<String>,
    pub transformations: Vec<String>,
    pub completeness: Completeness,
}

/// A non-journalled operation still enforces the same per-hop ceilings.
/// Reserves are made before sending, including on redirects and retries.
#[derive(Clone, Copy)]
pub(super) struct LocalBudget {
    requests: u64,
    body: u64,
    buffer: u64,
    metadata: u64,
}

impl LocalBudget {
    pub(super) fn new(limits: &AcquisitionLimits, download_cap: Option<u64>) -> Self {
        let budget = super::transfer::limits(limits);
        Self {
            requests: budget.requests,
            body: budget.body_bytes.min(download_cap.unwrap_or(u64::MAX)),
            buffer: budget.buffer_bytes,
            metadata: budget.metadata_bytes,
        }
    }
}

/// The job, cancel flag, staging directory and limits a runner works with.
/// Every stage boundary and every chunk checks for cancel.
pub(crate) struct StageContext<'a> {
    pub(super) local_budget: std::cell::Cell<Option<LocalBudget>>,
    pub(super) provider_id: &'a str,
    pub(super) checkpoint: Option<&'a std::cell::RefCell<super::checkpoint::Checkpoint>>,
    pub(super) job: &'a JobHandle,
    #[cfg(test)]
    pub(super) natural_earth_cache: Option<&'a Path>,
    /// Shared, so a provider connection can interrupt DuckDB with it (#340).
    pub(super) cancel: &'a Arc<AtomicBool>,
    pub(super) staging: &'a Path,
    pub(super) limits: &'a AcquisitionLimits,
    pub(super) sleeper: &'a dyn Sleeper,
    pub(super) hook: Option<&'a (dyn Fn(Stage) + Send + Sync)>,
    pub(super) stage: Stage,
    pub(super) reached: Vec<Stage>,
    /// Resolved at begin. AWS credentials are only used for signed requests.
    pub(super) credential: Option<&'a crate::Secret>,
    /// The descriptor's `network.destination_host`: the one authority the
    /// credential is sent to.
    pub(super) credential_host: &'a str,
    /// Per-Add approval. Never set on offline, recipe or refresh operations.
    pub(super) aws: Option<super::requester_pays::Allowance>,
    /// Added to every later `done` (#353): cumulative progress across
    /// several files. Reset when a stage is entered.
    pub(super) progress_offset: u64,
    /// Replaces every later `total` while set (`Some(None)`: unknown).
    pub(super) progress_total: Option<Option<u64>>,
    /// The tile index the plan's provider planned from (#353).
    pub(super) tile_index: Option<std::sync::Arc<carto_catalog::CopernicusTileIndex>>,
    /// The recipe role this acquisition runs for (#361): progress is then
    /// reported as `<role>/<stage>`.
    pub(super) role: Option<&'a str>,
}

impl StageContext<'_> {
    /// Whether the job was asked to stop (the registry's Cancel, an
    /// agent's Stop, or the flag the HTTP transfer polls).
    pub(crate) fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Acquire) || self.job.cancel_requested()
    }

    fn check(&self) -> Result<(), SessionError> {
        if self.cancelled() {
            return Err(SessionError::Cancelled);
        }
        Ok(())
    }

    /// Enter `stage`: report it (`done` 0, `total` unknown) and stop if a
    /// cancel was requested, before any of its work.
    pub(crate) fn enter(&mut self, stage: Stage) -> Result<(), SessionError> {
        self.stage = stage;
        self.reached.push(stage);
        self.progress_offset = 0;
        self.progress_total = None;
        if let Some(hook) = self.hook {
            hook(stage);
        }
        if !self.job.progress(&self.stage_name(), 0, None) {
            return Err(SessionError::Cancelled);
        }
        self.check()
    }

    /// The current stage as the job reports it: `<role>/<stage>` for a
    /// recipe role (#361), else the stage's name.
    fn stage_name(&self) -> std::borrow::Cow<'static, str> {
        match self.role {
            Some(role) => format!("{role}/{}", self.stage.as_str()).into(),
            None => self.stage.as_str().into(),
        }
    }

    /// Report `done` of `total` units of the current stage (bytes while
    /// downloading, features while verifying).
    pub(crate) fn bytes(&mut self, done: u64, total: Option<u64>) -> Result<(), SessionError> {
        let done = self.progress_offset.saturating_add(done);
        let total = self.progress_total.unwrap_or(total);
        if !self.job.progress(&self.stage_name(), done, total) {
            return Err(SessionError::Cancelled);
        }
        self.check()
    }

    /// Later bytes()/progress calls report done_before + done of total (cumulative across several files).
    pub(crate) fn set_progress_offset(&mut self, done_before: u64, total: Option<u64>) {
        self.progress_offset = done_before;
        self.progress_total = Some(total);
    }

    /// The bytes of a metadata response also count against its own ceiling.
    pub(super) fn metadata_payload(&self, bytes: u64) -> Result<(), SessionError> {
        if let Some(cache) = self.checkpoint {
            return cache
                .borrow_mut()
                .metadata_payload(bytes)
                .map_err(super::transfer::failure);
        }
        if let Some(mut left) = self.local_budget.get() {
            left.metadata = left.metadata.checked_sub(bytes).ok_or_else(|| {
                super::transfer::failure(std::io::Error::other("metadata budget exhausted"))
            })?;
            self.local_budget.set(Some(left));
        }
        Ok(())
    }

    /// Persist the reservation before dispatch. A transport interruption or
    /// process death leaves that reservation charged, without reporting an
    /// invented measurement. One count per HTTP client call, not TCP frames.
    pub(super) fn bounded(
        &self,
        mut request: HttpRequest<'_>,
        fetch: impl FnOnce(&HttpRequest<'_>, &AtomicBool) -> Result<HttpResponse, HttpError>,
    ) -> Result<HttpResponse, SessionError> {
        self.check()?;
        let Some(cache) = self.checkpoint else {
            if let Some(mut left) = self.local_budget.get() {
                if left.requests == 0 || left.metadata == 0 {
                    return Err(super::transfer::failure(std::io::Error::other(
                        "request or metadata budget exhausted",
                    )));
                }
                // Never truncate a requested interval to fit a remaining allowance.
                if request.limit > 0 && request.range.is_none() {
                    request.limit = (request.limit as u64).min(left.body).min(left.buffer) as usize;
                    if request.limit == 0 {
                        return Err(super::transfer::failure(std::io::Error::other(
                            "download budget exhausted",
                        )));
                    }
                }
                let reserved = request.limit as u64;
                if reserved > left.body {
                    return Err(AcquisitionFailure::SizeCap {
                        bytes: self
                            .limits
                            .max_download_bytes
                            .saturating_sub(left.body)
                            .saturating_add(reserved),
                        cap: self.limits.max_download_bytes,
                    }
                    .into());
                }
                if reserved > left.buffer {
                    return Err(super::transfer::failure(std::io::Error::other(
                        "response buffer budget exhausted",
                    )));
                }
                left.requests -= 1;
                left.body -= reserved;
                self.local_budget.set(Some(left));
                let reply =
                    fetch(&request, self.cancel).map_err(|e| self.http_error(&request, e))?;
                left.body += reserved.saturating_sub(reply.bytes.len() as u64);
                self.local_budget.set(Some(left));
                self.metadata_payload(reply.header_bytes)?;
                return Ok(reply);
            }
            return fetch(&request, self.cancel).map_err(|e| self.http_error(&request, e));
        };
        let url = url::Url::parse(request.url)
            .map_err(|_| SessionError::Other("invalid transfer address".into()))?;
        let host = &url[url::Position::BeforeHost..url::Position::AfterPort];
        if request.range.is_none() && request.limit != 0 {
            request.limit = cache.borrow().request_limit(request.limit);
            if request.limit == 0 {
                return Err(super::transfer::failure(std::io::Error::other(
                    "response body budget exhausted",
                )));
            }
        }
        let reserved = request.limit as u64;
        cache
            .borrow_mut()
            .begin_request(host, reserved)
            .map_err(super::transfer::failure)?;
        let reply = fetch(&request, self.cancel).map_err(|e| self.http_error(&request, e))?;
        let retry = (reply.status == 429).then(|| {
            reply
                .header("retry-after")
                .and_then(|s| s.parse::<u64>().ok())
                .unwrap_or(60)
        });
        cache
            .borrow_mut()
            .response(
                host,
                reserved,
                reply.bytes.len() as u64,
                reply.header_bytes,
                reply.request_bytes,
                retry,
            )
            .map_err(super::transfer::failure)?;
        Ok(reply)
    }

    // Window and row-group reads bind a specific origin even without
    // a journal (including authenticated sessions). Apply the same rule
    // to HEAD and to the one-byte fallback as to the later range GETs.
    fn same_origin_only(&self) -> bool {
        self.local_budget.get().is_some()
            || self.checkpoint.is_some()
            || self.provider_id == carto_catalog::USGS_PROVIDER_ID
            || self.provider_id == carto_catalog::hydrosheds::PROVIDER
            || self.provider_id == "osm"
            || matches!(
                carto_catalog::TransferUnit::for_provider(self.provider_id),
                carto_catalog::TransferUnit::CogWindow | carto_catalog::TransferUnit::ParquetGroup
            )
    }

    pub(crate) fn fetch(&self, request: HttpRequest<'_>) -> Result<HttpResponse, SessionError> {
        if self.same_origin_only() {
            return self.fetch_same_origin(request);
        }
        self.bounded(request, carto_data::http::fetch)
    }

    /// One anonymous request to the exact reviewed URL. ArcGIS operations
    /// share an origin, so a redirect could switch layers or operations.
    pub(super) fn fetch_public_once(
        &self,
        url: &str,
        limit: usize,
    ) -> Result<HttpResponse, SessionError> {
        self.bounded(
            HttpRequest {
                url,
                range: None,
                if_match: None,
                bearer: None,
                limit,
                timeout: self.limits.request_timeout,
            },
            carto_data::http::fetch_one,
        )
    }

    /// Follow redirects only on the request's own origin (#349).
    pub(crate) fn fetch_same_origin(
        &self,
        request: HttpRequest<'_>,
    ) -> Result<HttpResponse, SessionError> {
        self.follow_same_origin(request, false, false)
    }

    pub(super) fn fetch_partial(
        &self,
        request: HttpRequest<'_>,
    ) -> Result<HttpResponse, SessionError> {
        self.follow_same_origin(request, false, true)
    }

    fn follow_same_origin(
        &self,
        request: HttpRequest<'_>,
        head_only: bool,
        strict: bool,
    ) -> Result<HttpResponse, SessionError> {
        // Only reviewed paid imagery hosts may sign a request. In particular,
        // the public STAC search and item re-check never receive a key.
        if matches!(
            self.credential_host,
            carto_catalog::LANDSAT_HOST | carto_catalog::naip::HOST
        ) && authority_matches(request.url, self.credential_host)
        {
            let (Some(allowance), Some(secret)) = (&self.aws, self.credential) else {
                return Err(SessionError::Other(
                    "Review the AWS payer and authorize this imagery Add first.".into(),
                ));
            };
            let mut request = request;
            if head_only {
                request.limit = 0;
                request.range = None;
            }
            allowance.reserve(request.limit)?;
            #[cfg(test)]
            if let Some(url) = super::requester_pays::fixture(request.url) {
                assert!(request.bearer.is_none());
                return self.bounded(
                    HttpRequest {
                        url: &url,
                        ..request
                    },
                    if head_only {
                        carto_data::http::head
                    } else if strict {
                        carto_data::http::partial_hop
                    } else {
                        carto_data::http::fetch_one
                    },
                );
            }
            let distribution = if self.credential_host == carto_catalog::naip::HOST {
                carto_data::http::S3Distribution::Naip
            } else {
                carto_data::http::S3Distribution::Landsat
            };
            return self.bounded(request, |req, cancel| {
                carto_data::http::requester_pays_fetch(
                    req,
                    cancel,
                    head_only,
                    secret.expose(),
                    distribution,
                )
            });
        }
        #[cfg(test)]
        if self.aws.is_some()
            && let Some(url) = super::requester_pays::fixture(request.url)
        {
            assert!(request.bearer.is_none());
            return self.bounded(
                HttpRequest {
                    url: &url,
                    ..request
                },
                carto_data::http::fetch_one,
            );
        }
        carto_data::http::fetch_same_origin_with(
            request,
            head_only,
            |hop, send| {
                self.bounded(
                    hop,
                    if strict {
                        carto_data::http::partial_hop
                    } else {
                        send
                    },
                )
            },
            |error| self.http_error(&request, error),
        )
    }

    /// A one-byte probe that ignored Range is inconclusive. Tracked
    /// transfers fail closed instead of issuing a fallback full download.
    pub(crate) fn fetch_within(
        &self,
        request: HttpRequest<'_>,
    ) -> Result<Option<HttpResponse>, SessionError> {
        if self.same_origin_only() {
            return self.fetch_same_origin(request).map(Some);
        }
        self.check()?;
        match carto_data::http::fetch(&request, self.cancel) {
            Ok(response) => Ok(Some(response)),
            Err(HttpError::TooLarge { .. }) => Ok(None),
            Err(error) => Err(self.http_error(&request, error)),
        }
    }

    pub(crate) fn head(&self, request: HttpRequest<'_>) -> Result<HttpResponse, SessionError> {
        if self.same_origin_only() {
            return self.follow_same_origin(request, true, false);
        }
        self.bounded(request, carto_data::http::head)
    }

    fn http_error(&self, request: &HttpRequest<'_>, error: HttpError) -> SessionError {
        let location = without_query(request.url);
        match error {
            HttpError::Cancelled => SessionError::Cancelled,
            HttpError::Timeout => AcquisitionFailure::Timeout { location }.into(),
            // The whole-file request is bounded by the cap; a byte range by
            // its own length, which a server must not exceed.
            HttpError::TooLarge { limit } if limit as u64 >= self.limits.max_download_bytes => {
                AcquisitionFailure::SizeCap {
                    bytes: limit as u64 + 1,
                    cap: self.limits.max_download_bytes,
                }
                .into()
            }
            HttpError::TooLarge { limit } => AcquisitionFailure::Transport {
                status: None,
                message: format!(
                    "{location}: the server sent more than the {limit} bytes asked for"
                ),
            }
            .into(),
            HttpError::InvalidUrl(message) | HttpError::Transport(message) => {
                AcquisitionFailure::Transport {
                    status: None,
                    message: format!("{location}: {message}"),
                }
                .into()
            }
        }
    }

    /// The bearer token for a request to `url`: the plan's secret only
    /// when `url`'s authority (host and port, lower-case, no user
    /// information) is the descriptor's declared host and its scheme is
    /// https; plain http only to a loopback host (the fixture). Every
    /// runner builds `HttpRequest.bearer` through this and never reads a
    /// store itself; a redirect to another origin is not followed with it
    /// (libcurl drops a custom Authorization header on a cross-host
    /// redirect; `credential_tests` proves it).
    pub(crate) fn bearer_for(&self, url: &str) -> Option<&str> {
        if matches!(
            self.credential_host,
            carto_catalog::LANDSAT_HOST | carto_catalog::naip::HOST
        ) {
            return None;
        }
        let secret = self.credential?;
        authority_matches(url, self.credential_host).then(|| secret.expose())
    }

    /// The 1° tile index the plan was made from; `None` for a provider
    /// without one.
    pub(crate) fn tile_index(&self) -> Option<&carto_catalog::CopernicusTileIndex> {
        self.tile_index.as_deref()
    }

    /// The job's cancel flag, for work that polls one of its own (the
    /// terrain decoder's `TerrainReadControl`).
    pub(crate) fn cancel_flag(&self) -> &Arc<AtomicBool> {
        self.cancel
    }

    pub(crate) fn staging(&self) -> &Path {
        self.staging
    }

    pub(crate) fn limits(&self) -> &AcquisitionLimits {
        self.limits
    }

    /// Wait on the job's sleeper (a manual clock in tests); a cancel during
    /// the wait is seen at the next check.
    pub(crate) fn sleep(&self, d: Duration) {
        self.sleeper.sleep(d);
    }
}

/// Whether `url` is https (or http to a loopback host) with exactly the
/// authority `host` (`example.org`, `127.0.0.1:8765`; compared lower-case,
/// the scheme's default port implied when `host` names none).
pub(crate) fn authority_matches(url: &str, host: &str) -> bool {
    let Ok(parsed) = url::Url::parse(url) else {
        return false;
    };
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return false;
    }
    let Some(url_host) = parsed.host_str() else {
        return false;
    };
    let url_host = url_host.to_ascii_lowercase();
    let loopback = matches!(url_host.as_str(), "127.0.0.1" | "localhost" | "[::1]");
    match parsed.scheme() {
        "https" => {}
        "http" if loopback => {}
        _ => return false,
    }
    let authority = match parsed.port() {
        Some(port) => format!("{url_host}:{port}"),
        None => url_host.clone(),
    };
    let declared = host.trim().to_ascii_lowercase();
    let default_port = parsed
        .port_or_known_default()
        .map(|p| format!("{url_host}:{p}"));
    !declared.is_empty() && (declared == authority || Some(&declared) == default_port.as_ref())
}

/// `url` without its query and fragment: what a snapshot records, so a
/// signed query (a credential) never reaches it.
pub(crate) fn without_query(url: &str) -> String {
    crate::catalog_service::without_query(url)
}
