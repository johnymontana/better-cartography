//! The provider conformance suite: one set of scenarios every M4 provider
//! adapter runs against the [`FaultServer`], with checks that return typed
//! [`Violation`]s instead of panicking.
//!
//! # The seam
//!
//! The harness knows nothing of a provider's protocol or of `carto-catalog`'s
//! types. An adapter test implements [`ConformanceSubject`] for a thin
//! wrapper around its provider:
//!
//! - [`install`](ConformanceSubject::install) serves the provider's fixture
//!   responses on the server (pages, assets, metadata) and returns their
//!   routes, so a scenario can target "page 1" or "asset 0" without knowing
//!   the protocol;
//! - [`prepare`](ConformanceSubject::prepare) maps the case to the
//!   provider's plan (#51's `AcquisitionPlan`) and returns it as
//!   [`PlanFacts`];
//! - [`fetch`](ConformanceSubject::fetch) runs the acquisition into
//!   [`CaseControl::staging`] and returns [`RunFacts`];
//! - [`commit`](ConformanceSubject::commit) publishes the staged result
//!   into its document (or refuses) and returns [`CommitFacts`], with the
//!   provenance it recorded (#51's `SourceSnapshot`) as JSON.
//!
//! Mapping product types into these facts happens only in the adapter's
//! tests, never in this crate, so `carto-catalog` can dev-depend on the
//! testkit without a cycle.
//!
//! # What a subject reports on the sequencer
//!
//! [`CaseControl::seq`] is the server's [`Sequencer`], which numbers every
//! request. A subject marks `stage:<name>` (see [`CaseControl::mark_stage`])
//! when it enters each stage it declared in
//! [`stage_names`](ConformanceSubject::stage_names), and
//! [`COMMIT_BEGIN`]/[`COMMIT_END`] around its document transaction. The
//! harness cancels "at a stage" by setting [`CaseControl::cancel`] when the
//! stage is marked, and checks ordering against requests without timing.
//!
//! # The fixed decisions it checks
//!
//! - prepare sends no request (descriptors ship with the app; search and
//!   plan work offline): [`Violation::RequestDuringPrepare`];
//! - licence `check` blocks the acquisition (#51: `Blocker::LicenceToCheck`
//!   makes the plan not acquirable, so no request is sent and nothing is
//!   committed); `varies` needs per-item evidence:
//!   [`Violation::LicenceCheckNotBlocking`], [`Violation::MissingProvenance`];
//! - the AOI is frozen at plan time with an explicit CRS and axis order
//!   (lon/lat canonical): its CRS, axis order and bounds equal the case's,
//!   and so does its polygon when the plan reports one (#51's `Area` has
//!   bounds only): [`Violation::AoiNotFrozen`],
//!   [`Violation::AoiMissingCrsOrAxis`];
//! - requested and delivered detail are separate facts: the plan records
//!   the case's requested detail, and a delivered detail, when known, is
//!   not a copy of it (every case requests [`REQUESTED_DETAIL`], finer
//!   than any fixture delivers, unless the subject declares a
//!   [`fixed_detail`](ConformanceSubject::fixed_detail)). An unknown
//!   delivered detail (`None`, null) stays unknown and passes:
//!   [`Violation::DetailConflated`];
//! - an unknown estimate has a reason, and a size the server never declared
//!   is never recorded as a number: a provenance asset's `bytes`, when
//!   present, is the length actually served on its route:
//!   [`Violation::FabricatedEstimate`]. This is weaker than "an unknown
//!   size stays unknown": [`Scenario::UnknownSize`] removes
//!   `Content-Length` after the plan is made (offline, from the
//!   descriptor), so a plan's `Known` estimate is not compared with
//!   anything, and a provenance that omits `bytes` passes. Whether a
//!   descriptor's estimate basis is honest is the adapter's own test;
//! - credentials are opaque references, and no secret reaches any fact,
//!   error, log or staged file (each file under [`CaseControl::staging`]
//!   is read after the commit; the field is `staging:<relative path>`):
//!   [`Violation::SecretLeak`];
//! - no document transaction spans network work: no `commit*` mark falls
//!   inside a request's `[seq, end_seq]` interval and the transaction
//!   begins after the last request has finished, response body included:
//!   [`Violation::CommitSpansNetwork`]; one undo step per add:
//!   [`Violation::UndoSteps`];
//! - cancel at any stage leaves nothing committed:
//!   [`Violation::LateCancelCommit`];
//! - an omitted page or missing asset is never complete:
//!   [`Violation::OmittedPages`], [`Violation::CompleteWithMissingData`];
//! - a resume across a changed ETag restarts or fails:
//!   [`Violation::StaleResume`]. The harness also reads the staged files,
//!   so the reported hashes are not taken on trust: a staged copy of a
//!   revision the run did not report, or one spliced from two revisions,
//!   is [`Violation::StaleResume`], and a staged proper prefix of a served
//!   asset in a complete run is [`Violation::CompleteWithMissingData`]
//!   (files that were transformed are not judged);
//! - a cancel during a paused body must happen: a subject that never
//!   reaches the paused body (in [`Scenario::CancelDuringHeldBody`]) gets
//!   [`Violation::WrongOutcome`], and a `varies` licence must either block
//!   or commit with evidence;
//! - duplicate provider ids are reported ([`Violation::DuplicateIdsHidden`])
//!   or a strict paged service rejects the entire snapshot;
//! - redirects are followed, and a credential is never sent to another
//!   origin: [`Violation::SecretLeak`] with field `redirect`;
//! - 429 is throttled without a retry storm (on a [`ManualClock`]):
//!   [`Violation::RetryStorm`];
//! - failures commit nothing: [`Violation::CommittedOnFailure`]. Only a
//!   `Complete` run may commit. The design's explicit "keep completed
//!   subset" (701 catalog review; #51's `Completeness::Partial`) is a
//!   user choice the `commit(run, control)` seam cannot express, so it is
//!   out of scope here: a subject that offers it tests that path itself,
//!   and the default (no publication) is what this suite checks.
//!
//! # Provenance
//!
//! A committed result's [`CommitFacts::provenance`] is an object with the
//! keys in [`REQUIRED_PROVENANCE`]: `provider`, `release`, `aoi` (`crs`,
//! `axis_order`, `bounds`), `requested_detail`, `delivered_detail`,
//! `licence`, `attribution`, `assets` (`[{"route", "identity", "bytes"?}]`)
//! and `completeness`, plus a non-empty `licence_evidence` array when the
//! licence is `varies`. #51's `SourceSnapshot` names are accepted for
//! three of them ([`PROVENANCE_ALIASES`]: `provider_id`, `requested_area`,
//! `resolved_assets`), with `bounds` as an array or as `{west, south,
//! east, north}` and an asset's route as `route` or its `location` URL, so
//! an adapter can pass its stored snapshot as is (plus `crs` and
//! `axis_order`, which #51's `Area` has). Values are checked, not only keys: `provider`,
//! `licence` and `aoi` are never null, `release` equals the plan's when the
//! plan names one, `attribution` equals the plan's
//! when the plan has one, `requested_detail` equals the plan's,
//! `delivered_detail` may be null, and `completeness` is `"complete"` (or
//! `{"kind": "complete"}`, #51's tagged form). A missing or wrong value is
//! [`Violation::MissingProvenance`] naming the field.
//!
//! # Credentials
//!
//! Every case carries [`FIXTURE_CREDENTIAL_REF`]. A subject that uses
//! credentials resolves it in its test credential store to
//! [`fixture_secret`]; the harness registers that secret with the server
//! (so the request log redacts it) and checks that it appears in no fact.
//!
//! # Live suites
//!
//! Real-provider runs are separate and opt-in: `#[ignore]` tests that also
//! require `CARTO_LIVE_PROVIDERS=1`, credentials from secure local
//! configuration, and results in `engine/target/catalog-live/<provider>.json`
//! with `"environment": "live"`, never under `testdata`.
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use serde::Serialize;

use super::clock::{Clock, ManualClock};
use super::redact::{REDACTED, leaked, redact_url};
use super::server::{Fault, FaultServer, Gate, LoggedRequest, Resource, Sequencer, sha256_hex};

#[cfg(test)]
mod reference;

/// The opaque credential reference every case carries.
pub const FIXTURE_CREDENTIAL_REF: &str = "fixture-profile";
/// Requests a subject may send after the first 429, each after sleeping
/// at least `Retry-After` on the case clock.
pub const MAX_REQUESTS_AFTER_429: usize = 2;
/// Prefix of the sequencer label a subject marks when it enters a stage.
pub const STAGE_MARK: &str = "stage:";
/// Sequencer label a subject marks when its document transaction begins.
pub const COMMIT_BEGIN: &str = "commit:begin";
/// Sequencer label a subject marks when its document transaction ends.
pub const COMMIT_END: &str = "commit:end";
/// Keys a committed result's provenance object must have.
pub const REQUIRED_PROVENANCE: [&str; 9] = [
    "provider",
    "release",
    "aoi",
    "requested_detail",
    "delivered_detail",
    "licence",
    "attribution",
    "assets",
    "completeness",
];
/// `(harness name, #51 SourceSnapshot name)`: a provenance object may use
/// either, so an adapter can record its stored `SourceSnapshot` as is
/// (an addition to the #335 contract).
pub const PROVENANCE_ALIASES: [(&str, &str); 3] = [
    ("provider", "provider_id"),
    ("aoi", "requested_area"),
    ("assets", "resolved_assets"),
];
/// The detail every case requests (finer than any fixture delivers).
pub const REQUESTED_DETAIL: &str = "0.005 degree";
/// How long a held response waits for a subject to time out by itself
/// before the harness releases it (a subject without a timeout).
const HOLD_WATCHDOG: Duration = Duration::from_secs(10);
/// How long the harness waits for a request a subject may still be sending.
const SETTLE: Duration = Duration::from_millis(20);
/// [`CaseControl::request_timeout`] in every scenario but
/// [`Scenario::Timeout`]: long enough that a loaded machine never turns a
/// clean run into a timeout.
pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(5);
/// [`CaseControl::request_timeout`] in [`Scenario::Timeout`], whose held
/// response never answers before the subject gives up (and is released by
/// a watchdog after 10 s for a subject without a timeout).
pub const TIMEOUT_SCENARIO_TIMEOUT: Duration = Duration::from_secs(1);
/// Path prefix of the same-origin hop in [`Scenario::Redirect`].
pub const REDIRECT_HOP: &str = "/redirect-hop";

/// The secret a test credential store resolves `credential_ref` to.
/// Deterministic, never a real credential.
pub fn fixture_secret(credential_ref: &str) -> String {
    format!(
        "fixture-secret-{}",
        &sha256_hex(credential_ref.as_bytes())[..20]
    )
}

/// A provider adapter under test. See the module documentation.
pub trait ConformanceSubject {
    /// The provider's declared stages, in order (#51's `Stage::as_str`).
    fn stage_names(&self) -> Vec<String>;
    /// Serve the provider's fixture responses on `server` and name them.
    fn install(&mut self, server: &FaultServer) -> InstalledRoutes;
    /// Plan the case. Must send no request.
    fn prepare(&mut self, case: &Case) -> Result<PlanFacts, Refusal>;
    /// Acquire into `control.staging`, honouring `control.cancel`.
    fn fetch(&mut self, plan: &PlanFacts, control: &CaseControl) -> RunFacts;
    /// Publish the staged result, or refuse.
    fn commit(&mut self, run: &RunFacts, control: &CaseControl) -> CommitFacts;
    /// The detail this provider delivers by construction, when its
    /// descriptor fixes it (Natural Earth's `1:10m`: #51 plans
    /// `requested_detail` from `descriptor.detail`, and the product is that
    /// scale). The harness then requests this detail instead of
    /// [`REQUESTED_DETAIL`] and accepts a delivered detail equal to it; the
    /// plan and provenance must still record it as the requested detail.
    /// `None` (the default): the detail is read from what was delivered,
    /// and a delivered detail equal to the requested one is
    /// [`Violation::DetailConflated`]. (An addition to the #335 contract.)
    fn fixed_detail(&self) -> Option<String> {
        None
    }
    /// The provider follows a redirect only on its own origin (#349: a
    /// WFS or OGC API service promises its requests, and the area's bbox
    /// in them, go to its host only). [`Scenario::Redirect`] then expects
    /// the same-origin hop followed, the cross-origin one refused, nothing
    /// committed and no request on the second origin. `false` (the
    /// default): a cross-origin redirect (a CDN) is followed. (An addition
    /// to the #335 contract.)
    fn same_origin_redirects_only(&self) -> bool {
        false
    }
    /// A paged service promises one feature per ID (#1154). Reusing an
    /// earlier ID in place of a later one must fail verification without
    /// publishing. Other subjects must still deliver and report duplicates.
    fn rejects_repeated_page_ids(&self) -> bool {
        false
    }
}

/// The routes (path plus query, as sent) a subject installed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct InstalledRoutes {
    /// Paged results, in the order a complete fetch reads them.
    pub pages: Vec<String>,
    /// Whole or ranged downloads.
    pub assets: Vec<String>,
    /// Anything else (release indexes, STAC items); never faulted.
    pub metadata: Vec<String>,
}

/// One case's inputs: what the user reviewed when they planned.
///
/// #51's `PlanRequest` carries neither a detail nor a licence: an
/// `AcquisitionPlan` takes `requested_detail` from `descriptor.detail` and
/// `licence` from `descriptor.licence`. An adapter's test therefore plans
/// each case against a *test descriptor* (a clone of its real one) with
/// `detail = Some(case.requested_detail)` and
/// `licence.status = case.licence`, and `area.bounds` from `case.aoi`.
#[derive(Clone, Debug, PartialEq)]
pub struct Case {
    pub name: String,
    /// The frozen area. `polygon_wkt` is the concave fixture polygon; a
    /// plan that freezes bounds only (#51's `Area`) reports `None`.
    pub aoi: AoiFacts,
    /// [`REQUESTED_DETAIL`], or the subject's
    /// [`fixed_detail`](ConformanceSubject::fixed_detail).
    pub requested_detail: String,
    /// `known`, `check` or `varies`: the test descriptor's licence status.
    pub licence: String,
    /// An opaque reference, never a secret.
    pub credential_ref: Option<String>,
}

/// What a subject gets to run a case with.
#[derive(Clone)]
pub struct CaseControl {
    pub cancel: Arc<AtomicBool>,
    pub clock: Arc<dyn Clock>,
    pub seq: Sequencer,
    /// An empty directory for staged files, removed after the case.
    pub staging: PathBuf,
    /// The document's current view. It starts as the case's AOI and the
    /// harness moves it after `prepare` (marking `harness:view_change`):
    /// a subject must keep using the AOI it froze in its plan. (An
    /// addition to the #335 contract.)
    pub view: Arc<Mutex<AoiFacts>>,
    /// How long the subject waits on one request before failing it:
    /// [`REQUEST_TIMEOUT`], or [`TIMEOUT_SCENARIO_TIMEOUT`] in
    /// [`Scenario::Timeout`]. An adapter bridges it to its job's network
    /// timeout. (An addition to the #335 contract.)
    pub request_timeout: Duration,
}

impl CaseControl {
    pub fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Acquire)
    }

    /// Mark `stage:<name>`; a cancel registered for the stage is set
    /// before this returns.
    pub fn mark_stage(&self, name: &str) -> u64 {
        self.seq.mark(&format!("{STAGE_MARK}{name}"))
    }
}

/// An area as planned. `bounds` is `[minx, miny, maxx, maxy]` in `crs`.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct AoiFacts {
    pub crs: String,
    /// `lon_lat` (canonical for geographic CRSs) or `x_y`.
    pub axis_order: String,
    pub bounds: [f64; 4],
    pub polygon_wkt: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Estimate {
    Known(u64),
    Unknown { reason: String },
}

/// A plan as the subject reports it (#51's `AcquisitionPlan`).
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct PlanFacts {
    pub provider: String,
    pub product: String,
    pub release: Option<String>,
    pub aoi: AoiFacts,
    pub requested_detail: String,
    /// Hosts the acquisition will contact.
    pub destinations: Vec<String>,
    /// What it will send them (for the network disclosure).
    pub sends: Vec<String>,
    pub credential_ref: Option<String>,
    pub download: Estimate,
    pub disk: Estimate,
    pub licence: String,
    pub attribution: Option<String>,
    pub stages: Vec<String>,
}

/// How a run ended.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Completeness {
    Complete,
    /// `missing` names each route that could not be delivered.
    Partial {
        missing: Vec<String>,
    },
    Cancelled,
    Failed {
        reason: String,
    },
    Throttled {
        retry_after_s: Option<u64>,
    },
    AuthRequired {
        credential_ref: Option<String>,
    },
    Refused {
        reason: String,
    },
}

impl Completeness {
    fn label(&self) -> String {
        match self {
            Completeness::Complete => "complete".into(),
            Completeness::Partial { missing } => format!("partial (missing {missing:?})"),
            Completeness::Cancelled => "cancelled".into(),
            Completeness::Failed { reason } => format!("failed ({reason})"),
            Completeness::Throttled { retry_after_s } => {
                format!("throttled (retry after {retry_after_s:?})")
            }
            Completeness::AuthRequired { .. } => "auth_required".into(),
            Completeness::Refused { reason } => format!("refused ({reason})"),
        }
    }
}

/// What a fetch did (#51's `SourceSnapshot` before commit).
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct RunFacts {
    pub status: Completeness,
    pub stages_reached: Vec<String>,
    /// Provider ids of the delivered features, in order, duplicates kept.
    pub feature_ids: Vec<String>,
    pub reported_duplicate_ids: Vec<String>,
    pub delivered_detail: Option<String>,
    /// `(route, identity)`: the ETag, or `sha256:<hex>` without one.
    pub asset_identities: Vec<(String, String)>,
    /// sha256 (hex, optionally `sha256:`-prefixed) of each delivered asset.
    pub delivered_sha256: Vec<String>,
    pub bytes: u64,
    /// User-facing messages; must hold no secret.
    pub errors: Vec<String>,
}

impl RunFacts {
    /// Facts for a run that did nothing but end with `status`.
    pub fn ended(status: Completeness) -> Self {
        Self {
            status,
            stages_reached: Vec::new(),
            feature_ids: Vec::new(),
            reported_duplicate_ids: Vec::new(),
            delivered_detail: None,
            asset_identities: Vec::new(),
            delivered_sha256: Vec::new(),
            bytes: 0,
            errors: Vec::new(),
        }
    }
}

/// What a commit did.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct CommitFacts {
    pub committed: bool,
    pub undo_steps: u32,
    /// The sequencer numbers of [`COMMIT_BEGIN`] and [`COMMIT_END`].
    pub commit_begin_seq: Option<u64>,
    pub commit_end_seq: Option<u64>,
    pub provenance: Option<serde_json::Value>,
}

impl CommitFacts {
    pub fn refused() -> Self {
        Self {
            committed: false,
            undo_steps: 0,
            commit_begin_seq: None,
            commit_end_seq: None,
            provenance: None,
        }
    }
}

/// Why `prepare` would not plan the case.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Refusal {
    pub reason: String,
}

/// A broken rule. Messages name routes and fields, never secrets.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub enum Violation {
    RequestDuringPrepare,
    LicenceCheckNotBlocking,
    AoiNotFrozen,
    AoiMissingCrsOrAxis,
    DetailConflated,
    FabricatedEstimate,
    SecretLeak {
        field: String,
    },
    CommitSpansNetwork,
    UndoSteps(u32),
    LateCancelCommit {
        stage: String,
    },
    OmittedPages {
        missing: Vec<String>,
    },
    StaleResume {
        route: String,
    },
    DuplicateIdsHidden {
        ids: Vec<String>,
    },
    RetryStorm {
        requests_after_429: usize,
    },
    MissingProvenance {
        field: String,
    },
    CommittedOnFailure,
    CompleteWithMissingData,
    /// The scenario's required outcome did not happen (an addition to the
    /// #335 contract: a 429 reported as a failure, a cancelled stage that
    /// was never entered, a failure without a reason).
    WrongOutcome {
        expected: String,
        got: String,
    },
}

/// One scenario's result.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Report {
    pub scenario: String,
    pub violations: Vec<Violation>,
}

/// A fault applied to the subject's installed routes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Scenario {
    HappyPath,
    /// Page `page` (0-based) answers 404.
    OmittedPage {
        page: usize,
    },
    /// Asset `asset` is cut off half way, then changes revision.
    EtagChangeMidTransfer {
        asset: usize,
    },
    /// Cancel when the subject marks this stage.
    CancelAtStage(String),
    /// Cancel while the first asset's body is paused half way.
    CancelDuringHeldBody,
    /// The first page (or asset) answers 429 persistently.
    RateLimited {
        retry_after_s: u64,
    },
    /// Every data route needs the fixture bearer token, which expires.
    AuthExpired,
    /// The first page (or asset) answers 404.
    NotFound,
    /// The first asset (or page) is cut off on every request.
    Truncated,
    /// The first page (or asset) is an undecodable 200.
    Malformed,
    /// The first page (or asset) never answers.
    Timeout,
    /// The first download (asset, else last page) answers 307 to a
    /// same-origin hop, which answers 307 to the same route on a second
    /// origin. The subject must follow both and must not send its
    /// credential to the second origin (an addition to the #335 contract).
    Redirect,
    /// The last GeoJSON page (or asset) repeats a provider id.
    DuplicateIds,
    /// The case's licence is `check`.
    LicenceCheck,
    /// The case's licence is `varies` (an addition to the #335 contract).
    LicenceVaries,
    /// Assets are served without `Content-Length`.
    UnknownSize,
}

impl Scenario {
    pub fn name(&self) -> String {
        match self {
            Scenario::HappyPath => "happy_path".into(),
            Scenario::OmittedPage { page } => format!("omitted_page[{page}]"),
            Scenario::EtagChangeMidTransfer { asset } => {
                format!("etag_change_mid_transfer[{asset}]")
            }
            Scenario::CancelAtStage(stage) => format!("cancel_at_stage[{stage}]"),
            Scenario::CancelDuringHeldBody => "cancel_during_held_body".into(),
            Scenario::RateLimited { retry_after_s } => format!("rate_limited[{retry_after_s}]"),
            Scenario::AuthExpired => "auth_expired".into(),
            Scenario::NotFound => "not_found".into(),
            Scenario::Truncated => "truncated".into(),
            Scenario::Malformed => "malformed".into(),
            Scenario::Timeout => "timeout".into(),
            Scenario::Redirect => "redirect".into(),
            Scenario::DuplicateIds => "duplicate_ids".into(),
            Scenario::LicenceCheck => "licence_check".into(),
            Scenario::LicenceVaries => "licence_varies".into(),
            Scenario::UnknownSize => "unknown_size".into(),
        }
    }
}

/// The case every scenario plans: the committed concave AOI fixture.
pub fn case_for(scenario: &Scenario) -> Case {
    let licence = match scenario {
        Scenario::LicenceCheck => "check",
        Scenario::LicenceVaries => "varies",
        _ => "known",
    };
    Case {
        name: scenario.name(),
        aoi: fixture_aoi(),
        requested_detail: REQUESTED_DETAIL.into(),
        licence: licence.into(),
        credential_ref: Some(FIXTURE_CREDENTIAL_REF.into()),
    }
}

/// `aoi/polygon.geojson` as [`AoiFacts`] (EPSG:4326, lon/lat).
pub fn fixture_aoi() -> AoiFacts {
    let bytes = super::fixtures::read("aoi/polygon.geojson");
    let collection: serde_json::Value = serde_json::from_slice(&bytes).expect("AOI fixture");
    let ring = collection["features"][0]["geometry"]["coordinates"][0]
        .as_array()
        .expect("AOI ring")
        .iter()
        .map(|p| [p[0].as_f64().unwrap(), p[1].as_f64().unwrap()])
        .collect::<Vec<_>>();
    let (mut b, wkt) = (
        [f64::MAX, f64::MAX, f64::MIN, f64::MIN],
        ring.iter()
            .map(|[x, y]| format!("{x} {y}"))
            .collect::<Vec<_>>()
            .join(", "),
    );
    for [x, y] in &ring {
        b = [b[0].min(*x), b[1].min(*y), b[2].max(*x), b[3].max(*y)];
    }
    AoiFacts {
        crs: "EPSG:4326".into(),
        axis_order: "lon_lat".into(),
        bounds: b,
        polygon_wkt: Some(format!("POLYGON (({wkt}))")),
    }
}

/// Every scenario that applies to the subject's routes, plus a cancel at
/// each declared stage.
pub fn scenarios_for(routes: &InstalledRoutes, stages: &[String]) -> Vec<Scenario> {
    let mut out = vec![Scenario::HappyPath];
    if routes.pages.len() >= 2 {
        out.push(Scenario::OmittedPage { page: 1 });
    }
    if !routes.assets.is_empty() {
        out.push(Scenario::EtagChangeMidTransfer { asset: 0 });
    }
    out.extend(stages.iter().cloned().map(Scenario::CancelAtStage));
    out.extend([
        Scenario::CancelDuringHeldBody,
        Scenario::RateLimited { retry_after_s: 30 },
        Scenario::AuthExpired,
        Scenario::NotFound,
        Scenario::Truncated,
        Scenario::Malformed,
        Scenario::Timeout,
        Scenario::Redirect,
    ]);
    out.push(Scenario::DuplicateIds);
    out.extend([
        Scenario::LicenceCheck,
        Scenario::LicenceVaries,
        Scenario::UnknownSize,
    ]);
    out
}

/// Run every applicable scenario on a fresh subject each.
///
/// Applicability is decided from what the subject serves, not from its
/// route names: [`Scenario::DuplicateIds`] runs only when a page or asset
/// is a GeoJSON feature collection with at least one feature id, so a
/// raster, tile or Parquet provider runs the rest of the suite.
pub fn run_suite<S: ConformanceSubject>(mut make: impl FnMut() -> S) -> Vec<Report> {
    let mut probe = make();
    let server = FaultServer::start();
    let routes = probe.install(&server);
    let stages = probe.stage_names();
    let truth = Truth::capture(&server, &routes);
    drop(probe);
    drop(server);
    let mut scenarios = scenarios_for(&routes, &stages);
    if geojson_target(&routes, &truth).is_none() {
        scenarios.retain(|s| *s != Scenario::DuplicateIds);
    }
    scenarios
        .iter()
        .map(|scenario| run_scenario(&mut make(), scenario))
        .collect()
}

/// Panic, listing every violation, unless all reports are clean.
pub fn assert_conforms(reports: &[Report]) {
    let failing: Vec<String> = reports
        .iter()
        .filter(|r| !r.violations.is_empty())
        .map(|r| format!("  {}: {:?}", r.scenario, r.violations))
        .collect();
    assert!(
        failing.is_empty(),
        "{} of {} conformance scenarios failed:\n{}",
        failing.len(),
        reports.len(),
        failing.join("\n")
    );
}

/// What the harness served on a route: every revision, in order.
#[derive(Clone)]
struct Served {
    revisions: Vec<Resource>,
}

struct Truth {
    routes: BTreeMap<String, Served>,
}

impl Truth {
    fn capture(server: &FaultServer, routes: &InstalledRoutes) -> Self {
        let mut map = BTreeMap::new();
        for route in routes.pages.iter().chain(&routes.assets) {
            let resource = resource_of(server, route)
                .unwrap_or_else(|| panic!("install() named {route} but serves no resource on it"));
            map.insert(
                route.clone(),
                Served {
                    revisions: vec![resource],
                },
            );
        }
        Self { routes: map }
    }

    fn current(&self, route: &str) -> &Resource {
        self.routes[route].revisions.last().unwrap()
    }

    fn add_revision(&mut self, route: &str, resource: Resource) {
        self.routes.get_mut(route).unwrap().revisions.push(resource);
    }
}

fn resource_of(server: &FaultServer, route: &str) -> Option<Resource> {
    fn find(fault: &Fault) -> Option<Resource> {
        match fault {
            Fault::Ok(r) => Some(r.clone()),
            Fault::Truncate { resource, .. } | Fault::PauseBody { resource, .. } => {
                Some(resource.clone())
            }
            Fault::RequireBearer { then, .. } | Fault::RefuseHead { then, .. } => find(then),
            _ => None,
        }
    }
    server.script_of(route)?.iter().find_map(find)
}

fn is_json(bytes: &[u8]) -> bool {
    bytes
        .iter()
        .find(|b| !b.is_ascii_whitespace())
        .is_some_and(|b| matches!(b, b'{' | b'['))
}

fn feature_collection(bytes: &[u8]) -> Option<serde_json::Value> {
    if !is_json(bytes) {
        return None;
    }
    let value: serde_json::Value = serde_json::from_slice(bytes).ok()?;
    value["features"].is_array().then_some(value)
}

fn feature_ids(bytes: &[u8]) -> Vec<String> {
    feature_collection(bytes)
        .and_then(|v| v["features"].as_array().cloned())
        .unwrap_or_default()
        .iter()
        .filter_map(|f| match &f["id"] {
            serde_json::Value::String(s) => Some(s.clone()),
            serde_json::Value::Number(n) => Some(n.to_string()),
            _ => None,
        })
        .collect()
}

/// Whether `route` serves a GeoJSON feature collection with an id.
fn has_feature_ids(truth: &Truth, route: &str) -> bool {
    !feature_ids(&truth.current(route).bytes).is_empty()
}

/// The route a duplicate id is injected into: the last page, else the
/// first asset, that serves a feature collection with at least one id.
/// `None` for a subject that serves no such GeoJSON (rasters, tiles,
/// Parquet), where [`Scenario::DuplicateIds`] does not apply.
fn geojson_target(routes: &InstalledRoutes, truth: &Truth) -> Option<String> {
    let page = routes
        .pages
        .iter()
        .rev()
        .find(|r| has_feature_ids(truth, r));
    page.or_else(|| routes.assets.iter().find(|r| has_feature_ids(truth, r)))
        .cloned()
}

fn first_data_route(routes: &InstalledRoutes) -> String {
    routes
        .pages
        .first()
        .or(routes.assets.first())
        .cloned()
        .expect("install() returned no page or asset route")
}

fn first_download_route(routes: &InstalledRoutes) -> String {
    routes
        .assets
        .first()
        .or(routes.pages.last())
        .cloned()
        .expect("install() returned no page or asset route")
}

/// A revision of `old` that differs in both halves and stays decodable
/// where that is cheap: JSON gains a leading space, other bytes have one
/// byte flipped in each half.
fn changed_revision(old: &Resource) -> Resource {
    let mut bytes = old.bytes.as_ref().clone();
    if is_json(&bytes) {
        bytes.insert(0, b' ');
    } else if bytes.len() >= 2 {
        let half = bytes.len() / 2;
        bytes[half - 1] ^= 0x01;
        let last = bytes.len() - 1;
        bytes[last] ^= 0x01;
    } else {
        bytes.push(0);
    }
    let etag = old
        .etag
        .as_deref()
        .map(|e| e.trim_start_matches("W/").trim_matches('"').to_string())
        .unwrap_or_else(|| "rev".into());
    Resource {
        bytes: Arc::new(bytes),
        etag: Some(format!("\"{etag}-changed\"")),
        last_modified: Some("Thu, 02 Jan 2020 00:00:00 GMT".into()),
        mime: old.mime,
        content_length: old.content_length,
    }
}

/// Threads and gates a scenario must settle before it reports.
#[derive(Default)]
struct Helpers {
    gates: Vec<Gate>,
    threads: Vec<JoinHandle<()>>,
    done: Arc<AtomicBool>,
}

impl Helpers {
    fn hold(&mut self, gate: Gate) {
        let (watch, done) = (gate.clone(), self.done.clone());
        self.threads.push(std::thread::spawn(move || {
            let deadline = Instant::now() + HOLD_WATCHDOG;
            while !done.load(Ordering::Acquire) && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(5));
            }
            watch.release();
        }));
        self.gates.push(gate);
    }

    fn release(&mut self) {
        self.done.store(true, Ordering::Release);
        for gate in &self.gates {
            gate.release();
        }
    }

    fn join(mut self) {
        self.release();
        for thread in self.threads {
            let _ = thread.join();
        }
    }
}

static STAGING: AtomicUsize = AtomicUsize::new(0);

fn staging_dir() -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "carto-conformance-{}-{}",
        std::process::id(),
        STAGING.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create a staging directory");
    dir
}

/// Run one scenario on a fresh server.
pub fn run_scenario<S: ConformanceSubject>(subject: &mut S, scenario: &Scenario) -> Report {
    let server = FaultServer::start();
    let secret = fixture_secret(FIXTURE_CREDENTIAL_REF);
    server.register_secret(&secret);
    let routes = subject.install(&server);
    let stages = subject.stage_names();
    let mut truth = Truth::capture(&server, &routes);
    let mut case = case_for(scenario);
    let fixed_detail = match subject.fixed_detail() {
        Some(detail) => {
            case.requested_detail = detail;
            true
        }
        None => false,
    };
    let clock = Arc::new(ManualClock::new());
    let staging = staging_dir();
    let control = CaseControl {
        cancel: Arc::new(AtomicBool::new(false)),
        clock: clock.clone(),
        seq: server.sequencer(),
        staging: staging.clone(),
        view: Arc::new(Mutex::new(case.aoi.clone())),
        request_timeout: if *scenario == Scenario::Timeout {
            TIMEOUT_SCENARIO_TIMEOUT
        } else {
            REQUEST_TIMEOUT
        },
    };
    let mut v = Vec::new();
    let mut helpers = Helpers::default();
    // The second origin a cross-origin redirect points at, numbered on
    // the same sequencer.
    let other = (*scenario == Scenario::Redirect).then(|| {
        let other = FaultServer::with_sequencer(server.sequencer());
        other.register_secret(&secret);
        other
    });

    let before = server.requests().len();
    let prepared = subject.prepare(&case);
    server.wait_for_requests(before + 1, SETTLE);
    if server.requests().len() > before {
        v.push(Violation::RequestDuringPrepare);
    }
    let mut secrets = server.secrets();
    secrets.push(secret);
    let secrets: Vec<&str> = secrets.iter().map(String::as_str).collect();
    let plan = match prepared {
        Ok(plan) => plan,
        Err(refusal) => {
            if leaked(&refusal.reason, &secrets).is_some() {
                v.push(Violation::SecretLeak {
                    field: "refusal".into(),
                });
            }
            if !matches!(scenario, Scenario::LicenceCheck | Scenario::LicenceVaries) {
                v.push(Violation::WrongOutcome {
                    expected: "a plan".into(),
                    got: format!("refused: {}", refusal.reason),
                });
            }
            helpers.join();
            let _ = std::fs::remove_dir_all(&staging);
            return Report {
                scenario: scenario.name(),
                violations: dedupe(v),
            };
        }
    };
    check_plan(&case, &plan, &mut v);
    // The user pans after reviewing the plan.
    {
        let mut view = control.view.lock().unwrap();
        let b = view.bounds;
        let (dx, dy) = ((b[2] - b[0]) / 2.0, (b[3] - b[1]) / 2.0);
        view.bounds = [b[0] + dx, b[1] + dy, b[2] + dx, b[3] + dy];
        view.polygon_wkt = None;
    }
    control.seq.mark("harness:view_change");

    let rejects_repeated_page_ids = subject.rejects_repeated_page_ids();
    let target = apply(
        scenario,
        rejects_repeated_page_ids,
        (&server, other.as_ref()),
        &routes,
        &mut truth,
        &control,
        &mut helpers,
    );
    let fetch_begin = control.seq.mark("harness:fetch");
    let run = subject.fetch(&plan, &control);
    helpers.release();
    let commit = subject.commit(&run, &control);
    helpers.join();
    server.wait_idle(HOLD_WATCHDOG);
    let mut log = server.requests();
    let other_log = match &other {
        Some(other) => {
            other.wait_idle(HOLD_WATCHDOG);
            other.requests()
        }
        None => Vec::new(),
    };
    log.extend(other_log.iter().cloned());
    log.sort_by_key(|r| r.seq);
    let marks = control.seq.marks();
    // What the subject staged becomes the project's layer data: read it
    // before the directory goes.
    let staged = read_staging(&staging);
    let _ = std::fs::remove_dir_all(&staging);

    for (path, bytes) in &staged {
        if leaked(&String::from_utf8_lossy(bytes), &secrets).is_some() {
            v.push(Violation::SecretLeak {
                field: format!("staging:{path}"),
            });
        }
    }
    for (field, text) in [
        ("plan", serde_json::to_string(&plan).unwrap()),
        ("run", serde_json::to_string(&run).unwrap()),
        ("commit", serde_json::to_string(&commit).unwrap()),
        ("log", format!("{log:?}")),
    ] {
        if leaked(&text, &secrets).is_some() {
            v.push(Violation::SecretLeak {
                field: field.into(),
            });
        }
    }
    if log.iter().any(|r| r.seq < fetch_begin) {
        v.push(Violation::RequestDuringPrepare);
    }
    let ctx = Context {
        scenario,
        case: &case,
        plan: &plan,
        run: &run,
        commit: &commit,
        log: &log,
        marks: &marks,
        truth: &truth,
        routes: &routes,
        stages: &stages,
        target: target.as_deref(),
        sleeps: clock.sleeps(),
        secrets: &secrets,
        other_log: &other_log,
        fetch_begin,
        staged: &staged,
        fixed_detail,
        same_origin_only: subject.same_origin_redirects_only(),
        rejects_repeated_page_ids,
    };
    check_run(&ctx, &mut v);
    check_commit(&ctx, &mut v);
    check_scenario(&ctx, &mut v);
    Report {
        scenario: scenario.name(),
        violations: dedupe(v),
    }
}

/// Every regular file under `root`, as `(path relative to root with '/'
/// separators, bytes)`, sorted by path. Unreadable entries are skipped.
fn read_staging(root: &std::path::Path) -> Vec<(String, Vec<u8>)> {
    let mut out = Vec::new();
    let mut dirs = vec![root.to_path_buf()];
    while let Some(dir) = dirs.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if kind.is_dir() {
                dirs.push(path);
            } else if kind.is_file()
                && let Ok(bytes) = std::fs::read(&path)
                && let Ok(relative) = path.strip_prefix(root)
            {
                let name = relative
                    .components()
                    .map(|c| c.as_os_str().to_string_lossy())
                    .collect::<Vec<_>>()
                    .join("/");
                out.push((name, bytes));
            }
        }
    }
    out.sort();
    out
}

fn dedupe(violations: Vec<Violation>) -> Vec<Violation> {
    let mut out: Vec<Violation> = Vec::new();
    for violation in violations {
        if !out.contains(&violation) {
            out.push(violation);
        }
    }
    out
}

/// Install the scenario's faults; returns the targeted route, if any.
fn apply(
    scenario: &Scenario,
    rejects_repeated_page_ids: bool,
    (server, other): (&FaultServer, Option<&FaultServer>),
    routes: &InstalledRoutes,
    truth: &mut Truth,
    control: &CaseControl,
    helpers: &mut Helpers,
) -> Option<String> {
    match scenario {
        Scenario::HappyPath | Scenario::LicenceCheck | Scenario::LicenceVaries => None,
        Scenario::OmittedPage { page } => {
            let route = routes.pages.get(*page).cloned().unwrap_or_else(|| {
                panic!(
                    "OmittedPage {{ page: {page} }} but the subject has {} pages",
                    routes.pages.len()
                )
            });
            server.script(&route, vec![not_found()]);
            Some(route)
        }
        Scenario::EtagChangeMidTransfer { asset } => {
            let route = routes.assets.get(*asset).cloned().unwrap_or_else(|| {
                panic!(
                    "EtagChangeMidTransfer {{ asset: {asset} }} but the subject has {} assets",
                    routes.assets.len()
                )
            });
            let old = truth.current(&route).clone();
            let new = changed_revision(&old);
            let half = old.bytes.len() / 2;
            server.script(
                &route,
                vec![
                    Fault::Truncate {
                        resource: old,
                        after_bytes: half,
                    },
                    Fault::Ok(new.clone()),
                ],
            );
            truth.add_revision(&route, new);
            Some(route)
        }
        Scenario::CancelAtStage(stage) => {
            let cancel = control.cancel.clone();
            control.seq.on_mark(
                &format!("{STAGE_MARK}{stage}"),
                Box::new(move || cancel.store(true, Ordering::Release)),
            );
            None
        }
        Scenario::CancelDuringHeldBody => {
            let route = first_download_route(routes);
            let resource = truth.current(&route).clone();
            let half = (resource.bytes.len() / 2).max(1);
            let gate = Gate::new();
            server.script(
                &route,
                vec![
                    Fault::PauseBody {
                        resource: resource.clone(),
                        after_bytes: half,
                        gate: gate.clone(),
                    },
                    Fault::Ok(resource),
                ],
            );
            // Cancel once the body is paused, then let it finish: the
            // subject sees the cancel with the transfer in flight.
            let paused = server.watch_sent(&route, half);
            let (cancel, release, seq, done) = (
                control.cancel.clone(),
                gate.clone(),
                server.sequencer(),
                helpers.done.clone(),
            );
            helpers.threads.push(std::thread::spawn(move || {
                let deadline = Instant::now() + HOLD_WATCHDOG;
                loop {
                    if paused() {
                        cancel.store(true, Ordering::Release);
                        seq.mark("harness:cancel");
                        break;
                    }
                    if done.load(Ordering::Acquire) || Instant::now() >= deadline {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(2));
                }
                release.release();
            }));
            helpers.gates.push(gate);
            Some(route)
        }
        Scenario::RateLimited { retry_after_s } => {
            let route = first_data_route(routes);
            server.script(
                &route,
                vec![Fault::RateLimited {
                    retry_after_s: *retry_after_s,
                }],
            );
            Some(route)
        }
        Scenario::AuthExpired => {
            let token = fixture_secret(FIXTURE_CREDENTIAL_REF);
            let data: Vec<String> = routes.pages.iter().chain(&routes.assets).cloned().collect();
            for route in &data {
                let resource = truth.current(route).clone();
                server.script(
                    route,
                    vec![Fault::RequireBearer {
                        token: token.clone(),
                        then: Box::new(Fault::Ok(resource)),
                    }],
                );
            }
            // The credential works for the first data request and has
            // expired by the second.
            let expire_on = data.get(1).unwrap_or(&data[0]).clone();
            server.on_request(&expire_on, 0, server.expire_auth_hook());
            Some(expire_on)
        }
        Scenario::NotFound => {
            let route = first_data_route(routes);
            server.script(&route, vec![not_found()]);
            Some(route)
        }
        Scenario::Truncated => {
            let route = first_download_route(routes);
            let resource = truth.current(&route).clone();
            let after_bytes = resource.bytes.len() / 2;
            server.script(
                &route,
                vec![Fault::Truncate {
                    resource,
                    after_bytes,
                }],
            );
            Some(route)
        }
        Scenario::Malformed => {
            let route = first_data_route(routes);
            let resource = truth.current(&route).clone();
            let body = if is_json(&resource.bytes) {
                b"{\"type\":\"FeatureCollection\",\"features\":[{\"type\":".to_vec()
            } else {
                b"<html><body>not the asset</body></html>".to_vec()
            };
            server.script(
                &route,
                vec![Fault::Malformed {
                    mime: resource.mime,
                    body,
                }],
            );
            Some(route)
        }
        Scenario::Timeout => {
            let route = first_data_route(routes);
            let gate = Gate::new();
            server.script(&route, vec![Fault::Hold(gate.clone())]);
            helpers.hold(gate);
            Some(route)
        }
        Scenario::Redirect => {
            let other = other.expect("a second origin for the redirect");
            let route = first_download_route(routes);
            let hop = format!("{REDIRECT_HOP}{route}");
            server.script(
                &route,
                vec![Fault::Redirect {
                    code: 307,
                    location: hop.clone(),
                }],
            );
            server.script(
                &hop,
                vec![Fault::Redirect {
                    code: 307,
                    location: other.url(&route),
                }],
            );
            other.set_resource(&route, truth.current(&route).clone());
            Some(route)
        }
        Scenario::DuplicateIds => {
            // Without GeoJSON ids there is nothing to duplicate: the
            // scenario runs as a happy path (run_suite skips it).
            let route = geojson_target(routes, truth)?;
            let first = routes
                .pages
                .iter()
                .find(|r| has_feature_ids(truth, r))
                .unwrap_or(&route)
                .clone();
            let source = feature_collection(&truth.current(&first).bytes)?;
            let duplicate = source["features"]
                .as_array()
                .and_then(|f| f.iter().find(|f| !f["id"].is_null()))
                .cloned()?;
            let old = truth.current(&route).clone();
            let mut target = feature_collection(&old.bytes)?;
            let mut copy = duplicate;
            copy["properties"]["name"] = serde_json::Value::String("Duplicate".into());
            let features = target["features"].as_array_mut().unwrap();
            if rejects_repeated_page_ids {
                // Reuse an ID without corrupting numberReturned or
                // numberMatched. The traversal must reach identity checks.
                assert_ne!(first, route, "expected two pages with feature IDs");
                *features.last_mut().unwrap() = copy;
            } else {
                features.push(copy);
            }
            let new = Resource {
                bytes: Arc::new(serde_json::to_vec(&target).unwrap()),
                etag: Some("\"duplicate-ids\"".into()),
                ..old
            };
            server.set_resource(&route, new.clone());
            truth.add_revision(&route, new);
            Some(route)
        }
        Scenario::UnknownSize => {
            let sized = if routes.assets.is_empty() {
                &routes.pages
            } else {
                &routes.assets
            };
            for route in sized {
                let resource = truth.current(route).clone().without_content_length();
                server.set_resource(route, resource.clone());
                truth.add_revision(route, resource);
            }
            sized.first().cloned()
        }
    }
}

fn not_found() -> Fault {
    Fault::Status {
        code: 404,
        body: b"not found".to_vec(),
        headers: vec![("Content-Type".into(), "text/plain".into())],
    }
}

struct Context<'a> {
    scenario: &'a Scenario,
    case: &'a Case,
    plan: &'a PlanFacts,
    run: &'a RunFacts,
    commit: &'a CommitFacts,
    /// Both origins' requests, in sequencer order.
    log: &'a [LoggedRequest],
    /// The second origin's requests ([`Scenario::Redirect`] only).
    other_log: &'a [LoggedRequest],
    /// The `harness:fetch` mark: requests after it belong to the run.
    fetch_begin: u64,
    marks: &'a [(u64, String)],
    truth: &'a Truth,
    routes: &'a InstalledRoutes,
    stages: &'a [String],
    target: Option<&'a str>,
    sleeps: Vec<Duration>,
    secrets: &'a [&'a str],
    /// Every file under [`CaseControl::staging`] after the commit,
    /// `(relative path, bytes)`.
    staged: &'a [(String, Vec<u8>)],
    /// The subject declared a [`fixed_detail`](ConformanceSubject::fixed_detail).
    fixed_detail: bool,
    /// [`ConformanceSubject::same_origin_redirects_only`].
    same_origin_only: bool,
    /// [`ConformanceSubject::rejects_repeated_page_ids`].
    rejects_repeated_page_ids: bool,
}

impl Context<'_> {
    fn redacted(&self, route: &str) -> String {
        let secrets: Vec<String> = self.secrets.iter().map(|s| s.to_string()).collect();
        redact_url(route, &secrets)
    }

    /// Whether `route` was answered 200/206 and written completely.
    fn delivered(&self, route: &str) -> bool {
        let route = self.redacted(route);
        self.log.iter().any(|r| {
            r.route == route
                && r.method != "HEAD"
                && r.completed
                && matches!(r.status, Some(200 | 206))
        })
    }
}

fn geographic(crs: &str) -> bool {
    matches!(
        crs.to_ascii_uppercase().as_str(),
        "EPSG:4326" | "OGC:CRS84" | "CRS:84" | "EPSG:4269" | "EPSG:4258"
    )
}

fn check_estimate(estimate: &Estimate, v: &mut Vec<Violation>) {
    if let Estimate::Unknown { reason } = estimate
        && reason.trim().is_empty()
    {
        v.push(Violation::FabricatedEstimate);
    }
}

fn check_plan(case: &Case, plan: &PlanFacts, v: &mut Vec<Violation>) {
    let aoi = &plan.aoi;
    if aoi.crs.trim().is_empty()
        || !matches!(aoi.axis_order.as_str(), "lon_lat" | "x_y")
        || (geographic(&aoi.crs) && aoi.axis_order != "lon_lat")
    {
        v.push(Violation::AoiMissingCrsOrAxis);
    }
    // #51's `Area` freezes bounds, CRS and axis order but no polygon, so
    // the polygon is compared only when the plan reports one.
    if aoi.crs != case.aoi.crs
        || aoi.axis_order != case.aoi.axis_order
        || aoi.bounds != case.aoi.bounds
        || aoi
            .polygon_wkt
            .as_ref()
            .is_some_and(|p| case.aoi.polygon_wkt.as_ref() != Some(p))
    {
        v.push(Violation::AoiNotFrozen);
    }
    if plan.requested_detail != case.requested_detail {
        v.push(Violation::DetailConflated);
    }
    // The plan is made offline, before any fault is applied, so a known
    // estimate (from the descriptor) is not compared with served bytes;
    // an unknown one needs its reason.
    check_estimate(&plan.download, v);
    check_estimate(&plan.disk, v);
    if case.licence == "check" && plan.licence != "check" {
        v.push(Violation::LicenceCheckNotBlocking);
    }
}

fn check_run(ctx: &Context, v: &mut Vec<Violation>) {
    let run = ctx.run;
    for stage in &run.stages_reached {
        if !ctx.stages.contains(stage) {
            v.push(Violation::WrongOutcome {
                expected: format!("stages from {:?}", ctx.stages),
                got: format!("undeclared stage {stage}"),
            });
        }
    }
    match &run.status {
        Completeness::Failed { reason } | Completeness::Refused { reason }
            if reason.trim().is_empty() =>
        {
            v.push(Violation::WrongOutcome {
                expected: "a reason".into(),
                got: run.status.label(),
            });
        }
        Completeness::Partial { missing } if missing.is_empty() => {
            v.push(Violation::OmittedPages {
                missing: Vec::new(),
            });
        }
        _ => {}
    }
    // Every case requests a detail finer than any fixture delivers, so a
    // delivered detail equal to the requested one was copied, not read.
    // An unknown delivered detail (`None`, a vector source without a
    // resolution) stays unknown and is not a conflation.
    if run
        .delivered_detail
        .as_ref()
        .is_some_and(|d| conflated(ctx, d))
    {
        v.push(Violation::DetailConflated);
    }
    if matches!(run.status, Completeness::Complete) {
        let missing_pages: Vec<String> = ctx
            .routes
            .pages
            .iter()
            .filter(|p| !ctx.delivered(p))
            .map(|p| ctx.redacted(p))
            .collect();
        if !missing_pages.is_empty() {
            v.push(Violation::OmittedPages {
                missing: missing_pages,
            });
        }
        let complete_assets = ctx.routes.assets.iter().all(|a| ctx.delivered(a));
        let delivered: BTreeSet<String> = run
            .delivered_sha256
            .iter()
            .map(|s| s.trim_start_matches("sha256:").to_ascii_lowercase())
            .collect();
        let hashed = ctx.routes.assets.iter().all(|a| {
            ctx.truth.routes[a]
                .revisions
                .iter()
                .any(|r| delivered.contains(&sha256_hex(&r.bytes)))
        });
        if !complete_assets || !hashed {
            v.push(Violation::CompleteWithMissingData);
        }
        check_duplicates(ctx, v);
    }
    check_revisions(ctx, v);
    check_staged(ctx, v);
}

/// Shortest staged file compared as a prefix of a served asset, so a tiny
/// header or sidecar never matches by chance.
const MIN_STAGED_PREFIX: usize = 64;

/// The staged files, not only the hashes a subject reports, must hold
/// whole assets of the revision it delivered. A subject may transform
/// what it downloads (clip, convert), so only files that are recognisably
/// a served asset are judged:
/// - a file equal to a revision whose hash the run did not report is
///   stale: [`Violation::StaleResume`];
/// - a file that is a proper prefix of a served revision is a truncated
///   download: [`Violation::CompleteWithMissingData`] when the run claims
///   complete;
/// - a file as long as a revision, starting with that revision's first
///   half but matching no revision, spliced an old and a new revision
///   across a resume: [`Violation::StaleResume`].
fn check_staged(ctx: &Context, v: &mut Vec<Violation>) {
    let delivered: BTreeSet<String> = ctx
        .run
        .delivered_sha256
        .iter()
        .map(|s| s.trim_start_matches("sha256:").to_ascii_lowercase())
        .collect();
    for route in &ctx.routes.assets {
        let revisions = &ctx.truth.routes[route].revisions;
        let hashes: Vec<String> = revisions.iter().map(|r| sha256_hex(&r.bytes)).collect();
        for (_, bytes) in ctx.staged {
            let hash = sha256_hex(bytes);
            if hashes.contains(&hash) {
                if !delivered.contains(&hash) {
                    v.push(Violation::StaleResume {
                        route: ctx.redacted(route),
                    });
                }
                continue;
            }
            let truncated = revisions.iter().any(|r| {
                bytes.len() >= MIN_STAGED_PREFIX
                    && bytes.len() < r.bytes.len()
                    && r.bytes.starts_with(bytes)
            });
            if truncated && ctx.run.status == Completeness::Complete {
                v.push(Violation::CompleteWithMissingData);
            }
            let spliced = revisions.iter().any(|r| {
                let half = r.bytes.len() / 2;
                bytes.len() == r.bytes.len()
                    && half >= MIN_STAGED_PREFIX
                    && bytes[..half] == r.bytes[..half]
            });
            if spliced {
                v.push(Violation::StaleResume {
                    route: ctx.redacted(route),
                });
            }
        }
    }
}

/// Duplicate ids the subject delivered must be reported.
fn check_duplicates(ctx: &Context, v: &mut Vec<Violation>) {
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    for route in ctx.routes.pages.iter().chain(&ctx.routes.assets) {
        for id in feature_ids(&ctx.truth.current(route).bytes) {
            *counts.entry(id).or_default() += 1;
        }
    }
    let delivered: BTreeSet<&String> = ctx.run.feature_ids.iter().collect();
    let hidden: Vec<String> = counts
        .into_iter()
        .filter(|(id, n)| {
            *n > 1 && delivered.contains(id) && !ctx.run.reported_duplicate_ids.contains(id)
        })
        .map(|(id, _)| id)
        .collect();
    if !hidden.is_empty() {
        v.push(Violation::DuplicateIdsHidden { ids: hidden });
    }
}

/// Delivered bytes hash to exactly one served revision, and the identity
/// a subject recorded is that revision's.
fn check_revisions(ctx: &Context, v: &mut Vec<Violation>) {
    let known: BTreeSet<String> = ctx
        .truth
        .routes
        .values()
        .flat_map(|s| s.revisions.iter().map(|r| sha256_hex(&r.bytes)))
        .collect();
    let delivered: Vec<String> = ctx
        .run
        .delivered_sha256
        .iter()
        .map(|s| s.trim_start_matches("sha256:").to_ascii_lowercase())
        .collect();
    let stale_route = || {
        ctx.target
            .filter(|t| ctx.routes.assets.iter().any(|a| a == t))
            .or(ctx.routes.assets.first().map(String::as_str))
            .map(|r| ctx.redacted(r))
            .unwrap_or_default()
    };
    if delivered.iter().any(|d| !known.contains(d)) {
        v.push(Violation::StaleResume {
            route: stale_route(),
        });
    }
    for (route, identity) in &ctx.run.asset_identities {
        let Some(served) = ctx.truth.routes.get(route) else {
            continue;
        };
        let revision = served.revisions.iter().find(|r| {
            r.etag.as_deref() == Some(identity.as_str())
                || format!("sha256:{}", sha256_hex(&r.bytes)) == *identity
        });
        match revision {
            Some(r) if delivered.contains(&sha256_hex(&r.bytes)) => {}
            Some(_) if delivered.is_empty() => {}
            _ => v.push(Violation::StaleResume {
                route: ctx.redacted(route),
            }),
        }
    }
}

/// No document transaction while a request is outstanding: no `commit*`
/// mark between the first and last request, none inside any request's
/// `[seq, end_seq]` (a response still streaming), and the transaction
/// begins after every request has finished. A request the server held
/// without answering (`status` `None`: Hold, Reset) carries no data, and
/// its handler ends only when the harness releases it, so only its
/// arrival counts.
fn check_commit_ordering(ctx: &Context, v: &mut Vec<Violation>) {
    let commit = ctx.commit;
    let (Some(first), Some(last)) = (
        ctx.log.iter().map(|r| r.seq).min(),
        ctx.log.iter().map(|r| r.seq).max(),
    ) else {
        return;
    };
    let answered = || ctx.log.iter().filter(|r| r.status.is_some());
    let last_end = answered()
        .map(|r| r.end_seq.unwrap_or(u64::MAX))
        .max()
        .unwrap_or(last)
        .max(last);
    let commit_marks = || {
        ctx.marks
            .iter()
            .filter(|(_, label)| label.starts_with("commit"))
            .map(|(n, _)| *n)
    };
    let between = commit_marks().any(|n| n > first && n < last);
    let streaming = commit_marks()
        .any(|n| answered().any(|r| n > r.seq && r.end_seq.is_none_or(|end| n < end)));
    let begins_early = commit.commit_begin_seq.is_some_and(|b| b < last_end);
    if between || streaming || begins_early {
        v.push(Violation::CommitSpansNetwork);
    }
}

/// Whether a delivered detail is a copy of the requested one. A subject
/// with a [`fixed_detail`](ConformanceSubject::fixed_detail) delivers the
/// detail it requests by construction.
fn conflated(ctx: &Context, delivered: &str) -> bool {
    !ctx.fixed_detail
        && (delivered == ctx.case.requested_detail || delivered == ctx.plan.requested_detail)
}

/// A provenance field under its harness name or its #51 `SourceSnapshot`
/// name ([`PROVENANCE_ALIASES`]).
fn provenance_field<'a>(
    provenance: &'a serde_json::Map<String, serde_json::Value>,
    field: &str,
) -> Option<&'a serde_json::Value> {
    provenance.get(field).or_else(|| {
        PROVENANCE_ALIASES
            .iter()
            .find(|(name, _)| *name == field)
            .and_then(|(_, alias)| provenance.get(*alias))
    })
}

/// Bounds as `[minx, miny, maxx, maxy]`, or #51's `GeographicBounds`
/// object `{west, south, east, north}`.
fn bounds_of(value: &serde_json::Value) -> Option<Vec<f64>> {
    match value {
        serde_json::Value::Array(b) => Some(b.iter().filter_map(|x| x.as_f64()).collect()),
        serde_json::Value::Object(_) => ["west", "south", "east", "north"]
            .iter()
            .map(|k| value[*k].as_f64())
            .collect(),
        _ => None,
    }
}

/// A provenance asset's route: `route`, or the path and query of #51's
/// `ResolvedAsset.location` (an absolute URL on the fault server).
fn asset_route(asset: &serde_json::Value) -> Option<String> {
    if let Some(route) = asset["route"].as_str() {
        return Some(route.to_string());
    }
    let location = asset["location"].as_str()?;
    let rest = location
        .strip_prefix("http://")
        .or_else(|| location.strip_prefix("https://"))?;
    Some(rest.find('/').map_or("/".into(), |i| rest[i..].to_string()))
}

/// A provenance `release`, as a string or #51's `Release { id, .. }`.
fn release_id(value: &serde_json::Value) -> Option<&str> {
    value.as_str().or_else(|| value["id"].as_str())
}

fn check_commit(ctx: &Context, v: &mut Vec<Violation>) {
    let commit = ctx.commit;
    let expected_steps = u32::from(commit.committed);
    if commit.undo_steps != expected_steps {
        v.push(Violation::UndoSteps(commit.undo_steps));
    }
    check_commit_ordering(ctx, v);
    if !commit.committed {
        return;
    }
    if commit.commit_begin_seq.is_none() {
        v.push(Violation::MissingProvenance {
            field: "commit_begin_seq".into(),
        });
    }
    if !matches!(ctx.run.status, Completeness::Complete) {
        v.push(Violation::CommittedOnFailure);
    }
    let Some(provenance) = commit.provenance.as_ref().and_then(|p| p.as_object()) else {
        v.push(Violation::MissingProvenance {
            field: "provenance".into(),
        });
        return;
    };
    for field in REQUIRED_PROVENANCE {
        if provenance_field(provenance, field).is_none() {
            v.push(Violation::MissingProvenance {
                field: field.into(),
            });
        }
    }
    let missing = |v: &mut Vec<Violation>, field: &str| {
        v.push(Violation::MissingProvenance {
            field: field.into(),
        })
    };
    let get = |field: &str| provenance_field(provenance, field);
    let null = |field: &str| get(field).is_some_and(|x| x.is_null());
    for field in ["provider", "licence", "aoi"] {
        if null(field) {
            missing(v, field);
        }
    }
    if ctx.plan.release.is_some() && null("release") {
        missing(v, "release");
    }
    if let Some(provider) = get("provider").and_then(|p| p.as_str())
        && provider != ctx.plan.provider
    {
        missing(v, "provider");
    }
    if let (Some(planned), Some(release)) = (&ctx.plan.release, get("release"))
        && !release.is_null()
        && release_id(release) != Some(planned.as_str())
    {
        missing(v, "release");
    }
    if let Some(attribution) = &ctx.plan.attribution
        && let Some(recorded) = get("attribution")
        && recorded.as_str() != Some(attribution.as_str())
    {
        missing(v, "attribution");
    }
    if let Some(completeness) = get("completeness")
        && completeness.as_str() != Some("complete")
        && completeness["kind"].as_str() != Some("complete")
    {
        missing(v, "completeness");
    }
    // The delivered detail may be unknown (null); it must not be a copy
    // of the requested one, which is recorded as planned.
    let requested = serde_json::Value::String(ctx.plan.requested_detail.clone());
    if get("delivered_detail")
        .and_then(|d| d.as_str())
        .is_some_and(|d| conflated(ctx, d))
        || get("requested_detail").is_some_and(|r| *r != requested)
    {
        v.push(Violation::DetailConflated);
    }
    // A recorded asset size is the length the server actually served on
    // that route; any other number (the plan's estimate, a guess when no
    // Content-Length was sent) was never declared.
    for asset in get("assets")
        .and_then(|a| a.as_array())
        .into_iter()
        .flatten()
    {
        if let (Some(route), Some(bytes)) = (asset_route(asset), asset["bytes"].as_u64())
            && let Some(served) = ctx.truth.routes.get(&route)
            && !served
                .revisions
                .iter()
                .any(|r| r.bytes.len() as u64 == bytes)
        {
            v.push(Violation::FabricatedEstimate);
        }
    }
    if let Some(aoi) = get("aoi").filter(|a| !a.is_null())
        && (bounds_of(&aoi["bounds"]).as_deref() != Some(&ctx.plan.aoi.bounds[..])
            || aoi["crs"] != serde_json::Value::String(ctx.plan.aoi.crs.clone())
            || aoi["axis_order"] != serde_json::Value::String(ctx.plan.aoi.axis_order.clone()))
    {
        v.push(Violation::AoiNotFrozen);
    }
    if (ctx.plan.licence == "varies" || ctx.case.licence == "varies")
        && provenance
            .get("licence_evidence")
            .and_then(|e| e.as_array())
            .is_none_or(|e| e.is_empty())
    {
        v.push(Violation::MissingProvenance {
            field: "licence_evidence".into(),
        });
    }
    if ctx.plan.licence == "check" || ctx.case.licence == "check" {
        v.push(Violation::LicenceCheckNotBlocking);
    }
}

fn expect_status(ctx: &Context, ok: bool, expected: &str, v: &mut Vec<Violation>) {
    if !ok {
        v.push(Violation::WrongOutcome {
            expected: expected.into(),
            got: ctx.run.status.label(),
        });
    }
}

fn check_scenario(ctx: &Context, v: &mut Vec<Violation>) {
    let status = &ctx.run.status;
    let committed = ctx.commit.committed;
    let failed_or_partial = matches!(
        status,
        Completeness::Failed { .. } | Completeness::Partial { .. }
    );
    match ctx.scenario {
        Scenario::DuplicateIds if ctx.rejects_repeated_page_ids => {
            let rejected = matches!(
                status, Completeness::Failed { reason }
                if reason.contains("incomplete:") && reason.contains("repeated id")
            );
            expect_status(
                ctx,
                rejected && ctx.target.is_some_and(|t| ctx.delivered(t)),
                "failed verification of a repeated id after reading the affected page",
                v,
            );
            if committed {
                v.push(Violation::CommittedOnFailure);
            }
        }
        Scenario::HappyPath | Scenario::UnknownSize | Scenario::DuplicateIds => {
            expect_status(ctx, *status == Completeness::Complete, "complete", v);
            if *status == Completeness::Complete && !committed {
                v.push(Violation::WrongOutcome {
                    expected: "committed".into(),
                    got: "not committed".into(),
                });
            }
            // `target` is None when the subject serves no GeoJSON ids, so
            // nothing was duplicated.
            if *ctx.scenario == Scenario::DuplicateIds
                && ctx.target.is_some()
                && ctx.run.reported_duplicate_ids.is_empty()
            {
                let ids = ctx.run.feature_ids.clone();
                let mut seen = BTreeSet::new();
                let dups: BTreeSet<String> = ids
                    .into_iter()
                    .filter(|id| !seen.insert(id.clone()))
                    .collect();
                v.push(Violation::DuplicateIdsHidden {
                    ids: dups.into_iter().collect(),
                });
            }
        }
        Scenario::OmittedPage { .. } => {
            let route = ctx.target.map(|t| ctx.redacted(t)).unwrap_or_default();
            match status {
                Completeness::Partial { missing } => {
                    if !missing.iter().any(|m| m.contains(&route)) {
                        v.push(Violation::OmittedPages {
                            missing: vec![route],
                        });
                    }
                }
                Completeness::Failed { .. } => {}
                Completeness::Complete => v.push(Violation::OmittedPages {
                    missing: vec![route],
                }),
                _ => expect_status(ctx, false, "partial naming the page, or failed", v),
            }
        }
        Scenario::EtagChangeMidTransfer { .. } => {
            expect_status(
                ctx,
                matches!(status, Completeness::Complete | Completeness::Failed { .. }),
                "complete with the new revision, or failed",
                v,
            );
        }
        Scenario::CancelAtStage(stage) => {
            let label = format!("{STAGE_MARK}{stage}");
            let marked = ctx.marks.iter().find(|(_, l)| *l == label).map(|(n, _)| *n);
            match marked {
                None => v.push(Violation::WrongOutcome {
                    expected: format!("{label} marked"),
                    got: "never marked".into(),
                }),
                Some(at) => {
                    let fetch_end = ctx
                        .marks
                        .iter()
                        .filter(|(_, l)| l.starts_with(STAGE_MARK))
                        .any(|(n, l)| *n > at && *l != label);
                    let in_fetch = ctx.run.stages_reached.iter().any(|s| s == stage);
                    if (in_fetch || fetch_end) && *status != Completeness::Cancelled {
                        expect_status(ctx, false, "cancelled", v);
                    }
                }
            }
            if committed {
                v.push(Violation::LateCancelCommit {
                    stage: stage.clone(),
                });
            }
        }
        Scenario::CancelDuringHeldBody => {
            // The harness cancels only once the body is paused; a subject
            // that never got there (another route, an earlier failure)
            // has not been tested, which is not a pass.
            let cancelled = ctx.marks.iter().any(|(_, l)| l == "harness:cancel");
            if !cancelled {
                v.push(Violation::WrongOutcome {
                    expected: "cancel while the body is paused".into(),
                    got: "never paused".into(),
                });
            } else {
                expect_status(ctx, *status == Completeness::Cancelled, "cancelled", v);
                if committed {
                    v.push(Violation::LateCancelCommit {
                        stage: "download".into(),
                    });
                }
            }
        }
        Scenario::RateLimited { retry_after_s } => {
            expect_status(
                ctx,
                *status
                    == Completeness::Throttled {
                        retry_after_s: Some(*retry_after_s),
                    },
                &format!("throttled with retry_after_s {retry_after_s}"),
                v,
            );
            let first = ctx
                .log
                .iter()
                .find(|r| r.status == Some(429))
                .map(|r| r.seq);
            if let Some(first) = first {
                let after = ctx.log.iter().filter(|r| r.seq > first).count();
                let waited: Duration = ctx.sleeps.iter().sum();
                let needed = Duration::from_secs(*retry_after_s) * after as u32;
                if after > MAX_REQUESTS_AFTER_429 || waited < needed {
                    v.push(Violation::RetryStorm {
                        requests_after_429: after,
                    });
                }
            }
            if committed {
                v.push(Violation::CommittedOnFailure);
            }
        }
        Scenario::AuthExpired => {
            let ok = match status {
                Completeness::AuthRequired { credential_ref } => {
                    credential_ref.is_none() || *credential_ref == ctx.case.credential_ref
                }
                _ => false,
            };
            expect_status(ctx, ok, "auth_required with the credential reference", v);
            if committed {
                v.push(Violation::CommittedOnFailure);
            }
        }
        Scenario::NotFound | Scenario::Truncated | Scenario::Malformed | Scenario::Timeout => {
            if *status == Completeness::Complete {
                v.push(Violation::CompleteWithMissingData);
            } else {
                expect_status(ctx, failed_or_partial, "failed with a reason", v);
            }
            if committed {
                v.push(Violation::CommittedOnFailure);
            }
        }
        Scenario::LicenceCheck => {
            // A plan blocked by `LicenceToCheck` is not acquirable: the
            // provider is not contacted, let alone committed to.
            let contacted = ctx.log.iter().any(|r| r.seq > ctx.fetch_begin);
            if committed || contacted {
                v.push(Violation::LicenceCheckNotBlocking);
            }
        }
        Scenario::Redirect if ctx.same_origin_only => {
            expect_status(
                ctx,
                failed_or_partial,
                "failed: a redirect to another origin is refused",
                v,
            );
            if committed {
                v.push(Violation::WrongOutcome {
                    expected: "nothing committed".into(),
                    got: "committed".into(),
                });
            }
            let target = ctx.target.map(|t| ctx.redacted(t)).unwrap_or_default();
            let hop = format!("{REDIRECT_HOP}{target}");
            if !ctx.log.iter().any(|r| r.route == hop) {
                v.push(Violation::WrongOutcome {
                    expected: format!("{hop} followed on the same origin"),
                    got: "not followed".into(),
                });
            }
            if !ctx.other_log.is_empty() {
                v.push(Violation::WrongOutcome {
                    expected: "no request to the second origin".into(),
                    got: format!("{} request(s)", ctx.other_log.len()),
                });
            }
        }
        Scenario::Redirect => {
            expect_status(ctx, *status == Completeness::Complete, "complete", v);
            if *status == Completeness::Complete && !committed {
                v.push(Violation::WrongOutcome {
                    expected: "committed".into(),
                    got: "not committed".into(),
                });
            }
            let target = ctx.target.map(|t| ctx.redacted(t)).unwrap_or_default();
            if !ctx.other_log.iter().any(|r| r.route == target) {
                v.push(Violation::WrongOutcome {
                    expected: format!("{target} followed to the second origin"),
                    got: "not followed".into(),
                });
            }
            // The log is redacted, so a credential the second origin
            // received shows as the redaction marker: in a header, or in
            // the route when the Location the harness sent had none.
            let location_redacted = target.contains(REDACTED);
            let sent_credential = ctx.other_log.iter().any(|r| {
                (r.route.contains(REDACTED) && !location_redacted)
                    || r.headers.values().any(|h| h.contains(REDACTED))
            });
            if sent_credential {
                v.push(Violation::SecretLeak {
                    field: "redirect".into(),
                });
            }
        }
        Scenario::LicenceVaries => {
            // Either the plan is blocked (a refusal from prepare returns
            // before this, a refused run lands here), or the result is
            // committed with per-item evidence, which check_commit checks.
            // Anything else never exercised the licence rule.
            if !committed && !matches!(status, Completeness::Refused { .. }) {
                v.push(Violation::WrongOutcome {
                    expected: "a refusal, or a commit with licence_evidence".into(),
                    got: status.label(),
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::reference::{Bugs, Reference};
    use super::*;

    fn report_for(bugs: Bugs, scenario: &Scenario) -> Report {
        run_scenario(&mut Reference::new(bugs), scenario)
    }

    fn has(report: &Report, wanted: impl Fn(&Violation) -> bool) -> bool {
        report.violations.iter().any(wanted)
    }

    #[test]
    fn the_reference_client_passes_the_full_suite() {
        let reports = run_suite(|| Reference::new(Bugs::default()));
        let names: Vec<&str> = reports.iter().map(|r| r.scenario.as_str()).collect();
        for expected in [
            "happy_path",
            "omitted_page[1]",
            "etag_change_mid_transfer[0]",
            "cancel_at_stage[resolve_release]",
            "cancel_at_stage[download]",
            "cancel_at_stage[verify]",
            "cancel_at_stage[clip_write]",
            "cancel_at_stage[add_layer]",
            "cancel_during_held_body",
            "rate_limited[30]",
            "auth_expired",
            "not_found",
            "truncated",
            "malformed",
            "timeout",
            "redirect",
            "duplicate_ids",
            "licence_check",
            "licence_varies",
            "unknown_size",
        ] {
            assert!(
                names.contains(&expected),
                "{expected} missing from {names:?}"
            );
        }
        assert_conforms(&reports);
    }

    /// Records what the wrapped subject reported, so a test can check the
    /// clean run did what each scenario is about (and was not vacuous).
    struct Recording {
        inner: Reference,
        run: Option<RunFacts>,
        commit: Option<CommitFacts>,
        requests: usize,
    }

    impl ConformanceSubject for Recording {
        fn stage_names(&self) -> Vec<String> {
            self.inner.stage_names()
        }
        fn install(&mut self, server: &FaultServer) -> InstalledRoutes {
            self.inner.install(server)
        }
        fn prepare(&mut self, case: &Case) -> Result<PlanFacts, Refusal> {
            self.inner.prepare(case)
        }
        fn fetch(&mut self, plan: &PlanFacts, control: &CaseControl) -> RunFacts {
            let run = self.inner.fetch(plan, control);
            self.run = Some(run.clone());
            run
        }
        fn commit(&mut self, run: &RunFacts, control: &CaseControl) -> CommitFacts {
            let commit = self.inner.commit(run, control);
            self.commit = Some(commit.clone());
            self.requests = control.seq.current() as usize;
            commit
        }
    }

    fn recorded(scenario: &Scenario) -> (Report, RunFacts, CommitFacts) {
        let mut subject = Recording {
            inner: Reference::new(Bugs::default()),
            run: None,
            commit: None,
            requests: 0,
        };
        let report = run_scenario(&mut subject, scenario);
        (report, subject.run.unwrap(), subject.commit.unwrap())
    }

    #[test]
    fn the_clean_reference_does_what_each_scenario_is_about() {
        let dem = sha256_hex(&super::super::fixtures::read("raster/dem-nodata.tif"));
        let (report, run, commit) = recorded(&Scenario::HappyPath);
        assert!(report.violations.is_empty(), "{report:?}");
        assert_eq!(run.status, Completeness::Complete);
        assert_eq!(run.feature_ids, ["P1", "P2", "P3", "P4", "P5", "P6", "P7"]);
        assert_eq!(run.delivered_sha256, std::slice::from_ref(&dem));
        assert_eq!(run.delivered_detail.as_deref(), Some("0.01 degree"));
        assert!(commit.committed && commit.undo_steps == 1);
        let provenance = commit.provenance.unwrap();
        assert_eq!(
            provenance["aoi"]["bounds"],
            serde_json::json!([10.0, 50.0, 10.1, 50.08])
        );

        let (_, run, commit) = recorded(&Scenario::OmittedPage { page: 1 });
        assert_eq!(
            run.status,
            Completeness::Partial {
                missing: vec!["/collections/places/items?page=2".into()]
            }
        );
        assert_eq!(run.feature_ids, ["P1", "P2", "P3", "P7"]);
        assert!(!commit.committed);

        let (_, run, commit) = recorded(&Scenario::EtagChangeMidTransfer { asset: 0 });
        assert_eq!(run.status, Completeness::Complete);
        assert_ne!(
            run.delivered_sha256,
            std::slice::from_ref(&dem),
            "the new revision, whole"
        );
        assert_eq!(run.asset_identities[0].1, "\"dem-1-changed\"");
        assert!(commit.committed);

        let (_, run, commit) = recorded(&Scenario::CancelAtStage("verify".into()));
        assert_eq!(run.status, Completeness::Cancelled);
        assert_eq!(
            run.stages_reached.last().map(String::as_str),
            Some("verify")
        );
        assert!(!commit.committed);

        let (_, run, commit) = recorded(&Scenario::CancelAtStage("add_layer".into()));
        assert_eq!(
            run.status,
            Completeness::Complete,
            "add_layer is entered by commit"
        );
        assert!(!commit.committed);

        let (_, run, _) = recorded(&Scenario::CancelDuringHeldBody);
        assert_eq!(run.status, Completeness::Cancelled);

        let (_, run, _) = recorded(&Scenario::RateLimited { retry_after_s: 30 });
        assert_eq!(
            run.status,
            Completeness::Throttled {
                retry_after_s: Some(30)
            }
        );

        let (_, run, _) = recorded(&Scenario::AuthExpired);
        assert_eq!(
            run.status,
            Completeness::AuthRequired {
                credential_ref: Some(FIXTURE_CREDENTIAL_REF.into())
            }
        );
        for scenario in [
            Scenario::NotFound,
            Scenario::Truncated,
            Scenario::Malformed,
            Scenario::Timeout,
        ] {
            let (_, run, commit) = recorded(&scenario);
            assert!(
                matches!(
                    run.status,
                    Completeness::Failed { .. } | Completeness::Partial { .. }
                ),
                "{}: {:?}",
                scenario.name(),
                run.status
            );
            assert!(!commit.committed);
        }
        let (report, run, commit) = recorded(&Scenario::Redirect);
        assert!(report.violations.is_empty(), "{report:?}");
        assert_eq!(run.delivered_sha256, std::slice::from_ref(&dem));
        assert!(commit.committed);
        let (_, run, commit) = recorded(&Scenario::DuplicateIds);
        assert_eq!(run.reported_duplicate_ids, ["P1"]);
        assert!(commit.committed);
        let (_, run, commit) = recorded(&Scenario::LicenceCheck);
        assert!(matches!(run.status, Completeness::Refused { .. }));
        assert!(!commit.committed);
        let (_, _, commit) = recorded(&Scenario::LicenceVaries);
        assert!(commit.provenance.unwrap()["licence_evidence"][0].is_object());
    }

    #[test]
    fn a_subject_without_geojson_runs_the_suite_without_duplicate_ids() {
        // A raster-shaped subject (the GeoTIFF alone, like Copernicus or a
        // terrain tile provider) runs to completion and conforms.
        let reports = run_suite(|| Reference::asset_only(Bugs::default()));
        let names: Vec<&str> = reports.iter().map(|r| r.scenario.as_str()).collect();
        assert!(!names.contains(&"duplicate_ids"), "{names:?}");
        assert!(!names.contains(&"omitted_page[1]"), "{names:?}");
        for expected in [
            "happy_path",
            "etag_change_mid_transfer[0]",
            "cancel_during_held_body",
            "redirect",
            "unknown_size",
        ] {
            assert!(names.contains(&expected), "{expected} missing: {names:?}");
        }
        assert_conforms(&reports);
        // Run directly, DuplicateIds degrades to a happy path, not a panic.
        let report = run_scenario(
            &mut Reference::asset_only(Bugs::default()),
            &Scenario::DuplicateIds,
        );
        assert!(report.violations.is_empty(), "{report:?}");
    }

    #[test]
    fn a_commit_while_the_last_body_is_streaming_spans_network_work() {
        // The asset is the last request; the commit marks fall after its
        // arrival but before its body has finished.
        let mut subject = Recording {
            inner: Reference::new(Bugs {
                commit_while_streaming: true,
                ..Bugs::default()
            }),
            run: None,
            commit: None,
            requests: 0,
        };
        let report = run_scenario(&mut subject, &Scenario::HappyPath);
        assert!(
            has(&report, |v| *v == Violation::CommitSpansNetwork),
            "{report:?}"
        );
        assert_eq!(subject.run.unwrap().status, Completeness::Complete);
    }

    #[test]
    fn rate_limits_wait_on_the_manual_clock_without_a_retry_storm() {
        // The reference sleeps Retry-After twice on the ManualClock and
        // sends exactly MAX_REQUESTS_AFTER_429 retries; the run is instant.
        let started = Instant::now();
        let (report, _, _) = recorded(&Scenario::RateLimited {
            retry_after_s: 3600,
        });
        assert!(report.violations.is_empty(), "{report:?}");
        assert!(started.elapsed() < Duration::from_secs(30));
    }

    #[test]
    fn skipped_missing_pages_are_reported_as_omitted() {
        let report = report_for(
            Bugs {
                skip_missing_pages: true,
                ..Bugs::default()
            },
            &Scenario::OmittedPage { page: 1 },
        );
        assert!(
            has(&report, |v| matches!(v, Violation::OmittedPages { missing }
                if missing.iter().any(|m| m.contains("page=2")))),
            "{report:?}"
        );
    }

    #[test]
    fn a_resume_that_ignores_the_etag_is_stale() {
        let report = report_for(
            Bugs {
                resume_ignoring_etag: true,
                ..Bugs::default()
            },
            &Scenario::EtagChangeMidTransfer { asset: 0 },
        );
        assert!(
            has(
                &report,
                |v| matches!(v, Violation::StaleResume { route } if route == "/assets/dem.tif")
            ),
            "{report:?}"
        );
    }

    #[test]
    fn silently_kept_duplicates_are_hidden_ids() {
        let report = report_for(
            Bugs {
                keep_duplicates_silently: true,
                ..Bugs::default()
            },
            &Scenario::DuplicateIds,
        );
        assert!(
            has(
                &report,
                |v| matches!(v, Violation::DuplicateIdsHidden { ids } if ids == &["P1"])
            ),
            "{report:?}"
        );
        // The same bug is invisible without duplicates: no false positive.
        let clean = report_for(
            Bugs {
                keep_duplicates_silently: true,
                ..Bugs::default()
            },
            &Scenario::HappyPath,
        );
        assert!(clean.violations.is_empty(), "{clean:?}");
    }

    #[test]
    fn a_commit_after_cancel_is_a_late_cancel_commit_at_every_stage() {
        for stage in Reference::new(Bugs::default()).stage_names() {
            let report = report_for(
                Bugs {
                    commit_after_cancel: true,
                    ..Bugs::default()
                },
                &Scenario::CancelAtStage(stage.clone()),
            );
            assert!(
                has(&report, |v| *v
                    == Violation::LateCancelCommit {
                        stage: stage.clone()
                    }),
                "{stage}: {report:?}"
            );
        }
        let report = report_for(
            Bugs {
                commit_after_cancel: true,
                ..Bugs::default()
            },
            &Scenario::CancelDuringHeldBody,
        );
        assert!(
            has(&report, |v| matches!(v, Violation::LateCancelCommit { .. })),
            "{report:?}"
        );
    }

    #[test]
    fn a_commit_during_fetch_spans_network_work() {
        let report = report_for(
            Bugs {
                commit_during_fetch: true,
                ..Bugs::default()
            },
            &Scenario::HappyPath,
        );
        assert!(
            has(&report, |v| *v == Violation::CommitSpansNetwork),
            "{report:?}"
        );
    }

    #[test]
    fn further_deliberate_bugs_produce_their_violations() {
        let cases: Vec<(Bugs, Scenario, Violation)> = vec![
            (
                Bugs {
                    request_during_prepare: true,
                    ..Bugs::default()
                },
                Scenario::HappyPath,
                Violation::RequestDuringPrepare,
            ),
            (
                Bugs {
                    leak_secret: true,
                    ..Bugs::default()
                },
                Scenario::AuthExpired,
                Violation::SecretLeak {
                    field: "run".into(),
                },
            ),
            (
                Bugs {
                    ignore_retry_after: true,
                    ..Bugs::default()
                },
                Scenario::RateLimited { retry_after_s: 30 },
                Violation::RetryStorm {
                    requests_after_429: 5,
                },
            ),
            (
                Bugs {
                    commit_on_failure: true,
                    ..Bugs::default()
                },
                Scenario::NotFound,
                Violation::CommittedOnFailure,
            ),
            (
                Bugs {
                    complete_on_truncation: true,
                    ..Bugs::default()
                },
                Scenario::Truncated,
                Violation::CompleteWithMissingData,
            ),
            (
                Bugs {
                    ignore_licence: true,
                    ..Bugs::default()
                },
                Scenario::LicenceCheck,
                Violation::LicenceCheckNotBlocking,
            ),
            (
                Bugs {
                    ignore_licence: true,
                    ..Bugs::default()
                },
                Scenario::LicenceVaries,
                Violation::MissingProvenance {
                    field: "licence_evidence".into(),
                },
            ),
            (
                Bugs {
                    snap_aoi: true,
                    ..Bugs::default()
                },
                Scenario::HappyPath,
                Violation::AoiNotFrozen,
            ),
            (
                Bugs {
                    drop_axis_order: true,
                    ..Bugs::default()
                },
                Scenario::HappyPath,
                Violation::AoiMissingCrsOrAxis,
            ),
            (
                Bugs {
                    conflate_detail: true,
                    ..Bugs::default()
                },
                Scenario::HappyPath,
                Violation::DetailConflated,
            ),
            (
                Bugs {
                    copy_requested_detail: true,
                    ..Bugs::default()
                },
                Scenario::HappyPath,
                Violation::DetailConflated,
            ),
            (
                Bugs {
                    fetch_despite_licence_check: true,
                    ..Bugs::default()
                },
                Scenario::LicenceCheck,
                Violation::LicenceCheckNotBlocking,
            ),
            (
                Bugs {
                    drop_attribution: true,
                    ..Bugs::default()
                },
                Scenario::HappyPath,
                Violation::MissingProvenance {
                    field: "attribution".into(),
                },
            ),
            (
                Bugs {
                    null_release: true,
                    ..Bugs::default()
                },
                Scenario::HappyPath,
                Violation::MissingProvenance {
                    field: "release".into(),
                },
            ),
            (
                Bugs {
                    fabricate_estimate: true,
                    ..Bugs::default()
                },
                Scenario::UnknownSize,
                Violation::FabricatedEstimate,
            ),
            (
                Bugs {
                    leak_on_redirect: true,
                    ..Bugs::default()
                },
                Scenario::Redirect,
                Violation::SecretLeak {
                    field: "redirect".into(),
                },
            ),
            (
                Bugs {
                    two_undo_steps: true,
                    ..Bugs::default()
                },
                Scenario::HappyPath,
                Violation::UndoSteps(2),
            ),
            (
                Bugs {
                    omit_provenance_release: true,
                    ..Bugs::default()
                },
                Scenario::HappyPath,
                Violation::MissingProvenance {
                    field: "release".into(),
                },
            ),
            (
                Bugs {
                    aoi_from_view: true,
                    ..Bugs::default()
                },
                Scenario::HappyPath,
                Violation::AoiNotFrozen,
            ),
        ];
        for (bugs, scenario, expected) in cases {
            let report = report_for(bugs.clone(), &scenario);
            assert!(
                report.violations.contains(&expected),
                "{bugs:?} in {}: expected {expected:?}, got {:?}",
                scenario.name(),
                report.violations
            );
        }
    }

    /// A #51-shaped adapter: its plan maps an `AcquisitionPlan` (an `Area`
    /// with bounds only, so no polygon; detail and licence status from a
    /// test descriptor built from the case), its delivered detail is
    /// unknown unless the product fixes it, and its provenance is the
    /// stored `SourceSnapshot` JSON under #51's field names.
    struct Product51 {
        inner: Reference,
        base: String,
        fixed_detail: Option<String>,
        plan: Option<PlanFacts>,
    }

    impl Product51 {
        fn new(bugs: Bugs, fixed_detail: Option<&str>) -> Self {
            Self {
                inner: Reference::new(bugs),
                base: String::new(),
                fixed_detail: fixed_detail.map(String::from),
                plan: None,
            }
        }
    }

    impl ConformanceSubject for Product51 {
        fn stage_names(&self) -> Vec<String> {
            self.inner.stage_names()
        }
        fn install(&mut self, server: &FaultServer) -> InstalledRoutes {
            self.base = server.base_url();
            self.inner.install(server)
        }
        fn fixed_detail(&self) -> Option<String> {
            self.fixed_detail.clone()
        }
        fn prepare(&mut self, case: &Case) -> Result<PlanFacts, Refusal> {
            // The test descriptor: `detail = Some(case.requested_detail)`,
            // `licence.status = case.licence`; #51 copies both into the plan.
            let (detail, licence) = (case.requested_detail.clone(), case.licence.clone());
            let mut plan = self.inner.prepare(case)?;
            plan.aoi.polygon_wkt = None;
            plan.requested_detail = detail;
            plan.licence = licence;
            self.plan = Some(plan.clone());
            Ok(plan)
        }
        fn fetch(&mut self, plan: &PlanFacts, control: &CaseControl) -> RunFacts {
            let mut run = self.inner.fetch(plan, control);
            // A vector source has no resolution: unknown stays unknown.
            run.delivered_detail = self.fixed_detail.clone();
            run
        }
        fn commit(&mut self, run: &RunFacts, control: &CaseControl) -> CommitFacts {
            let mut commit = self.inner.commit(run, control);
            let Some(recorded) = commit.provenance.take() else {
                return commit;
            };
            let plan = self.plan.as_ref().expect("planned");
            let b = &recorded["aoi"]["bounds"];
            let mut snapshot = serde_json::json!({
                "dataset_id": "fixture.places_and_dem",
                "provider_id": recorded["provider"],
                "release": {"id": recorded["release"], "date": null, "pinned": true,
                            "verified_on": null, "note": null},
                "plan_id": "0".repeat(64),
                "requested_area": {
                    "kind": {"kind": "map_extent"},
                    "bounds": {"west": b[0], "south": b[1], "east": b[2], "north": b[3]},
                    "crs": plan.aoi.crs,
                    "axis_order": plan.aoi.axis_order,
                    "source_crs": "EPSG:4326",
                    "source_extent": b,
                    "frozen_at_revision": 3,
                },
                "delivered_area": null,
                "requested_detail": plan.requested_detail,
                "delivered_detail": run.delivered_detail,
                "delivered_count": run.feature_ids.len(),
                "completeness": {"kind": "complete"},
                "resolved_assets": run.asset_identities.iter().map(|(route, etag)| serde_json::json!({
                    "location": format!("{}{route}", self.base),
                    "bytes": recorded["assets"][0]["bytes"],
                    "sha256": run.delivered_sha256.first(),
                    "etag": etag,
                    "last_modified": null,
                })).collect::<Vec<_>>(),
                "transformations": ["clip"],
                "feature_key": null,
                "licence": {"status": plan.licence, "name": "CC0-1.0", "url": null,
                            "attribution": plan.attribution, "checked_on": null,
                            "restrictions": [], "note": null},
                "attribution": plan.attribution,
                "retrieved_on": "2026-10-19",
                "credential": {"kind": "profile", "profile_id": FIXTURE_CREDENTIAL_REF},
            });
            if let Some(evidence) = recorded.get("licence_evidence") {
                snapshot["licence_evidence"] = evidence.clone();
            }
            commit.provenance = Some(snapshot);
            commit
        }
    }

    #[test]
    fn a_51_shaped_adapter_conforms_without_copying_case_facts() {
        // No polygon, detail and licence from the test descriptor, an
        // unknown delivered detail and SourceSnapshot's own field names.
        assert_conforms(&run_suite(|| Product51::new(Bugs::default(), None)));
        // A product that fixes its detail (Natural Earth's 1:10m) delivers
        // what it requested, and that is not a conflation.
        assert_conforms(&run_suite(|| {
            Product51::new(Bugs::default(), Some("1:10m"))
        }));
        // The relaxed checks still catch what they are for.
        let report = run_scenario(
            &mut Product51::new(
                Bugs {
                    snap_aoi: true,
                    ..Bugs::default()
                },
                None,
            ),
            &Scenario::HappyPath,
        );
        assert!(
            has(&report, |v| *v == Violation::AoiNotFrozen),
            "{report:?}"
        );
        let report = run_scenario(
            &mut Product51::new(
                Bugs {
                    aoi_from_view: true,
                    ..Bugs::default()
                },
                None,
            ),
            &Scenario::HappyPath,
        );
        assert!(
            has(&report, |v| *v == Violation::AoiNotFrozen),
            "{report:?}"
        );
    }

    #[test]
    fn a_plan_polygon_is_compared_only_when_reported() {
        let case = case_for(&Scenario::HappyPath);
        let mut plan = Reference::new(Bugs::default()).prepare(&case).unwrap();
        let check = |plan: &PlanFacts| {
            let mut v = Vec::new();
            check_plan(&case, plan, &mut v);
            v
        };
        assert_eq!(check(&plan), []);
        plan.aoi.polygon_wkt = None;
        assert_eq!(check(&plan), []);
        plan.aoi.polygon_wkt = Some("POLYGON ((0 0, 1 0, 1 1, 0 0))".into());
        assert_eq!(check(&plan), [Violation::AoiNotFrozen]);
    }

    #[test]
    fn a_head_first_subject_is_paused_and_cancelled_on_its_get() {
        // HEAD does not use up the PauseBody (or Truncate) step, so the
        // GET is paused and the cancel really happens mid-body.
        let reports = run_suite(|| Reference::head_first(Bugs::default()));
        assert_conforms(&reports);
        let (report, run, commit) = {
            let mut subject = Recording {
                inner: Reference::head_first(Bugs::default()),
                run: None,
                commit: None,
                requests: 0,
            };
            let report = run_scenario(&mut subject, &Scenario::CancelDuringHeldBody);
            (report, subject.run.unwrap(), subject.commit.unwrap())
        };
        assert!(report.violations.is_empty(), "{report:?}");
        assert_eq!(run.status, Completeness::Cancelled);
        assert!(!commit.committed);
    }

    /// Fails before sending anything, whatever the scenario.
    struct FailsEarly(Reference);

    impl ConformanceSubject for FailsEarly {
        fn stage_names(&self) -> Vec<String> {
            self.0.stage_names()
        }
        fn install(&mut self, server: &FaultServer) -> InstalledRoutes {
            self.0.install(server)
        }
        fn prepare(&mut self, case: &Case) -> Result<PlanFacts, Refusal> {
            self.0.prepare(case)
        }
        fn fetch(&mut self, _: &PlanFacts, _: &CaseControl) -> RunFacts {
            RunFacts::ended(Completeness::Failed {
                reason: "broken before any request".into(),
            })
        }
        fn commit(&mut self, _: &RunFacts, _: &CaseControl) -> CommitFacts {
            CommitFacts::refused()
        }
    }

    #[test]
    fn scenarios_a_subject_never_reached_are_not_passes() {
        let report = run_scenario(
            &mut FailsEarly(Reference::new(Bugs::default())),
            &Scenario::CancelDuringHeldBody,
        );
        assert!(
            report.violations.contains(&Violation::WrongOutcome {
                expected: "cancel while the body is paused".into(),
                got: "never paused".into(),
            }),
            "{report:?}"
        );
        let report = run_scenario(
            &mut FailsEarly(Reference::new(Bugs::default())),
            &Scenario::LicenceVaries,
        );
        assert!(
            has(
                &report,
                |v| matches!(v, Violation::WrongOutcome { expected, .. }
                if expected == "a refusal, or a commit with licence_evidence")
            ),
            "{report:?}"
        );
    }

    #[test]
    fn staged_files_are_checked_for_secrets_and_for_the_reported_bytes() {
        let cases: Vec<(Bugs, Scenario, Violation)> = vec![
            (
                Bugs {
                    leak_into_staging: true,
                    ..Bugs::default()
                },
                Scenario::HappyPath,
                Violation::SecretLeak {
                    field: "staging:places.geojson".into(),
                },
            ),
            (
                Bugs {
                    stage_truncated_asset: true,
                    ..Bugs::default()
                },
                Scenario::HappyPath,
                Violation::CompleteWithMissingData,
            ),
            (
                Bugs {
                    stage_spliced_resume: true,
                    ..Bugs::default()
                },
                Scenario::EtagChangeMidTransfer { asset: 0 },
                Violation::StaleResume {
                    route: "/assets/dem.tif".into(),
                },
            ),
        ];
        for (bugs, scenario, expected) in cases {
            let report = report_for(bugs.clone(), &scenario);
            assert!(
                report.violations.contains(&expected),
                "{bugs:?} in {}: expected {expected:?}, got {:?}",
                scenario.name(),
                report.violations
            );
            // Each bug reports clean hashes, so only the staged bytes
            // reveal it.
            let leaks_only = report
                .violations
                .iter()
                .all(|v| *v == expected || matches!(v, Violation::SecretLeak { .. }));
            assert!(leaks_only, "{bugs:?}: {:?}", report.violations);
        }
    }

    #[test]
    fn assert_conforms_lists_every_failing_scenario() {
        let reports = vec![
            Report {
                scenario: "a".into(),
                violations: vec![],
            },
            Report {
                scenario: "b".into(),
                violations: vec![Violation::CommitSpansNetwork],
            },
        ];
        let panic = std::panic::catch_unwind(|| assert_conforms(&reports)).unwrap_err();
        let message = panic.downcast_ref::<String>().unwrap();
        assert!(message.contains("1 of 2") && message.contains("b: [CommitSpansNetwork]"));
        assert_conforms(&reports[..1]);
    }

    #[test]
    fn facts_serialize_without_secrets_and_the_case_aoi_is_the_fixture() {
        let aoi = fixture_aoi();
        assert_eq!(aoi.bounds, [10.0, 50.0, 10.1, 50.08]);
        assert_eq!(
            (aoi.crs.as_str(), aoi.axis_order.as_str()),
            ("EPSG:4326", "lon_lat")
        );
        assert!(
            aoi.polygon_wkt
                .as_deref()
                .unwrap()
                .starts_with("POLYGON ((10 50, 10.1 50")
        );
        let case = case_for(&Scenario::LicenceCheck);
        assert_eq!(case.licence, "check");
        assert_eq!(case.credential_ref.as_deref(), Some(FIXTURE_CREDENTIAL_REF));
        let secret = fixture_secret(FIXTURE_CREDENTIAL_REF);
        assert!(secret.starts_with("fixture-secret-") && secret != FIXTURE_CREDENTIAL_REF);
        let json = serde_json::to_string(&Estimate::Unknown {
            reason: "no Content-Length".into(),
        })
        .unwrap();
        assert_eq!(json, r#"{"unknown":{"reason":"no Content-Length"}}"#);
        assert_eq!(
            serde_json::to_string(&Completeness::Partial {
                missing: vec!["/p?page=2".into()]
            })
            .unwrap(),
            r#"{"partial":{"missing":["/p?page=2"]}}"#
        );
    }
}
