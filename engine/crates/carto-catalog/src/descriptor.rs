//! What a dataset is, as the catalog shows it before anything is fetched
//! (CAT-01): provider and product, release, geometry, coverage, licence,
//! columns, sample rows, elevation facts and the network disclosure of
//! acquiring it.
//!
//! Descriptors ship with the app in `assets/descriptors.json` and are
//! refreshed on release; nothing here is read from the network. A value the
//! bundle does not know is `null` or empty, never a reassuring default.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::area::GeographicBounds;
use crate::snapshot::ResolvedAsset;

/// The pattern every descriptor id matches: `<provider_id>.<product>`.
pub const DATASET_ID_PATTERN: &str = r"^[a-z0-9-]+\.[a-z0-9_-]+$";

/// One dataset of one provider.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DatasetDescriptor {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub boundary: Option<crate::boundary::BoundaryEdition>,
    /// `<provider_id>.<product>`, e.g. `overture.buildings`.
    #[schemars(regex(pattern = r"^[a-z0-9-]+\.[a-z0-9_-]+$"))]
    pub id: String,
    /// The per-layer release and viewpoint within a Natural Earth distribution.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub natural_earth: Option<crate::natural_earth::NaturalEarthEdition>,
    /// `overture`, `natural-earth`, `copernicus`, `aws`.
    pub provider_id: String,
    /// The provider as a person reads it: "Overture Maps Foundation".
    pub provider_name: String,
    /// The product's id within the provider; the id's second segment.
    pub product: String,
    pub title: String,
    pub summary: String,
    pub geometry: Geometry,
    pub coverage: Coverage,
    pub release: Release,
    pub licence: Licence,
    /// Whether a map using the data must show `licence.attribution`.
    pub attribution_required: bool,
    pub columns: Vec<Column>,
    /// Rows copied from the pinned release; empty when the bundle has none.
    /// Never invented.
    pub sample_rows: Vec<serde_json::Map<String, serde_json::Value>>,
    /// Surface, vertical reference and native resolution of an elevation
    /// raster; `None` for anything else.
    pub elevation: Option<ElevationFacts>,
    /// Native resolution or source scale, as text: "1:10m",
    /// "30 m (1 arc-second)".
    pub detail: Option<String>,
    /// The exact `s3://` or `https://` root the data is read from, without a
    /// query string (and so without any secret).
    pub source_location: String,
    /// Where acquisition connects and what it sends.
    pub network: NetworkDisclosure,
    pub credential: CredentialNeed,
    /// The column that identifies a feature and how far it can be trusted;
    /// `None` when the source has no feature identity.
    pub feature_key: Option<FeatureKey>,
    pub keywords: Vec<String>,
    /// How estimates are derived, or why they are unknown.
    pub estimate_basis: String,
    /// The exact files of a pinned release, as measured from them (bytes and
    /// SHA-256); empty when the release is not a fixed set of files. An
    /// additive field beyond the #51 contract (ADR 0014): estimates are only
    /// ever derived from these measured numbers. Empty for a partitioned
    /// release (Overture, #340): its objects are in
    /// [`part_index`](Self::part_index), which refresh and relink read
    /// instead.
    #[serde(default)]
    pub pinned_assets: Vec<ResolvedAsset>,
    /// Features in the whole pinned release, counted from its files; `None`
    /// when not counted. Additive, like `pinned_assets`.
    #[serde(default)]
    pub feature_count: Option<u64>,
    /// How a tiled dataset is addressed (`{z}/{x}/{y}`, encoding, zoom
    /// range and the pixel size per zoom); `None` for anything else.
    /// Additive, like `pinned_assets` (#352).
    #[serde(default)]
    pub xyz: Option<crate::xyz::XyzTiles>,
    /// A summary of [`part_index`](Self::part_index): what `describe`
    /// shows of a partitioned release instead of every part. `None` when
    /// the descriptor has no part index. Derived when the catalog loads;
    /// never read from `descriptors.json`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parts: Option<PartIndexSummary>,
    /// Every object of a partitioned release (Overture's GeoParquet parts,
    /// #340), with size, ETag, Last-Modified and bbox: what the plan and
    /// the job read to choose parts offline. Loaded from its own bundled
    /// asset (`assets/overture-parts.json`) and never serialized, so a
    /// descriptor stays small enough to describe (the assistant's 8 KiB
    /// result limit); [`parts`](Self::parts) summarises it.
    #[serde(skip)]
    #[schemars(skip)]
    pub part_index: Vec<ResolvedAsset>,
    /// How a service's collection is requested (#349): set only on a
    /// descriptor made by describing a WFS or OGC API Features service,
    /// never on a bundled one. Additive.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub service: Option<crate::service::ServiceEndpoint>,
    /// Why this build cannot add the dataset, when it is listed for
    /// discovery only (#835: Earth Search Landsat, whose bands are
    /// requester-pays). Every plan of it is blocked with
    /// [`Blocker::ProviderUnavailable`](crate::Blocker::ProviderUnavailable)
    /// naming this reason; search shows it on the hit. `None` for every
    /// dataset this build can add. Additive.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unavailable: Option<String>,
}

/// What a descriptor's part index holds, in a few numbers.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PartIndexSummary {
    /// Objects in the pinned release.
    pub count: u64,
    /// Their sizes summed; `None` when one is unknown.
    pub bytes: Option<u64>,
    /// The union of the parts' bboxes; `None` when one has none.
    pub bbox: Option<GeographicBounds>,
}

impl PartIndexSummary {
    /// The summary of `parts`; `None` for no parts.
    pub fn of(parts: &[ResolvedAsset]) -> Option<PartIndexSummary> {
        if parts.is_empty() {
            return None;
        }
        let bytes = parts.iter().map(|p| p.bytes).sum();
        let bbox = parts
            .iter()
            .map(|p| p.bbox)
            .try_fold(None::<GeographicBounds>, |acc, b| {
                let b = b?;
                Some(Some(match acc {
                    None => b,
                    Some(a) => GeographicBounds {
                        west: a.west.min(b.west),
                        south: a.south.min(b.south),
                        east: a.east.max(b.east),
                        north: a.north.max(b.north),
                    },
                }))
            });
        Some(PartIndexSummary {
            count: parts.len() as u64,
            bytes,
            bbox: bbox.flatten(),
        })
    }
}

impl DatasetDescriptor {
    /// Replaces the part index and its summary together.
    pub fn set_part_index(&mut self, parts: Vec<ResolvedAsset>) {
        self.parts = PartIndexSummary::of(&parts);
        self.part_index = parts;
    }
}

/// What a dataset holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Geometry {
    Points,
    Lines,
    Polygons,
    Mixed,
    Raster { bands: u32 },
}

impl Geometry {
    /// The geometry as a search word and in the CLI: `points`, `raster`.
    pub fn word(&self) -> &'static str {
        match self {
            Geometry::Points => "points",
            Geometry::Lines => "lines",
            Geometry::Polygons => "polygons",
            Geometry::Mixed => "mixed",
            Geometry::Raster { .. } => "raster",
        }
    }
}

/// Where the dataset has data.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Coverage {
    Global,
    /// The extent of the pinned release, measured from its files.
    Bounds(GeographicBounds),
    /// Coverage that is not one rectangle, in words.
    Described(String),
}

/// Which release a plan acquires.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Release {
    /// The provider's release id (`2025-09-24.0`, a commit), or `unpinned`.
    pub id: String,
    /// The release date, `YYYY-MM-DD`, when known.
    pub date: Option<String>,
    /// Whether the id names immutable content.
    pub pinned: bool,
    /// When a live check last confirmed the release exists; `None` until one
    /// does (#340 and the provider issues run those checks).
    pub verified_on: Option<String>,
    pub note: Option<String>,
}

/// Whether the terms of use are known.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum LicenceStatus {
    /// Recorded from the provider's documentation; name and attribution
    /// are given. [`Licence::checked_on`] says whether the text was checked
    /// against the provider's live terms (`None`: not yet; the CLI prints
    /// "not checked live").
    Known,
    /// Not reviewed: acquisition is blocked until it is (CAT-03A).
    Check,
    /// Differs per item or per area: acquisition needs per-item evidence.
    Varies,
}

impl LicenceStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            LicenceStatus::Known => "known",
            LicenceStatus::Check => "check",
            LicenceStatus::Varies => "varies",
        }
    }
}

/// The terms of use, as reviewed. A generic acknowledgement never turns
/// `check` or `varies` into `known`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Licence {
    /// Host-reviewed publication terms for a connected service edition.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub publication: Option<crate::PublicationReview>,
    pub status: LicenceStatus,
    /// "CDLA-Permissive-2.0", "ODbL-1.0", "Public domain".
    pub name: Option<String>,
    pub url: Option<String>,
    /// The credit a map must show.
    pub attribution: Option<String>,
    /// When the terms were last reviewed, `YYYY-MM-DD`; `None` when not
    /// reviewed against the provider's live text.
    pub checked_on: Option<String>,
    pub restrictions: Vec<String>,
    pub note: Option<String>,
}

/// One column of a vector dataset, or one band of a raster.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Column {
    pub name: String,
    pub data_type: String,
    pub doc: Option<String>,
}

/// What the cells of an elevation raster mean.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ElevationFacts {
    pub surface: Surface,
    /// "metres".
    pub vertical_unit: String,
    /// "EGM2008".
    pub vertical_reference: String,
    pub native_resolution_m: Option<f64>,
    /// The nodata value or rule, in words; `None` when there is none.
    pub nodata: Option<String>,
}

/// Surface model (buildings and trees included) or bare earth.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Surface {
    Dsm,
    Dtm,
    Unknown,
}

/// Where acquisition connects, what it sends and whether that reveals the
/// area (boards 04 and 14: "Destination", "Sends").
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct NetworkDisclosure {
    pub destination_host: String,
    pub sends: String,
    pub can_reveal_area: bool,
}

/// What credentials acquisition needs. Secrets never appear in a
/// descriptor, a plan or a snapshot: they are named by opaque profile
/// references ([`crate::CredentialRef`]) that #338 resolves.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum CredentialNeed {
    None,
    ApiKey { provider_profile: String },
    Account,
}

/// The column identifying a feature, its scope and how stable it is. No
/// universal identity is promised.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FeatureKey {
    pub column: String,
    pub scope: String,
    pub stability: String,
}
