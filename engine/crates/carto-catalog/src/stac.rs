//! STAC collections as service descriptors, and the imagery a plan asks of
//! them (#347).
//!
//! A STAC dataset is a [`ServiceEndpoint`](crate::ServiceEndpoint) of kind
//! [`ServiceKind::Stac`](crate::ServiceKind::Stac) made only by an explicit
//! describe (carto-session's `describe_stac`), cached in the session and
//! never in the document or the bundle. Its licence starts `check` (or
//! `varies` with the collection's `license` and `rel=license` text) and
//! blocks Add until the user records it.
//!
//! A plan for one carries an [`ImageryRequest`] in its
//! [`ServiceOptions`]: explicit scenes or filters (datetime, cloud cover,
//! how many scenes), the scene priority of a mosaic and the display
//! stretch. The area is frozen at plan time as EPSG:4326 lon/lat and
//! converted to the composite's grid only in the job. Requested detail is
//! the collection's native resolution; delivered detail is the composite's
//! actual pixel size and CRS, recorded on the snapshot with an
//! [`ImageryDelivered`] listing every scene and asset that contributed. A
//! composite of several scenes is never presented as one observation.
//!
//! This module is pure data: nothing here reaches the network.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::area::{AreaKind, GeographicBounds};

/// The provider id of STAC datasets.
pub const STAC_PROVIDER_ID: &str = "stac";
/// Most scenes one composite mosaics.
pub const MAX_MOSAIC_SCENES: u32 = 8;
/// Most pixels of one composite (16 megapixels: 40 km square at 10 m).
pub const MAX_COMPOSITE_PIXELS: u64 = 16_000_000;
/// Most bytes the band windows of one composite may take in the job's
/// temporary staging (each a compressed Float32 GeoTIFF of the composite's
/// grid, three per scene) before they are combined; uncompressed, the
/// largest composite of the most scenes would be about 1.5 GB.
pub const MAX_STAGED_WINDOW_BYTES: u64 = 1024 * 1024 * 1024;
/// The media type a band asset must have: a cloud-optimized GeoTIFF.
pub const COG_MEDIA_TYPE: &str = "image/tiff; application=geotiff; profile=cloud-optimized";
/// Items asked for per search page.
pub const STAC_PAGE_SIZE: u32 = 100;
/// What [`ImageryDelivered::rule`] says of a mosaic.
pub const FIRST_VALID_RULE: &str = "first valid sample in scene order wins";
/// What [`ImageryDelivered::materialisation`] says: only the area's window
/// of each band was read.
pub const AOI_WINDOW: &str = "aoi_window";

/// How a STAC source is read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum StacMode {
    /// A STAC API with Item Search (GET `/search`).
    Api,
    /// A static catalog: `catalog.json`, `rel=child` and `rel=item` links.
    Static,
}

/// One band of an asset, from `eo:bands` and `raster:bands`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct StacBand {
    /// `eo:bands` `name` (`B04`, `OLI_B4`).
    pub name: Option<String>,
    /// `eo:bands` `common_name` (`red`).
    pub common_name: Option<String>,
    /// `raster:bands` `data_type` (`uint16`).
    pub data_type: Option<String>,
    pub nodata: Option<f64>,
    pub scale: Option<f64>,
    pub offset: Option<f64>,
    pub unit: Option<String>,
}

/// One asset of a collection's items, as `item_assets` (or a sample item)
/// declares it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct StacAssetSpec {
    pub key: String,
    pub title: Option<String>,
    pub roles: Vec<String>,
    pub media_type: Option<String>,
    pub bands: Vec<StacBand>,
}

/// The band a composite channel reads: which asset, which band of it, and
/// how its raw values become physical values (`raw × scale + offset`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BandRef {
    pub asset_key: String,
    /// 1-based within the asset.
    pub band_index: u32,
    pub eo_name: Option<String>,
    pub common_name: Option<String>,
    /// `raster:bands` `data_type` (`uint16`).
    pub data_type: String,
    pub nodata: Option<f64>,
    pub scale: f64,
    /// The collection's offset; an item that declares its own (Sentinel-2
    /// processing baseline 04.00 and later) is read with its own.
    pub offset: f64,
}

/// What describing a STAC collection found: how its true colour is read.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct StacCollection {
    pub mode: StacMode,
    pub collection_id: String,
    pub stac_version: String,
    pub item_assets: Vec<StacAssetSpec>,
    pub red: BandRef,
    pub green: BandRef,
    pub blue: BandRef,
    /// Assets recorded on the snapshot for information only (`scl`), never
    /// read.
    pub info_assets: Vec<String>,
    /// The native pixel size of the bands, in metres.
    pub resolution_m: f64,
    /// `eo:cloud_cover` when the items have it.
    pub cloud_cover_property: Option<String>,
    /// The collection's temporal extent, `[start, end]`, open ends `None`.
    pub datetime_extent: Option<(Option<String>, Option<String>)>,
    /// `L2A`, `L2SP`, as the recipe or the collection names it.
    pub processing_level: Option<String>,
    /// The one host every band asset of the sample item is on: the
    /// descriptor's `network.destination_host`.
    pub asset_host: String,
    /// The [`ImageryRecipe`] that pinned the band mapping, if any.
    pub recipe_id: Option<String>,
    pub recipe_verified_on: Option<String>,
    /// Add needs explicit scenes (#835): a plan without any is blocked with
    /// [`Blocker::ScenesNotChosen`](crate::Blocker::ScenesNotChosen) and its
    /// estimates are unknown until scenes are chosen. Set on the bundled
    /// Earth Search descriptors, which nobody described for an area; a
    /// collection described on request keeps the filter-only search.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub scenes_required: bool,
}

/// A true-colour recipe for one collection of one STAC API: the band
/// mapping and value semantics verified against the provider's published
/// collection metadata on `verified_on`. A collection a recipe names must
/// agree with it when described; a disagreement is unsupported, naming
/// both values.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ImageryRecipe {
    pub id: &'static str,
    pub api_host: &'static str,
    pub collection: &'static str,
    /// Asset keys.
    pub red: &'static str,
    pub green: &'static str,
    pub blue: &'static str,
    pub scale: f64,
    /// The offset of the collection's current processing; an item's own
    /// declared `raster:bands` offset is what the job applies (Sentinel-2
    /// items before processing baseline 04.00 declare 0).
    pub offset: f64,
    pub nodata: f64,
    pub data_type: &'static str,
    pub resolution_m: f64,
    pub cloud_cover_property: &'static str,
    pub info_assets: &'static [&'static str],
    pub processing_level: &'static str,
    pub doc_url: &'static str,
    /// `YYYY-MM-DD` the collection JSON was read and compared.
    pub verified_on: &'static str,
}

/// The bundled true-colour recipes, verified against Earth Search's
/// collection JSON (`https://earth-search.aws.element84.com/v1/collections/<id>`)
/// on 2026-10-22: `item_assets.red|green|blue` `raster:bands`
/// `{nodata: 0, data_type: uint16}`; Sentinel-2 L2A scale 0.0001 offset 0
/// in the collection's `item_assets` (its items since processing baseline
/// 04.00 declare their own offset −0.1, which the job applies per scene and
/// records), Landsat C2 L2 scale 0.0000275 offset −0.2. Earth Search's Landsat band hrefs are `s3://usgs-landsat`
/// Requester Pays objects. The reviewed 8/9 route uses a separate signed Add.
///
/// Each recipe has a bundled descriptor in `assets/descriptors.json`
/// (#835), checked against it when the bundle loads
/// ([`check_bundled_stac`]); changing one means changing the other.
pub const IMAGERY_RECIPES: &[ImageryRecipe] = &[
    // Collection 1 is separate from the original L2A recipe. Its COGs
    // use a different host, EO names and a nonzero reflectance offset.
    ImageryRecipe {
        id: "earth-search-sentinel-2-c1-l2a",
        api_host: "earth-search.aws.element84.com",
        collection: "sentinel-2-c1-l2a",
        red: "red",
        green: "green",
        blue: "blue",
        scale: 0.0001,
        offset: -0.1,
        nodata: 0.0,
        data_type: "uint16",
        resolution_m: 10.0,
        cloud_cover_property: "eo:cloud_cover",
        info_assets: &["scl"],
        processing_level: "L2A",
        doc_url: "https://element84.com/earth-search/",
        verified_on: "2026-12-29",
    },
    ImageryRecipe {
        id: "earth-search-sentinel-2-l2a",
        api_host: "earth-search.aws.element84.com",
        collection: "sentinel-2-l2a",
        red: "red",
        green: "green",
        blue: "blue",
        scale: 0.0001,
        offset: 0.0,
        nodata: 0.0,
        data_type: "uint16",
        resolution_m: 10.0,
        cloud_cover_property: "eo:cloud_cover",
        info_assets: &["scl"],
        processing_level: "L2A",
        doc_url: "https://element84.com/earth-search/",
        verified_on: "2026-10-22",
    },
    ImageryRecipe {
        id: "earth-search-landsat-c2-l2",
        api_host: "earth-search.aws.element84.com",
        collection: "landsat-c2-l2",
        red: "red",
        green: "green",
        blue: "blue",
        scale: 0.0000275,
        offset: -0.2,
        nodata: 0.0,
        data_type: "uint16",
        resolution_m: 30.0,
        cloud_cover_property: "eo:cloud_cover",
        info_assets: &["qa_pixel"],
        processing_level: "L2SP",
        doc_url: "https://www.usgs.gov/landsat-missions/landsat-collection-2-level-2-science-products",
        verified_on: "2026-12-29",
    },
];

/// The Earth Search API root the bundled STAC descriptors name (#835).
pub const EARTH_SEARCH_API: &str = "https://earth-search.aws.element84.com/v1";

/// The only paid route. Searching this collection still uses public
/// Earth Search metadata, without sending the AWS profile.
pub const LANDSAT_DATASET: &str = "stac.landsat-c2-l2-4f81f7d4";
pub const LANDSAT_HOST: &str = "usgs-landsat.s3.us-west-2.amazonaws.com";
pub const LANDSAT_PROFILE: &str = "landsat-aws";

/// `Ok` when the bundled STAC descriptor `d` (in `assets/descriptors.json`,
/// #835) is what its [`ImageryRecipe`] says: the same API host and
/// collection, band assets, scale, offset, nodata, data type, native
/// resolution, cloud property, info assets, processing level and
/// verification date, with the id describing that collection would give.
/// The bundle is checked when it loads, so a recipe and its descriptor
/// cannot drift: one changed without the other fails every test. The
/// refusal names the first field that differs.
pub fn check_bundled_stac(d: &crate::DatasetDescriptor) -> Result<(), String> {
    let endpoint = d
        .service
        .as_ref()
        .filter(|e| e.kind == crate::ServiceKind::Stac)
        .ok_or("a bundled stac descriptor needs a STAC service endpoint")?;
    let stac = endpoint
        .stac
        .as_ref()
        .ok_or("a bundled stac descriptor needs its STAC collection")?;
    let host = endpoint
        .service_url
        .strip_prefix("https://")
        .and_then(|rest| rest.split('/').next())
        .ok_or("service_url is not an https URL")?;
    let recipe = imagery_recipe(host, &endpoint.collection)
        .ok_or_else(|| format!("no imagery recipe for {} on {host}", endpoint.collection))?;
    let differs = |field: &str, bundled: String, recipe_value: String| {
        Err(format!(
            "{field} is {bundled} in the bundle, {recipe_value} in the recipe {}",
            recipe.id
        ))
    };
    let product = crate::service_product_id(&endpoint.service_url, &endpoint.collection);
    if d.provider_id != STAC_PROVIDER_ID || d.product != product {
        return differs("the product", d.product.clone(), product);
    }
    if d.id == LANDSAT_DATASET
        && (stac.asset_host != LANDSAT_HOST
            || endpoint.service_url != EARTH_SEARCH_API
            || !matches!(&d.credential, crate::CredentialNeed::ApiKey { provider_profile } if provider_profile == LANDSAT_PROFILE)
            || d.unavailable.is_some())
    {
        return Err("Landsat requires the reviewed Earth Search and Requester Pays route".into());
    }
    if stac.collection_id != recipe.collection {
        return differs(
            "stac.collection_id",
            stac.collection_id.clone(),
            recipe.collection.into(),
        );
    }
    if stac.mode != StacMode::Api {
        return Err("a bundled STAC collection is read through its API".into());
    }
    for (role, band, key) in [
        ("red", &stac.red, recipe.red),
        ("green", &stac.green, recipe.green),
        ("blue", &stac.blue, recipe.blue),
    ] {
        if band.asset_key != key {
            return differs(
                &format!("{role}.asset_key"),
                band.asset_key.clone(),
                key.into(),
            );
        }
        if band.scale != recipe.scale {
            return differs(
                &format!("{role}.scale"),
                band.scale.to_string(),
                recipe.scale.to_string(),
            );
        }
        if band.offset != recipe.offset {
            return differs(
                &format!("{role}.offset"),
                band.offset.to_string(),
                recipe.offset.to_string(),
            );
        }
        if band.nodata != Some(recipe.nodata) {
            return differs(
                &format!("{role}.nodata"),
                format!("{:?}", band.nodata),
                recipe.nodata.to_string(),
            );
        }
        if band.data_type != recipe.data_type {
            return differs(
                &format!("{role}.data_type"),
                band.data_type.clone(),
                recipe.data_type.into(),
            );
        }
    }
    if stac.resolution_m != recipe.resolution_m {
        return differs(
            "stac.resolution_m",
            stac.resolution_m.to_string(),
            recipe.resolution_m.to_string(),
        );
    }
    let detail = native_detail(recipe.resolution_m, true);
    if d.detail.as_deref() != Some(detail.as_str()) {
        return differs("detail", format!("{:?}", d.detail), detail);
    }
    if stac.cloud_cover_property.as_deref() != Some(recipe.cloud_cover_property) {
        return differs(
            "stac.cloud_cover_property",
            format!("{:?}", stac.cloud_cover_property),
            recipe.cloud_cover_property.into(),
        );
    }
    if stac.info_assets != recipe.info_assets {
        return differs(
            "stac.info_assets",
            format!("{:?}", stac.info_assets),
            format!("{:?}", recipe.info_assets),
        );
    }
    if stac.processing_level.as_deref() != Some(recipe.processing_level) {
        return differs(
            "stac.processing_level",
            format!("{:?}", stac.processing_level),
            recipe.processing_level.into(),
        );
    }
    if stac.recipe_id.as_deref() != Some(recipe.id)
        || stac.recipe_verified_on.as_deref() != Some(recipe.verified_on)
    {
        return differs(
            "stac.recipe_id/recipe_verified_on",
            format!("{:?}/{:?}", stac.recipe_id, stac.recipe_verified_on),
            format!("{}/{}", recipe.id, recipe.verified_on),
        );
    }
    if !stac.scenes_required {
        return Err(
            "a bundled STAC collection composites only chosen scenes (scenes_required)".into(),
        );
    }
    // An addable one is read from the one band host its disclosure names.
    if d.unavailable.is_none() && d.network.destination_host != stac.asset_host {
        return differs(
            "network.destination_host",
            d.network.destination_host.clone(),
            stac.asset_host.clone(),
        );
    }
    Ok(())
}

/// The recipe for `collection` of the API at `api_host` (lower-case, no
/// port), if any.
pub fn imagery_recipe(api_host: &str, collection: &str) -> Option<&'static ImageryRecipe> {
    IMAGERY_RECIPES
        .iter()
        .find(|r| r.api_host.eq_ignore_ascii_case(api_host) && r.collection == collection)
}

/// Which scene of a mosaic comes first.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ScenePriority {
    /// Least `eo:cloud_cover` first, then newest.
    #[default]
    LeastCloud,
    /// Newest `datetime` first.
    Newest,
}

impl ScenePriority {
    /// `least_cloud`, `newest`.
    pub fn as_str(&self) -> &'static str {
        match self {
            ScenePriority::LeastCloud => "least_cloud",
            ScenePriority::Newest => "newest",
        }
    }
}

/// How the composite's physical values become 8-bit display values. It is
/// recorded on the snapshot with the per-band range actually used, so the
/// same plan gives the same picture.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DisplayStretch {
    /// Each band from its `low` to its `high` percentile of the composited
    /// values (default 2 to 98).
    Percentile { low: f64, high: f64 },
    /// Every band from `min` to `max` physical value.
    Fixed { min: f64, max: f64 },
}

impl Default for DisplayStretch {
    fn default() -> Self {
        DisplayStretch::Percentile {
            low: 2.0,
            high: 98.0,
        }
    }
}

/// The imagery a plan asks of a STAC dataset: explicit scenes, or filters
/// the job searches with.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ImageryRequest {
    /// Item ids, in mosaic order; empty: search with the filters.
    #[serde(default)]
    pub scenes: Vec<String>,
    #[serde(default)]
    pub priority: ScenePriority,
    /// Most `eo:cloud_cover`, percent (0–100).
    #[serde(default)]
    pub max_cloud: Option<f64>,
    /// RFC 3339 instant or interval (`a/b`, `../b`, `a/..`).
    #[serde(default)]
    pub datetime: Option<String>,
    /// Most scenes mosaicked, 1 to 8; default 1.
    #[serde(default)]
    pub max_scenes: Option<u32>,
    #[serde(default)]
    pub stretch: DisplayStretch,
    /// The identity of the explicit scenes as a search reported them
    /// (filled by the plan from the session's latest scene search): the
    /// job refuses (`changed`) when an item no longer matches it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selection: Option<ImagerySelection>,
}

/// The pinned identity of explicit scenes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ImagerySelection {
    pub scenes: Vec<SceneRecord>,
    /// Reviewed Collection 1 band identities in red, green, blue order by item.
    /// Add requires matching session evidence, including after a restart.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub preview_keys: std::collections::BTreeMap<String, [String; 3]>,
}

/// Provider-specific plan options. Each service family adds its own field
/// here, never on [`PlanRequest`](crate::PlanRequest).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct ServiceOptions {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub water: Option<crate::water::WaterSelection>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub survey: Option<crate::swiss::Survey>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub imagery: Option<ImageryRequest>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub overture: Option<crate::OvertureOptions>,
}

impl ServiceOptions {
    /// No option is set.
    pub fn is_empty(&self) -> bool {
        self.imagery.is_none()
            && self.overture.is_none()
            && self.survey.is_none()
            && self.water.is_none()
    }
}

/// One asset of a scene as it was read (or recorded for information).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SceneAsset {
    /// Collection 1 RGB facts actually used, including any per-item overrides.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub radiometry: Option<BandRef>,
    pub key: String,
    /// `red`, `green`, `blue` or `info`.
    pub role: String,
    /// Without its query: a signed or expiring URL is never recorded.
    pub href: String,
    pub media_type: Option<String>,
    pub band_index: u32,
    /// `file:checksum`, a multihash in hex, as published.
    pub published_checksum: Option<String>,
    /// `file:size`, as published.
    pub published_size: Option<u64>,
}

/// Collection 1 scene classification evidence for the exact frozen
/// footprint. Denominator includes unobserved sites, never just valid cells.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ClearCoverage {
    pub area_key: String,
    pub scene_id: String,
    pub asset_key: String,
    pub etag: String,
    pub bytes_read: u64,
    pub inside: u64,
    pub observed: u64,
    pub clear: u64,
    pub clear_percent: Option<f64>,
}

impl ClearCoverage {
    /// Nearest-neighbour SCL. Only vegetation, bare ground and water (4–6)
    /// count as clear. Shadows, uncertain pixels and snow are conservative
    /// exclusions. No data or defective samples alone give no estimate.
    pub fn from_scl(
        area_key: String,
        scene_id: String,
        etag: String,
        bytes_read: u64,
        classes: &[f32],
        inside: &[bool],
    ) -> Result<Self, &'static str> {
        if classes.len() != inside.len() {
            return Err("The classification grid and area do not align.");
        }
        let (mut total, mut observed, mut clear) = (0, 0, 0);
        for (&v, &include) in classes.iter().zip(inside) {
            if !include {
                continue;
            }
            total += 1;
            if v.is_nan() || v == 0. || v == 1. {
                continue;
            }
            if !v.is_finite() || v.fract() != 0. || !(2.0..=11.0).contains(&v) {
                return Err(
                    "Expected integer Sentinel-2 SCL classes 0–11. Check the mask and resampling.",
                );
            }
            observed += 1;
            if (4.0..=6.0).contains(&v) {
                clear += 1;
            }
        }
        Ok(Self {
            area_key,
            scene_id,
            asset_key: "scl".into(),
            etag,
            bytes_read,
            inside: total,
            observed,
            clear,
            clear_percent: (observed > 0).then(|| 100. * clear as f64 / total as f64),
        })
    }
}

pub const SENTINEL_C1_DATASET: &str = "stac.sentinel-2-c1-l2a-a7f9cdcd";
pub const SENTINEL_C1_HOST: &str = "e84-earth-search-sentinel-data.s3.us-west-2.amazonaws.com";

/// Only scene IDs from the reviewed search can be supplied, never asset URLs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SceneReadRequest {
    pub area: AreaKind,
    pub search_id: String,
    pub item_id: String,
    pub purpose: SceneReadPurpose,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SceneReadPurpose {
    ClearCoverage,
    PreviewBands,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SceneReadResult {
    pub request: SceneReadRequest,
    pub bytes_read: u64,
    pub coverage: Option<ClearCoverage>,
    pub preview_png: Option<String>,
    pub band_ranges: Option<[[f64; 2]; 3]>,
}

/// Landsat sensor, processing edition, footprint and delivered contribution.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LandsatLineage {
    pub platform: String,
    pub product_id: String,
    pub level: String,
    pub processed: String,
    /// Closed WGS84 scene polygon. Valid pixels are recorded as alpha,
    /// independently of the provider's scene footprint.
    pub footprint: Vec<[f64; 2]>,
    /// Final pixels contributed after QA, nodata and priority.
    pub valid_pixels: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SceneRecord {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub landsat: Option<LandsatLineage>,
    pub item_id: String,
    pub collection: String,
    pub datetime: Option<String>,
    pub cloud_cover: Option<f64>,
    pub processing_level: Option<String>,
    pub epsg: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub coverage: Option<ClearCoverage>,
    pub assets: Vec<SceneAsset>,
}

/// The grid a composite was written on.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CompositeGrid {
    /// `EPSG:326zz`.
    pub crs: String,
    pub resolution_m: f64,
    /// The top-left corner, in `crs`.
    pub origin: [f64; 2],
    pub width: u64,
    pub height: u64,
    /// The grid's lon/lat envelope.
    pub lonlat: GeographicBounds,
}

/// What a STAC composite delivered, recorded on its snapshot.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ImageryDelivered {
    /// Every scene, in mosaic order.
    pub scenes: Vec<SceneRecord>,
    pub priority: ScenePriority,
    /// [`FIRST_VALID_RULE`].
    pub rule: String,
    pub stretch: DisplayStretch,
    /// `[low, high]` physical values of red, green and blue actually used.
    pub stretch_applied: [[f64; 2]; 3],
    pub grid: CompositeGrid,
    /// [`AOI_WINDOW`]: only the area's window of each band was read.
    pub materialisation: String,
}

/// What `catalog.stac.query` takes: a scene search for a STAC dataset and
/// an area, sent only when the user asks.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SceneSearchRequest {
    pub dataset_id: String,
    pub area: AreaKind,
    #[serde(default)]
    pub datetime: Option<String>,
    #[serde(default)]
    pub max_cloud: Option<f64>,
    /// Items asked for per page, 1 to 100; default 100.
    #[serde(default)]
    pub limit: Option<u32>,
}

/// The search as it was sent.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SearchRequestRecord {
    pub collections: Vec<String>,
    pub bbox: GeographicBounds,
    pub datetime: Option<String>,
    pub limit: u32,
}

/// One item a search found, as the scene picker shows it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SceneCandidate {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub landsat: Option<LandsatLineage>,
    pub item_id: String,
    pub collection: String,
    pub datetime: Option<String>,
    pub cloud_cover: Option<f64>,
    pub bbox: Option<GeographicBounds>,
    /// The item's bbox contains the whole area.
    pub covers_area: bool,
    pub epsg: Option<u32>,
    /// The item's thumbnail, without its query.
    pub thumbnail: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub coverage: Option<ClearCoverage>,
    pub assets: Vec<SceneAsset>,
    /// Why it cannot be composited (a missing band, an unreadable href).
    pub problem: Option<String>,
}

/// Unknown coverage stays last. Global cloud cover is a tie-breaker,
/// never a substitute for local evidence.
pub fn compare_scene_coverage(a: &SceneCandidate, b: &SceneCandidate) -> std::cmp::Ordering {
    let pct = |s: &SceneCandidate| {
        s.coverage
            .as_ref()
            .and_then(|c| c.clear_percent)
            .unwrap_or(-1.)
    };
    pct(b)
        .total_cmp(&pct(a))
        .then_with(|| {
            a.cloud_cover
                .unwrap_or(101.)
                .total_cmp(&b.cloud_cover.unwrap_or(101.))
        })
        .then_with(|| a.item_id.cmp(&b.item_id))
}

/// Bounded Assistant response. It never carries raw asset links or
/// coordinates from an unrelated document.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SceneEvidence {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub footprint: Option<GeographicBounds>,
    pub item_id: String,
    pub datetime: Option<String>,
    pub global_cloud_percent: Option<f64>,
    pub local_clear_percent: Option<f64>,
    pub observed_cells: Option<u64>,
    pub area_cells: Option<u64>,
    pub mask_available: bool,
    pub usable: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SceneEvidencePage {
    pub area_key: Option<String>,
    pub date_filter: Option<String>,
    pub scenes: Vec<SceneEvidence>,
    pub incomplete: bool,
    pub next: Option<u32>,
    pub guidance: String,
}

/// What a scene search found.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SceneSearch {
    /// Digest of the original result and area. Ranking annotations do not
    /// change the identity of the reviewed metadata.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub search_id: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub area_key: String,
    pub dataset_id: String,
    /// `YYYY-MM-DD`.
    pub searched_on: String,
    pub request: SearchRequestRecord,
    /// The API's `numberMatched` (or `context.matched`), when it says.
    pub matched: Option<u64>,
    pub candidates: Vec<SceneCandidate>,
    /// Why the traversal stopped before the end (a page cap, a next link
    /// that is not a same-origin GET); `None` when it reached the end.
    pub truncated: Option<String>,
    /// Requests sent.
    pub requests: u64,
}

/// Whether `text` is an RFC 3339 date-time (`2026-10-21T18:32:01.369Z`,
/// `…+02:00`).
fn is_instant(text: &str) -> bool {
    let b = text.as_bytes();
    let digits =
        |r: std::ops::Range<usize>| b.get(r).is_some_and(|s| s.iter().all(u8::is_ascii_digit));
    if b.len() < 20
        || !text.get(..10).is_some_and(crate::valid_survey_date)
        || !matches!(b[10], b'T' | b't')
        || !digits(11..13)
        || b[13] != b':'
        || !digits(14..16)
        || b[16] != b':'
        || !digits(17..19)
    {
        return false;
    }
    let num = |r: std::ops::Range<usize>| text[r].parse::<u32>().unwrap_or(99);
    if num(11..13) > 23 || num(14..16) > 59 || num(17..19) > 60 {
        return false;
    }
    let mut rest = &text[19..];
    if let Some(fraction) = rest.strip_prefix('.') {
        let n = fraction.bytes().take_while(u8::is_ascii_digit).count();
        if n == 0 {
            return false;
        }
        rest = &fraction[n..];
    }
    match rest.as_bytes() {
        [b'Z' | b'z'] => true,
        [b'+' | b'-', h1, h2, b':', m1, m2] => {
            [h1, h2, m1, m2].iter().all(|c| c.is_ascii_digit())
                && rest[1..3].parse::<u32>().is_ok_and(|h| h <= 23)
                && rest[4..6].parse::<u32>().is_ok_and(|m| m <= 59)
        }
        _ => false,
    }
}

/// `Ok` when `datetime` is an RFC 3339 instant or an interval `a/b` whose
/// ends are instants or open (`..` or empty; not both). The refusal says
/// what is wrong.
pub fn validate_datetime(datetime: &str) -> Result<(), String> {
    let text = datetime.trim();
    let usage = "use an RFC 3339 date-time (2026-07-01T00:00:00Z) or an interval \
                 (2026-07-01T00:00:00Z/2026-09-30T23:59:59Z, with .. for an open end)";
    match text.split_once('/') {
        None if is_instant(text) => Ok(()),
        None => Err(format!("{text:?} is not a date-time: {usage}")),
        Some((a, b)) => {
            let open = |s: &str| s.is_empty() || s == "..";
            if b.contains('/') || (open(a) && open(b)) {
                return Err(format!("{text:?} is not an interval: {usage}"));
            }
            for end in [a, b] {
                if !open(end) && !is_instant(end) {
                    return Err(format!("{end:?} is not a date-time: {usage}"));
                }
            }
            if instant_key(a)
                .zip(instant_key(b))
                .is_some_and(|(x, y)| x > y)
            {
                return Err(format!("the interval {text:?} ends before it starts"));
            }
            Ok(())
        }
    }
}

/// `request` checked and with its defaults filled in: what a plan
/// records. The refusal names the field.
pub fn normalize_imagery(request: &ImageryRequest) -> Result<ImageryRequest, String> {
    let mut out = request.clone();
    let mut seen = std::collections::BTreeSet::new();
    out.scenes = Vec::with_capacity(request.scenes.len());
    for scene in &request.scenes {
        let id = scene.trim();
        if id.is_empty() || id.chars().any(char::is_control) {
            return Err("scenes: an item id is empty or has control characters".into());
        }
        if !seen.insert(id.to_string()) {
            return Err(format!("scenes: {id} is listed twice"));
        }
        out.scenes.push(id.to_string());
    }
    if out.scenes.len() as u32 > MAX_MOSAIC_SCENES {
        return Err(format!(
            "scenes: at most {MAX_MOSAIC_SCENES} scenes are mosaicked, not {}",
            out.scenes.len()
        ));
    }
    if let Some(cloud) = out.max_cloud
        && !(cloud.is_finite() && (0.0..=100.0).contains(&cloud))
    {
        return Err(format!("max_cloud: {cloud} is not a percentage (0–100)"));
    }
    if let Some(datetime) = &out.datetime {
        validate_datetime(datetime).map_err(|e| format!("datetime: {e}"))?;
        out.datetime = Some(datetime.trim().to_string());
    }
    out.max_scenes = Some(match (out.scenes.len(), out.max_scenes) {
        (0, None) => 1,
        (0, Some(n)) if (1..=MAX_MOSAIC_SCENES).contains(&n) => n,
        (0, Some(n)) => {
            return Err(format!("max_scenes: {n} is outside 1–{MAX_MOSAIC_SCENES}"));
        }
        (n, None) => n as u32,
        (n, Some(m)) if m as usize == n => m,
        (n, Some(m)) => {
            return Err(format!(
                "max_scenes: {m} differs from the {n} scenes chosen; leave it out with scenes"
            ));
        }
    });
    match out.stretch {
        DisplayStretch::Percentile { low, high } => {
            if !(low.is_finite() && high.is_finite() && 0.0 <= low && low < high && high <= 100.0) {
                return Err(format!(
                    "stretch: percentiles {low} to {high} must satisfy 0 ≤ low < high ≤ 100"
                ));
            }
        }
        DisplayStretch::Fixed { min, max } => {
            if !(min.is_finite() && max.is_finite() && min < max) {
                return Err(format!(
                    "stretch: the range {min} to {max} must be increasing"
                ));
            }
        }
    }
    if let Some(selection) = &out.selection {
        let ids: Vec<&str> = selection
            .scenes
            .iter()
            .map(|s| s.item_id.as_str())
            .collect();
        if out.scenes.is_empty() || ids != out.scenes.iter().map(String::as_str).collect::<Vec<_>>()
        {
            return Err("selection: it must list exactly the chosen scenes, in order".into());
        }
        if selection.preview_keys.iter().any(|(id, keys)| {
            !out.scenes.contains(id)
                || keys
                    .iter()
                    .any(|k| k.len() != 64 || !k.bytes().all(|b| b.is_ascii_hexdigit()))
        }) {
            return Err("selection: review the previewed bands of the chosen scenes again".into());
        }
    }
    Ok(out)
}

/// Seconds since 1970-01-01T00:00:00Z of an RFC 3339 date-time
/// ([`validate_datetime`]'s instants), with its fraction; `None` otherwise.
pub fn rfc3339_seconds(text: &str) -> Option<f64> {
    let (seconds, leap, digits) = instant_key(text.trim())?;
    let fraction = if digits.is_empty() {
        0.0
    } else {
        format!("0.{digits}").parse::<f64>().ok()?
    };
    Some((seconds + i64::from(leap)) as f64 + fraction)
}

/// Compare UTC instants without rounding an epoch timestamp to floating point.
/// A leap second sorts after all fractions of :59 but before the next minute.
/// Decimal fractions without trailing zeroes sort exactly as strings.
fn instant_key(text: &str) -> Option<(i64, bool, &str)> {
    if !is_instant(text) {
        return None;
    }
    let n = |r: std::ops::Range<usize>| text[r].parse::<i64>().ok();
    let (y, m, d) = (n(0..4)?, n(5..7)?, n(8..10)?);
    let (hh, mm, ss) = (n(11..13)?, n(14..16)?, n(17..19)?);
    // Days from the civil date (H. Hinnant's `days_from_civil`).
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    let mut rest = &text[19..];
    let mut fraction = "";
    if let Some(f) = rest.strip_prefix('.') {
        let k = f.bytes().take_while(u8::is_ascii_digit).count();
        fraction = f[..k].trim_end_matches('0');
        rest = &f[k..];
    }
    let offset = match rest.as_bytes() {
        [b'Z' | b'z'] => 0,
        [sign, ..] => {
            let h = rest[1..3].parse::<i64>().ok()?;
            let m = rest[4..6].parse::<i64>().ok()?;
            let o = h * 3600 + m * 60;
            if *sign == b'-' { -o } else { o }
        }
        _ => return None,
    };
    let seconds = days * 86_400 + hh * 3600 + mm * 60 + ss.min(59) - offset;
    Some((seconds, ss == 60, fraction))
}

/// Whether an item's `datetime` lies in `filter` (an instant: the same
/// moment; an interval: within it, ends included, open ends unbounded).
/// An item without a readable date-time matches no filter.
pub fn datetime_matches(filter: &str, datetime: Option<&str>) -> bool {
    let Some(at) = datetime.map(str::trim).and_then(instant_key) else {
        return false;
    };
    let filter = filter.trim();
    let open = |s: &str| s.is_empty() || s == "..";
    match filter.split_once('/') {
        None => instant_key(filter) == Some(at),
        Some((a, b)) => {
            !(open(a) && open(b))
                && (open(a) || instant_key(a).is_some_and(|start| at >= start))
                && (open(b) || instant_key(b).is_some_and(|end| at <= end))
        }
    }
}

/// A STAC descriptor's `detail`, the plan's requested detail: the
/// collection's native pixel size (`10 m native (recipe)`).
pub fn native_detail(resolution_m: f64, recipe: bool) -> String {
    if recipe {
        format!("{resolution_m} m native (recipe)")
    } else {
        format!("{resolution_m} m native (collection metadata)")
    }
}

/// The composite's approximate size in pixels for `bounds` at
/// `resolution_m` (the plan's estimate; the job computes the exact grid).
pub fn composite_pixels(bounds: &GeographicBounds, resolution_m: f64) -> Option<u64> {
    if !bounds.is_valid() || !(resolution_m.is_finite() && resolution_m > 0.0) {
        return None;
    }
    let lat = ((bounds.south + bounds.north) / 2.0).to_radians();
    // The widest parallel of the area, so the estimate is not below the
    // grid the job computes.
    let widest = bounds.south.abs().min(bounds.north.abs());
    let widest = if bounds.south < 0.0 && bounds.north > 0.0 {
        0.0
    } else {
        widest
    };
    let cos = widest.to_radians().cos().max(lat.cos());
    let width = (bounds.east - bounds.west) * 111_320.0 * cos;
    let height = (bounds.north - bounds.south) * 110_574.0;
    let w = (width / resolution_m).ceil() as u64 + 2;
    let h = (height / resolution_m).ceil() as u64 + 2;
    w.checked_mul(h)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use carto_core::Bbox;

    use super::*;
    use crate::{
        Area, Blocker, Catalog, Coverage, CredentialNeed, CredentialRef, DatasetDescriptor,
        Geometry, Licence, LicenceStatus, NetworkDisclosure, PlanRequest, Release, ResolvedAsset,
        ServiceAxisOrder, ServiceEndpoint, ServiceKind, ServiceProvider, is_dataset_id, plan_id,
        plan_id_full, service_product_id,
    };

    const API: &str = "https://earth-search.aws.element84.com/v1";

    fn band(asset: &str, name: &str, common: &str) -> BandRef {
        BandRef {
            asset_key: asset.into(),
            band_index: 1,
            eo_name: Some(name.into()),
            common_name: Some(common.into()),
            data_type: "uint16".into(),
            nodata: Some(0.0),
            scale: 0.0001,
            offset: -0.1,
        }
    }

    fn collection() -> StacCollection {
        StacCollection {
            mode: StacMode::Api,
            collection_id: "sentinel-2-l2a".into(),
            stac_version: "1.0.0".into(),
            item_assets: Vec::new(),
            red: band("red", "B04", "red"),
            green: band("green", "B03", "green"),
            blue: band("blue", "B02", "blue"),
            info_assets: vec!["scl".into()],
            resolution_m: 10.0,
            cloud_cover_property: Some("eo:cloud_cover".into()),
            datetime_extent: Some((Some("2015-06-27T10:25:31Z".into()), None)),
            processing_level: Some("L2A".into()),
            asset_host: "sentinel-cogs.s3.us-west-2.amazonaws.com".into(),
            recipe_id: Some("earth-search-sentinel-2-l2a".into()),
            recipe_verified_on: Some("2026-10-22".into()),
            scenes_required: false,
        }
    }

    fn descriptor() -> DatasetDescriptor {
        let product = service_product_id(API, "sentinel-2-l2a");
        DatasetDescriptor {
            natural_earth: None,
            boundary: None,
            id: format!("stac.{product}"),
            provider_id: STAC_PROVIDER_ID.into(),
            provider_name: "Earth Search".into(),
            product,
            title: "Sentinel-2 L2A".into(),
            summary: "Sentinel-2 surface reflectance".into(),
            geometry: Geometry::Raster { bands: 4 },
            coverage: Coverage::Global,
            release: Release {
                id: "stac-0123456789abcdef".into(),
                date: Some("2026-10-22".into()),
                pinned: false,
                verified_on: Some("2026-10-22".into()),
                note: None,
            },
            licence: Licence {
                publication: None,
                status: LicenceStatus::Known,
                name: Some("Copernicus Sentinel data terms".into()),
                url: None,
                attribution: Some("Contains modified Copernicus Sentinel data".into()),
                checked_on: Some("2026-10-22".into()),
                restrictions: Vec::new(),
                note: None,
            },
            attribution_required: true,
            columns: Vec::new(),
            sample_rows: Vec::new(),
            elevation: None,
            detail: Some(native_detail(10.0, true)),
            source_location: API.into(),
            network: NetworkDisclosure {
                destination_host: "sentinel-cogs.s3.us-west-2.amazonaws.com".into(),
                sends: "HTTPS GET item searches with the area's bounding box".into(),
                can_reveal_area: true,
            },
            credential: CredentialNeed::None,
            feature_key: None,
            keywords: vec!["stac".into()],
            estimate_basis: "the collection's native resolution".into(),
            pinned_assets: Vec::new(),
            feature_count: None,
            xyz: None,
            parts: None,
            part_index: Vec::new(),
            service: Some(ServiceEndpoint {
                arcgis: None,
                kind: ServiceKind::Stac,
                service_url: API.into(),
                version: "1.0.0".into(),
                collection: "sentinel-2-l2a".into(),
                output_format: COG_MEDIA_TYPE.into(),
                srs_name: None,
                bbox_crs: crate::CRS84.into(),
                bbox_axis_order: ServiceAxisOrder::LonLat,
                paging: true,
                page_size: STAC_PAGE_SIZE,
                conformance: vec!["https://api.stacspec.org/v1.0.0/core".into()],
                number_matched: None,
                capabilities: ResolvedAsset {
                    location: API.into(),
                    bytes: Some(10),
                    sha256: Some("00".into()),
                    etag: None,
                    last_modified: None,
                    bbox: None,
                    pinned: None,
                    item: None,
                    published_checksum: None,
                },
                stac: Some(collection()),
                ogc_imagery: None,
            }),
            unavailable: None,
        }
    }

    fn catalog() -> Catalog {
        let base = Arc::new(Catalog::from_json(crate::BUNDLED_DESCRIPTORS).unwrap());
        Catalog::with_service_providers(
            &base,
            vec![ServiceProvider::new(ServiceKind::Stac, vec![descriptor()])],
        )
        .unwrap()
    }

    fn area(west: f64, south: f64, east: f64, north: f64) -> Area {
        Area::freeze(
            AreaKind::MapExtent,
            GeographicBounds {
                west,
                south,
                east,
                north,
            },
            "EPSG:4326",
            Bbox::new(west, south, east, north),
            1,
        )
        .unwrap()
    }

    fn request(options: Option<ServiceOptions>) -> PlanRequest {
        PlanRequest {
            area_rule: Default::default(),
            dataset_id: descriptor().id,
            area: AreaKind::MapExtent,
            clip: true,
            layer_name: None,
            credential: CredentialRef::None,
            zoom: None,
            service_options: options,
            ogc_imagery: None,
        }
    }

    fn scenes(ids: &[&str]) -> ServiceOptions {
        ServiceOptions {
            water: None,
            survey: None,
            overture: None,
            imagery: Some(ImageryRequest {
                scenes: ids.iter().map(|s| s.to_string()).collect(),
                ..ImageryRequest::default()
            }),
        }
    }

    #[test]
    fn stac_kind_product_ids_and_schema_round_trip() {
        assert_eq!(ServiceKind::Stac.provider_id(), "stac");
        assert_eq!(ServiceKind::Stac.title(), "STAC");
        assert_eq!(ServiceKind::of_provider("stac"), Some(ServiceKind::Stac));
        let d = descriptor();
        assert!(is_dataset_id(&d.id), "{}", d.id);
        assert!(d.id.starts_with("stac.sentinel-2-l2a-"), "{}", d.id);
        // The descriptor and the imagery types round-trip through JSON.
        let json = serde_json::to_value(&d).unwrap();
        assert_eq!(json["service"]["kind"], "stac");
        assert_eq!(json["service"]["stac"]["red"]["eo_name"], "B04");
        let back: DatasetDescriptor = serde_json::from_value(json).unwrap();
        assert_eq!(back, d);
        // An endpoint written before #347 has no `stac` key and parses.
        let mut old = serde_json::to_value(d.service.as_ref().unwrap()).unwrap();
        old.as_object_mut().unwrap().remove("stac");
        let parsed: ServiceEndpoint = serde_json::from_value(old).unwrap();
        assert_eq!(parsed.stac, None);
        let request = ImageryRequest {
            scenes: vec!["S2C_12TWP_20261021_0_L2A".into()],
            priority: ScenePriority::Newest,
            max_cloud: Some(10.0),
            datetime: Some("2026-07-01T00:00:00Z/..".into()),
            max_scenes: None,
            stretch: DisplayStretch::Fixed { min: 0.0, max: 0.3 },
            selection: None,
        };
        let json = serde_json::to_value(ServiceOptions {
            water: None,
            survey: None,
            overture: None,
            imagery: Some(request.clone()),
        })
        .unwrap();
        assert_eq!(json["imagery"]["priority"], "newest");
        assert_eq!(json["imagery"]["stretch"]["kind"], "fixed");
        let back: ServiceOptions = serde_json::from_value(json).unwrap();
        assert_eq!(back.imagery, Some(request));
        // Unknown option keys are refused, empty options parse.
        assert!(serde_json::from_value::<ServiceOptions>(serde_json::json!({"x": 1})).is_err());
        assert!(
            serde_json::from_value::<ServiceOptions>(serde_json::json!({}))
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            serde_json::to_value(DisplayStretch::default()).unwrap(),
            serde_json::json!({"kind": "percentile", "low": 2.0, "high": 98.0})
        );
        // The schema names the new definitions.
        let schema: serde_json::Value =
            serde_json::from_str(&crate::schema_file_contents()).unwrap();
        for def in [
            "StacCollection",
            "ServiceOptions",
            "SceneSearch",
            "SceneSearchRequest",
            "ImageryDelivered",
            "ImageryRequest",
        ] {
            assert!(schema["$defs"].get(def).is_some(), "{def}");
        }
        // Every recipe is verified and names its documentation.
        for r in IMAGERY_RECIPES {
            assert_eq!(r.verified_on.len(), 10, "{}", r.id);
            assert!(r.doc_url.starts_with("https://"), "{}", r.id);
            assert_eq!(imagery_recipe(r.api_host, r.collection), Some(r));
        }
        assert!(imagery_recipe("example.org", "sentinel-2-l2a").is_none());
    }

    #[test]
    fn plan_id_is_unchanged_without_service_options_and_changes_with_scenes() {
        let a = area(-110.8, 43.7, -110.7, 43.8);
        let id = plan_id("x.y", "r", &a, true, "L");
        assert_eq!(id, plan_id_full("x.y", "r", &a, true, "L", None, None));
        assert_eq!(
            id,
            plan_id_full(
                "x.y",
                "r",
                &a,
                true,
                "L",
                None,
                Some(&ServiceOptions::default())
            ),
            "empty options leave the id"
        );
        let one = plan_id_full("x.y", "r", &a, true, "L", None, Some(&scenes(&["a"])));
        assert_ne!(one, id);
        assert_ne!(
            one,
            plan_id_full("x.y", "r", &a, true, "L", None, Some(&scenes(&["a", "b"])))
        );
        assert_ne!(
            plan_id_full("x.y", "r", &a, true, "L", None, Some(&scenes(&["b", "a"]))),
            plan_id_full("x.y", "r", &a, true, "L", None, Some(&scenes(&["a", "b"]))),
            "scene order is part of the id"
        );
        // A plan made from the catalog records its normalized imagery and
        // its id covers it.
        let c = catalog();
        let plan = c.plan(&request(None), a.clone()).unwrap();
        assert!(plan.is_consistent());
        let imagery = plan
            .service_options
            .as_ref()
            .unwrap()
            .imagery
            .as_ref()
            .unwrap();
        assert_eq!(imagery.max_scenes, Some(1));
        assert_eq!(imagery.priority, ScenePriority::LeastCloud);
        assert_eq!(
            plan.requested_detail.as_deref(),
            Some("10 m native (recipe)")
        );
        let chosen = c
            .plan(&request(Some(scenes(&["S2C_A"]))), a.clone())
            .unwrap();
        assert!(chosen.is_consistent());
        assert_ne!(chosen.plan_id, plan.plan_id);
        let mut edited = chosen.clone();
        edited
            .service_options
            .as_mut()
            .unwrap()
            .imagery
            .as_mut()
            .unwrap()
            .scenes = vec!["S2C_B".into()];
        assert!(!edited.is_consistent(), "the scenes are part of the id");
        // Options for a dataset they do not apply to, and bad values, are
        // refused.
        let mut ne = request(Some(scenes(&["a"])));
        ne.dataset_id = "natural-earth.ne_110m_admin_0_countries".into();
        assert!(c.plan(&ne, a.clone()).is_err());
        for bad in [
            ImageryRequest {
                max_cloud: Some(120.0),
                ..ImageryRequest::default()
            },
            ImageryRequest {
                datetime: Some("last week".into()),
                ..ImageryRequest::default()
            },
            ImageryRequest {
                max_scenes: Some(9),
                ..ImageryRequest::default()
            },
            ImageryRequest {
                scenes: vec!["a".into(), "a".into()],
                ..ImageryRequest::default()
            },
            ImageryRequest {
                stretch: DisplayStretch::Percentile {
                    low: 50.0,
                    high: 10.0,
                },
                ..ImageryRequest::default()
            },
        ] {
            let r = request(Some(ServiceOptions {
                water: None,
                survey: None,
                overture: None,
                imagery: Some(bad.clone()),
            }));
            assert!(c.plan(&r, a.clone()).is_err(), "{bad:?}");
        }
        // Bundled plans are unchanged: no service options.
        let bundled = Catalog::bundled()
            .plan(
                &PlanRequest {
                    dataset_id: "overture.places".into(),
                    ..request(None)
                },
                a,
            )
            .unwrap();
        assert_eq!(bundled.service_options, None);
        assert!(
            !serde_json::to_string(&bundled)
                .unwrap()
                .contains("service_options")
        );
    }

    #[test]
    fn stac_pixel_cap_is_a_blocker() {
        let c = catalog();
        // A 0.1° Tetons box at 10 m is about 0.9 megapixels: acquirable.
        let small = c
            .plan(&request(None), area(-110.8, 43.7, -110.7, 43.8))
            .unwrap();
        assert!(small.acquirable, "{:?}", small.blockers);
        assert!(small.estimates.all_explained());
        assert!(small.estimates.disk_bytes.value.unwrap() < MAX_COMPOSITE_PIXELS * 4);
        assert_eq!(small.estimates.download_bytes.value, None);
        // A whole degree is about 90 megapixels: blocked, with the count
        // and the remedy.
        let large = c
            .plan(&request(None), area(-111.0, 43.0, -110.0, 44.0))
            .unwrap();
        assert!(!large.acquirable);
        let reason = large
            .blockers
            .iter()
            .find_map(|b| match b {
                Blocker::AreaUnsupported { reason } => Some(reason.clone()),
                _ => None,
            })
            .expect("a pixel-cap blocker");
        assert!(reason.contains("megapixels at 10 m"), "{reason}");
        assert!(reason.contains("choose a smaller area"), "{reason}");
        let pixels = composite_pixels(
            &GeographicBounds {
                west: -111.0,
                south: 43.0,
                east: -110.0,
                north: 44.0,
            },
            10.0,
        )
        .unwrap();
        assert!(pixels > 80_000_000 && pixels < 100_000_000, "{pixels}");
    }

    #[test]
    fn stac_datetime_values_are_rfc_3339() {
        for ok in [
            "2026-10-21T18:32:01Z",
            "2026-10-21T18:32:01.369Z",
            "2024-02-29t18:32:01z",
            "/2000-02-29T00:00:00Z",
            "2026-10-21T18:32:01+02:00",
            "2026-07-01T00:00:00Z/2026-09-30T23:59:59Z",
            "../2026-09-30T23:59:59Z",
            "2026-07-01T00:00:00Z/..",
            "2026-07-01T00:00:00Z/",
        ] {
            assert!(validate_datetime(ok).is_ok(), "{ok}");
        }
        for bad in [
            "2026-10-21",
            "yesterday",
            "2026-13-01T00:00:00Z",
            "2026-02-29T00:00:00Z",
            "1900-02-29T00:00:00Z",
            "2026-04-31T00:00:00Z/..",
            "../2026-02-31T00:00:00Z",
            "../..",
            "2026-09-30T00:00:00Z/2026-07-01T00:00:00Z",
            "2026-07-01T00:00:00Z/2026-08-01T00:00:00Z/2026-09-01T00:00:00Z",
            "2026-07-01T00:00:00",
        ] {
            assert!(validate_datetime(bad).is_err(), "{bad}");
        }
        assert_eq!(rfc3339_seconds("1970-01-01T00:00:00Z"), Some(0.0));
        assert_eq!(
            rfc3339_seconds("2026-10-21T18:32:01Z"),
            rfc3339_seconds("2026-10-21T20:32:01+02:00")
        );
        assert_eq!(rfc3339_seconds("2000-03-01T00:00:00Z"), Some(951_868_800.0));
        let at = Some("2026-08-01T10:00:00Z");
        assert!(datetime_matches("2026-07-01T00:00:00Z/..", at));
        assert!(datetime_matches("../2026-08-01T10:00:00Z", at));
        assert!(!datetime_matches("2026-09-01T00:00:00Z/..", at));
        assert!(datetime_matches("2026-08-01T10:00:00Z", at));
        assert!(!datetime_matches("2026-07-01T00:00:00Z/..", None));
    }

    #[test]
    fn stac_datetime_filters_use_exact_instants_and_inclusive_utc_bounds() {
        let july = "2026-07-01T00:00:00Z/2026-07-31T23:59:59.999999999Z";
        assert!(datetime_matches(july, Some("2026-06-30T20:00:00-04:00")));
        assert!(datetime_matches(
            july,
            Some("2026-08-01T01:59:59.9999999990+02:00")
        ));
        assert!(!datetime_matches(july, Some("2026-08-01T02:00:00+02:00")));
        let at = Some("2026-07-01T00:00:00.000000001Z");
        assert!(datetime_matches("2026-06-30T20:00:00.0000000010-04:00", at));
        assert!(!datetime_matches("2026-07-01T00:00:00Z", at));
        assert!(!datetime_matches("../2026-07-01T00:00:00Z", at));
        assert!(!datetime_matches("2026-02-31T00:00:00Z/..", at));
        assert!(!datetime_matches("../..", at));
        assert!(
            validate_datetime("2026-07-01T00:00:00.000000001Z/2026-06-30T20:00:00-04:00").is_err()
        );
        assert!(rfc3339_seconds("2026-02-31T00:00:00Z").is_none());
        assert!(!datetime_matches(
            "2016-12-31T23:59:60Z",
            Some("2017-01-01T00:00:00Z")
        ));
    }
}

#[cfg(test)]
mod scene_coverage_tests {
    use super::*;
    #[test]
    fn clear_mask_counts_the_site_and_rejects_interpolated_classes() {
        let read = |v: &[f32]| {
            ClearCoverage::from_scl(
                "area".into(),
                "scene".into(),
                "etag".into(),
                52,
                v,
                &[true, true, true, true, false],
            )
        };
        let c = read(&[4., 5., 0., 9., 6.]).unwrap();
        assert_eq!(
            (c.inside, c.observed, c.clear, c.clear_percent),
            (4, 3, 2, Some(50.))
        );
        assert!(
            read(&[0., f32::NAN, 1., 0., 4.])
                .unwrap()
                .clear_percent
                .is_none()
        );
        assert!(read(&[4., 4.5, 0., 0., 1.]).is_err());
        assert!(read(&[4.]).is_err());
    }
}
