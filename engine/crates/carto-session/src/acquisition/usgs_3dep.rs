//! USGS 3DEP (#354): `resolve_release → list_tiles → download → verify`,
//! then the shared terrain `clip_write` and `add_layer`
//! ([`super::terrain`]), as Copernicus GLO-30 runs.
//!
//! - `resolve_release`: no request. The plan's release must be the
//!   descriptor's (the pinned benchmark's, or the selection a search of The
//!   National Map stored), with between one and [`USGS_MAX_TILES`] files.
//!   The National Map is not asked again: its `lastUpdated` changes on
//!   metadata-only edits, so content identity is the HEAD's size and ETag
//!   and `If-Match` while downloading.
//! - `list_tiles`: one HEAD per file. A length other than the listed
//!   `sizeInBytes` (or the pinned size) is [`AcquisitionFailure::Changed`];
//!   a sum above the download cap is [`AcquisitionFailure::SizeCap`],
//!   before any body is read.
//! - `download`: each whole file in 256 KiB ranges with `If-Match`,
//!   restarted once when it changes.
//! - `verify`: each file's SHA-256 (compared when pinned), then GDAL must
//!   read one Float32 band in the product's CRS (EPSG:4269), with the
//!   product's pixel size, nodata -999999 and a declared unit (if any) of
//!   metres, whose extent lies within its listed bounding box ±1 pixel.
//!   Nothing is reinterpreted: a mismatch fails.
//! - The 1° cells of the area that no listed file covers (The National Map
//!   lists none there: sea, beyond the Canadian or Mexican border) are
//!   left empty and named: `no_tile`, a transformation, and
//!   `Completeness::Partial { missing }` on the snapshot.

use carto_catalog::{
    AcquisitionPlan, Completeness, DatasetDescriptor, GeographicBounds, ResolvedAsset, Stage,
    USGS_MAX_TILES, selection_rule, three_dep_product, uncovered_cells, uncovered_text,
};

use super::pinned_files::{Client, Fetch, Probe, file_name};
use super::runner::{StageContext, without_query};
use super::terrain::{StagedTerrainTile, TerrainDelivered, TerrainRunner};
use super::{AcquisitionFailure, sha256_file};
use crate::SessionError;

pub(crate) struct ThreeDepRunner;

fn verify(reason: impl Into<String>) -> SessionError {
    AcquisitionFailure::Verify {
        reason: reason.into(),
    }
    .into()
}

/// What a 3DEP add delivers: native cells, kept.
pub(crate) fn delivered_detail(native: &str, metres: f64) -> String {
    format!("{native} source cells (≈{metres} m); native cells kept, not resampled")
}

/// The name a file is reported by: its listed title, else its file name.
fn name_of(asset: &ResolvedAsset) -> String {
    asset
        .item
        .as_ref()
        .and_then(|i| i.title.clone())
        .unwrap_or_else(|| file_name(&asset.location))
}

impl TerrainRunner for ThreeDepRunner {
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
        let product = three_dep_product(&descriptor.product)
            .filter(|p| p.addable)
            .ok_or_else(|| verify(format!("{} is not added in this build", descriptor.id)))?;
        if plan.release.id != descriptor.release.id {
            return Err(verify(format!(
                "the plan is for release {}, the catalog has {}; search again and plan again",
                plan.release.id, descriptor.release.id
            )));
        }
        let listed = &descriptor.pinned_assets;
        if listed.is_empty() {
            return Err(verify(
                "no file is selected; search The National Map for this area first",
            ));
        }
        if listed.len() as u64 > USGS_MAX_TILES {
            return Err(verify(format!(
                "the selection has {} files; this build adds at most {USGS_MAX_TILES}",
                listed.len()
            )));
        }
        if carto_catalog::is_usgs_window(&descriptor.id) {
            return super::usgs_project::run(plan, descriptor, cx);
        }
        let n = listed.len() as u64;

        cx.enter(Stage::ListTiles)?;
        cx.bytes(0, Some(n))?;
        let mut probes: Vec<Probe> = Vec::with_capacity(listed.len());
        for (i, asset) in listed.iter().enumerate() {
            let probe = client.probe(cx, &asset.location)?;
            if let (Some(want), Some(got)) = (asset.bytes, probe.length)
                && want != got
            {
                return Err(AcquisitionFailure::Changed {
                    location: without_query(&asset.location),
                }
                .into());
            }
            probes.push(probe);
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
        let mut assets = Vec::with_capacity(listed.len());
        let mut files = Vec::with_capacity(listed.len());
        for (i, asset) in listed.iter().enumerate() {
            let location = &asset.location;
            let file = cx.staging().join(format!("{i:03}-{}", file_name(location)));
            cx.set_progress_offset(done_before, total);
            let downloaded = match client.download(cx, location, &probes[i], &file) {
                Err(Fetch::Changed) => {
                    // The file changed under us: start it again, once.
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
            let mut delivered = downloaded.asset;
            delivered.bbox = asset.bbox;
            delivered.item = asset.item.clone();
            assets.push(delivered);
            files.push(file);
        }

        cx.enter(Stage::Verify)?;
        cx.bytes(0, Some(n))?;
        let epsg = product
            .horizontal_crs
            .strip_prefix("EPSG:")
            .and_then(|c| c.parse::<u32>().ok());
        let mut tiles = Vec::with_capacity(listed.len());
        for (i, ((listed, file), asset)) in listed.iter().zip(&files).zip(&mut assets).enumerate() {
            let name = name_of(listed);
            let sha256 = sha256_file(file)
                .map_err(|e| verify(format!("reading the downloaded file {name}: {e}")))?;
            if let Some(expected) = listed.sha256.as_deref()
                && !expected.eq_ignore_ascii_case(&sha256)
            {
                return Err(verify(format!(
                    "{name} is not the pinned file: its SHA-256 is {sha256}, the release's is \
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
            if facts.epsg != epsg || epsg.is_none() {
                return Err(verify(format!(
                    "{name} is in {}, not {}, the {} product's CRS; nothing is reinterpreted",
                    facts
                        .epsg
                        .map_or_else(|| "an unknown CRS".to_string(), |c| format!("EPSG:{c}")),
                    product.horizontal_crs,
                    product.native_resolution
                )));
            }
            let (Some(extent), Some(pixel), Some(want)) =
                (facts.extent, facts.pixel, product.pixel_deg)
            else {
                return Err(verify(format!("{name} has no north-up grid")));
            };
            let off = |got: f64| (got - want).abs() > want * 1e-3;
            if off(pixel[0]) || off(pixel[1]) {
                return Err(verify(format!(
                    "{name}'s pixel is {:.3e}° × {:.3e}°, not {}'s {want:.3e}°",
                    pixel[0], pixel[1], product.native_resolution
                )));
            }
            if facts.nodata != Some(product.nodata) {
                return Err(verify(format!(
                    "{name}'s nodata is {}, not {}",
                    facts
                        .nodata
                        .map_or_else(|| "undeclared".to_string(), |v| v.to_string()),
                    product.nodata
                )));
            }
            if let Some(unit) = facts.unit.as_deref()
                && !matches!(
                    unit.to_ascii_lowercase().as_str(),
                    "m" | "metre" | "metres" | "meter" | "meters"
                )
            {
                return Err(verify(format!(
                    "{name}'s heights are declared in {unit}, not {}",
                    product.vertical_unit
                )));
            }
            let Some(cell) = listed.bbox else {
                return Err(verify(format!("{name} has no listed bounding box")));
            };
            let (tx, ty) = (pixel[0], pixel[1]);
            let inside = extent.min_x >= cell.west - tx
                && extent.max_x <= cell.east + tx
                && extent.min_y >= cell.south - ty
                && extent.max_y <= cell.north + ty;
            if !inside {
                return Err(verify(format!(
                    "{name} covers {:.4},{:.4} to {:.4},{:.4}, outside its listed bounding box",
                    extent.min_x, extent.min_y, extent.max_x, extent.max_y
                )));
            }
            tiles.push(StagedTerrainTile {
                cropped: false,
                path: file.clone(),
                cell_bounds: cell,
                location: asset.location.clone(),
            });
            cx.bytes(i as u64 + 1, Some(n))?;
        }
        let transformations = selection_rule(&descriptor.release).into_iter().collect();
        // The 1° cells of the area no listed file covers: The National Map
        // has no 3DEP file there (sea, beyond the borders). Kept, named and
        // partial, as Copernicus keeps its ocean cells named.
        let boxes: Vec<GeographicBounds> = listed.iter().filter_map(|a| a.bbox).collect();
        let gap = uncovered_cells(&plan.area.bounds, &boxes);
        let completeness = if gap.is_empty() {
            Completeness::Complete
        } else {
            Completeness::Partial {
                missing: uncovered_text(&gap),
            }
        };
        Ok(TerrainDelivered {
            tiles,
            assets,
            delivered_detail: Some(delivered_detail(
                product.native_resolution,
                product.native_resolution_m,
            )),
            no_tile: gap,
            no_tile_why: "The National Map lists no 3DEP file there",
            transformations,
            completeness,
            encoding: None,
            mosaic: None,
        })
    }
}
