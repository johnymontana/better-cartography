//! A single bounded Area API GET, after a reviewed and explicitly started
//! plan. The path containing the MAP_KEY never enters a receipt or diagnostic.
use super::{AcquisitionFailure, AcquisitionRunner, Delivered, StageContext};
use crate::SessionError;
use carto_catalog::{AcquisitionPlan, Completeness, DatasetDescriptor, Stage, firms};
#[cfg(any(test, not(feature = "mac-smoke")))]
use carto_data::http::{self, HttpError};
use carto_data::http::{HttpRequest, HttpResponse};
use serde_json::json;
use std::sync::atomic::{AtomicI64, Ordering};

pub(super) struct FirmsRunner;
static NEXT: AtomicI64 = AtomicI64::new(0);

#[cfg(any(test, feature = "mac-smoke"))]
const AT: i64 = 1_798_502_400;
#[cfg(any(test, feature = "mac-smoke"))]
const DATA: &[u8] = include_bytes!("../../../../../testdata/firms/noaa20.csv");

#[cfg(feature = "mac-smoke")]
fn smoke_profile(credential: &carto_catalog::CredentialRef) -> bool {
    matches!(credential, carto_catalog::CredentialRef::Profile { profile_id } if profile_id == "firms-smoke")
}

#[cfg(feature = "mac-smoke")]
impl crate::Session {
    /// The recorded Add uses a fixed retrieval time. Inspect and export that
    /// receipt at its exact cutoff even on a Mac with a different wall clock.
    pub(crate) fn firms_smoke_time(source: &carto_catalog::SourceSnapshot, now: i64) -> i64 {
        if let Some(feed) = &source.firms
            && smoke_profile(&source.credential)
            && feed.retrieved_at == AT
            && feed.source_sha256 == crate::catalog_service::sha256_hex(DATA)
        {
            return AT + firms::TTL;
        }
        now
    }
}

fn invalid(reason: &'static str) -> SessionError {
    AcquisitionFailure::Verify {
        reason: reason.into(),
    }
    .into()
}

fn throttled(at: i64, next: i64) -> SessionError {
    AcquisitionFailure::Throttled {
        retry_after_s: Some(next.saturating_sub(at) as u64),
    }
    .into()
}

// The server counts transactions, not requests. Reserve a whole local
// interval rather than infer an undocumented cost from the area or days.
fn reserve(next: &AtomicI64, at: i64) -> Result<(), SessionError> {
    next.fetch_update(Ordering::SeqCst, Ordering::SeqCst, |until| {
        (at >= until).then(|| firms::next_request(at, None))
    })
    .map(|_| ())
    .map_err(|until| throttled(at, until))
}

fn response(next: &AtomicI64, at: i64, reply: HttpResponse) -> Result<Vec<u8>, SessionError> {
    match reply.status {
        200 if !reply.headers.contains_key("content-range") => Ok(reply.bytes),
        429 => {
            let until = firms::next_request(at, reply.header("retry-after"));
            next.fetch_max(until, Ordering::SeqCst);
            Err(throttled(at, until))
        }
        401 | 403 => Err(invalid(
            "FIRMS refused this MAP_KEY. Check the account in Catalog Connections.",
        )),
        _ => Err(AcquisitionFailure::Transport {
            status: Some(reply.status),
            message: "FIRMS coverage unavailable. No redirect or retry was attempted.".into(),
        }
        .into()),
    }
}

#[cfg(any(test, not(feature = "mac-smoke")))]
fn sanitized(error: HttpError) -> HttpError {
    match error {
        HttpError::InvalidUrl(_) | HttpError::Transport(_) => {
            HttpError::Transport("FIRMS request failed".into())
        }
        _ => error,
    }
}

fn request(plan: &AcquisitionPlan, cx: &StageContext<'_>) -> Result<(Vec<u8>, i64), SessionError> {
    let key = cx
        .bearer_for(firms::ENDPOINT)
        .filter(|key| {
            key.len() == 32
                && key
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        })
        .ok_or_else(|| invalid("Connect a valid FIRMS MAP_KEY in Catalog Connections."))?;
    let b = plan.area.bounds;
    let days = firms::days(&plan.dataset_id).map_err(invalid)?;
    let limit = cx.limits().max_download_bytes.min(firms::MAX_BYTES as u64) as usize;
    if limit == 0 {
        return Err(invalid("FIRMS download budget exhausted."));
    }
    let public = HttpRequest {
        url: firms::ENDPOINT,
        range: None,
        if_match: None,
        bearer: None,
        limit,
        timeout: cx.limits().request_timeout,
    };
    #[cfg(test)]
    if let Some((fixture, at)) = REPLAY.take() {
        let reply = cx.bounded(public, |_, _| fixture.map_err(sanitized))?;
        let gate = AtomicI64::new(0);
        return Ok((response(&gate, at, reply)?, at));
    }
    // The app starts Add on a worker, so the unit test's thread-local
    // replay cannot carry it. Compile out the live path in the smoke host.
    #[cfg(feature = "mac-smoke")]
    {
        if !smoke_profile(&plan.credential)
            || key.as_bytes() != [b'0'; 32]
            || days != 3
            || [b.west, b.south, b.east, b.north] != [22.5, -28.6, 22.6, -28.5]
        {
            return Err(invalid("No matching FIRMS recording. No request was sent."));
        }
        reserve(&NEXT, AT)?;
        let reply = cx.bounded(public, |safe, _| {
            if DATA.len() > safe.limit {
                return Err(carto_data::http::HttpError::TooLarge { limit: safe.limit });
            }
            Ok(HttpResponse {
                status: 200,
                header_bytes: 0,
                request_bytes: 0,
                headers: Default::default(),
                bytes: DATA.to_vec(),
            })
        })?;
        Ok((response(&NEXT, AT, reply)?, AT))
    }
    #[cfg(not(feature = "mac-smoke"))]
    {
        if http::network_denied() {
            return Err(invalid("FIRMS is offline. No request was sent."));
        }
        reserve(&NEXT, firms::now())?;
        let reply = cx.bounded(public, |safe, cancel| {
            let private = format!(
                "{}csv/{key}/VIIRS_NOAA20_NRT/{},{},{},{}/{days}",
                firms::ENDPOINT,
                b.west,
                b.south,
                b.east,
                b.north
            );
            // The transfer ledger and HTTP error adapter only see the safe base.
            http::fetch_one(
                &HttpRequest {
                    url: &private,
                    ..*safe
                },
                cancel,
            )
            .map_err(sanitized)
        })?;
        let at = firms::now();
        Ok((response(&NEXT, at, reply)?, at))
    }
}

impl AcquisitionRunner for FirmsRunner {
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
        cx.enter(Stage::ResolveRelease)?;
        if descriptor.source_location != firms::ENDPOINT
            || descriptor.network.destination_host != firms::HOST
        {
            return Err(invalid(
                "FIRMS destination changed. Review the source again.",
            ));
        }
        firms::check_area(&plan.area).map_err(invalid)?;
        cx.enter(Stage::Download)?;
        let (bytes, at) = request(plan, cx)?;
        cx.bytes(bytes.len() as u64, Some(bytes.len() as u64))?;
        cx.enter(Stage::Verify)?;
        let delivery =
            firms::parse(&plan.dataset_id, &plan.area.bounds, &bytes, at).map_err(invalid)?;
        let mut features = Vec::with_capacity(delivery.detections.len());
        for d in &delivery.detections {
            if cx.cancelled() {
                return Err(SessionError::Cancelled);
            }
            features.push(json!({"type":"Feature","geometry":{"type":"Point","coordinates":[d.longitude,d.latitude]},
                "properties":{"observed_utc":firms::utc(d.observed_at),"instrument":delivery.instrument,
                "confidence":d.confidence,"processing":d.processing}}));
        }
        let file = cx.staging().join("firms.geojson");
        let data = json!({"type":"FeatureCollection","features":features});
        std::fs::write(&file, serde_json::to_vec(&data)?)
            .map_err(|_| invalid("Cannot stage FIRMS observations."))?;
        Ok(Delivered {
            file,
            assets: vec![],
            delivered_detail: descriptor.detail.clone(),
            delivered_count: Some(delivery.detections.len() as u64),
            duplicate_ids: vec![],
            transformations: vec![
                "VIIRS pixel centres as WGS84 points. No fire perimeter or safety inference."
                    .into(),
            ],
            completeness: Completeness::Complete,
            lookout: None,
            firms: Some(delivery),
        })
    }
}

#[cfg(test)]
type Replay = (Result<HttpResponse, HttpError>, i64);

#[cfg(test)]
thread_local! {
    static REPLAY: std::cell::Cell<Option<Replay>> = const { std::cell::Cell::new(None) };
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        AcquisitionOptions, AreaKind, Bbox, ConnectionProfile, CredentialRef, JobRequest,
        MemoryCredentialStore, PlanRequest, Secret, Session,
    };
    use std::sync::Arc;
    const TEST_KEY: &str = "offlineexample0123456789abcdefgh";

    #[test]
    fn firms_quota_retry_and_secret_path_are_guarded() {
        let gate = AtomicI64::new(0);
        reserve(&gate, AT).unwrap();
        assert!(reserve(&gate, AT + 599).is_err());
        let reply = HttpResponse {
            status: 429,
            header_bytes: 0,
            request_bytes: 0,
            headers: [("retry-after".into(), vec!["1200".into()])].into(),
            bytes: TEST_KEY.as_bytes().to_vec(),
        };
        let error = response(&gate, AT, reply).unwrap_err().to_string();
        assert!(error.contains("1200") && !error.contains(TEST_KEY));
        assert!(reserve(&gate, AT + 1199).is_err());
        assert!(reserve(&gate, AT + 1200).is_ok());
        let failed = HttpError::Transport(format!("{}csv/{TEST_KEY}/", firms::ENDPOINT));
        assert!(!sanitized(failed).to_string().contains(TEST_KEY));
        // A partial CSV can end on a valid row. Never publish it as complete.
        for status in [200, 206, 302] {
            let partial = HttpResponse {
                status,
                header_bytes: 0,
                request_bytes: 0,
                headers: [("content-range".into(), vec!["bytes 0-80/100".into()])].into(),
                bytes: DATA.to_vec(),
            };
            assert!(response(&gate, AT, partial).is_err());
        }
    }

    #[test]
    fn firms_offline_add_persists_dated_points_and_checks_export() {
        let _offline = http::NetworkDenied::enter();
        let mut s = Session::new("FIRMS");
        s.set_crs("EPSG:4326").unwrap();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("observations.bcarto");
        let mut request = PlanRequest {
            dataset_id: firms::THREE_DAYS.into(),
            area: AreaKind::CurrentView {
                extent: Bbox::new(22.5, -28.6, 22.6, -28.5),
            },
            clip: true,
            area_rule: Default::default(),
            layer_name: None,
            credential: CredentialRef::None,
            zoom: None,
            service_options: None,
            ogc_imagery: None,
        };
        assert!(!s.catalog_plan(request.clone()).unwrap().acquirable);
        let store = Arc::new(MemoryCredentialStore::default());
        let profile = ConnectionProfile {
            profile_id: "firms".into(),
            provider_profile: "firms".into(),
        };
        let connect =
            |host| store.set_scoped(profile.clone(), Secret::new(TEST_KEY.into()).unwrap(), host);
        assert!(connect(None).is_err());
        assert!(connect(Some("not-nasa.example".into())).is_err());
        connect(Some(firms::HOST.into())).unwrap();
        s.set_credential_store(Some(store));
        request.credential = CredentialRef::Profile {
            profile_id: "firms".into(),
        };
        let plan = s.catalog_plan(request).unwrap();
        let failed = HttpError::Transport(format!("{}csv/{TEST_KEY}/", firms::ENDPOINT));
        REPLAY.set(Some((Err(failed), AT)));
        let error = s
            .run_acquisition(
                plan.clone(),
                JobRequest::default(),
                AcquisitionOptions::default(),
            )
            .err()
            .unwrap();
        assert!(!error.to_string().contains(TEST_KEY));
        assert!(
            !serde_json::to_string(&s.job_list())
                .unwrap()
                .contains(TEST_KEY)
        );
        assert!(s.list_layers().is_empty());
        let response = || HttpResponse {
            status: 200,
            header_bytes: 0,
            request_bytes: 0,
            headers: Default::default(),
            bytes: DATA.to_vec(),
        };
        REPLAY.set(Some((Ok(response()), AT)));
        let before = s.project_json().unwrap();
        let prepared = s
            .begin_acquisition(
                plan.clone(),
                JobRequest::default(),
                AcquisitionOptions::default(),
            )
            .unwrap()
            .into_new()
            .unwrap()
            .prepare()
            .unwrap();
        // The document may close after decoding but before the table swap.
        prepared.publication.as_ref().unwrap().stop();
        assert!(s.commit_acquisition(prepared).is_err());
        assert_eq!(s.project_json().unwrap(), before);
        assert!(s.list_layers().is_empty());
        REPLAY.set(Some((Ok(response()), AT)));
        let outcome = s
            .run_acquisition(plan, JobRequest::default(), AcquisitionOptions::default())
            .unwrap()
            .into_new()
            .unwrap();
        let id = outcome.layer.id;
        s.save_package(&path).unwrap();
        let reopened = Session::open_package(&path).unwrap();
        let review = reopened.refresh_review(&id).unwrap();
        assert!(!review.can_compare && review.advice.contains("new Add"));
        let report = reopened.layer_source(&id).unwrap().unwrap();
        assert!(!serde_json::to_string(&report).unwrap().contains(TEST_KEY));
        let data = report.snapshot.firms.as_ref().unwrap();
        assert_eq!(data.detections.len(), 15);
        assert_eq!(data.retrieved_at, AT);
        assert_eq!(report.snapshot.retrieved_on, "2026-12-29");
        let mut shifted = report.snapshot.clone();
        shifted.retrieved_on = "2026-12-30".to_owned();
        assert!(firms::verify_snapshot(&shifted).is_err());
        // A project cannot opt this snapshot into refresh by inventing a key.
        let mut forged = report.snapshot.clone();
        forged.feature_key = Some(carto_catalog::FeatureKey {
            column: "observed_utc".into(),
            scope: "firms".into(),
            stability: "unverified".into(),
        });
        assert!(firms::verify_snapshot(&forged).is_err());
        let fresh = reopened.firms_at(firms::THREE_DAYS, Some(&id), AT).unwrap();
        assert_eq!(fresh.freshness, firms::Freshness::Fresh);
        let stale = reopened
            .firms_at(firms::THREE_DAYS, Some(&id), AT + firms::TTL)
            .unwrap();
        assert_eq!(stale.freshness, firms::Freshness::Expired);
        let export = |time| crate::catalog_rights::check_hazard(&report.snapshot, time);
        assert!(export(AT - 1).is_err());
        assert!(export(AT + firms::TTL - 1).is_ok());
        assert!(export(AT + firms::TTL).is_err());
    }
}
