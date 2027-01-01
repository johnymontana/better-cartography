//! An acquisition plan: what adding a dataset would do, disclosed before
//! anything is sent (CAT-03).
//!
//! Making a plan is an inspection. It reads the bundled descriptor and the
//! frozen area, contacts no network and commits nothing to the document; no
//! document transaction ever spans network work. #336 runs a plan as one
//! `JobKind::Import` job whose `JobProgress.stage` strings are exactly
//! [`Stage::as_str`], bound to [`AcquisitionPlan::plan_id`], and refuses to
//! publish when the document is no longer at [`Area::frozen_at_revision`]
//! of the plan the user reviewed (CAT-02A). A successful run is one Undo
//! step; that is #336's contract.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::area::{Area, AreaKind};
use crate::descriptor::{Licence, NetworkDisclosure, Release};
use crate::ogc_imagery::{OgcImageryPlan, OgcImageryRequest};

/// The only result kind of M4: a clipped, editable working copy.
pub const RESULT_CLIPPED_WORKING_COPY: &str = "clipped_working_copy";

/// The size of one byte-range request of a download (256 KiB): what #336's
/// job keeps in memory at once, and the unit a pinned file's request
/// estimate is counted in.
pub const DOWNLOAD_CHUNK_BYTES: u64 = 256 * 1024;

/// A number that may be unknown. `value: null` always carries a `reason`;
/// a known value may carry one too (an upper bound, say). An estimate is
/// derived only from numbers measured from pinned files or computed from the
/// frozen area, never from a fixture or an illustration.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Estimate<T> {
    pub value: Option<T>,
    pub reason: Option<String>,
}

impl<T> Estimate<T> {
    pub fn known(value: T) -> Self {
        Estimate {
            value: Some(value),
            reason: None,
        }
    }

    /// A known value with a qualifier ("upper bound: …").
    pub fn known_with(value: T, reason: impl Into<String>) -> Self {
        Estimate {
            value: Some(value),
            reason: Some(reason.into()),
        }
    }

    pub fn unknown(reason: impl Into<String>) -> Self {
        Estimate {
            value: None,
            reason: Some(reason.into()),
        }
    }

    /// `value` or a reason is present (an unknown value is never silent).
    pub fn is_explained(&self) -> bool {
        self.value.is_some() || self.reason.as_deref().is_some_and(|r| !r.trim().is_empty())
    }
}

/// What acquiring would cost, as far as is known before any request.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Estimates {
    pub features: Estimate<u64>,
    pub download_bytes: Estimate<u64>,
    /// The working copy's size in the project.
    pub disk_bytes: Estimate<u64>,
    pub requests: Estimate<u64>,
    /// 1° cells or zoom tiles the job will request; present only for tiled families.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tiles: Option<Estimate<u64>>,
    /// The requested area on the ground, square kilometres
    /// ([`Area::size_km2`]); set by `Catalog::plan`, unknown with the reason
    /// when the area is unsupported, absent from search estimates.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub area_km2: Option<Estimate<f64>>,
}

impl Estimates {
    /// Every estimate unknown for the same reason.
    pub fn unknown(reason: &str) -> Estimates {
        Estimates {
            features: Estimate::unknown(reason),
            download_bytes: Estimate::unknown(reason),
            disk_bytes: Estimate::unknown(reason),
            requests: Estimate::unknown(reason),
            tiles: None,
            area_km2: None,
        }
    }

    pub fn all_explained(&self) -> bool {
        self.features.is_explained()
            && self.download_bytes.is_explained()
            && self.disk_bytes.is_explained()
            && self.requests.is_explained()
            && self.tiles.as_ref().is_none_or(Estimate::is_explained)
            && self.area_km2.as_ref().is_none_or(Estimate::is_explained)
    }
}

/// One stage of an acquisition job, in the order a provider declares them.
/// #336 reports `JobProgress.stage` with exactly these strings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Stage {
    ResolveRelease,
    ReadFooters,
    ListTiles,
    Download,
    Verify,
    ClipWrite,
    AddLayer,
}

impl Stage {
    pub const ALL: &[Stage] = &[
        Stage::ResolveRelease,
        Stage::ReadFooters,
        Stage::ListTiles,
        Stage::Download,
        Stage::Verify,
        Stage::ClipWrite,
        Stage::AddLayer,
    ];

    pub fn as_str(&self) -> &'static str {
        match self {
            Stage::ResolveRelease => "resolve_release",
            Stage::ReadFooters => "read_footers",
            Stage::ListTiles => "list_tiles",
            Stage::Download => "download",
            Stage::Verify => "verify",
            Stage::ClipWrite => "clip_write",
            Stage::AddLayer => "add_layer",
        }
    }
}

/// A credential, by opaque reference only: never a secret, a token or a URL
/// containing one. #338 resolves a profile in the Keychain.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CredentialRef {
    /// No credential is needed (or, in a request, none is offered).
    #[default]
    None,
    /// The dataset needs a credential of this provider profile and none was
    /// given (a plan reports this with [`Blocker::CredentialMissing`]).
    Required { provider_profile: String },
    /// A stored connection profile, by id.
    Profile { profile_id: String },
}

/// Why a plan cannot be acquired. A generic acknowledgement never clears a
/// blocker (CAT-03A).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Blocker {
    /// The licence is `check`: not reviewed, so Add stays disabled.
    LicenceToCheck { note: Option<String> },
    /// The licence is `varies`: each item needs its own evidence.
    LicenceVaries { evidence_needed: String },
    /// The dataset needs a credential and the request named none.
    CredentialMissing { provider_profile: String },
    /// The area cannot be acquired: outside the dataset's coverage, or not a
    /// valid lon/lat rectangle.
    AreaUnsupported { reason: String },
    /// The provider's acquisition is not available in this build.
    ProviderUnavailable { owner: String },
    /// A STAC imagery dataset that composites only explicit scenes (the
    /// bundled Earth Search ones, #835) and none were chosen: find the
    /// area's scenes and choose at least one.
    ScenesNotChosen,
}

impl Blocker {
    /// The blocker as one line: `licence to check: <note>`.
    pub fn reason(&self) -> String {
        match self {
            Blocker::LicenceToCheck { note: None } => "licence to check".into(),
            Blocker::LicenceToCheck { note: Some(note) } => format!("licence to check: {note}"),
            Blocker::LicenceVaries { evidence_needed } => {
                format!("licence varies: {evidence_needed}")
            }
            Blocker::CredentialMissing { provider_profile } => {
                format!("credential missing: a {provider_profile} connection profile")
            }
            Blocker::AreaUnsupported { reason } => format!("area unsupported: {reason}"),
            Blocker::ProviderUnavailable { owner } => {
                format!("provider unavailable in this build ({owner})")
            }
            Blocker::ScenesNotChosen => SCENES_NOT_CHOSEN.into(),
        }
    }
}

/// [`Blocker::ScenesNotChosen`]'s reason, as the CLI and the app word it.
pub const SCENES_NOT_CHOSEN: &str =
    "scenes not chosen: find this area's scenes and choose at least one";

/// Why a scene-only STAC dataset's estimates are unknown before scenes are
/// chosen (#835).
pub const UNTIL_SCENES_CHOSEN: &str = "unknown until scenes are chosen";

fn default_true() -> bool {
    true
}

/// What a plan with `clip` keeps of a vector dataset (#778): the features
/// that intersect the area, whole, or the features cut to it. A raster is
/// always cropped to the area's envelope; cutting is refused for one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum AreaRule {
    /// Keep every feature that intersects the area, whole.
    #[default]
    Intersect,
    /// Cut every feature to the area; what lies outside is dropped.
    Clip,
}

impl AreaRule {
    pub fn is_intersect(&self) -> bool {
        *self == AreaRule::Intersect
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            AreaRule::Intersect => "intersect",
            AreaRule::Clip => "clip",
        }
    }
}

/// A corridor or polygon area drawn in the map CRS, for the app's coverage
/// preview (#778): presentation only, never part of the plan id.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AreaOutline {
    /// The map CRS the rings are in.
    pub crs: String,
    /// The rings' envelope in `crs`.
    pub extent: carto_core::Bbox,
    /// Every ring of the shape (outer and inner), `[x, y]` in `crs`.
    pub rings: Vec<Vec<[f64; 2]>>,
}

/// What the caller asks a plan for.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PlanRequest {
    pub dataset_id: String,
    pub area: AreaKind,
    /// Clip the working copy to the area (default `true`).
    #[serde(default = "default_true")]
    pub clip: bool,
    /// With `clip`, whether intersecting features are kept whole or cut to
    /// the area (default intersect); cutting is refused for a raster.
    #[serde(default)]
    pub area_rule: AreaRule,
    /// The new layer's name; the dataset's title when absent.
    #[serde(default)]
    pub layer_name: Option<String>,
    /// The credential offered, by reference (default none).
    #[serde(default)]
    pub credential: CredentialRef,
    /// The tile zoom of a tiled dataset (`aws.terrain-tiles`: 0–15, default
    /// its `xyz.default_zoom`); refused for a dataset without tiles.
    #[serde(default)]
    pub zoom: Option<u8>,
    /// Provider-specific options (#347: a STAC dataset's imagery); refused
    /// for a dataset they do not apply to.
    #[serde(default)]
    pub service_options: Option<crate::stac::ServiceOptions>,
    /// WMS/WMTS options (#348): style, CRS, format, dimensions, resolution,
    /// tile matrix set, transparency, storage, keep_partial; refused for
    /// other datasets.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ogc_imagery: Option<OgcImageryRequest>,
}

/// A prepared plan. `acquirable == blockers.is_empty()`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AcquisitionPlan {
    /// Lowercase hex SHA-256 of the canonical JSON of `{area, clip,
    /// dataset_id, layer_name, release_id}`, plus `zoom` when the plan has
    /// one ([`plan_id_with`]); #336 binds its job to it.
    pub plan_id: String,
    /// The provider's unit of work and its checkpoint limits when eligible.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transfer: Option<crate::TransferPlan>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub water: Option<crate::water::WaterReview>,
    /// Local eligibility only. No credentials are resolved or supplied.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub opentopography: Option<crate::opentopography::OpenTopographyReview>,
    pub dataset_id: String,
    pub title: String,
    pub provider_id: String,
    pub release: Release,
    pub area: Area,
    pub clip: bool,
    /// `clipped_working_copy`, the only result of M4.
    pub result: String,
    pub layer_name: String,
    /// Where acquiring connects and what it sends.
    pub destination: NetworkDisclosure,
    pub credential: CredentialRef,
    pub estimates: Estimates,
    /// The detail asked for: the source's native detail in M4. What was
    /// delivered is recorded only on the [`crate::SourceSnapshot`].
    pub requested_detail: Option<String>,
    pub licence: Licence,
    /// Use decisions for this edition. Recomputed before acquisition.
    #[serde(default)]
    pub rights: crate::EditionRights,
    /// This disclosure never authorizes a request or makes a payment.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub connection_scope: Option<crate::ConnectionScope>,
    pub attribution: Option<String>,
    pub stages: Vec<Stage>,
    pub acquirable: bool,
    pub blockers: Vec<Blocker>,
    /// The bundle date of the descriptor the plan was made from.
    pub cached_on: String,
    /// The tile zoom a tiled dataset is acquired at; `None` for any other.
    /// Part of the plan id when present.
    #[serde(default)]
    pub zoom: Option<u8>,
    /// The provider-specific options the plan was made with, normalized
    /// (defaults filled in); part of the plan id when present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub service_options: Option<crate::stac::ServiceOptions>,
    /// The resolved WMS/WMTS request (#348); part of the plan id when
    /// present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ogc_imagery: Option<OgcImageryPlan>,
    /// With `clip`, whether features are kept whole or cut to the area
    /// (#778); part of the plan id only when it is `clip`.
    #[serde(default, skip_serializing_if = "AreaRule::is_intersect")]
    pub area_rule: AreaRule,
    /// A corridor or polygon area in the map CRS, for the coverage preview
    /// (#778); not part of the plan id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub area_outline: Option<AreaOutline>,
}

/// The id of a plan: the lowercase hex SHA-256 of the compact JSON of
/// `{"area":…,"clip":…,"dataset_id":…,"layer_name":…,"release_id":…}`, keys
/// in that (sorted) order. Equal inputs give equal ids in every process.
pub fn plan_id(
    dataset_id: &str,
    release_id: &str,
    area: &Area,
    clip: bool,
    layer_name: &str,
) -> String {
    plan_id_with(dataset_id, release_id, area, clip, layer_name, None)
}

/// [`plan_id`] of a plan with a tile zoom: the canonical JSON gains a
/// `"zoom"` key (sorted last) only when `zoom` is `Some`, so a plan without
/// one keeps its id.
pub fn plan_id_with(
    dataset_id: &str,
    release_id: &str,
    area: &Area,
    clip: bool,
    layer_name: &str,
    zoom: Option<u8>,
) -> String {
    plan_id_full(dataset_id, release_id, area, clip, layer_name, zoom, None)
}

/// `value` with every object's keys sorted, recursively: the same bytes in
/// every process whatever the map's ordering feature.
fn sorted(value: serde_json::Value) -> serde_json::Value {
    match value {
        serde_json::Value::Object(map) => {
            let mut entries: Vec<(String, serde_json::Value)> = map.into_iter().collect();
            entries.sort_by(|a, b| a.0.cmp(&b.0));
            serde_json::Value::Object(entries.into_iter().map(|(k, v)| (k, sorted(v))).collect())
        }
        serde_json::Value::Array(items) => {
            serde_json::Value::Array(items.into_iter().map(sorted).collect())
        }
        other => other,
    }
}

/// [`plan_id_with`] of a plan with provider-specific options (#347): the
/// canonical JSON gains a `"service_options"` key (sorted before `zoom`,
/// its nested keys sorted recursively) only when they are `Some` and not
/// empty, so every plan without them keeps its id.
pub fn plan_id_full(
    dataset_id: &str,
    release_id: &str,
    area: &Area,
    clip: bool,
    layer_name: &str,
    zoom: Option<u8>,
    service_options: Option<&crate::stac::ServiceOptions>,
) -> String {
    let extras: Vec<(&str, serde_json::Value)> = service_options
        .filter(|o| !o.is_empty())
        .map(|options| {
            (
                "service_options",
                sorted(serde_json::to_value(options).expect("service options serialize")),
            )
        })
        .into_iter()
        .collect();
    plan_id_with_extras(
        dataset_id, release_id, area, clip, layer_name, zoom, &extras,
    )
}

/// [`plan_id_with`] with more keys (#347's `service_options`, #348's
/// `ogc_imagery`): every key of the canonical JSON, these included, is
/// inserted in sorted order, so a plan without extras keeps its id.
pub fn plan_id_with_extras(
    dataset_id: &str,
    release_id: &str,
    area: &Area,
    clip: bool,
    layer_name: &str,
    zoom: Option<u8>,
    extras: &[(&str, serde_json::Value)],
) -> String {
    let mut sorted = std::collections::BTreeMap::<String, serde_json::Value>::new();
    sorted.insert(
        "area".into(),
        serde_json::to_value(area).expect("an area serializes"),
    );
    sorted.insert("clip".into(), clip.into());
    sorted.insert("dataset_id".into(), dataset_id.into());
    sorted.insert("layer_name".into(), layer_name.into());
    sorted.insert("release_id".into(), release_id.into());
    if let Some(zoom) = zoom {
        sorted.insert("zoom".into(), zoom.into());
    }
    for (key, value) in extras {
        sorted.insert((*key).into(), value.clone());
    }
    let canonical: serde_json::Map<String, serde_json::Value> = sorted.into_iter().collect();
    let text = serde_json::to_string(&serde_json::Value::Object(canonical))
        .expect("canonical JSON serializes");
    Sha256::digest(text.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

impl AcquisitionPlan {
    /// Whether the plan's id, acquirable flag and area are consistent: what
    /// #336 checks before it runs a plan it did not make itself.
    pub fn is_consistent(&self) -> bool {
        self.acquirable == self.blockers.is_empty()
            && self.area.is_canonical()
            && self.plan_id == self.expected_id()
    }

    /// The id the plan's contents give ([`plan_id_full`]): what every
    /// caller that recomputes an id compares with.
    pub fn expected_id(&self) -> String {
        let mut extras = Vec::new();
        if let Some(options) = self.service_options.as_ref().filter(|o| !o.is_empty()) {
            extras.push((
                "service_options",
                sorted(serde_json::to_value(options).expect("service options serialize")),
            ));
        }
        if let Some(imagery) = &self.ogc_imagery {
            extras.push((
                "ogc_imagery",
                serde_json::to_value(imagery).expect("an imagery plan serializes"),
            ));
        }
        if let Some(limit) = self.transfer.as_ref().and_then(|t| t.max_download_bytes) {
            extras.push(("max_download_bytes", limit.into()));
        }
        if self.area_rule == AreaRule::Clip {
            extras.push(("area_rule", self.area_rule.as_str().into()));
        }
        plan_id_with_extras(
            &self.dataset_id,
            &self.release.id,
            &self.area,
            self.clip,
            &self.layer_name,
            self.zoom,
            &extras,
        )
    }

    /// The plan with [`Blocker::AreaUnsupported`] for `reason`, not
    /// acquirable, and every estimate unknown for that reason: its area is
    /// an envelope standing in for one that is not a lon/lat rectangle (an
    /// area beyond the map projection's edge, or across the antimeridian),
    /// so nothing computed from it describes what the user asked for.
    pub fn with_area_unsupported(mut self, reason: impl Into<String>) -> AcquisitionPlan {
        let reason = reason.into();
        if let Some(review) = &mut self.opentopography {
            let profile = review.profile_present;
            *review = crate::opentopography::OpenTopographyReview::from_size(None);
            review.profile_present = profile;
        }
        self.estimates = Estimates::unknown(&format!("area unsupported: {reason}"));
        self.estimates.area_km2 = Some(Estimate::unknown(format!("area unsupported: {reason}")));
        self.blockers
            .retain(|b| !matches!(b, Blocker::AreaUnsupported { .. }));
        self.blockers.push(Blocker::AreaUnsupported { reason });
        self.acquirable = false;
        self
    }
}
