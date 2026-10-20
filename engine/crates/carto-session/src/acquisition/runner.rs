//! The seam provider issues plug into: a runner per stage shape (ADR 0014),
//! and the context it runs its stages in.
//!
//! A runner reads the network and stages files; it never touches the
//! document. It runs the stages up to and including `verify` and returns
//! what it delivered; [`super`] then writes the working copy
//! (`clip_write`) and publishes it (`add_layer`) as one Undo step. #339
//! registers Natural Earth on [`PinnedFilesRunner`](super::pinned_files)
//! by adding `"natural-earth"` to [`super::RUNNABLE_PROVIDERS`]; #340, #353
//! and #352 add runners for their stage shapes.

use std::path::{Path, PathBuf};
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

/// The job, cancel flag, staging directory and limits a runner works with.
/// Every stage boundary and every chunk checks for cancel.
pub(crate) struct StageContext<'a> {
    pub(super) job: &'a JobHandle,
    pub(super) cancel: &'a AtomicBool,
    pub(super) staging: &'a Path,
    pub(super) limits: &'a AcquisitionLimits,
    pub(super) sleeper: &'a dyn Sleeper,
    pub(super) hook: Option<&'a (dyn Fn(Stage) + Send + Sync)>,
    pub(super) stage: Stage,
    pub(super) reached: Vec<Stage>,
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
        if let Some(hook) = self.hook {
            hook(stage);
        }
        if !self.job.progress(stage.as_str(), 0, None) {
            return Err(SessionError::Cancelled);
        }
        self.check()
    }

    /// Report `done` of `total` units of the current stage (bytes while
    /// downloading, features while verifying).
    pub(crate) fn bytes(&mut self, done: u64, total: Option<u64>) -> Result<(), SessionError> {
        if !self.job.progress(self.stage.as_str(), done, total) {
            return Err(SessionError::Cancelled);
        }
        self.check()
    }

    /// One bounded GET, cancelled with the job.
    pub(crate) fn fetch(&self, request: HttpRequest<'_>) -> Result<HttpResponse, SessionError> {
        self.check()?;
        carto_data::http::fetch(&request, self.cancel).map_err(|e| self.http_error(&request, e))
    }

    /// [`fetch`](Self::fetch), but a body longer than `request.limit` is
    /// `None` rather than a failure: a probe that asked for one byte from a
    /// server that ignores Range.
    pub(crate) fn fetch_within(
        &self,
        request: HttpRequest<'_>,
    ) -> Result<Option<HttpResponse>, SessionError> {
        self.check()?;
        match carto_data::http::fetch(&request, self.cancel) {
            Ok(response) => Ok(Some(response)),
            Err(HttpError::TooLarge { .. }) => Ok(None),
            Err(error) => Err(self.http_error(&request, error)),
        }
    }

    /// One HEAD, cancelled with the job.
    pub(crate) fn head(&self, request: HttpRequest<'_>) -> Result<HttpResponse, SessionError> {
        self.check()?;
        carto_data::http::head(&request, self.cancel).map_err(|e| self.http_error(&request, e))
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

/// `url` without its query and fragment: what a snapshot records, so a
/// signed query (a credential) never reaches it.
pub(crate) fn without_query(url: &str) -> String {
    url.split(['?', '#']).next().unwrap_or(url).to_string()
}
