//! What an acquisition actually delivered, recorded with the layer it
//! added (CAT-04A, CAT-06A).
//!
//! #51 defines the shape only; #336's job produces it and #57 stores it as
//! the layer's source record. Requested and delivered area and detail are
//! separate fields: the plan fills only the requested ones, the job only the
//! delivered ones, and resampling never claims detail the source lacks.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::area::{Area, GeographicBounds};
use crate::descriptor::{FeatureKey, Licence, Release};
use crate::plan::CredentialRef;

/// Whether the delivered data is all the plan asked for. A successful HTTP
/// response is not proof of completeness.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Completeness {
    Complete,
    /// Kept deliberately as an incomplete snapshot; `missing` names what is
    /// not there (CAT-05A).
    Partial {
        missing: String,
    },
    Unknown {
        reason: String,
    },
}

/// One file or object read, with what identifies its content.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ResolvedAsset {
    /// `s3://` or `https://` location, without a query string.
    pub location: String,
    pub bytes: Option<u64>,
    /// Lowercase hex SHA-256 computed locally; not a published digest.
    pub sha256: Option<String>,
    pub etag: Option<String>,
    pub last_modified: Option<String>,
    /// The lon/lat extent the object covers, when its metadata says
    /// (an Overture part's GeoParquet `geo` bbox, #340); omitted otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bbox: Option<GeographicBounds>,
    /// The copy of this file kept in the project package by Prepare
    /// Offline (#359, ADR 0014's retained source); omitted while it is not
    /// pinned.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pinned: Option<PinnedCopy>,
    /// The digest the provider publishes for the file (a STAC asset's
    /// `file:checksum` multihash, #347), as published; never computed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub published_checksum: Option<String>,
    /// The provider's item this file belongs to (a The National Map
    /// product, #354): its id, title and dates as the provider listed them;
    /// omitted when the provider lists no items. Additive; #347 (STAC)
    /// reuses it for an item's id and datetime.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item: Option<AssetItem>,
}

/// The provider's record of one listed item (#354): what identifies a
/// product beyond its file, kept exactly as listed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AssetItem {
    /// The provider's item id (The National Map's `sourceId`).
    pub id: String,
    pub title: Option<String>,
    /// The publication date, `YYYY-MM-DD` (TNM `publicationDate`).
    pub published: Option<String>,
    /// When the provider last updated the item's record, as given (TNM
    /// `lastUpdated`); a metadata edit changes it, so it is not content
    /// identity.
    pub updated: Option<String>,
    /// The item's metadata page, without a query.
    pub metadata_url: Option<String>,
    /// Native survey identity and FGDC time period of a 3DEP 1 m tile.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub survey: Option<crate::SurveyTile>,
    /// A seamless tile with verified object identity and native cell evidence.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seamless: Option<crate::S1mTile>,
}

/// A source file kept in the project package (#359): its package-relative
/// path, `assets/sources/<sha256>.<ext>`, and the identity it was verified
/// against: the asset's recorded SHA-256 (computed locally when it was
/// acquired; not a published digest) and its size.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PinnedCopy {
    pub path: String,
    pub sha256: String,
    pub bytes: u64,
}

/// The source record of one acquired layer.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SourceSnapshot {
    /// Original band-one class definitions, separate from editable colours.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub class_legend: Option<carto_core::raster_style::ClassLegend>,
    /// Local verification receipt for the portable working copy.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub overture: Option<crate::OvertureSubset>,
    pub dataset_id: String,
    pub provider_id: String,
    pub release: Release,
    /// The plan the job ran.
    pub plan_id: String,
    pub requested_area: Area,
    pub delivered_area: Option<GeographicBounds>,
    pub requested_detail: Option<String>,
    pub delivered_detail: Option<String>,
    pub delivered_count: Option<u64>,
    pub completeness: Completeness,
    pub resolved_assets: Vec<ResolvedAsset>,
    /// What was done to the delivered data, in order ("kept features intersecting the area").
    pub transformations: Vec<String>,
    pub feature_key: Option<FeatureKey>,
    pub licence: Licence,
    pub attribution: Option<String>,
    /// `YYYY-MM-DD`.
    pub retrieved_on: String,
    pub credential: CredentialRef,
    /// The scenes, assets, mosaic rule, stretch and grid of a STAC
    /// composite (#347).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub imagery: Option<crate::stac::ImageryDelivered>,
    /// The WMS/WMTS request identity and what it delivered (#348).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ogc_imagery: Option<crate::ogc_imagery::OgcImageryDelivery>,
    /// Reviewed production tile identities, year priority and known gaps.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub survey: Option<crate::swiss::Survey>,
    /// Source-exact selected GNIS lines, their archive positions, release hashes and acquisition time.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lookout: Option<crate::lookout::LookoutDelivery>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub firms: Option<crate::firms::FirmsDelivery>,
}

/// The transformation an acquisition records when it keeps only the
/// features whose geometry intersects the area (#336). The geometry is not
/// cut: a line or polygon crossing the boundary is kept whole, so this is
/// not reported as clipping. The area's envelope is transformed into the
/// source CRS by its corners, which is approximate for a projected source.
pub const KEPT_INTERSECTING_AREA: &str = "kept features intersecting the area";

/// The transformation a plan with `area_rule: clip` records (#778): each
/// feature was cut to the area's shape (its footprint, or its bounds), and
/// what lay outside was dropped.
pub const CUT_TO_AREA: &str = "cut features to the area";

impl SourceSnapshot {
    /// A malformed receipt for this recognized immutable release prevents opening
    /// the document. Other providers keep their usual forward-compatible opaque
    /// source records. The raw extract and original also identify a renamed dataset.
    pub fn claims_frozen_lookout(value: &serde_json::Value) -> bool {
        use crate::lookout::{DATASET, SOURCE_HASH, URL};
        value["dataset_id"] == DATASET
            || !value["lookout"].is_null()
            || value["resolved_assets"].as_array().is_some_and(|assets| {
                assets
                    .iter()
                    .any(|asset| asset["location"] == URL || asset["sha256"] == SOURCE_HASH)
            })
    }

    /// Decode a retained source before using its rights, file references or raw evidence.
    pub fn from_stored(value: &serde_json::Value) -> Result<Self, serde_json::Error> {
        let snapshot = Self::deserialize(value)?;
        snapshot
            .validate_lookout_receipt()
            .map_err(serde::de::Error::custom)?;
        crate::firms::verify_snapshot(&snapshot).map_err(serde::de::Error::custom)?;
        Ok(snapshot)
    }

    /// Validate the rights and identity accompanying the v1 Montana archive and
    /// its selected source lines as one receipt, including after Prepare Offline.
    pub fn validate_lookout_receipt(&self) -> Result<(), String> {
        use crate::lookout::{DATASET, SOURCE_BYTES, SOURCE_HASH, URL};
        if self.dataset_id != DATASET
            && self.lookout.is_none()
            && !self
                .resolved_assets
                .iter()
                .any(|a| a.location == URL || a.sha256.as_deref() == Some(SOURCE_HASH))
        {
            return Ok(());
        }
        let descriptor = crate::Catalog::bundled()
            .describe(DATASET)
            .expect("bundled GNIS release");
        if self.dataset_id != DATASET
            || self.provider_id != descriptor.provider_id
            || self.feature_key != descriptor.feature_key
            || self.release != descriptor.release
        {
            return Err("The GNIS source identity, feature key or pinned release contradicts its frozen receipt".into());
        }
        if self.licence != descriptor.licence || self.attribution != descriptor.licence.attribution
        {
            return Err(
                "The GNIS licence or attribution contradicts the reviewed rights for this release"
                    .into(),
            );
        }
        let [source] = self.resolved_assets.as_slice() else {
            return Err("The GNIS acquisition must retain one original archive identity".into());
        };
        if source.location != URL
            || source.bytes != Some(SOURCE_BYTES as u64)
            || source.sha256.as_deref() != Some(SOURCE_HASH)
            || source.pinned.as_ref().is_some_and(|pin| {
                pin.sha256 != SOURCE_HASH
                    || pin.bytes != SOURCE_BYTES as u64
                    || pin.path != format!("assets/sources/{SOURCE_HASH}.txt")
            })
        {
            return Err("The GNIS original archive location, size or fingerprint contradicts its frozen receipt".into());
        }
        self.lookout
            .as_ref()
            .ok_or("The retained GNIS source extract is missing")?
            .validate()
    }

    /// The credit to show for this source (#57): the snapshot's attribution,
    /// else the licence's required credit, trimmed; `None` when neither
    /// gives one. The one string Copy Attribution copies and the CLI, the
    /// inspector and the project's credits show.
    pub fn attribution_text(&self) -> Option<String> {
        self.validate_lookout_receipt().ok()?;
        [
            self.attribution.as_deref(),
            self.licence.attribution.as_deref(),
        ]
        .into_iter()
        .flatten()
        .map(str::trim)
        .find(|text| !text.is_empty())
        .map(|credit| {
            // Print the layer edition actually acquired. A later catalog
            // update cannot rewrite a saved layer's export credit.
            if self.provider_id == crate::NATURAL_EARTH_PROVIDER_ID
                && let Some(detail) = self.delivered_detail.as_deref()
                && let Some(detail) = detail.strip_prefix("Natural Earth ")
            {
                return format!("{credit} · {detail}");
            }
            credit.to_owned()
        })
    }
}
