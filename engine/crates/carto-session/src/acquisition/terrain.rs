//! The terrain branch of an acquisition (#353; #352 builds on it): a
//! runner that delivers verified elevation tiles into staging, the
//! `clip_write` that turns them into a prepared terrain import, and the
//! `add_layer` that commits it as one Undo step carrying its source
//! snapshot.
//!
//! The tiles become a managed local copy, never a remote link: each tile is
//! cropped to the area (plus a margin of source cells for terrain
//! processing) on whole source pixels, and passed to the existing terrain
//! import as one ordered source per tile, which composes them as a mosaic
//! (last valid sample wins). Nothing is resampled into one file, so tiles of
//! different longitudinal spacing (above 50° latitude) stay separate
//! sources. The import copies each cropped file into the document's managed
//! terrain store, so the layer works offline after save and Undo only
//! removes the layer.
//!
//! A runner that decodes and mosaics its tiles itself (#352's Terrarium
//! tiles) delivers one staged GeoTIFF with its grid
//! ([`TerrainDelivered::mosaic`]); it is imported as one managed source on a
//! processing grid of exactly its pixels.

use std::path::PathBuf;

use carto_catalog::{
    AcquisitionPlan, Completeness, DatasetDescriptor, GeographicBounds, ResolvedAsset,
    SourceSnapshot, Stage,
};
use carto_core::terrain::{TerrainAssumption, TerrainEncoding, TerrainProvenance, VerticalUnit};

use super::runner::StageContext;
use super::{AcquisitionFailure, utc_today};
use crate::terrain::{
    PreparedTerrainImport, TerrainGridRequest, TerrainImportSnapshot, TerrainSourceRequest,
};
use crate::{LayerSummary, Session, SessionError};

/// Source cells kept around the area on every side of a cropped tile: what
/// terrain processing reads beyond the edge (slopes, filters).
pub(crate) const CROP_MARGIN_PX: u32 = 2;

/// One terrain acquisition strategy (Copernicus COG tiles, #353; Terrarium
/// tiles, #352).
pub(crate) trait TerrainRunner: Send + Sync {
    /// resolve_release, list_tiles, download, verify, clip_write, add_layer.
    fn stages(&self) -> &'static [Stage];
    /// The stages up to and including `verify`, into the staging directory.
    fn run(
        &self,
        plan: &AcquisitionPlan,
        descriptor: &DatasetDescriptor,
        cx: &mut StageContext<'_>,
    ) -> Result<TerrainDelivered, SessionError>;
}

/// One verified tile in staging.
pub(crate) struct StagedTerrainTile {
    pub path: PathBuf,
    /// The range reader already wrote the native area and processing margin.
    pub cropped: bool,
    /// The source cell the tile covers (a 1° cell for Copernicus).
    pub cell_bounds: GeographicBounds,
    /// Where it was read from, without a query.
    pub location: String,
}

/// What a terrain runner delivered.
pub(crate) struct TerrainDelivered {
    /// Verified, in staging, in mosaic order.
    pub tiles: Vec<StagedTerrainTile>,
    /// One per tile, URL without query.
    pub assets: Vec<ResolvedAsset>,
    pub delivered_detail: Option<String>,
    /// Tile names the source does not have (ocean / absent zoom tiles).
    pub no_tile: Vec<String>,
    /// Why the source has no tile there, as the snapshot's transformation
    /// says it (`open ocean` for Copernicus).
    pub no_tile_why: &'static str,
    pub transformations: Vec<String>,
    /// Unknown is refused at clip_write, as for vectors. Partial is kept
    /// deliberately (CAT-05A) only when the runner names the empty cells in
    /// `no_tile`.
    pub completeness: Completeness,
    /// None for GeoTIFF (#353); Some(Terrarium) for #352.
    pub encoding: Option<TerrainEncoding>,
    /// A runner that mosaicked and cropped its tiles itself (#352's
    /// Terrarium tiles, decoded to one Float32 GeoTIFF): its one staged tile
    /// is that file, imported on a processing grid of exactly its pixels so
    /// nothing is resampled. `None` for per-tile sources (#353).
    pub mosaic: Option<TerrainMosaic>,
}

/// The grid of a staged elevation mosaic (#352).
pub(crate) struct TerrainMosaic {
    pub horizontal_crs: carto_core::Crs,
    /// The delivered pixel size, in metres of `horizontal_crs`.
    pub resolution_m: f64,
    /// `[min_x, min_y, max_x, max_y]` of the file's pixels.
    pub bounds: [f64; 4],
    /// Pixels across and down.
    pub size: [u64; 2],
    /// The lon/lat bounds of the pixels: the snapshot's delivered area.
    pub lonlat: GeographicBounds,
}

fn verify(reason: impl Into<String>) -> SessionError {
    AcquisitionFailure::Verify {
        reason: reason.into(),
    }
    .into()
}

/// A terrain preparation error as the job reports it: a cancel stays a
/// cancel; anything else is a verification failure naming the cause.
fn preparation_error(error: SessionError, cx: &StageContext<'_>) -> SessionError {
    match error {
        SessionError::Cancelled => SessionError::Cancelled,
        SessionError::Terrain(carto_terrain::TerrainReadError::Cancelled) => {
            SessionError::Cancelled
        }
        _ if cx.cancelled() => SessionError::Cancelled,
        SessionError::Acquisition(failure) => failure.into(),
        other => verify(format!("the terrain could not be prepared: {other}")),
    }
}

/// The transformation a clipped terrain acquisition records.
pub(crate) const CROPPED_TO_AREA: &str = "cropped each 1° tile to the area plus 2 source cells";

/// clip_write: crop the tiles to the plan's area (when clip is set), build the TerrainSourceRequests
/// (ManagedCopy, provenance from the descriptor), prepare them off the lock, and record the SourceSnapshot.
pub(crate) fn prepare_terrain_working_copy(
    plan: &AcquisitionPlan,
    descriptor: &DatasetDescriptor,
    mut terrain: TerrainImportSnapshot,
    delivered: TerrainDelivered,
    cx: &StageContext<'_>,
) -> Result<(PreparedTerrainImport, SourceSnapshot), SessionError> {
    let kept_partial = matches!(delivered.completeness, Completeness::Partial { .. })
        && !delivered.no_tile.is_empty();
    if delivered.completeness != Completeness::Complete && !kept_partial {
        return Err(verify("the delivered data is incomplete; nothing is added"));
    }
    if delivered.encoding.is_some() {
        // Packed RGB tiles are decoded by #352's runner before they get here.
        return Err(verify(
            "packed elevation tiles are not prepared by this build",
        ));
    }
    if delivered.tiles.is_empty() {
        return Err(verify("no elevation tile was delivered"));
    }
    if delivered.mosaic.is_some() && delivered.tiles.len() != 1 {
        return Err(verify("a mosaic is delivered as one staged file"));
    }
    // GEBCO has already selected complete native cells. A second,
    // single-band crop would discard its aligned Type Identifier band.
    let crop_tiles = plan.clip && descriptor.provider_id != "gebco";
    let crop_dir = cx.staging().join("cropped");
    std::fs::create_dir_all(&crop_dir).map_err(|error| SessionError::Write {
        path: crop_dir.clone(),
        error,
    })?;
    let metres = descriptor
        .elevation
        .as_ref()
        .is_some_and(|e| e.vertical_unit.eq_ignore_ascii_case("metres"));
    let vertical_reference = descriptor
        .elevation
        .as_ref()
        .map(|e| e.vertical_reference.clone());
    let retrieved_on = utc_today();
    let mut sources = Vec::with_capacity(delivered.tiles.len());
    let mut delivered_area: Option<GeographicBounds> = None;
    for (i, tile) in delivered.tiles.iter().enumerate() {
        if cx.cancelled() {
            return Err(SessionError::Cancelled);
        }
        let (path, extent) = if let Some(mosaic) = &delivered.mosaic {
            // Already cropped (with clip) to whole pixels by the runner.
            let l = &mosaic.lonlat;
            (
                tile.path.clone(),
                carto_core::Bbox::new(l.west, l.south, l.east, l.north),
            )
        } else if crop_tiles && !tile.cropped {
            let a = &plan.area.bounds;
            let c = &tile.cell_bounds;
            let bounds = carto_core::Bbox::new(
                a.west.max(c.west),
                a.south.max(c.south),
                a.east.min(c.east),
                a.north.min(c.north),
            );
            let out = crop_dir.join(format!("tile-{i:03}.tif"));
            let info = carto_data::raster_crop::crop_lonlat_geotiff(
                &tile.path,
                bounds,
                CROP_MARGIN_PX,
                &out,
            )
            .map_err(|e| verify(format!("cropping {}: {e}", tile.location)))?;
            (out, info.extent)
        } else {
            let facts = carto_data::raster_crop::grid_facts(&tile.path)
                .map_err(|e| verify(format!("reading {}: {e}", tile.location)))?;
            let extent = facts
                .extent
                .ok_or_else(|| verify(format!("{} has no north-up grid", tile.location)))?;
            (tile.path.clone(), extent)
        };
        let mut extent = GeographicBounds::from_bbox(extent);
        if descriptor.provider_id == carto_catalog::COPERNICUS_PROVIDER_ID {
            // RasterPixelIsPoint extends the outer pixel edges half a post
            // west and north of the first sample. Preserve the transform,
            // but keep snapshot longitude/latitude within the legal domain.
            extent.west = extent.west.max(-180.);
            extent.north = extent.north.min(90.);
        }
        delivered_area = Some(match delivered_area {
            None => extent,
            Some(u) => GeographicBounds {
                west: u.west.min(extent.west),
                south: u.south.min(extent.south),
                east: u.east.max(extent.east),
                north: u.north.max(extent.north),
            },
        });
        let path = path
            .to_str()
            .ok_or_else(|| verify("the staging path is not UTF-8"))?
            .to_owned();
        let mut source = TerrainSourceRequest::linked(path);
        if metres {
            source.vertical_unit = Some(VerticalUnit::Metres);
        }
        if descriptor.provider_id == "gebco" {
            // Bind the verified source CRS before terrain preparation
            // resolves its canonical horizontal WKT2 definition.
            source.horizontal_crs = Some(carto_core::Crs::WGS84);
        }
        if let Some(mosaic) = &delivered.mosaic {
            source.horizontal_crs = Some(mosaic.horizontal_crs.clone());
        }
        source.provenance = TerrainProvenance {
            dataset: descriptor.id.clone(),
            provider: descriptor.provider_name.clone(),
            license: descriptor.licence.name.clone().unwrap_or_default(),
            attribution: plan
                .attribution
                .clone()
                .or_else(|| descriptor.licence.attribution.clone())
                .unwrap_or_default(),
            // The terrain document keeps only https locations (a loopback
            // test server's http one is recorded on the snapshot only).
            source_url: Some(tile.location.clone()).filter(|u| u.starts_with("https://")),
            acquired_at: Some(retrieved_on.clone()),
            assumptions: vertical_reference
                .iter()
                .map(|reference| TerrainAssumption {
                    field: "vertical_reference".into(),
                    value: reference.clone(),
                    reason: format!("{} descriptor, release {}", descriptor.id, plan.release.id),
                })
                .collect(),
        };
        sources.push(source);
    }
    terrain.set_sources(sources);
    if let Some(mosaic) = &delivered.mosaic {
        terrain.set_processing(TerrainGridRequest::Explicit {
            grid: carto_core::terrain::ProcessingGrid {
                crs: mosaic.horizontal_crs.clone(),
                origin: [mosaic.bounds[0], mosaic.bounds[3]],
                resolution_m: mosaic.resolution_m,
                width: mosaic.size[0],
                height: mosaic.size[1],
            },
        });
    }
    let prepared = terrain.prepare().map_err(|e| preparation_error(e, cx))?;
    if cx.cancelled() {
        return Err(SessionError::Cancelled);
    }
    let mut transformations = Vec::new();
    // A mosaic's runner records its own crop.
    if crop_tiles && delivered.mosaic.is_none() {
        transformations.push(CROPPED_TO_AREA.to_string());
    }
    if !delivered.no_tile.is_empty() {
        transformations.push(format!(
            "no tile in release {} for {} ({}; left empty)",
            plan.release.id,
            delivered.no_tile.join(", "),
            delivered.no_tile_why
        ));
    }
    transformations.extend(delivered.transformations);
    // Without clip the tiles (or mosaic) are kept whole, so no envelope crop
    // is recorded for a shaped area either (#778).
    if plan.clip {
        transformations.extend(crate::catalog_area::raster_envelope_note(&plan.area));
    }
    let snapshot = SourceSnapshot {
        firms: None,
        class_legend: None,
        overture: None,
        lookout: None,
        survey: plan.service_options.as_ref().and_then(|o| o.survey.clone()),
        dataset_id: plan.dataset_id.clone(),
        provider_id: plan.provider_id.clone(),
        release: plan.release.clone(),
        plan_id: plan.plan_id.clone(),
        requested_area: plan.area.clone(),
        delivered_area,
        requested_detail: plan.requested_detail.clone(),
        delivered_detail: delivered.delivered_detail,
        delivered_count: None,
        completeness: delivered.completeness,
        resolved_assets: delivered.assets,
        transformations,
        feature_key: descriptor.feature_key.clone(),
        licence: plan.licence.clone(),
        attribution: plan.attribution.clone(),
        retrieved_on,
        credential: plan.credential.clone(),
        imagery: None,
        ogc_imagery: None,
    };
    Ok((prepared, snapshot))
}

/// add_layer: one Undo step labelled `Add “<layer_name>”`, with Layer.source = LayerSource::Catalog{snapshot}.
pub(crate) fn commit_terrain_acquisition(
    session: &mut Session,
    prepared: PreparedTerrainImport,
    snapshot: &SourceSnapshot,
    layer_name: &str,
    publication: Option<&carto_core::command::CommitControl>,
) -> Result<LayerSummary, SessionError> {
    let snapshot = serde_json::to_value(snapshot)?;
    session.commit_terrain_import_as(
        prepared,
        layer_name,
        &format!("Add “{layer_name}”"),
        Some(carto_core::LayerSource::Catalog { snapshot }),
        publication,
    )
}

/// The processing CRS of a terrain acquisition over `bounds`: the WGS 84
/// UTM zone of the area's centre (EPSG:326zz north, 327zz south), or WGS 84
/// polar stereographic (EPSG:3995, EPSG:3031) beyond UTM's ±84°. The tiles
/// are WGS 84 lon/lat, so this is a projection with no datum shift and one
/// coordinate operation. A national CRS on another datum (DHDN Gauss-Krüger
/// around 10° E 50° N, the first local suggestion there) needs a datum
/// transformation with several candidates, which terrain preparation
/// refuses. `None` for invalid bounds (refused, never a silent fallback).
pub(crate) fn processing_crs_for(bounds: &GeographicBounds) -> Option<String> {
    let lon = (bounds.west + bounds.east) / 2.0;
    let lat = (bounds.south + bounds.north) / 2.0;
    if !(lon.is_finite() && lat.is_finite()) || !(-180.0..=180.0).contains(&lon) {
        return None;
    }
    if lat > 84.0 {
        return Some("EPSG:3995".into());
    }
    if lat < -80.0 {
        return Some("EPSG:3031".into());
    }
    let zone = (((lon + 180.0) / 6.0).floor() as u32).min(59) + 1;
    let hemisphere = if lat >= 0.0 { 326 } else { 327 };
    Some(format!("EPSG:{hemisphere}{zone:02}"))
}

#[cfg(test)]
mod processing_crs_tests {
    use super::*;

    fn crs(w: f64, s: f64, e: f64, n: f64) -> Option<String> {
        processing_crs_for(&GeographicBounds {
            west: w,
            south: s,
            east: e,
            north: n,
        })
    }

    /// One WGS 84 projection per area, never a CRS on another datum.
    #[test]
    fn terrain_processing_crs_is_wgs84_utm_or_polar() {
        // Germany: UTM 32N, not DHDN / 3-degree Gauss-Krüger (EPSG:5677).
        assert_eq!(
            crs(10.02, 50.02, 10.06, 50.06).as_deref(),
            Some("EPSG:32632")
        );
        // Zermatt: UTM 32N, not CH1903+ / LV95.
        assert_eq!(crs(7.52, 46.10, 7.62, 46.22).as_deref(), Some("EPSG:32632"));
        assert_eq!(
            crs(-122.5, 37.5, -122.0, 38.0).as_deref(),
            Some("EPSG:32610")
        );
        assert_eq!(
            crs(-70.0, -33.5, -69.5, -33.0).as_deref(),
            Some("EPSG:32719")
        );
        assert_eq!(crs(179.5, 10.0, 180.0, 10.5).as_deref(), Some("EPSG:32660"));
        assert_eq!(
            crs(-180.0, 10.0, -179.5, 10.5).as_deref(),
            Some("EPSG:32601")
        );
        assert_eq!(crs(10.0, 84.5, 11.0, 85.0).as_deref(), Some("EPSG:3995"));
        assert_eq!(crs(10.0, -82.0, 11.0, -81.0).as_deref(), Some("EPSG:3031"));
        assert_eq!(crs(f64::NAN, 0.0, 1.0, 1.0), None);
    }
}
