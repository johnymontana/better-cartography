//! Copernicus DEM GLO-30/GLO-90 (#353, #1155): `resolve_release → list_tiles → download
//! → verify`, then the shared terrain `clip_write` and `add_layer`
//! ([`super::terrain`]).
//!
//! - `resolve_release`: no request. The plan's release must be the one the
//!   bundled tile index lists, and the area's tiles are read from it (the
//!   same index the plan was made from).
//! - `list_tiles`: one HEAD per listed tile, progress in tiles. The sizes
//!   are summed and a sum above the download cap fails
//!   [`AcquisitionFailure::SizeCap`] before any body is read. A listed tile
//!   that answers 404 fails the job: it is never taken for ocean.
//! - `download`: each tile in 256 KiB ranges (the pinned-files client, with
//!   `If-Match`), progress in bytes over all tiles.
//! - `verify`: each tile's SHA-256 (compared when the descriptor pins one;
//!   none does today), and GDAL must read it as one Float32 band in
//!   EPSG:4326 whose extent lies within its 1° cell (±1 pixel).

use carto_catalog::{
    AcquisitionPlan, COPERNICUS_MAX_TILES, Completeness, CopernicusProduct, DatasetDescriptor,
    Stage, TileCell, copernicus_tile_base,
};

use super::pinned_files::{Client, Fetch, Probe, file_name};
use super::runner::{StageContext, without_query};
use super::terrain::{StagedTerrainTile, TerrainDelivered, TerrainRunner};
use super::{AcquisitionFailure, sha256_file};
use crate::SessionError;

/// One arc-second, the native GLO-30 cell in latitude.
const ARC_SECOND: f64 = 1.0 / 3600.0;

pub(crate) fn delivered_detail(product: CopernicusProduct) -> &'static str {
    match product {
        CopernicusProduct::Glo30 => {
            "1 arc-second source cells (≈30 m); native cells kept, not resampled"
        }
        CopernicusProduct::Glo90 => {
            "3 arc-second source cells (≈90 m); native cells kept, not resampled"
        }
    }
}

pub(crate) struct CopernicusRunner;

fn verify(reason: impl Into<String>) -> SessionError {
    AcquisitionFailure::Verify {
        reason: reason.into(),
    }
    .into()
}

impl TerrainRunner for CopernicusRunner {
    fn stages(&self) -> &'static [Stage] {
        &[
            Stage::ResolveRelease,
            Stage::ListTiles,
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
    ) -> Result<TerrainDelivered, SessionError> {
        let client = Client {
            credential: &plan.credential,
        };

        cx.enter(Stage::ResolveRelease)?;
        let product = CopernicusProduct::from_id(&descriptor.id)
            .ok_or_else(|| verify("unknown Copernicus product"))?;
        let expected = product.release();
        if plan.release.id != expected {
            return Err(verify(format!(
                "the bundled tile index lists release {expected}; the plan is \
                 for release {}; plan again",
                plan.release.id
            )));
        }
        let index = cx
            .tile_index()
            .ok_or_else(|| verify("this catalog has no matching tile index"))?;
        let (cells, no_tile) = index.tiles_for(&plan.area.bounds);
        if cells.is_empty() {
            return Err(verify("no listed tile covers this area"));
        }
        if cells.len() as u64 > COPERNICUS_MAX_TILES {
            return Err(verify(format!(
                "the area touches {} tiles; this build adds at most {COPERNICUS_MAX_TILES}",
                cells.len()
            )));
        }
        let base = copernicus_tile_base(descriptor);
        let locations: Vec<String> = cells
            .iter()
            .map(|&cell| product.tile_url(&base, cell))
            .collect();
        let n = cells.len() as u64;

        cx.enter(Stage::ListTiles)?;
        cx.bytes(0, Some(n))?;
        let mut probes: Vec<Probe> = Vec::with_capacity(cells.len());
        for (i, location) in locations.iter().enumerate() {
            probes.push(client.probe(cx, location)?);
            cx.bytes(i as u64 + 1, Some(n))?;
        }
        let cap = cx.limits().max_download_bytes;
        let sizes: Option<Vec<u64>> = probes.iter().map(|p| p.length).collect();
        let total = sizes.as_ref().map(|s| s.iter().sum::<u64>());
        if let Some(bytes) = total
            && bytes > cap
        {
            return Err(AcquisitionFailure::SizeCap { bytes, cap }.into());
        }

        cx.enter(Stage::Download)?;
        let mut done_before: u64 = 0;
        let mut assets = Vec::with_capacity(cells.len());
        let mut files = Vec::with_capacity(cells.len());
        for (i, location) in locations.iter().enumerate() {
            let file = cx.staging().join(format!("{i:03}-{}", file_name(location)));
            cx.set_progress_offset(done_before, total);
            let downloaded = match client.download(cx, location, &probes[i], &file) {
                Err(Fetch::Changed) => {
                    // The tile changed under us: start it again, once.
                    probes[i] = client.probe(cx, location)?;
                    cx.set_progress_offset(done_before, total);
                    match client.download(cx, location, &probes[i], &file) {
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
            done_before += downloaded.asset.bytes.unwrap_or(0);
            if done_before > cap {
                return Err(AcquisitionFailure::SizeCap {
                    bytes: done_before,
                    cap,
                }
                .into());
            }
            assets.push(downloaded.asset);
            files.push(file);
        }

        cx.enter(Stage::Verify)?;
        cx.bytes(0, Some(n))?;
        let mut tiles = Vec::with_capacity(cells.len());
        let mut wide_cells: Vec<(TileCell, f64)> = Vec::new();
        for (i, ((cell, file), asset)) in cells.iter().zip(&files).zip(&mut assets).enumerate() {
            let name = product.tile_name(*cell);
            let sha256 = sha256_file(file)
                .map_err(|e| verify(format!("reading the downloaded tile {name}: {e}")))?;
            if let Some(expected) = descriptor
                .pinned_assets
                .iter()
                .find(|a| a.location == asset.location)
                .and_then(|a| a.sha256.as_deref())
                && !expected.eq_ignore_ascii_case(&sha256)
            {
                return Err(verify(format!(
                    "{name} is not the pinned tile: its SHA-256 is {sha256}, the release's is \
                     {expected}"
                )));
            }
            asset.sha256 = Some(sha256);
            let facts = carto_data::raster_crop::grid_facts(file)
                .map_err(|e| verify(format!("{name} is not a readable GeoTIFF: {e}")))?;
            if facts.bands != 1 || facts.band_type.as_deref() != Some("Float32") {
                return Err(verify(format!(
                    "{name} is not one Float32 band ({} bands of {})",
                    facts.bands,
                    facts.band_type.as_deref().unwrap_or("no type")
                )));
            }
            if facts.epsg != Some(4326) {
                return Err(verify(format!("{name} is not in EPSG:4326")));
            }
            let (Some(extent), Some(pixel)) = (facts.extent, facts.pixel) else {
                return Err(verify(format!("{name} has no north-up grid")));
            };
            let c = cell.bounds();
            let (tx, ty) = (pixel[0], pixel[1]);
            let inside = extent.min_x >= c.west - tx
                && extent.max_x <= c.east + tx
                && extent.min_y >= c.south - ty
                && extent.max_y <= c.north + ty;
            if !inside {
                return Err(verify(format!(
                    "{name} covers {:.4},{:.4} to {:.4},{:.4}, outside its 1° cell",
                    extent.min_x, extent.min_y, extent.max_x, extent.max_y
                )));
            }
            if (tx - ty).abs() > ARC_SECOND * 1e-3 {
                wide_cells.push((*cell, tx / ARC_SECOND));
            }
            tiles.push(StagedTerrainTile {
                path: file.clone(),
                cell_bounds: c,
                location: asset.location.clone(),
            });
            cx.bytes(i as u64 + 1, Some(n))?;
        }
        let mut delivered_detail = delivered_detail(product).to_owned();
        if !wide_cells.is_empty() {
            let spacing = wide_cells
                .iter()
                .map(|(cell, arc)| format!("{} {arc:.1}″", cell.short_name()))
                .collect::<Vec<_>>()
                .join(", ");
            delivered_detail.push_str(&format!(
                "; above 50° latitude the longitudinal spacing is wider: {spacing}"
            ));
        }
        Ok(TerrainDelivered {
            tiles,
            assets,
            delivered_detail: Some(delivered_detail),
            no_tile: no_tile.iter().map(|&c| product.tile_name(c)).collect(),
            no_tile_why: "open ocean or unpublished",
            transformations: Vec::new(),
            completeness: if no_tile.is_empty() {
                Completeness::Complete
            } else {
                Completeness::Partial {
                    missing: format!(
                        "{} degree cells absent from the product index",
                        no_tile.len()
                    ),
                }
            },
            encoding: None,
            mosaic: None,
        })
    }
}
