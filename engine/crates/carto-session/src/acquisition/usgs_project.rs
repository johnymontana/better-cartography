//! A reviewed USGS survey becomes one managed native DEM. The output is a
//! whole-pixel native window, never a reprojected or interpolated surface.

use carto_catalog::{
    AcquisitionPlan, Completeness, DatasetDescriptor, GeographicBounds, PROJECT_HALO,
    PROJECT_PRIORITY, PROJECT_TILE_SIDE, Stage, selected_project,
};
use carto_core::Bbox;

use super::pinned_files::Client;
use super::runner::StageContext;
use super::terrain::{StagedTerrainTile, TerrainDelivered, TerrainMosaic};
use super::transfer::failure;
use super::{AcquisitionFailure, cog};
use crate::SessionError;
use crate::terrain::TerrainReadControl;
use crate::tnm::project::Window;

const NODATA: f32 = -999_999.0;

fn verify(reason: impl Into<String>) -> SessionError {
    AcquisitionFailure::Verify {
        reason: reason.into(),
    }
    .into()
}

pub(super) fn run(
    plan: &AcquisitionPlan,
    descriptor: &DatasetDescriptor,
    cx: &mut StageContext<'_>,
) -> Result<TerrainDelivered, SessionError> {
    cx.enter(Stage::ListTiles)?;
    let files = &descriptor.pinned_assets;
    let survey = selected_project(&descriptor.source_location, files).map_err(verify)?;
    let crs = survey.footprint.crs();
    let epsg = 26900 + u32::from(survey.footprint.utm_zone);
    let core = Window::for_area(&plan.area.bounds, &crs).map_err(verify)?;
    let target = core.with_halo();
    let width = (target.east - target.west) as usize;
    let height = (target.north - target.south) as usize;
    let mut data = vec![f32::NAN; width * height];
    let mut assets = Vec::new();
    let mut read_bytes = 0;
    let client = Client {
        credential: &plan.credential,
    };
    let control = TerrainReadControl::with_cancellation(
        cx.limits()
            .max_download_bytes
            .clamp(1, 2 * 1024 * 1024 * 1024),
        cx.cancel_flag().clone(),
    )?;
    cx.enter(Stage::Download)?;
    for file in files {
        let tile = file
            .item
            .as_ref()
            .and_then(|i| i.survey.as_ref())
            .ok_or_else(|| verify("missing survey tile"))?;
        let [west, north] = tile.footprint.origin();
        let east = west + PROJECT_TILE_SIDE;
        let south = north - PROJECT_TILE_SIDE;
        let x0 = target.west.max(west - PROJECT_HALO);
        let y0 = target.north.min(north + PROJECT_HALO);
        let x1 = target.east.min(east + PROJECT_HALO);
        let y1 = target.south.max(south - PROJECT_HALO);
        if x0 >= x1 || y0 <= y1 {
            // A geographic envelope can meet a corner outside the UTM grid.
            continue;
        }
        let [left, top] = [west - PROJECT_HALO, north + PROJECT_HALO];
        let offset = [(x0 - left) as usize, (top - y0) as usize];
        let size = [(x1 - x0) as usize, (y0 - y1) as usize];
        let probe = client.probe_capped(cx, &file.location, None)?;
        if probe.length != file.bytes {
            return Err(AcquisitionFailure::Changed {
                location: file.location.clone(),
            }
            .into());
        }
        let (pixels, mut asset, _) = cog::read_window(
            cx,
            &client,
            &file.location,
            probe,
            &control,
            &mut read_bytes,
            |cog| {
                let path = std::path::Path::new(&cog.vsi_path);
                carto_data::raster_crop::read_project_window(path, epsg, [left, top], offset, size)
                    .map_err(|e| verify(format!("{}: {e}", tile.footprint.title())))
            },
        )?;
        asset.bbox = file.bbox;
        asset.item = file.item.clone();
        assets.push(asset);
        for (row, src) in pixels.chunks_exact(size[0]).enumerate() {
            if cx.cancelled() {
                return Err(SessionError::Cancelled);
            }
            let y = y0 - row as i32;
            let start = (target.north - y) as usize * width + (x0 - target.west) as usize;
            for (col, &v) in src.iter().enumerate() {
                let x = x0 + col as i32;
                let interior = west <= x && x < east && south < y && y <= north;
                let dst = &mut data[start + col];
                // Always take the nominal owner, even if its value is NoData.
                // For exterior halo-only ties the pinned URL order is stable.
                if interior || dst.is_nan() {
                    *dst = v;
                }
            }
        }
    }
    cx.enter(Stage::Verify)?;
    let halo = PROJECT_HALO as usize;
    let mut valid = 0;
    let mut missing = 0;
    for (row, line) in data.chunks_exact_mut(width).enumerate() {
        for (col, v) in line.iter_mut().enumerate() {
            if v.is_nan() {
                *v = NODATA;
            }
            if (halo..height - halo).contains(&row) && (halo..width - halo).contains(&col) {
                if *v == NODATA {
                    missing += 1;
                } else {
                    valid += 1;
                }
            }
        }
    }
    let project = &survey.footprint.project_id;
    if valid == 0 {
        return Err(verify(format!(
            "{project} has no usable cells inside this window. Choose another survey or search usgs.3dep-13as separately."
        )));
    }
    let native = Bbox::new(
        target.west.into(),
        target.south.into(),
        target.east.into(),
        target.north.into(),
    );
    let lonlat = GeographicBounds::from_bbox(
        super::project_envelope(native, &crs, "EPSG:4326")
            .ok_or_else(|| verify("cannot map the native survey bounds"))?,
    );
    let path = cx.staging().join("survey.tif");
    carto_data::raster::write_metric_dem(
        &path,
        [width, height],
        [native.min_x, 1.0, 0.0, native.max_y, 0.0, -1.0],
        &carto_data::crs_wkt(&crs)?,
        data,
        NODATA,
    )?;
    if let Some(cache) = cx.checkpoint {
        let bytes = path.metadata().map_err(failure)?.len();
        cache.borrow_mut().staged(bytes).map_err(failure)?;
    }
    let detail = format!(
        "{project} • {crs} • 1 m native grid {width} × {height}, NW ({}, {}) • NAVD88 metres • {valid} valid and {missing} NoData (−999999) cells inside the window, plus 6 m halo",
        target.west, target.north
    );
    let (completeness, no_tile) = if missing == 0 {
        (Completeness::Complete, Vec::new())
    } else {
        let unit = if missing == 1 { "cell" } else { "cells" };
        (
            Completeness::Partial {
                missing: format!("{missing} NoData {unit} in {project}"),
            },
            vec![format!("{missing} source NoData {unit}")],
        )
    };
    Ok(TerrainDelivered {
        tiles: vec![StagedTerrainTile {
            path,
            cropped: true,
            cell_bounds: lonlat,
            location: assets[0].location.clone(),
        }],
        assets,
        delivered_detail: Some(detail),
        no_tile,
        no_tile_why: "the chosen project reports NoData",
        transformations: vec![
            format!(
                "USGS 3DEP {project}. Native 1 m COG windows snapped to the metre grid (maximum origin drift 1 mm). No resampling."
            ),
            PROJECT_PRIORITY.into(),
        ],
        completeness,
        encoding: None,
        mosaic: Some(TerrainMosaic {
            horizontal_crs: carto_core::Crs::Epsg { code: epsg },
            resolution_m: 1.0,
            bounds: [native.min_x, native.min_y, native.max_x, native.max_y],
            size: [width as u64, height as u64],
            lonlat,
        }),
    })
}
