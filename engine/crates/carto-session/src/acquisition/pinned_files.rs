//! The runner of `resolve_release → download → verify → clip_write →
//! add_layer`: one pinned file per product (Natural Earth's family, #339,
//! and the loopback fixture provider).
//!
//! - `resolve_release`: one HEAD per file, for its size and validator. A
//!   size above [`AcquisitionLimits::max_download_bytes`] fails
//!   [`AcquisitionFailure::SizeCap`] before any body is read. (HEAD rather
//!   than a `Range: bytes=0-0` GET: it reads no body and, on the #335 fault
//!   server, does not use up the step the download gets.)
//! - `download`: byte ranges of [`AcquisitionLimits::chunk_bytes`] written
//!   to the staging directory as they arrive, each with `If-Match` when the
//!   file has a strong ETag; progress in bytes. A 412 or a changed ETag
//!   discards the file and restarts it once; a second change is
//!   [`AcquisitionFailure::Changed`]. A 429 waits `Retry-After` once on the
//!   job's sleeper; another is [`AcquisitionFailure::Throttled`]. 401 and
//!   403 are [`AcquisitionFailure::AuthRequired`]; 404, 5xx, a truncated or
//!   inconsistent response and a timeout fail at once, with no retry.
//! - `verify`: the file's SHA-256, compared with the descriptor's pinned
//!   digest when there is one (a mismatch fails) and otherwise recorded as
//!   a local digest only; GDAL must open it as vector data with a CRS; its
//!   features are counted.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;

use carto_catalog::{
    AcquisitionPlan, Completeness, CredentialRef, DatasetDescriptor, ResolvedAsset, Stage,
};
use carto_data::http::{HttpRequest, HttpResponse};

use super::runner::{AcquisitionRunner, Delivered, StageContext, without_query};
use super::{AcquisitionFailure, sha256_file};
use crate::SessionError;

/// The longest `Retry-After` the job waits for; a longer one ends it
/// throttled at once, with the time to wait.
const MAX_RETRY_WAIT: Duration = Duration::from_secs(120);

pub(crate) struct PinnedFilesRunner;

impl AcquisitionRunner for PinnedFilesRunner {
    fn stages(&self) -> &'static [Stage] {
        &[
            Stage::ResolveRelease,
            Stage::Download,
            Stage::Verify,
            Stage::ClipWrite,
            Stage::AddLayer,
        ]
    }

    fn run(
        &self,
        plan: &AcquisitionPlan,
        descriptor: &DatasetDescriptor,
        cx: &mut StageContext<'_>,
    ) -> Result<Delivered, SessionError> {
        if descriptor.provider_id == carto_catalog::osm::LOCAL {
            return Err(SessionError::Other(
                "Choose the local OSM files again and review a new Add.".into(),
            ));
        }
        let hydro = (descriptor.provider_id == carto_catalog::hydrosheds::PROVIDER)
            .then(|| super::hydrosheds::review(descriptor))
            .transpose()?;
        let (file, asset) = verified_file(plan, descriptor, cx, hydro.as_ref())?;
        if descriptor.provider_id == "osm" {
            return super::osm::prepare(descriptor, vec![file], vec![asset], cx);
        }
        if let Some(a) = hydro {
            return super::hydrosheds::prepare(&a, descriptor, &file, asset, cx);
        }
        if descriptor.provider_id == "census" {
            return super::census::prepare(&file, descriptor, asset, cx);
        }
        if descriptor.id == carto_catalog::lookout::DATASET {
            return super::lookout::prepare(&file, asset, cx);
        }
        let info = carto_data::vector_info(&file).map_err(|e| AcquisitionFailure::Verify {
            reason: format!("the download is not readable vector data: {e}"),
        })?;
        let Some(layer) = info.layers.first() else {
            return Err(AcquisitionFailure::Verify {
                reason: "the download holds no vector layer".into(),
            }
            .into());
        };
        if layer.crs.is_none() {
            return Err(AcquisitionFailure::Verify {
                reason: "the download's CRS could not be resolved".into(),
            }
            .into());
        }
        let count = layer.feature_count;
        if let Some(edition) = &descriptor.boundary {
            let source = std::fs::File::open(&file).map_err(|_| AcquisitionFailure::Verify {
                reason: "Cannot read the verified boundary file".into(),
            })?;
            edition
                .verify(
                    std::io::BufReader::new(source),
                    descriptor.feature_count.unwrap_or_default(),
                )
                .map_err(|reason| AcquisitionFailure::Verify {
                    reason: reason.into(),
                })?;
        }
        cx.bytes(count, Some(count))?;
        Ok(Delivered {
            firms: None,
            lookout: None,
            file,
            assets: vec![asset],
            delivered_detail: descriptor
                .natural_earth
                .as_ref()
                .map(|e| e.detail())
                .or_else(|| descriptor.boundary.as_ref().map(|b| b.detail())),
            delivered_count: Some(count),
            duplicate_ids: Vec::new(),
            transformations: Vec::new(),
            completeness: Completeness::Complete,
        })
    }
}

pub(super) fn verified_file(
    plan: &AcquisitionPlan,
    descriptor: &DatasetDescriptor,
    cx: &mut StageContext<'_>,
    hydro: Option<&carto_catalog::hydrosheds::Archive>,
) -> Result<(PathBuf, ResolvedAsset), SessionError> {
    let pinned: Vec<(String, Option<String>)> = if descriptor.pinned_assets.is_empty() {
        vec![(descriptor.source_location.clone(), None)]
    } else {
        descriptor
            .pinned_assets
            .iter()
            .map(|a| (a.location.clone(), a.sha256.clone()))
            .collect()
    };
    if pinned.len() != 1 {
        // A product of several files (a shapefile's parts) is read
        // through one of them; no bundled product has that shape yet.
        return Err(AcquisitionFailure::Verify {
            reason: format!(
                "{} has {} files; this build adds products of one file",
                plan.dataset_id,
                pinned.len()
            ),
        }
        .into());
    }
    let (location, digest) = &pinned[0];
    let osm = descriptor.provider_id == "osm";
    if osm
        && (location != carto_catalog::osm::SOURCE
            || digest.as_deref() != Some(carto_catalog::osm::DIGEST))
    {
        return Err(SessionError::Other(
            "This OSM edition has no verified download.".into(),
        ));
    }
    let transport = location.as_str();
    // Preserve the real release identity in the GNIS fault-server fixture.
    // All HTTP operations, including a HEAD fallback or a range restart,
    // are served by the test transport. Production has no override.
    #[cfg(test)]
    let fixture = descriptor
        .network
        .destination_host
        .parse::<std::net::SocketAddr>()
        .ok()
        .filter(|host| host.ip().is_loopback() && transport == carto_catalog::lookout::URL)
        .map(|host| format!("http://{host}/montana.txt"));
    #[cfg(test)]
    let transport = fixture.as_deref().unwrap_or(transport);
    #[cfg(any(test, feature = "test-support"))]
    let local = super::hydrosheds::test_transport(descriptor);
    #[cfg(any(test, feature = "test-support"))]
    let transport = local.as_deref().unwrap_or(transport);
    let client = Client {
        credential: &plan.credential,
    };

    cx.enter(Stage::ResolveRelease)?;
    let file = cx.staging().join(file_name(location));
    let cache = super::natural_earth_cache::Entry::open(
        cx,
        &descriptor.id,
        location,
        digest.as_deref(),
        &plan.credential,
    )?;
    if let Some(cache) = &cache
        && let Some(hit) = cache.restore(location, &file)?
    {
        cx.enter(Stage::Download)?;
        cx.bytes(hit.bytes.unwrap_or_default(), hit.bytes)?;
        cx.enter(Stage::Verify)?;
        return Ok((file, hit));
    }
    let probe_archive = |cx: &StageContext<'_>| -> Result<Probe, SessionError> {
        let probe = client.probe(cx, transport)?;
        if osm && probe.length != Some(carto_catalog::osm::BYTES) {
            return Err(AcquisitionFailure::Changed {
                location: location.clone(),
            }
            .into());
        }
        super::census::check_size(descriptor, probe.length)?;
        if let Some(a) = hydro {
            super::hydrosheds::check_size(a, probe.length)?;
        }
        Ok(probe)
    };
    let mut probe = probe_archive(cx)?;

    cx.enter(Stage::Download)?;
    let mut downloaded = match client.download(cx, transport, &probe, &file) {
        Err(Fetch::Changed) if !osm => {
            // The file changed under us: start it again, once.
            probe = probe_archive(cx)?;
            match client.download(cx, transport, &probe, &file) {
                Err(Fetch::Changed) => {
                    return Err(AcquisitionFailure::Changed {
                        location: without_query(location),
                    }
                    .into());
                }
                other => other.map_err(Fetch::into_error)?,
            }
        }
        other => other.map_err(Fetch::into_error)?,
    };

    cx.enter(Stage::Verify)?;
    let sha256 = sha256_file(&file).map_err(|e| AcquisitionFailure::Verify {
        reason: format!("reading the downloaded file: {e}"),
    })?;
    if let Some(expected) = digest
        && !expected.eq_ignore_ascii_case(&sha256)
    {
        return Err(AcquisitionFailure::Verify {
            reason: format!(
                "{} is not the pinned file: its SHA-256 is {sha256}, the release's is \
                     {expected}",
                without_query(location)
            ),
        }
        .into());
    }
    #[cfg(test)]
    if fixture.is_some() {
        downloaded.asset.location = location.clone();
    }
    if hydro.is_some() {
        downloaded.asset.location = location.clone();
    }
    downloaded.asset.sha256 = Some(sha256);
    if let Some(cache) = cache {
        cache.publish(&file)?;
    }
    Ok((file, downloaded.asset))
}

/// A file's size and validators, from its HEAD.
pub(super) struct Probe {
    pub(super) length: Option<u64>,
    pub(super) etag: Option<String>,
    pub(super) last_modified: Option<String>,
}

pub(super) struct Downloaded {
    pub(super) asset: ResolvedAsset,
}

/// Why a download stopped.
pub(super) enum Fetch {
    /// The file changed (a 412, another ETag or length): restart it.
    Changed,
    Failed(SessionError),
}

impl Fetch {
    pub(super) fn into_error(self) -> SessionError {
        match self {
            Fetch::Failed(error) => error,
            Fetch::Changed => AcquisitionFailure::Transport {
                status: None,
                message: "the file changed while it was downloaded".into(),
            }
            .into(),
        }
    }
}

impl From<SessionError> for Fetch {
    fn from(error: SessionError) -> Self {
        Fetch::Failed(error)
    }
}

impl From<AcquisitionFailure> for Fetch {
    fn from(failure: AcquisitionFailure) -> Self {
        Fetch::Failed(failure.into())
    }
}

pub(super) struct Client<'a> {
    pub(super) credential: &'a CredentialRef,
}

/// The name a downloaded file is staged under: the URL's last path
/// segment, reduced to safe characters (GDAL and the table name read it).
pub(super) fn file_name(location: &str) -> String {
    let path = without_query(location);
    let last = path.rsplit('/').next().unwrap_or("");
    let safe: String = last
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .collect();
    let safe = safe.trim_start_matches('.');
    if safe.is_empty() {
        "download".into()
    } else {
        safe.chars().take(120).collect()
    }
}

/// A single strong, quoted ETag; anything else is not sent as `If-Match`.
pub(super) fn strong(etag: Option<&str>) -> Option<&str> {
    etag.filter(|e| {
        e.len() >= 2
            && e.starts_with('"')
            && e.ends_with('"')
            && !e[1..e.len() - 1].contains(['"', '\r', '\n'])
    })
}

/// Validate an identity-encoded slice of the exact approved object. A 200
/// response to a partial request must never be used as a full-file fallback.
pub(super) fn check_interval(
    response: &HttpResponse,
    url: &str,
    etag: &str,
    bytes: u64,
    at: u64,
    len: u64,
) -> Result<(), SessionError> {
    let last = at + len - 1;
    if response.status == 412
        || (response.status == 206 && strong(response.header("etag")) != Some(etag))
    {
        return Err(AcquisitionFailure::Changed {
            location: without_query(url),
        }
        .into());
    }
    if response.status != 206 {
        return Err(Client::failed(url, response).into());
    }
    let expected = format!("bytes {at}-{last}/{}", bytes);
    if response.header("content-range") != Some(expected.as_str())
        || response.bytes.len() as u64 != len
        || (response.headers.contains_key("content-length")
            && response
                .header("content-length")
                .and_then(|v| v.parse::<u64>().ok())
                != Some(len))
        || (response.headers.contains_key("content-encoding")
            && !response
                .header("content-encoding")
                .is_some_and(|s| s.eq_ignore_ascii_case("identity")))
    {
        return Err(AcquisitionFailure::Verify {
            reason: "Invalid pinned byte range or encoding.".into(),
        }
        .into());
    }
    Ok(())
}

/// `Retry-After` in whole seconds (the HTTP-date form is not read).
fn retry_after(response: &HttpResponse) -> Option<u64> {
    response.header("retry-after")?.parse().ok()
}

impl Client<'_> {
    /// Send `request`, waiting out one 429 (`Retry-After`, at most
    /// [`MAX_RETRY_WAIT`]) on the job's sleeper; 401/403 end the job
    /// asking for the credential.
    pub(super) fn send(
        &self,
        cx: &StageContext<'_>,
        request: HttpRequest<'_>,
        head: bool,
    ) -> Result<HttpResponse, SessionError> {
        self.send_as(cx, request, head, false)
    }

    /// [`send`](Self::send) with redirects followed only on the request's
    /// own origin (#349's service requests).
    pub(super) fn send_same_origin(
        &self,
        cx: &StageContext<'_>,
        request: HttpRequest<'_>,
    ) -> Result<HttpResponse, SessionError> {
        self.send_as(cx, request, false, true)
    }

    /// A conditional interval. Refuse 200 at the headers, before any body.
    pub(super) fn send_partial(
        &self,
        cx: &StageContext<'_>,
        request: HttpRequest<'_>,
    ) -> Result<HttpResponse, SessionError> {
        self.retry(cx, request, false, |cx, req| cx.fetch_partial(req))
    }

    fn send_as(
        &self,
        cx: &StageContext<'_>,
        request: HttpRequest<'_>,
        head: bool,
        same_origin: bool,
    ) -> Result<HttpResponse, SessionError> {
        self.retry(cx, request, head, |cx, req| {
            if head {
                cx.head(req)
            } else if same_origin {
                cx.fetch_same_origin(req)
            } else {
                cx.fetch(req)
            }
        })
    }

    fn retry(
        &self,
        cx: &StageContext<'_>,
        request: HttpRequest<'_>,
        head: bool,
        send: impl Fn(&StageContext<'_>, HttpRequest<'_>) -> Result<HttpResponse, SessionError>,
    ) -> Result<HttpResponse, SessionError> {
        let mut throttled = 0;
        loop {
            let response = send(cx, request)?;
            match response.status {
                429 => {
                    let wait = retry_after(&response);
                    let retry = throttled < cx.limits().max_retries_after_429
                        && wait.is_some_and(|s| Duration::from_secs(s) <= MAX_RETRY_WAIT);
                    if !retry {
                        return Err(AcquisitionFailure::Throttled {
                            retry_after_s: wait,
                        }
                        .into());
                    }
                    throttled += 1;
                    cx.sleep(Duration::from_secs(wait.unwrap_or(0)));
                    if cx.cancelled() {
                        return Err(SessionError::Cancelled);
                    }
                }
                // A HEAD's 403 is often a GET-signed URL refusing the
                // method: the probe falls back to a range GET.
                403 if head && cx.aws.is_none() => return Ok(response),
                400 if cx.aws.is_some() => {
                    return Err(AcquisitionFailure::AuthRequired {
                        credential: self.credential.clone(),
                        reason: super::AuthReason::Refused,
                    }
                    .into());
                }
                401 | 403 => {
                    return Err(AcquisitionFailure::AuthRequired {
                        credential: self.credential.clone(),
                        reason: super::AuthReason::Refused,
                    }
                    .into());
                }
                _ => return Ok(response),
            }
        }
    }

    pub(super) fn request<'u>(
        &self,
        cx: &'u StageContext<'_>,
        url: &'u str,
        limit: usize,
    ) -> HttpRequest<'u> {
        HttpRequest {
            url,
            range: None,
            if_match: None,
            bearer: cx.bearer_for(url),
            limit,
            timeout: cx.limits().request_timeout,
        }
    }

    pub(super) fn failed(location: &str, response: &HttpResponse) -> AcquisitionFailure {
        let what = match response.status {
            404 | 410 => "not found",
            500..=599 => "the server failed",
            _ => "unexpected response",
        };
        AcquisitionFailure::Transport {
            status: Some(response.status),
            message: format!("{}: {what}", without_query(location)),
        }
    }

    /// `resolve_release`: the file's size and validators, from a HEAD. A
    /// server that refuses HEAD (403 from a GET-signed object-store URL,
    /// 405, 501) is asked again with a one-byte range GET, the length read
    /// from its Content-Range; a 401/403 to that GET asks for the
    /// credential.
    pub(super) fn probe(
        &self,
        cx: &StageContext<'_>,
        location: &str,
    ) -> Result<Probe, SessionError> {
        self.probe_capped(cx, location, Some(cx.limits().max_download_bytes))
    }

    /// [`probe`](Self::probe) without the size cap when `cap` is `None`: a
    /// file only windows of which are read (#347's STAC band assets).
    pub(super) fn probe_capped(
        &self,
        cx: &StageContext<'_>,
        location: &str,
        cap: Option<u64>,
    ) -> Result<Probe, SessionError> {
        let response = self.send(cx, self.request(cx, location, 0), true)?;
        let (response, length) = if matches!(response.status, 403 | 405 | 501) {
            if cap.is_none() {
                return super::cog::probe_window(cx, self, location);
            }
            self.range_probe(cx, location)?
        } else {
            let length = response
                .header("content-length")
                .and_then(|v| v.parse::<u64>().ok());
            (response, length)
        };
        if !(200..300).contains(&response.status) {
            return Err(Self::failed(location, &response).into());
        }
        if let (Some(bytes), Some(cap)) = (length, cap)
            && bytes > cap
        {
            return Err(AcquisitionFailure::SizeCap { bytes, cap }.into());
        }
        Ok(Probe {
            length,
            etag: response.header("etag").map(str::to_owned),
            last_modified: response.header("last-modified").map(str::to_owned),
        })
    }

    /// The HEAD fallback: `Range: bytes=0-0`. A 206 gives the length in its
    /// Content-Range (`*` leaves it unknown); a server that ignores Range
    /// sends more than the one byte asked for, which is not read, and
    /// leaves the length unknown too: the download learns it then.
    fn range_probe(
        &self,
        cx: &StageContext<'_>,
        location: &str,
    ) -> Result<(HttpResponse, Option<u64>), SessionError> {
        let request = HttpRequest {
            range: Some((0, 0)),
            ..self.request(cx, location, 1)
        };
        let Some(response) = cx.fetch_within(request)? else {
            let ok = HttpResponse {
                request_bytes: 0,
                header_bytes: 0,
                status: 200,
                headers: Default::default(),
                bytes: Vec::new(),
            };
            return Ok((ok, None));
        };
        match response.status {
            429 => {
                return Err(AcquisitionFailure::Throttled {
                    retry_after_s: retry_after(&response),
                }
                .into());
            }
            401 | 403 => {
                return Err(AcquisitionFailure::AuthRequired {
                    credential: self.credential.clone(),
                    reason: super::AuthReason::Refused,
                }
                .into());
            }
            _ => {}
        }
        let length = match response.status {
            206 => content_range(&response).and_then(|(_, _, total)| total),
            _ => None,
        };
        Ok((response, length))
    }

    /// `download`: the whole file into `path`, in byte ranges.
    pub(super) fn download(
        &self,
        cx: &mut StageContext<'_>,
        location: &str,
        probe: &Probe,
        path: &Path,
    ) -> Result<Downloaded, Fetch> {
        let cap = cx.limits().max_download_bytes;
        let chunk = cx.limits().chunk_bytes.max(1) as u64;
        let mut file = std::fs::File::create(path).map_err(|e| staging_error(path, e))?;
        let mut done: u64 = 0;
        let mut total = probe.length;
        let mut etag = probe.etag.clone();
        let mut last_modified = probe.last_modified.clone();
        let checkpoint = match (cx.checkpoint, strong(etag.as_deref()), total) {
            (Some(cache), Some(tag), Some(len)) => {
                let key = cache
                    .borrow_mut()
                    .bind(location, tag, len)
                    .map_err(super::transfer::failure)?;
                Some((cache, key))
            }
            (Some(cache), _, _) if cache.borrow().resuming() => {
                return Err(AcquisitionFailure::Verify {
                    reason: "the source no longer provides a strong validator and size, review a new Add".into(),
                }.into());
            }
            _ => None,
        };
        cx.bytes(0, total)?;
        loop {
            if total.is_some_and(|t| done >= t) {
                break;
            }
            let mut last = done.saturating_add(chunk - 1);
            if let Some(t) = total {
                last = last.min(t - 1);
            }
            let requested = last - done + 1;
            if cx.checkpoint.is_some() {
                super::checkpoint::require_space(cx.staging(), requested)
                    .map_err(super::transfer::failure)?;
            }
            if let Some((cache, key)) = &checkpoint
                && let Some(bytes) = cache
                    .borrow_mut()
                    .reuse(key, done, requested)
                    .map_err(super::transfer::failure)?
            {
                file.write_all(&bytes).map_err(|e| staging_error(path, e))?;
                done += requested;
                cx.bytes(done, total)?;
                continue;
            }
            // An unapproved full file is never a fallback on a tracked job.
            let limit = if cx.checkpoint.is_some()
                || cx.provider_id == "osm"
                || cx.provider_id == carto_catalog::hydrosheds::PROVIDER
            {
                requested as usize
            } else if done == 0 {
                usize::try_from(cap).unwrap_or(usize::MAX)
            } else {
                chunk as usize
            };
            let request = HttpRequest {
                range: Some((done, last)),
                if_match: strong(etag.as_deref()),
                ..self.request(cx, location, limit)
            };
            let response = self.send(cx, request, false)?;
            let served_etag = response.header("etag").map(str::to_owned);
            match response.status {
                412 => return Err(Fetch::Changed),
                206 => {
                    let (start, end, length) =
                        content_range(&response).ok_or_else(|| AcquisitionFailure::Transport {
                            status: Some(206),
                            message: format!(
                                "{}: a byte range without a valid Content-Range",
                                without_query(location)
                            ),
                        })?;
                    if etag.is_some() && served_etag.is_some() && served_etag != etag {
                        return Err(Fetch::Changed);
                    }
                    if let (Some(t), Some(l)) = (total, length)
                        && t != l
                    {
                        return Err(Fetch::Changed);
                    }
                    let got = response.bytes.len() as u64;
                    if start != done
                        || got == 0
                        || end.checked_sub(start).and_then(|n| n.checked_add(1)) != Some(got)
                        || end > last
                        || ((checkpoint.is_some() || cx.provider_id == "osm")
                            && (end != last || length != total || served_etag != etag))
                    {
                        return Err(AcquisitionFailure::Transport {
                            status: Some(206),
                            message: format!(
                                "{}: the server sent bytes {start}-{end} for {done}-{last}",
                                without_query(location)
                            ),
                        }
                        .into());
                    }
                    if etag.is_none() {
                        etag = served_etag;
                    }
                    if last_modified.is_none() {
                        last_modified = response.header("last-modified").map(str::to_owned);
                    }
                    total = total.or(length);
                    file.write_all(&response.bytes)
                        .map_err(|e| staging_error(path, e))?;
                    if let Some((cache, key)) = &checkpoint {
                        cache
                            .borrow_mut()
                            .store(key, done, &response.bytes)
                            .map_err(super::transfer::failure)?;
                    } else if let Some(cache) = cx.checkpoint {
                        cache
                            .borrow_mut()
                            .staged(got)
                            .map_err(super::transfer::failure)?;
                    }
                    done += got;
                    if total.is_none() && got < last + 1 - start {
                        // No length anywhere: a short range is the end.
                        total = Some(done);
                    }
                }
                200 if done == 0
                    && ((cx.checkpoint.is_none()
                        && cx.provider_id != "osm"
                        && cx.provider_id != carto_catalog::hydrosheds::PROVIDER)
                        || total == Some(requested)) =>
                {
                    if etag.is_some() && served_etag.is_some() && served_etag != etag {
                        return Err(Fetch::Changed);
                    }
                    let got = response.bytes.len() as u64;
                    if let Some(declared) = response
                        .header("content-length")
                        .and_then(|v| v.parse::<u64>().ok())
                        && declared != got
                    {
                        return Err(AcquisitionFailure::Transport {
                            status: Some(200),
                            message: format!(
                                "{}: {got} of {declared} bytes arrived",
                                without_query(location)
                            ),
                        }
                        .into());
                    }
                    if total.is_some_and(|t| t != got) {
                        return Err(Fetch::Changed);
                    }
                    etag = etag.or(served_etag);
                    last_modified =
                        last_modified.or(response.header("last-modified").map(str::to_owned));
                    file.write_all(&response.bytes)
                        .map_err(|e| staging_error(path, e))?;
                    if let Some((cache, key)) = &checkpoint
                        && response.header("etag") == etag.as_deref()
                    {
                        cache
                            .borrow_mut()
                            .store(key, done, &response.bytes)
                            .map_err(super::transfer::failure)?;
                    } else if let Some(cache) = cx.checkpoint {
                        cache
                            .borrow_mut()
                            .staged(got)
                            .map_err(super::transfer::failure)?;
                    }
                    done = got;
                    total = Some(got);
                }
                416 if total.is_none() && done > 0 => total = Some(done),
                200 => {
                    return Err(AcquisitionFailure::Transport {
                        status: Some(200),
                        message: format!(
                            "{}: the server stopped answering byte ranges part way",
                            without_query(location)
                        ),
                    }
                    .into());
                }
                _ => return Err(Self::failed(location, &response).into()),
            }
            if done > cap {
                return Err(AcquisitionFailure::SizeCap { bytes: done, cap }.into());
            }
            cx.bytes(done, total)?;
        }
        file.flush().map_err(|e| staging_error(path, e))?;
        file.sync_all().map_err(|e| staging_error(path, e))?;
        Ok(Downloaded {
            asset: ResolvedAsset {
                location: without_query(location),
                bytes: Some(done),
                sha256: None,
                etag,
                last_modified,
                bbox: None,
                pinned: None,
                published_checksum: None,
                item: None,
            },
        })
    }
}

fn staging_error(path: &Path, error: std::io::Error) -> Fetch {
    Fetch::Failed(SessionError::Write {
        path: PathBuf::from(path),
        error,
    })
}

/// `Content-Range: bytes a-b/total` (`total` `*` when unknown).
fn content_range(response: &HttpResponse) -> Option<(u64, u64, Option<u64>)> {
    let value = response.header("content-range")?;
    let (span, total) = value.strip_prefix("bytes ")?.split_once('/')?;
    let (start, end) = span.split_once('-')?;
    let (start, end) = (start.parse::<u64>().ok()?, end.parse::<u64>().ok()?);
    let total = match total {
        "*" => None,
        t => Some(t.parse::<u64>().ok()?),
    };
    (start <= end && total.is_none_or(|t| end < t)).then_some((start, end, total))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn staged_file_names_are_safe_and_keep_the_extension() {
        assert_eq!(
            file_name("https://h/x/ne_10m_rivers.geojson?sig=secret"),
            "ne_10m_rivers.geojson"
        );
        assert_eq!(file_name("https://h/../..%2F.."), "_2F..");
        assert_eq!(file_name("https://h/"), "download");
        assert_eq!(strong(Some("\"a\"")), Some("\"a\""));
        assert_eq!(strong(Some("W/\"a\"")), None);
        assert_eq!(strong(Some("\"a\", \"b\"")), None);
    }
}
