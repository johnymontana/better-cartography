//! USGS 3D Elevation Program (3DEP) through The National Map (#354).
//!
//! The descriptors (`usgs.3dep-1as`, `usgs.3dep-13as`, `usgs.3dep-1m`, `usgs.3dep-s1m` and
//! the pinned benchmark `usgs.3dep-1as-tetons`) ship with the app like every
//! other; search, describe and plan stay offline. Which files acquiring
//! reads is not known until the user searches The National Map for the area
//! (`catalog.elevation_products.query`, carto-session's `tnm` module): that
//! approved search can include the 1 m metadata checks and S1M byte probe.
//! Its [`TnmSelection`] pins the survey, S1M generation or newest publication per 1° cell by
//! sourceId and URL; [`UsgsProvider::with_selection`] makes it the
//! descriptor's release and pinned files, so the plan id, the job and the
//! snapshot name exactly those files.
//!
//! The supported subset is the [`THREE_DEP_PRODUCTS`] table: 1 and 1/3
//! arc-second GeoTIFFs, 1 m project COGs and S1M COG windows. Every
//! product's native resolution, CRS, vertical unit,
//! vertical reference and nodata are recorded here and checked against the
//! delivered files; nothing returned by the search is taken as equivalent to
//! another product. 1/9 arc-second, 2 arc-second (Alaska) and IFSAR products
//! are not supported. Refreshing a pinned map is not this module's: a newer
//! publication is added as a new layer and replaces an older DEM through
//! `terrain.source.set` (#318) with its own snapshot.

use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::CatalogError;
use crate::area::{Area, GeographicBounds};
use crate::catalog::Catalog;
use crate::descriptor::{Coverage, DatasetDescriptor, Release};
use crate::plan::{Blocker, DOWNLOAD_CHUNK_BYTES, Estimate, Estimates, Stage};
use crate::provider::{NO_AREA, Provider};
use crate::snapshot::ResolvedAsset;

/// The provider id, the first segment of every USGS dataset id.
pub const USGS_PROVIDER_ID: &str = "usgs";

/// The National Map's products endpoint (TNM Access API v1), verified on
/// 2026-10-22: `GET ?datasets=<name>&bbox=<minX>,<minY>,<maxX>,<maxY>
/// &prodFormats=GeoTIFF&max=<n>&offset=<n>`, unauthenticated.
pub const TNM_PRODUCTS_URL: &str = "https://tnmaccess.nationalmap.gov/api/v1/products";

/// Where 3DEP files are downloaded from.
pub const TNM_DOWNLOAD_BASE: &str = "https://prd-tnm.s3.amazonaws.com";

/// The most files one add reads.
pub const USGS_MAX_TILES: u64 = 16;

/// The download limit a plan's known sizes are compared with: the
/// acquisition job's (256 MiB), which it enforces again from its HEADs.
pub const USGS_DOWNLOAD_CAP: u64 = 256 * 1024 * 1024;

/// The selection rule a usgs snapshot records, before its count.
pub const NEWEST_PER_CELL: &str = "selected the newest publication per 1° cell";

/// The benchmark's dataset id: the pinned 1 arc-second n44w111 file the
/// Tetons fixture pack uses.
pub const USGS_TETONS_BENCHMARK: &str = "usgs.3dep-1as-tetons";

/// What the products unsupported in this build are, as a search lists them.
pub const UNSUPPORTED_PRODUCTS: &str = "1/9 arc-second, 2 arc-second (Alaska) and IFSAR products";

/// One 3DEP product this build reads, with what its files are.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct ThreeDepProduct {
    /// The descriptor's product (`3dep-1as`).
    pub product: &'static str,
    /// The National Map's dataset name.
    pub tnm_dataset: &'static str,
    /// The download path segment after `StagedProducts/Elevation/`.
    pub url_segment: &'static str,
    pub native_resolution: &'static str,
    pub native_resolution_m: f64,
    /// The cell size in degrees of a geographic product; `None` for 1 m.
    pub pixel_deg: Option<f64>,
    pub horizontal_crs: &'static str,
    pub vertical_unit: &'static str,
    pub vertical_reference: &'static str,
    pub nodata: f64,
    /// Whether this build has a runner for validated selections.
    pub addable: bool,
}

/// The 3DEP products this build knows, verified against The National Map
/// on 2026-10-22.
pub const THREE_DEP_PRODUCTS: &[ThreeDepProduct] = &[
    ThreeDepProduct {
        product: "3dep-1as",
        tnm_dataset: "National Elevation Dataset (NED) 1 arc-second",
        url_segment: "1",
        native_resolution: "1 arc-second",
        native_resolution_m: 30.0,
        pixel_deg: Some(1.0 / 3600.0),
        horizontal_crs: "EPSG:4269",
        vertical_unit: "metres",
        vertical_reference: "NAVD88 (CONUS; varies elsewhere)",
        nodata: -999_999.0,
        addable: true,
    },
    ThreeDepProduct {
        product: "3dep-13as",
        tnm_dataset: "National Elevation Dataset (NED) 1/3 arc-second",
        url_segment: "13",
        native_resolution: "1/3 arc-second",
        native_resolution_m: 10.0,
        pixel_deg: Some(1.0 / 10800.0),
        horizontal_crs: "EPSG:4269",
        vertical_unit: "metres",
        vertical_reference: "NAVD88 (CONUS; varies elsewhere)",
        nodata: -999_999.0,
        addable: true,
    },
    ThreeDepProduct {
        product: "3dep-s1m",
        tnm_dataset: "Seamless 1-m DEM (S1M)",
        url_segment: "S1M",
        native_resolution: "1 m postings",
        native_resolution_m: 1.0,
        pixel_deg: None,
        horizontal_crs: crate::S1M_CRS,
        vertical_unit: "metres",
        vertical_reference: crate::S1M_DATUM,
        nodata: -999_999.0,
        addable: true,
    },
    ThreeDepProduct {
        product: "3dep-1m",
        tnm_dataset: "Digital Elevation Model (DEM) 1 meter",
        url_segment: "1m",
        native_resolution: "1 m",
        native_resolution_m: 1.0,
        pixel_deg: None,
        horizontal_crs: "NAD83 / UTM zone per project (EPSG:269zz)",
        vertical_unit: "metres",
        vertical_reference: "NAVD88 (CONUS; varies elsewhere)",
        nodata: -999_999.0,
        addable: true,
    },
];

/// The product of a descriptor's `product` (`3dep-1as`, or a pinned variant
/// of it such as `3dep-1as-tetons`).
pub fn three_dep_product(product: &str) -> Option<&'static ThreeDepProduct> {
    THREE_DEP_PRODUCTS.iter().find(|p| {
        product == p.product
            || product
                .strip_prefix(p.product)
                .is_some_and(|rest| rest.starts_with('-'))
    })
}

/// The NAD83 UTM zone of `bounds`' centre (`EPSG:269zz`), the processing CRS
/// of a 3DEP terrain acquisition: the files are NAD83 lon/lat, so this is a
/// projection with no datum shift. Only zones 1–23 north have an EPSG
/// NAD83 UTM code; `None` elsewhere (refused, never a WGS 84 fallback).
pub fn nad83_utm_crs_for(bounds: &GeographicBounds) -> Option<String> {
    let lon = (bounds.west + bounds.east) / 2.0;
    let lat = (bounds.south + bounds.north) / 2.0;
    if !(lon.is_finite() && lat.is_finite())
        || !(-180.0..=180.0).contains(&lon)
        || !(0.0..=84.0).contains(&lat)
    {
        return None;
    }
    let zone = (((lon + 180.0) / 6.0).floor() as u32).min(59) + 1;
    (1..=23)
        .contains(&zone)
        .then(|| format!("EPSG:269{zone:02}"))
}

/// One product The National Map listed for the area.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ElevationCandidate {
    /// TNM `sourceId`.
    pub source_id: String,
    pub title: String,
    /// `publicationDate`, as listed.
    pub publication_date: Option<String>,
    /// `lastUpdated`, as listed (changes on metadata edits).
    pub last_updated: Option<String>,
    /// `downloadURL`, without a query.
    pub download_url: String,
    /// `sizeInBytes`.
    pub size_bytes: Option<u64>,
    /// `boundingBox`, lon/lat.
    pub bounds: GeographicBounds,
    pub format: String,
    pub metadata_url: Option<String>,
    /// The 1° cell (`n44w111`) or the 1 m tile (`12 x49y482`).
    pub cell: Option<String>,
    pub horizontal_crs: String,
    pub native_resolution: String,
    /// The project tile when its path, grid and metadata agree.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub survey: Option<crate::SurveyTile>,
    /// The publication or explicit project choice an add reads.
    pub selected: bool,
    /// The sourceId of the newer publication that replaces it.
    pub superseded_by: Option<String>,
}

/// A listed product the search does not offer, with why.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ExcludedProduct {
    pub source_id: Option<String>,
    pub title: String,
    pub reason: String,
}

/// Something the user decides before the selection can be added.
/// Codes: `metadata_missing` (blocking; accepting it pins a release with no
/// date), `vertical_reference_outside_conus` (blocking; accepting it records
/// the vertical reference as unknown), `mixed_projects` (blocking; not
/// acceptable in this build), `size_unknown` (a warning) and `coverage_gap`
/// (a warning naming the 1° cells of the area no listed file covers; an add
/// leaves them empty and its snapshot is partial).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SelectionConflict {
    pub code: String,
    pub blocking: bool,
    pub accepted: bool,
    pub reason: String,
}

/// The conflict codes a caller may accept.
pub const ACCEPTABLE_CONFLICTS: &[&str] = &["metadata_missing", "vertical_reference_outside_conus"];

/// The files a search selected for one dataset, pinned.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TnmSelection {
    pub dataset_id: String,
    /// The area searched, lon/lat.
    pub area: GeographicBounds,
    /// `YYYY-MM-DD`.
    pub searched_on: String,
    /// `tnm-<12 hex>` over the selected sourceIds and URLs
    /// ([`tnm_release_id`]); dated by the newest publication.
    pub release: Release,
    /// The selected files: location, `sizeInBytes`, bbox and item.
    pub assets: Vec<ResolvedAsset>,
    /// The conflict codes the user accepted.
    pub accepted: Vec<String>,
}

/// What a search of The National Map found for one dataset and area.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ElevationProductSearch {
    pub dataset_id: String,
    pub tnm_dataset: String,
    /// The area, frozen in EPSG:4326 lon/lat; TNM's `bbox` is its
    /// minX,minY,maxX,maxY.
    pub area: Area,
    /// The first page's URL.
    pub request_url: String,
    /// Each page read, with its local SHA-256.
    pub pages: Vec<ResolvedAsset>,
    /// TNM's `total`.
    pub total: u64,
    pub candidates: Vec<ElevationCandidate>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub surveys: Vec<crate::SurveyChoice>,
    /// Compact per-tile source evidence. Selection assets retain the exact masks.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub seamless_evidence: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub coarser_alternative: Option<String>,
    pub excluded: Vec<ExcludedProduct>,
    pub conflicts: Vec<SelectionConflict>,
    /// Present only when every blocking conflict is accepted and a file is
    /// selected.
    pub selection: Option<TnmSelection>,
    /// Whether the selection is the session catalog's now.
    pub stored: bool,
}

/// `tnm-` and the first 12 hex digits of the SHA-256 of the sorted
/// `sourceId@downloadURL` lines of `assets`.
pub fn tnm_release_id(assets: &[ResolvedAsset]) -> String {
    let mut lines: Vec<String> = assets
        .iter()
        .map(|a| {
            let mut line = format!(
                "{}@{}",
                a.item.as_ref().map_or("", |i| i.id.as_str()),
                a.location
            );
            if let Some(tile) = a.item.as_ref().and_then(|i| i.survey.as_ref()) {
                // Bind the reviewed XML evidence and length too. Older,
                // arc-second release ids must stay byte-for-byte stable.
                line.push_str(&format!("@{}@{}", tile.metadata_sha256, tile.object_bytes));
            }
            if let Some(tile) = a.item.as_ref().and_then(|i| i.seamless.as_ref()) {
                line.push_str(&format!(
                    "@{}@{}@{}@{}@{}",
                    tile.tile_version,
                    tile.spec,
                    tile.verified_bytes,
                    a.etag.as_deref().unwrap_or_default(),
                    tile.footprint_sha256.as_deref().unwrap_or("unknown")
                ));
            }
            line
        })
        .collect();
    lines.sort();
    let digest = Sha256::digest(lines.join("\n").as_bytes());
    let hex: String = digest.iter().take(6).map(|b| format!("{b:02x}")).collect();
    format!("tnm-{hex}")
}

/// The note a selection's release carries: the selection rule with its
/// count, which the snapshot records as a transformation.
pub fn selection_note(older: usize, searched_on: &str) -> String {
    format!(
        "{NEWEST_PER_CELL} ({older} older versions listed, not used); The National Map search \
         on {searched_on}"
    )
}

/// The selection rule of `release`, as a snapshot's transformation: the
/// note's first clause when it is one.
pub fn selection_rule(release: &Release) -> Option<String> {
    let note = release.note.as_deref()?;
    note.starts_with(NEWEST_PER_CELL)
        .then(|| note.split("; ").next().unwrap_or(note).to_string())
}

/// The name of the 1° cell whose south-west corner is (`lon`, `lat`), as
/// 3DEP's arc-second paths name it, by its north-west corner (`n41w100` is
/// 40–41° N, 100–99° W).
pub fn three_dep_cell_name(lon: i32, lat: i32) -> String {
    let north = lat + 1;
    format!(
        "{}{:02}{}{:03}",
        if north >= 0 { 'n' } else { 's' },
        north.unsigned_abs(),
        if lon >= 0 { 'e' } else { 'w' },
        lon.unsigned_abs()
    )
}

/// The 1° cells of `area` that no rectangle of `files` covers, by name
/// ([`three_dep_cell_name`]), west to east within south to north. A cell is
/// covered when one file's bounding box contains the part of the area in
/// it. The National Map lists nothing where 3DEP has no data (open sea,
/// beyond the Canadian and Mexican borders), so an add leaves these empty
/// and its snapshot is partial.
pub fn uncovered_cells(area: &GeographicBounds, files: &[GeographicBounds]) -> Vec<String> {
    if !area.is_valid() {
        return Vec::new();
    }
    // A bound on a whole degree belongs to the cell it opens, not the one
    // it closes.
    let first = |v: f64| v.floor() as i32;
    let last = |v: f64| (v.ceil() as i32 - 1).max(v.floor() as i32);
    let mut missing = Vec::new();
    for lat in first(area.south)..=last(area.north) {
        for lon in first(area.west)..=last(area.east) {
            let part = GeographicBounds {
                west: area.west.max(f64::from(lon)),
                south: area.south.max(f64::from(lat)),
                east: area.east.min(f64::from(lon + 1)),
                north: area.north.min(f64::from(lat + 1)),
            };
            if part.west >= part.east || part.south >= part.north {
                continue;
            }
            if !files.iter().any(|f| f.contains(&part)) {
                missing.push(three_dep_cell_name(lon, lat));
            }
        }
    }
    missing
}

/// What a selection's release note, its `coverage_gap` conflict and a
/// snapshot's `missing` say of the cells [`uncovered_cells`] found.
pub fn uncovered_text(cells: &[String]) -> String {
    format!(
        "no 3DEP file listed for 1° cell{} {} (The National Map lists none; left empty)",
        if cells.len() == 1 { "" } else { "s" },
        cells.join(", ")
    )
}

/// The 3DEP datasets, with any selections made by searching.
#[derive(Debug, Clone)]
pub struct UsgsProvider {
    /// As bundled (or rebased), before any selection.
    base: Vec<DatasetDescriptor>,
    /// With each selection's release and files.
    descriptors: Vec<DatasetDescriptor>,
    selections: BTreeMap<String, TnmSelection>,
}

impl UsgsProvider {
    pub fn new(mut descriptors: Vec<DatasetDescriptor>) -> Self {
        descriptors.sort_by(|a, b| a.id.cmp(&b.id));
        UsgsProvider {
            base: descriptors.clone(),
            descriptors,
            selections: BTreeMap::new(),
        }
    }

    /// The selection stored for `dataset_id`.
    pub fn selection(&self, dataset_id: &str) -> Option<&TnmSelection> {
        self.selections.get(dataset_id)
    }

    /// Clear the session's previous project when a search requires a fresh
    /// choice. Other products keep their pinned releases.
    pub fn without_selection(&self, dataset: &str) -> UsgsProvider {
        let mut next = self.clone();
        next.selections.remove(dataset);
        for (slot, base) in next.descriptors.iter_mut().zip(&self.base) {
            if slot.id == dataset {
                *slot = base.clone();
            }
        }
        next
    }

    /// This provider with `s` as its dataset's release and files (a newer
    /// selection replaces an older one). Refused for an unknown or pinned
    /// dataset, a product this build does not add, no files, a release id
    /// that is not the files', or a file outside the declared host's paths.
    pub fn with_selection(&self, s: TnmSelection) -> Result<UsgsProvider, CatalogError> {
        let refuse = |m: String| Err(CatalogError::InvalidRequest(m));
        let Some(base) = self.base.iter().find(|d| d.id == s.dataset_id) else {
            return Err(CatalogError::UnknownDataset(s.dataset_id.clone()));
        };
        if !base.pinned_assets.is_empty() {
            return refuse(format!("{} is pinned; it takes no search", base.id));
        }
        let Some(product) = three_dep_product(&base.product) else {
            return refuse(format!("{} is not a 3DEP product", base.id));
        };
        if !product.addable {
            return refuse(format!(
                "{} tiles are listed for comparison only in this build",
                product.native_resolution
            ));
        }
        if s.assets.is_empty() {
            return refuse("the selection has no file".into());
        }
        if s.release.id != tnm_release_id(&s.assets) || !s.release.pinned {
            return refuse("the selection's release is not its files'".into());
        }
        if s.assets
            .iter()
            .any(|a| a.item.is_none() || a.bbox.is_none())
        {
            return refuse("every selected file needs its item and bbox".into());
        }
        if let Some(a) = s
            .assets
            .iter()
            .find(|a| !a.location.starts_with(&base.source_location))
        {
            return refuse(format!(
                "{} is not a {} file of {}",
                a.location, product.native_resolution, base.source_location
            ));
        }
        let mut next = self.clone();
        let mut d = base.clone();
        d.release = s.release.clone();
        if base.id == crate::PROJECT_1M {
            let tile = crate::selected_project(&base.source_location, &s.assets)
                .map_err(|reason| CatalogError::InvalidRequest(reason.into()))?;
            d.title = format!(
                "3DEP 1 m • {} • UTM {}N",
                tile.footprint.project_id, tile.footprint.utm_zone
            );
        }
        if base.id == crate::SEAMLESS_1M {
            crate::selected_s1m(&base.source_location, &s.assets)
                .map_err(|reason| CatalogError::InvalidRequest(reason.into()))?;
        }
        d.pinned_assets = s.assets.clone();
        if s.accepted
            .iter()
            .any(|c| c == "vertical_reference_outside_conus")
            && let Some(e) = d.elevation.as_mut()
        {
            e.vertical_reference = "unknown (outside CONUS)".into();
        }
        for slot in next.descriptors.iter_mut().filter(|x| x.id == d.id) {
            *slot = d.clone();
        }
        next.selections.insert(s.dataset_id.clone(), s);
        Ok(next)
    }

    fn known_sizes(d: &DatasetDescriptor) -> Option<u64> {
        d.pinned_assets.iter().map(|a| a.bytes).sum()
    }
}

impl Provider for UsgsProvider {
    fn id(&self) -> &str {
        USGS_PROVIDER_ID
    }

    fn descriptors(&self) -> &[DatasetDescriptor] {
        &self.descriptors
    }

    fn as_usgs(&self) -> Option<&UsgsProvider> {
        Some(self)
    }

    fn stages(&self, _descriptor: &DatasetDescriptor) -> Vec<Stage> {
        use Stage::*;
        vec![
            ResolveRelease,
            ListTiles,
            Download,
            Verify,
            ClipWrite,
            AddLayer,
        ]
    }

    fn estimate(&self, descriptor: &DatasetDescriptor, area: Option<&Area>) -> Estimates {
        let Some(area) = area else {
            return Estimates::unknown(NO_AREA);
        };
        let files = &descriptor.pinned_assets;
        let raster = "a raster has cells, not features; see tiles for the file count";
        let disk = "the managed copy holds each file cropped to the area; its size is measured \
                    during the job";
        if files.is_empty() {
            let first = if descriptor.id == crate::SEAMLESS_1M {
                "Show source footprints to check limited coverage and verify actual object sizes."
            } else if descriptor.id == crate::PROJECT_1M {
                "Find surveys for this area and choose one project and UTM zone. Object sizes and actual COG transfer sizes differ."
            } else {
                "search The National Map for this area first (Find Products); sizes come from its sizeInBytes"
            };
            return Estimates {
                area_km2: None,
                features: Estimate::unknown(raster),
                download_bytes: Estimate::unknown(first),
                disk_bytes: Estimate::unknown(disk),
                requests: Estimate::unknown(first),
                tiles: Some(Estimate::unknown(first)),
            };
        }
        let n = files.len() as u64;
        if descriptor.id == crate::SEAMLESS_1M {
            return Estimates {
                area_km2: None,
                features: Estimate::unknown(raster),
                download_bytes: Estimate::unknown(
                    "Only validated ranges of the reviewed objects, capped at 256 MiB. Object lengths are not transfer costs.",
                ),
                disk_bytes: Estimate::unknown(
                    "One native Float32 window, at most 16 MiB before compression.",
                ),
                requests: Estimate::unknown(
                    "A fresh validator check per tile and conditional byte ranges.",
                ),
                tiles: Some(Estimate::known_with(n, crate::S1M_RULE)),
            };
        }
        if descriptor.id == crate::PROJECT_1M {
            return Estimates {
                area_km2: None,
                features: Estimate::unknown(raster),
                download_bytes: Estimate::unknown(
                    "Native COG ranges only, capped at 256 MiB. Listed sizes are whole objects.",
                ),
                disk_bytes: Estimate::unknown(
                    "A native Float32 window with a 6 m halo, at most 64 MiB before compression",
                ),
                requests: Estimate::unknown(
                    "One HEAD per tile, then validated byte ranges for the window",
                ),
                tiles: Some(Estimate::known_with(n, crate::PROJECT_PRIORITY)),
            };
        }
        let bytes = Self::known_sizes(descriptor);
        let what = if self.selections.contains_key(&descriptor.id) {
            "The National Map's sizeInBytes for the selected files"
        } else {
            "the pinned file's measured size"
        };
        Estimates {
            area_km2: None,
            features: Estimate::unknown(raster),
            download_bytes: match bytes {
                Some(b) => Estimate::known_with(b, format!("{what}; whole files are read")),
                None => Estimate::unknown(
                    "The National Map listed no size for a selected file; list_tiles measures it",
                ),
            },
            disk_bytes: Estimate::unknown(disk),
            requests: match bytes {
                Some(_) => Estimate::known_with(
                    n + files
                        .iter()
                        .map(|a| a.bytes.unwrap_or(0).div_ceil(DOWNLOAD_CHUNK_BYTES))
                        .sum::<u64>(),
                    "at most: one HEAD per file, then one byte-range GET per 256 KiB",
                ),
                None => Estimate::unknown(
                    "one HEAD per file, then one byte-range GET per 256 KiB of a size not listed",
                ),
            },
            tiles: Some(Estimate::known_with(n, {
                let boxes: Vec<GeographicBounds> = files.iter().filter_map(|a| a.bbox).collect();
                let gap = uncovered_cells(&area.bounds, &boxes);
                let mut reason = "files, the newest publication of each 1° cell".to_string();
                if !gap.is_empty() {
                    reason.push_str(&format!("; {}", uncovered_text(&gap)));
                }
                reason
            })),
        }
    }

    fn extra_blockers(&self, descriptor: &DatasetDescriptor, area: &Area) -> Vec<Blocker> {
        let blocked = |reason: String| vec![Blocker::AreaUnsupported { reason }];
        let product = three_dep_product(&descriptor.product);
        if product.is_some_and(|p| !p.addable) {
            return blocked("This product has no acquisition runner in this build.".into());
        }
        let files = &descriptor.pinned_assets;
        if descriptor.id == crate::SEAMLESS_1M {
            if self
                .selections
                .get(&descriptor.id)
                .is_none_or(|s| s.area != area.bounds)
            {
                return blocked(format!(
                    "Show source footprints for this area first. {}",
                    crate::S1M_ALTERNATIVES
                ));
            }
            return match crate::selected_s1m(&descriptor.source_location, files) {
                Ok(()) => Vec::new(),
                Err(reason) => blocked(reason.into()),
            };
        }
        if files.is_empty() && descriptor.id == crate::PROJECT_1M {
            return blocked("Find surveys for this area and choose a project and UTM zone, or search usgs.3dep-13as separately.".into());
        }
        if files.is_empty() {
            return blocked(
                "search The National Map for this area first (catalog.elevation_products.query)"
                    .into(),
            );
        }
        match self.selections.get(&descriptor.id) {
            Some(s) if !s.area.contains(&area.bounds) => {
                return blocked(format!(
                    "the area changed since the search on {}; search again",
                    s.searched_on
                ));
            }
            Some(_) => {}
            None => {
                // An area outside the coverage is blocked by the shared plan.
                if let Coverage::Bounds(coverage) = &descriptor.coverage
                    && coverage.intersects(&area.bounds)
                    && !coverage.contains(&area.bounds)
                {
                    return blocked(
                        "the area reaches beyond the pinned file; choose an area inside it".into(),
                    );
                }
            }
        }
        let n = files.len() as u64;
        if n > USGS_MAX_TILES {
            return blocked(format!(
                "the selection has {n} files; this build adds at most {USGS_MAX_TILES}; choose a \
                 smaller area"
            ));
        }
        if descriptor.id == crate::PROJECT_1M {
            return match crate::selected_project(&descriptor.source_location, files) {
                Ok(_)
                    if self
                        .selections
                        .get(&descriptor.id)
                        .is_some_and(|s| s.area == area.bounds) =>
                {
                    Vec::new()
                }
                Ok(_) => {
                    blocked("Find surveys for this exact area and choose a project again".into())
                }
                Err(reason) => blocked(reason.into()),
            };
        }
        if let Some(bytes) = Self::known_sizes(descriptor)
            && bytes > USGS_DOWNLOAD_CAP
        {
            let remedy = if product.is_some_and(|p| p.product == "3dep-1as") {
                "choose a smaller area"
            } else {
                "choose 1 arc-second (usgs.3dep-1as) or a smaller area; windowed reads are not \
                 in this build"
            };
            return blocked(format!(
                "the selected files total {bytes} bytes, above the 256 MiB download limit; \
                 {remedy}"
            ));
        }
        Vec::new()
    }
}

/// The bundled 3DEP datasets with their files read from `base_url`
/// (`http://127.0.0.1:PORT`) instead of prd-tnm.s3.amazonaws.com: the
/// pinned benchmark's file keeps its path, sizes and digests. Tests and the
/// CLI's hidden `--tnm-base-url` only.
pub fn usgs_rebased(base_url: &str) -> Result<UsgsProvider, CatalogError> {
    let base = base_url.trim_end_matches('/');
    let invalid = || {
        CatalogError::InvalidRequest(format!(
            "the USGS base URL {base_url:?} is not an http(s) URL without a query"
        ))
    };
    let (scheme, rest) = base.split_once("://").ok_or_else(invalid)?;
    let host = rest.split('/').next().unwrap_or_default();
    if !matches!(scheme, "http" | "https") || host.is_empty() || base.contains(['?', '#']) {
        return Err(invalid());
    }
    let descriptors: Vec<DatasetDescriptor> = Catalog::bundled()
        .descriptors()
        .filter(|d| d.provider_id == USGS_PROVIDER_ID)
        .cloned()
        .map(|mut d| {
            d.source_location = d.source_location.replacen(TNM_DOWNLOAD_BASE, base, 1);
            d.network.destination_host = host.to_string();
            for a in &mut d.pinned_assets {
                a.location = a.location.replacen(TNM_DOWNLOAD_BASE, base, 1);
            }
            d
        })
        .collect();
    Ok(UsgsProvider::new(descriptors))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn three_dep_products_and_nad83_zones() {
        assert_eq!(three_dep_product("3dep-1as").unwrap().url_segment, "1");
        assert_eq!(
            three_dep_product("3dep-1as-tetons").unwrap().product,
            "3dep-1as"
        );
        assert_eq!(three_dep_product("3dep-13as").unwrap().url_segment, "13");
        assert!(three_dep_product("3dep-1m").unwrap().addable);
        assert!(three_dep_product("3dep-19as").is_none());
        let b = |w: f64, s: f64, e: f64, n: f64| GeographicBounds {
            west: w,
            south: s,
            east: e,
            north: n,
        };
        // The Tetons: zone 12, as the fixture pack's working CRS.
        assert_eq!(
            nad83_utm_crs_for(&b(-111.0, 43.45, -110.5, 43.95)).as_deref(),
            Some("EPSG:26912")
        );
        assert_eq!(
            nad83_utm_crs_for(&b(-100.0, 40.0, -99.9, 40.1)).as_deref(),
            Some("EPSG:26914")
        );
        // Europe and the south have no NAD83 UTM code.
        assert_eq!(nad83_utm_crs_for(&b(7.5, 46.0, 7.6, 46.1)), None);
        assert_eq!(nad83_utm_crs_for(&b(-70.0, -33.5, -69.5, -33.0)), None);
    }

    #[test]
    fn uncovered_cells_name_the_empty_degrees() {
        let b = |w: f64, s: f64, e: f64, n: f64| GeographicBounds {
            west: w,
            south: s,
            east: e,
            north: n,
        };
        assert_eq!(three_dep_cell_name(-100, 40), "n41w100");
        assert_eq!(three_dep_cell_name(7, -34), "s33e007");
        let margin = 6.0 / 3600.0;
        let n41w100 = b(
            -100.0 - margin,
            40.0 - margin,
            -99.0 + margin,
            41.0 + margin,
        );
        // Inside one listed cell: nothing missing.
        assert!(uncovered_cells(&b(-99.9, 40.2, -99.5, 40.8), &[n41w100]).is_empty());
        // Into n41w101 beyond the listed overlap: that cell is missing.
        assert_eq!(
            uncovered_cells(&b(-100.5, 40.2, -99.5, 40.8), &[n41w100]),
            ["n41w101"]
        );
        // Within the 6-cell overlap it is covered.
        assert!(uncovered_cells(&b(-100.001, 40.2, -99.5, 40.8), &[n41w100]).is_empty());
        // A bound on a whole degree opens no further cell.
        assert!(uncovered_cells(&b(-100.0, 40.0, -99.0, 41.0), &[n41w100]).is_empty());
        assert_eq!(
            uncovered_cells(&b(-100.5, 40.5, -99.5, 41.5), &[n41w100]),
            ["n41w101", "n42w101", "n42w100"]
        );
        assert_eq!(
            uncovered_text(&["n41w101".into()]),
            "no 3DEP file listed for 1° cell n41w101 (The National Map lists none; left empty)"
        );
    }
}
