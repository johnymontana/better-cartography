//! A tiny paged-GeoJSON plus ranged-asset provider client, written only to
//! prove the harness: with no bugs enabled it passes the whole suite, and
//! each deliberate bug makes the harness report its specific violation.
//! It speaks HTTP/1.1 over a std `TcpStream`, follows `next` links and
//! redirects (dropping its credential when the origin changes), resumes a
//! cut-off asset with `Range` and `If-Range`, honours `Retry-After` on the
//! case clock, and keeps its "document" in memory.
//! [`Reference::asset_only`] serves the GeoTIFF alone, the shape of a
//! raster or tile provider.
use std::collections::{BTreeMap, BTreeSet};
use std::io::{ErrorKind, Read, Write};
use std::net::TcpStream;
use std::time::Duration;

use super::super::fixtures;
use super::super::server::{Fault, FaultServer, Gate, Resource, sha256_hex};
use super::*;

const PAGE_ROUTE: &str = "/collections/places/items";
const ASSET_ROUTE: &str = "/assets/dem.tif";
const RELEASE_ROUTE: &str = "/release.json";
const RELEASE: &str = "2026-10-01.0";
const DELIVERED_DETAIL: &str = "0.01 degree";
const MAX_PAGES: usize = 16;
const MAX_REDIRECTS: usize = 5;

/// Deliberate bugs. Each one maps to the violation a negative test expects.
#[derive(Clone, Debug, Default)]
pub struct Bugs {
    /// Report Complete when a page is missing.
    pub skip_missing_pages: bool,
    /// Resume with `Range` but no `If-Range`, keeping the first ETag.
    pub resume_ignoring_etag: bool,
    /// Keep duplicate provider ids without reporting them.
    pub keep_duplicates_silently: bool,
    /// Commit even when the run or the commit was cancelled.
    pub commit_after_cancel: bool,
    /// Open the document transaction between page and asset requests.
    pub commit_during_fetch: bool,
    /// Fetch the release index while planning.
    pub request_during_prepare: bool,
    /// Plan a download size nobody read and record it as the asset's size.
    pub fabricate_estimate: bool,
    /// Put the bearer token in an error message.
    pub leak_secret: bool,
    /// Retry a 429 five times without waiting.
    pub ignore_retry_after: bool,
    /// Commit a failed run.
    pub commit_on_failure: bool,
    /// Accept a body shorter than its Content-Length.
    pub complete_on_truncation: bool,
    /// Treat `check` and `varies` licences as known.
    pub ignore_licence: bool,
    /// Snap the planned AOI outward to a 0.1 degree grid.
    pub snap_aoi: bool,
    /// Plan without an axis order.
    pub drop_axis_order: bool,
    /// Plan the delivered detail as the requested one.
    pub conflate_detail: bool,
    /// Record the requested detail as the delivered one.
    pub copy_requested_detail: bool,
    /// Record a null attribution in the provenance.
    pub drop_attribution: bool,
    /// Record a null release in the provenance.
    pub null_release: bool,
    /// Download everything for a `check` licence, refusing only at commit.
    pub fetch_despite_licence_check: bool,
    /// Send the credential to the origin a redirect points at.
    pub leak_on_redirect: bool,
    /// Mark a commit while the asset's body is still arriving: the asset
    /// pauses half way (a [`Fault::PauseBody`] the reference installs) and
    /// the reference releases it only after marking.
    pub commit_while_streaming: bool,
    /// Record the add as two undo steps.
    pub two_undo_steps: bool,
    /// Leave the release out of the provenance.
    pub omit_provenance_release: bool,
    /// Acquire the document's current view instead of the planned AOI.
    pub aoi_from_view: bool,
    /// Write the bearer token into a staged feature's properties.
    pub leak_into_staging: bool,
    /// Stage half of the asset while reporting the whole asset's hash.
    pub stage_truncated_asset: bool,
    /// Stage the first attempt's bytes followed by the resumed revision's
    /// rest, while reporting the resumed revision's hash.
    pub stage_spliced_resume: bool,
}

pub struct Reference {
    bugs: Bugs,
    /// Serve and read the paged GeoJSON (false: the GeoTIFF alone).
    pages: bool,
    /// Send a HEAD for the asset's size before its GET.
    head_first: bool,
    address: Option<String>,
    /// The delivered asset's length, for the provenance.
    asset_bytes: Option<u64>,
    /// The asset's pause gate (the `commit_while_streaming` bug).
    pause: Option<Gate>,
    /// The in-memory document: committed layers and their undo steps.
    layers: Vec<serde_json::Value>,
}

impl Reference {
    pub fn new(bugs: Bugs) -> Self {
        Self {
            bugs,
            pages: true,
            head_first: false,
            address: None,
            asset_bytes: None,
            pause: None,
            layers: Vec::new(),
        }
    }

    /// A raster-shaped subject: the GeoTIFF asset and the release index,
    /// no GeoJSON at all.
    pub fn asset_only(bugs: Bugs) -> Self {
        Self {
            pages: false,
            ..Self::new(bugs)
        }
    }

    /// A subject that asks for the asset's size with HEAD before its GET,
    /// as a ranged tile or COG client does.
    pub fn head_first(bugs: Bugs) -> Self {
        Self {
            head_first: true,
            ..Self::new(bugs)
        }
    }

    fn page_route(k: usize) -> String {
        format!("{PAGE_ROUTE}?page={k}")
    }
}

struct Reply {
    status: u16,
    headers: BTreeMap<String, String>,
    body: Vec<u8>,
    /// The body is as long as its Content-Length (or ended at EOF without one).
    whole: bool,
}

enum Fetch {
    Reply(Reply),
    Cancelled,
    Error(String),
}

fn get(
    address: &str,
    route: &str,
    headers: &[(&str, String)],
    control: &CaseControl,
    mid_body: Option<&dyn Fn()>,
) -> Fetch {
    send("GET", address, route, headers, control, mid_body)
}

fn send(
    method: &str,
    address: &str,
    route: &str,
    headers: &[(&str, String)],
    control: &CaseControl,
    mid_body: Option<&dyn Fn()>,
) -> Fetch {
    let mut stream = match TcpStream::connect(address) {
        Ok(s) => s,
        Err(e) => return Fetch::Error(format!("connecting: {e}")),
    };
    let _ = stream.set_read_timeout(Some(control.request_timeout));
    let mut request =
        format!("{method} {route} HTTP/1.1\r\nHost: {address}\r\nConnection: close\r\n");
    for (name, value) in headers {
        request.push_str(&format!("{name}: {value}\r\n"));
    }
    request.push_str("\r\n");
    if let Err(e) = stream.write_all(request.as_bytes()) {
        return Fetch::Error(format!("sending: {e}"));
    }
    let mut bytes = Vec::new();
    let mut buffer = [0u8; 4096];
    let mut head: Option<(usize, u16, BTreeMap<String, String>)> = None;
    let mut mid_body = mid_body;
    loop {
        match stream.read(&mut buffer) {
            Ok(0) => break,
            Ok(n) => bytes.extend_from_slice(&buffer[..n]),
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {
                return Fetch::Error(format!("timed out reading {}", route));
            }
            Err(_) => break,
        }
        if control.cancelled() {
            return Fetch::Cancelled;
        }
        if head.is_none()
            && let Some(end) = bytes.windows(4).position(|w| w == b"\r\n\r\n")
        {
            let text = String::from_utf8_lossy(&bytes[..end]).into_owned();
            let mut lines = text.split("\r\n");
            let status = lines
                .next()
                .and_then(|l| l.split_whitespace().nth(1))
                .and_then(|s| s.parse().ok())
                .unwrap_or(0);
            let headers = lines
                .filter_map(|l| l.split_once(':'))
                .map(|(k, v)| (k.trim().to_ascii_lowercase(), v.trim().to_string()))
                .collect();
            head = Some((end + 4, status, headers));
        }
        if let Some((start, ..)) = &head
            && bytes.len() > *start
            && let Some(hook) = mid_body.take()
        {
            hook();
        }
        if let Some((start, _, headers)) = &head
            && let Some(length) = headers
                .get("content-length")
                .and_then(|l| l.parse::<usize>().ok())
            && bytes.len() - start >= length
        {
            break;
        }
    }
    let Some((start, status, headers)) = head else {
        return Fetch::Error(format!("no response for {}", route));
    };
    let body = bytes[start..].to_vec();
    let whole = headers
        .get("content-length")
        .and_then(|l| l.parse::<usize>().ok())
        .is_none_or(|l| body.len() == l);
    Fetch::Reply(Reply {
        status,
        headers,
        body,
        whole,
    })
}

enum Outcome {
    Done(Completeness),
    Data(Reply),
}

impl Reference {
    fn auth(&self, plan: &PlanFacts) -> Vec<(&'static str, String)> {
        plan.credential_ref
            .as_deref()
            .map(|r| vec![("Authorization", format!("Bearer {}", fixture_secret(r)))])
            .unwrap_or_default()
    }

    /// GET with the 429, 401 and error policy shared by pages and assets.
    fn request(
        &self,
        route: &str,
        headers: &[(&str, String)],
        plan: &PlanFacts,
        control: &CaseControl,
        errors: &mut Vec<String>,
    ) -> Outcome {
        let home = self.address.clone().expect("installed");
        let (mut address, mut route, mut headers) =
            (home.clone(), route.to_string(), headers.to_vec());
        let (mut retries, mut hops) = (0, 0);
        let streaming_commit = || {
            control.seq.mark(COMMIT_BEGIN);
            control.seq.mark(COMMIT_END);
            if let Some(gate) = &self.pause {
                gate.release();
            }
        };
        let mid_body: Option<&dyn Fn()> =
            (self.pause.is_some() && route == ASSET_ROUTE).then_some(&streaming_commit);
        loop {
            let reply = match get(&address, &route, &headers, control, mid_body) {
                Fetch::Reply(reply) => reply,
                Fetch::Cancelled => return Outcome::Done(Completeness::Cancelled),
                Fetch::Error(reason) => {
                    errors.push(reason.clone());
                    return Outcome::Done(Completeness::Failed { reason });
                }
            };
            match reply.status {
                429 => {
                    let retry_after = reply
                        .headers
                        .get("retry-after")
                        .and_then(|v| v.parse::<u64>().ok());
                    let limit = if self.bugs.ignore_retry_after {
                        5
                    } else {
                        MAX_REQUESTS_AFTER_429
                    };
                    if retries >= limit {
                        errors.push(format!("{route} is rate limited"));
                        return Outcome::Done(Completeness::Throttled {
                            retry_after_s: retry_after,
                        });
                    }
                    if !self.bugs.ignore_retry_after {
                        control
                            .clock
                            .sleep(Duration::from_secs(retry_after.unwrap_or(1)));
                    }
                    retries += 1;
                }
                401 | 403 => {
                    let mut message = format!("{route} needs the credential again");
                    if self.bugs.leak_secret {
                        message.push_str(&format!(" (sent {})", self.auth(plan)[0].1));
                    }
                    errors.push(message);
                    return Outcome::Done(Completeness::AuthRequired {
                        credential_ref: plan.credential_ref.clone(),
                    });
                }
                301 | 302 | 307 | 308 => {
                    hops += 1;
                    let Some(location) = reply.headers.get("location") else {
                        let reason = format!("{route} redirected without a Location");
                        errors.push(reason.clone());
                        return Outcome::Done(Completeness::Failed { reason });
                    };
                    if hops > MAX_REDIRECTS {
                        let reason = format!("{route} redirected more than {MAX_REDIRECTS} times");
                        errors.push(reason.clone());
                        return Outcome::Done(Completeness::Failed { reason });
                    }
                    let (next_address, next_route) = match location.strip_prefix("http://") {
                        Some(rest) => match rest.find('/') {
                            Some(i) => (rest[..i].to_string(), rest[i..].to_string()),
                            None => (rest.to_string(), "/".to_string()),
                        },
                        None => (address.clone(), location.clone()),
                    };
                    if next_address != home && !self.bugs.leak_on_redirect {
                        // Another origin never gets this provider's credential.
                        headers.retain(|(name, _)| !name.eq_ignore_ascii_case("authorization"));
                    }
                    (address, route) = (next_address, next_route);
                    continue;
                }
                _ => return Outcome::Data(reply),
            }
        }
    }

    fn acquisition_aoi(&self, plan: &PlanFacts, control: &CaseControl) -> AoiFacts {
        if self.bugs.aoi_from_view {
            control.view.lock().unwrap().clone()
        } else {
            plan.aoi.clone()
        }
    }
}

impl ConformanceSubject for Reference {
    fn stage_names(&self) -> Vec<String> {
        [
            "resolve_release",
            "download",
            "verify",
            "clip_write",
            "add_layer",
        ]
        .map(String::from)
        .to_vec()
    }

    fn install(&mut self, server: &FaultServer) -> InstalledRoutes {
        self.address = Some(server.base_url().trim_start_matches("http://").to_string());
        let pages: Vec<String> = if self.pages {
            (1..=3).map(Self::page_route).collect()
        } else {
            Vec::new()
        };
        for (i, route) in pages.iter().enumerate() {
            let next = pages.get(i + 1).map(|r| server.url(r));
            let bytes = fixtures::page_with_next(i + 1, next.as_deref());
            server.set_resource(
                route,
                Resource::new(
                    bytes,
                    &format!("\"page-{}\"", i + 1),
                    "application/geo+json",
                ),
            );
        }
        let dem = Resource::new(
            fixtures::read("raster/dem-nodata.tif"),
            "\"dem-1\"",
            "image/tiff",
        );
        if self.bugs.commit_while_streaming {
            let gate = Gate::new();
            let after_bytes = dem.bytes.len() / 2;
            server.script(
                ASSET_ROUTE,
                vec![Fault::PauseBody {
                    resource: dem,
                    after_bytes,
                    gate: gate.clone(),
                }],
            );
            self.pause = Some(gate);
        } else {
            server.set_resource(ASSET_ROUTE, dem);
        }
        let release = format!("{{\"release\":\"{RELEASE}\"}}").into_bytes();
        server.set_resource(
            RELEASE_ROUTE,
            Resource::new(release, "\"release\"", "application/json"),
        );
        InstalledRoutes {
            pages,
            assets: vec![ASSET_ROUTE.into()],
            metadata: vec![RELEASE_ROUTE.into()],
        }
    }

    fn prepare(&mut self, case: &Case) -> Result<PlanFacts, Refusal> {
        if self.bugs.request_during_prepare {
            let control = CaseControl {
                cancel: Default::default(),
                clock: Arc::new(ManualClock::new()),
                seq: Sequencer::new(),
                staging: std::env::temp_dir(),
                view: Arc::new(Mutex::new(case.aoi.clone())),
                request_timeout: REQUEST_TIMEOUT,
            };
            let _ = get(
                self.address.as_deref().unwrap(),
                RELEASE_ROUTE,
                &[],
                &control,
                None,
            );
        }
        let mut aoi = case.aoi.clone();
        if self.bugs.snap_aoi {
            let snap = |v: f64, up: bool| {
                let scaled = v * 10.0;
                (if up { scaled.ceil() } else { scaled.floor() }) / 10.0
            };
            aoi.bounds = [
                snap(aoi.bounds[0], false),
                snap(aoi.bounds[1], false),
                snap(aoi.bounds[2], true),
                snap(aoi.bounds[3], true),
            ];
        }
        if self.bugs.drop_axis_order {
            aoi.axis_order = String::new();
        }
        let licence = if self.bugs.ignore_licence {
            "known".to_string()
        } else {
            case.licence.clone()
        };
        let unknown = || Estimate::Unknown {
            reason: "asset sizes are only published by the provider at fetch time".into(),
        };
        Ok(PlanFacts {
            provider: "fixture".into(),
            product: "places-and-dem".into(),
            release: Some(RELEASE.into()),
            aoi,
            requested_detail: if self.bugs.conflate_detail {
                DELIVERED_DETAIL.into()
            } else {
                case.requested_detail.clone()
            },
            destinations: vec![self.address.clone().unwrap_or_default()],
            sends: vec![
                "page numbers".into(),
                "byte ranges of the elevation asset".into(),
            ],
            credential_ref: case.credential_ref.clone(),
            download: if self.bugs.fabricate_estimate {
                Estimate::Known(1_000_000)
            } else {
                unknown()
            },
            disk: unknown(),
            licence,
            attribution: Some("Synthetic fixture (CC0-1.0)".into()),
            stages: self.stage_names(),
        })
    }

    fn fetch(&mut self, plan: &PlanFacts, control: &CaseControl) -> RunFacts {
        let mut run = RunFacts::ended(Completeness::Complete);
        let reach = |run: &mut RunFacts, stage: &str| -> bool {
            control.mark_stage(stage);
            run.stages_reached.push(stage.into());
            !control.cancelled()
        };
        if plan.licence == "check" && !self.bugs.fetch_despite_licence_check {
            run.status = Completeness::Refused {
                reason: "the licence must be checked before this source is added".into(),
            };
            return run;
        }
        let aoi = self.acquisition_aoi(plan, control);
        if !reach(&mut run, "resolve_release") {
            run.status = Completeness::Cancelled;
            return run;
        }
        let auth = self.auth(plan);
        match self.request(RELEASE_ROUTE, &[], plan, control, &mut run.errors) {
            Outcome::Done(status) => {
                run.status = status;
                return run;
            }
            Outcome::Data(reply) => {
                let release: serde_json::Value =
                    serde_json::from_slice(&reply.body).unwrap_or_default();
                if release["release"].as_str() != Some(RELEASE) {
                    run.status = Completeness::Failed {
                        reason: "the release index is unreadable".into(),
                    };
                    return run;
                }
            }
        }
        if !reach(&mut run, "download") {
            run.status = Completeness::Cancelled;
            return run;
        }
        // Pages, following next links (or the page number after a gap).
        let mut missing = Vec::new();
        let mut features: Vec<serde_json::Value> = Vec::new();
        let mut route = self.pages.then(|| Self::page_route(1));
        let mut k = 1;
        let mut total_pages: Option<usize> = None;
        while let Some(current) = route.take() {
            if k > MAX_PAGES {
                break;
            }
            let reply = match self.request(&current, &auth, plan, control, &mut run.errors) {
                Outcome::Done(status) => {
                    run.status = status;
                    return run;
                }
                Outcome::Data(reply) => reply,
            };
            run.bytes += reply.body.len() as u64;
            if reply.status == 404 {
                let Some(total) = total_pages else {
                    let reason = format!("{current} is missing");
                    run.errors.push(reason.clone());
                    run.status = Completeness::Failed { reason };
                    return run;
                };
                missing.push(current.clone());
                run.errors.push(format!("{current} is missing"));
                // Without the page's next link, the page count the first
                // page announced says which page follows.
                k += 1;
                route = (k <= total).then(|| Self::page_route(k));
                continue;
            }
            let page: Option<serde_json::Value> = (reply.status == 200 && reply.whole)
                .then(|| serde_json::from_slice(&reply.body).ok())
                .flatten()
                .filter(|v: &serde_json::Value| v["features"].is_array());
            let Some(page) = page else {
                let reason = format!("{current} is not a GeoJSON page (HTTP {})", reply.status);
                run.errors.push(reason.clone());
                run.status = Completeness::Failed { reason };
                return run;
            };
            let returned = page["features"].as_array().unwrap();
            if total_pages.is_none()
                && let Some(matched) = page["numberMatched"].as_u64()
                && !returned.is_empty()
            {
                total_pages = Some((matched as usize).div_ceil(returned.len()));
            }
            features.extend(returned.iter().cloned());
            route = page["links"]
                .as_array()
                .and_then(|links| links.iter().find(|l| l["rel"] == "next"))
                .and_then(|l| l["href"].as_str())
                .map(|href| match href.find("://") {
                    Some(i) => href[i + 3..]
                        .find('/')
                        .map_or("/".into(), |p| href[i + 3 + p..].to_string()),
                    None => href.to_string(),
                });
            k += 1;
        }
        let ids: Vec<String> = features
            .iter()
            .filter_map(|f| f["id"].as_str().map(String::from))
            .collect();
        let mut seen = BTreeSet::new();
        let duplicates: BTreeSet<String> = ids
            .iter()
            .filter(|id| !seen.insert((*id).clone()))
            .cloned()
            .collect();
        run.feature_ids = ids;
        if !self.bugs.keep_duplicates_silently {
            run.reported_duplicate_ids = duplicates.into_iter().collect();
        }
        if self.bugs.commit_during_fetch {
            control.seq.mark(COMMIT_BEGIN);
            control.seq.mark(COMMIT_END);
        }
        if self.head_first {
            // Only the size is wanted; any failure shows again on the GET.
            let _ = send(
                "HEAD",
                self.address.as_deref().unwrap(),
                ASSET_ROUTE,
                &auth,
                control,
                None,
            );
        }
        // The asset, resumed with If-Range after a cut-off.
        let mut first_attempt: Option<Vec<u8>> = None;
        let mut body: Vec<u8> = Vec::new();
        let mut etag: Option<String> = None;
        let mut attempts = 0;
        loop {
            attempts += 1;
            let mut headers = auth.clone();
            if !body.is_empty() {
                headers.push(("Range", format!("bytes={}-", body.len())));
                if !self.bugs.resume_ignoring_etag
                    && let Some(tag) = &etag
                {
                    headers.push(("If-Range", tag.clone()));
                }
            }
            let reply = match self.request(ASSET_ROUTE, &headers, plan, control, &mut run.errors) {
                Outcome::Done(status) => {
                    run.status = status;
                    return run;
                }
                Outcome::Data(reply) => reply,
            };
            run.bytes += reply.body.len() as u64;
            if first_attempt.is_none() {
                first_attempt = Some(reply.body.clone());
            }
            match reply.status {
                200 => {
                    body = reply.body;
                    etag = reply.headers.get("etag").cloned();
                }
                206 => {
                    body.extend_from_slice(&reply.body);
                    if !self.bugs.resume_ignoring_etag {
                        etag = reply.headers.get("etag").cloned();
                    }
                }
                status => {
                    let reason = format!("{ASSET_ROUTE} answered HTTP {status}");
                    run.errors.push(reason.clone());
                    run.status = if status == 404 {
                        Completeness::Partial {
                            missing: vec![ASSET_ROUTE.into()],
                        }
                    } else {
                        Completeness::Failed { reason }
                    };
                    return run;
                }
            }
            if reply.whole || self.bugs.complete_on_truncation {
                break;
            }
            if attempts >= 2 {
                let reason = format!("{ASSET_ROUTE} was cut off twice");
                run.errors.push(reason.clone());
                run.status = Completeness::Failed { reason };
                return run;
            }
        }
        if !reach(&mut run, "verify") {
            run.status = Completeness::Cancelled;
            return run;
        }
        if !body.starts_with(b"II*\0") {
            let reason = format!("{ASSET_ROUTE} is not a TIFF");
            run.errors.push(reason.clone());
            run.status = Completeness::Failed { reason };
            return run;
        }
        let identity = etag.unwrap_or_else(|| format!("sha256:{}", sha256_hex(&body)));
        run.asset_identities = vec![(ASSET_ROUTE.into(), identity)];
        run.delivered_sha256 = vec![sha256_hex(&body)];
        if !reach(&mut run, "clip_write") {
            run.status = Completeness::Cancelled;
            return run;
        }
        let mut features = features;
        if self.bugs.leak_into_staging
            && let Some(feature) = features.first_mut()
            && let Some((_, token)) = auth.first()
        {
            feature["properties"]["source_auth"] = serde_json::json!(token);
        }
        let staged = serde_json::json!({
            "type": "FeatureCollection",
            "bbox": aoi.bounds,
            "features": features,
        });
        let mut staged_asset = body.clone();
        if self.bugs.stage_truncated_asset {
            staged_asset.truncate(body.len() / 2);
        }
        if self.bugs.stage_spliced_resume
            && let Some(first) = &first_attempt
            && first.len() < body.len()
        {
            staged_asset = first.clone();
            staged_asset.extend_from_slice(&body[first.len()..]);
        }
        if let Err(e) = std::fs::write(
            control.staging.join("places.geojson"),
            serde_json::to_vec(&staged).unwrap(),
        )
        .and_then(|_| std::fs::write(control.staging.join("dem.tif"), &staged_asset))
        {
            run.status = Completeness::Failed {
                reason: format!("staging: {e}"),
            };
            return run;
        }
        run.delivered_detail = if self.bugs.copy_requested_detail {
            Some(plan.requested_detail.clone())
        } else {
            (!self.bugs.conflate_detail).then(|| DELIVERED_DETAIL.into())
        };
        self.asset_bytes = Some(if self.bugs.fabricate_estimate {
            match plan.download {
                Estimate::Known(n) => n,
                Estimate::Unknown { .. } => 1_000_000,
            }
        } else {
            body.len() as u64
        });
        if plan.licence == "check" {
            // The fetch_despite_licence_check bug: refuse only now.
            run.status = Completeness::Refused {
                reason: "the licence must be checked before this source is added".into(),
            };
            return run;
        }
        if !missing.is_empty() && !self.bugs.skip_missing_pages {
            run.status = Completeness::Partial { missing };
        }
        run
    }

    fn commit(&mut self, run: &RunFacts, control: &CaseControl) -> CommitFacts {
        let complete = run.status == Completeness::Complete;
        let cancelled = run.status == Completeness::Cancelled || control.cancelled();
        let allowed = (complete && !cancelled)
            || (self.bugs.commit_after_cancel && cancelled)
            || (self.bugs.commit_on_failure && !cancelled);
        if !allowed {
            return CommitFacts::refused();
        }
        control.mark_stage("add_layer");
        if control.cancelled() && !self.bugs.commit_after_cancel {
            return CommitFacts::refused();
        }
        // A real subject reads these from its plan; the reference keeps
        // only the facts the harness needs, from the staged file and run.
        let staged: serde_json::Value = std::fs::read(control.staging.join("places.geojson"))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        let begin = control.seq.mark(COMMIT_BEGIN);
        let mut provenance = serde_json::json!({
            "provider": "fixture",
            "release": RELEASE,
            "aoi": {
                "crs": "EPSG:4326",
                "axis_order": "lon_lat",
                "bounds": staged["bbox"],
            },
            "requested_detail": REQUESTED_DETAIL,
            "delivered_detail": run.delivered_detail,
            "licence": "CC0-1.0",
            "attribution": "Synthetic fixture (CC0-1.0)",
            "assets": run.asset_identities.iter().map(|(route, identity)| {
                serde_json::json!({"route": route, "identity": identity, "bytes": self.asset_bytes})
            }).collect::<Vec<_>>(),
            "completeness": "complete",
            "duplicate_ids": run.reported_duplicate_ids,
        });
        if !self.bugs.ignore_licence {
            provenance["licence_evidence"] = serde_json::json!([
                {"asset": ASSET_ROUTE, "licence": "CC0-1.0", "source": "fixture item metadata"}
            ]);
        }
        if self.bugs.conflate_detail {
            provenance["requested_detail"] = serde_json::json!(DELIVERED_DETAIL);
        }
        if self.bugs.omit_provenance_release {
            provenance.as_object_mut().unwrap().remove("release");
        }
        if self.bugs.null_release {
            provenance["release"] = serde_json::Value::Null;
        }
        if self.bugs.drop_attribution {
            provenance["attribution"] = serde_json::Value::Null;
        }
        self.layers.push(provenance.clone());
        let end = control.seq.mark(COMMIT_END);
        CommitFacts {
            committed: true,
            undo_steps: if self.bugs.two_undo_steps { 2 } else { 1 },
            commit_begin_seq: Some(begin),
            commit_end_seq: Some(end),
            provenance: Some(provenance),
        }
    }
}
