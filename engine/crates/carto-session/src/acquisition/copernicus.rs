//! GLO-30 and GLO-90. Probe listed cells before reading any native blocks.
//! Only a whole-cell selection or a whole-file pin needs the entire tile.
//! The header and all used blocks share one validated, bounded COG lease.

use crate::terrain::TerrainReadControl;
use carto_catalog::{
    AcquisitionPlan, COPERNICUS_MAX_TILES, Completeness, CopernicusProduct, DatasetDescriptor,
    Stage, TileCell, copernicus_tile_base,
};
use carto_data::raster_crop::{GridFacts, crop_lonlat_geotiff, geotiff_grid_facts};
use std::path::Path;

use super::pinned_files::{Client, Fetch, Probe, file_name};
use super::runner::{StageContext, without_query};
use super::terrain::{CROP_MARGIN_PX, StagedTerrainTile, TerrainDelivered, TerrainRunner};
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

/// A full native file has its first *post* at (west, north). GDAL
/// reports the edge half a sample beyond that point. The explicit loopback
/// fixture server also supplies previously cropped, smaller test grids.
fn check_grid(
    facts: &GridFacts,
    product: CopernicusProduct,
    cell: TileCell,
    fixture: bool,
) -> Result<[f64; 2], SessionError> {
    let name = product.tile_name(cell);
    if facts.bands != 1 || facts.band_type.as_deref() != Some("Float32") || facts.epsg != Some(4326)
    {
        return Err(verify(format!(
            "{name} must contain one EPSG:4326 Float32 band"
        )));
    }
    let (Some(extent), Some([dx, dy])) = (facts.extent, facts.pixel) else {
        return Err(verify(format!("{name} has no north-up grid")));
    };
    if !facts
        .block_size
        .is_some_and(|(w, h)| w as u64 * h as u64 <= 2048 * 2048)
        || facts.scale.is_some_and(|v| v != 1.)
        || facts.offset.is_some_and(|v| v != 0.)
        || facts
            .unit
            .as_deref()
            .is_some_and(|u| !matches!(u, "metre" | "m" | "metres" | "meter" | "meters"))
        || facts.nodata == Some(0.)
    {
        return Err(verify(format!(
            "{name} has unsupported native blocks, height units, scaling or a zero nodata value"
        )));
    }
    let bounds = cell.bounds();
    if ![
        dx,
        dy,
        extent.min_x,
        extent.min_y,
        extent.max_x,
        extent.max_y,
    ]
    .iter()
    .all(|v| v.is_finite())
        || extent.min_x < bounds.west - dx
        || extent.max_x > bounds.east + dx
        || extent.min_y < bounds.south - dy
        || extent.max_y > bounds.north + dy
    {
        return Err(verify(format!("{name} is outside its 1° cell")));
    }
    let [w, h] = product.size(cell);
    let subset = fixture
        && product == CopernicusProduct::Glo30
        && matches!(facts.size, [8, 8] | [512, 512])
        && extent.max_x - extent.min_x < 1.
        && extent.max_y - extent.min_y < 1.;
    if !subset
        && (facts.size != [w, h]
            || !facts.point
            || (dx * f64::from(w) - 1.).abs() > 1e-9
            || (dy * f64::from(h) - 1.).abs() > 1e-9
            || (extent.min_x + dx / 2. - bounds.west).abs() > dx * 1e-6
            || (extent.max_y - dy / 2. - bounds.north).abs() > dy * 1e-6)
    {
        return Err(verify(format!(
            "{name} does not match the {w} × {h} native northwest point grid"
        )));
    }
    Ok([dx, dy])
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
        let cap = cx.limits().max_download_bytes;
        let mut probes: Vec<Probe> = Vec::with_capacity(cells.len());
        let mut whole_bytes = 0u64;
        let mut windows = Vec::with_capacity(cells.len());
        for (i, location) in locations.iter().enumerate() {
            let bounds = cells[i].bounds();
            let window = plan.clip
                && !plan.area.bounds.contains(&bounds)
                && !descriptor
                    .pinned_assets
                    .iter()
                    .any(|a| a.location == *location && a.sha256.is_some());
            let probe = client.probe_capped(cx, location, (!window).then_some(cap))?;
            if !window {
                whole_bytes = whole_bytes.saturating_add(probe.length.unwrap_or(0));
            }
            windows.push(window);
            probes.push(probe);
            cx.bytes(i as u64 + 1, Some(n))?;
        }
        if whole_bytes > cap {
            return Err(AcquisitionFailure::SizeCap {
                bytes: whole_bytes,
                cap,
            }
            .into());
        }
        let total = (!windows.contains(&true) && probes.iter().all(|p| p.length.is_some()))
            .then_some(whole_bytes);
        let control =
            TerrainReadControl::with_cancellation(128 * 1024 * 1024, cx.cancel_flag().clone())?;
        let fixture =
            base.starts_with("http://127.0.0.1:") || base.starts_with("http://localhost:");
        cx.enter(Stage::Download)?;
        let mut read = 0u64;
        let mut assets = Vec::with_capacity(cells.len());
        let mut tiles = Vec::with_capacity(cells.len());
        let mut wide_cells = Vec::new();
        for (i, probe) in probes.into_iter().enumerate() {
            let location = &locations[i];
            let cell = cells[i];
            let file = cx.staging().join(format!("{i:03}-{}", file_name(location)));
            let c = cell.bounds();
            let (pixel, asset) = if windows[i] {
                let a = &plan.area.bounds;
                let bounds = carto_core::Bbox::new(
                    a.west.max(c.west),
                    a.south.max(c.south),
                    a.east.min(c.east),
                    a.north.min(c.north),
                );
                cx.set_progress_offset(0, None);
                let (pixel, asset, _) = super::cog::read_window(
                    cx,
                    &client,
                    location,
                    probe,
                    &control,
                    &mut read,
                    |cog| {
                        let path = Path::new(&cog.vsi_path);
                        let facts = geotiff_grid_facts(path)
                            .map_err(|e| verify(format!("invalid tile: {e}")))?;
                        let pixel = check_grid(&facts, product, cell, fixture)?;
                        crop_lonlat_geotiff(path, bounds, CROP_MARGIN_PX, &file)
                            .map_err(|e| verify(format!("native window: {e}")))?;
                        Ok(pixel)
                    },
                )?;
                (pixel, asset)
            } else {
                if probe
                    .length
                    .is_some_and(|len| len > cap.saturating_sub(read))
                {
                    return Err(AcquisitionFailure::SizeCap {
                        bytes: read.saturating_add(probe.length.unwrap_or(0)),
                        cap,
                    }
                    .into());
                }
                cx.set_progress_offset(read, total);
                let downloaded = match client.download(cx, location, &probe, &file) {
                    Err(Fetch::Changed) => {
                        return Err(AcquisitionFailure::Changed {
                            location: without_query(location),
                        }
                        .into());
                    }
                    other => other.map_err(Fetch::into_error)?,
                };
                read = read.saturating_add(downloaded.asset.bytes.unwrap_or(0));
                if read > cap {
                    return Err(AcquisitionFailure::SizeCap { bytes: read, cap }.into());
                }
                let facts =
                    geotiff_grid_facts(&file).map_err(|e| verify(format!("invalid tile: {e}")))?;
                (
                    check_grid(&facts, product, cell, fixture)?,
                    downloaded.asset,
                )
            };
            let arc = pixel[0] / ARC_SECOND;
            let expected = 3600.0 / f64::from(product.size(TileCell { lat: 0, lon: 0 })[0]);
            if (arc - expected).abs() > 1e-3 {
                wide_cells.push((cell, arc));
            }
            tiles.push(StagedTerrainTile {
                path: file,
                cell_bounds: c,
                location: asset.location.clone(),
                cropped: windows[i],
            });
            assets.push(asset);
        }
        cx.enter(Stage::Verify)?;
        cx.bytes(0, Some(n))?;
        for (i, (tile, asset)) in tiles.iter().zip(&mut assets).enumerate() {
            if !tile.cropped {
                let sha256 = sha256_file(&tile.path)
                    .map_err(|e| verify(format!("reading the downloaded tile: {e}")))?;
                if let Some(expected) = descriptor
                    .pinned_assets
                    .iter()
                    .find(|a| a.location == asset.location)
                    .and_then(|a| a.sha256.as_deref())
                    && !expected.eq_ignore_ascii_case(&sha256)
                {
                    return Err(verify("downloaded tile does not match its pinned SHA-256"));
                }
                asset.sha256 = Some(sha256);
            }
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

#[cfg(test)]
mod tests {
    use super::*;
    use carto_core::Bbox;

    #[test]
    fn copernicus_refuses_a_half_post_shift_or_false_zero_nodata() {
        let product = CopernicusProduct::Glo30;
        let cell = TileCell { lat: 50, lon: 1 };
        let (dx, dy) = (1. / 2400., 1. / 3600.);
        let mut facts = GridFacts {
            bands: 1,
            size: [2400, 3600],
            block_size: Some((1024, 1024)),
            point: true,
            scale: None,
            offset: None,
            band_type: Some("Float32".into()),
            epsg: Some(4326),
            extent: Some(Bbox::new(
                1. - dx / 2.,
                50. + dy / 2.,
                2. - dx / 2.,
                51. + dy / 2.,
            )),
            pixel: Some([dx, dy]),
            nodata: None,
            unit: None,
        };
        assert_eq!(check_grid(&facts, product, cell, false).unwrap(), [dx, dy]);
        facts.nodata = Some(0.);
        assert!(check_grid(&facts, product, cell, false).is_err());
        facts.nodata = None;
        facts.point = false;
        assert!(check_grid(&facts, product, cell, false).is_err());
        facts.point = true;
        facts.extent = Some(Bbox::new(1., 50., 2., 51.));
        assert!(check_grid(&facts, product, cell, false).is_err());
    }
}
