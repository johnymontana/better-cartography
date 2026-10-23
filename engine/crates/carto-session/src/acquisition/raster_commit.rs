//! Service imagery → a managed raster layer (#347; #348 calls it
//! unchanged): the seam a runner that writes an 8-bit RGB(A) GeoTIFF of
//! the area plugs into.
//!
//! - [`RasterRunner::run`] runs the stages up to and including
//!   `clip_write`, writing its GeoTIFF into the job's staging directory.
//! - [`prepare_raster_working_copy`], off the lock: the file is checked (a
//!   georeferenced 3- or 4-band Byte GeoTIFF, at most
//!   [`MAX_RASTER_ASSET_BYTES`]), hashed and installed into a private
//!   [`TerrainAssetStore`] as `assets/rasters/<sha256>.tif`, and the
//!   [`SourceSnapshot`] is recorded. A non-complete delivery is refused.
//! - [`commit_raster_acquisition`], under the lock: one Undo step
//!   "Add “<name>”" adding the layer (`RasterSource::File` with the managed
//!   file, `LayerSource::Catalog` with the snapshot) and, as an import does
//!   for a first layer, the view on its extent, with the managed file
//!   adopted into the document's store in the same transaction. Undo
//!   removes the layer; the store keeps the file until no step needs it.
//!
//! The composite is a package file, so the layer works offline after save
//! and renders before it from the store (`carto_data::xyz::managed_raster_path`).

use std::path::{Path, PathBuf};

use carto_catalog::{
    AcquisitionPlan, Completeness, DatasetDescriptor, GeographicBounds, ImageryDelivered,
    ResolvedAsset, SourceSnapshot, Stage,
};
use carto_core::command::{AddLayer, SetView};
use carto_core::terrain::ManagedTerrainFile;
use carto_core::{Bbox, Layer, LayerSource, RasterSource, RasterStyle, View};

use super::runner::StageContext;
use super::{AcquisitionFailure, utc_today};
use crate::terrain::TerrainReadControl;
use crate::{LayerSummary, Session, SessionError, TerrainAssetStore};

/// The largest composite a layer keeps (96 MiB): under the package reader's
/// 128 MiB budget, so a saved document always reopens.
pub(crate) const MAX_RASTER_ASSET_BYTES: u64 = 96 * 1024 * 1024;

/// One service-imagery acquisition strategy (STAC composites, #347; WMS and
/// WMTS map images, #348).
pub(crate) trait RasterRunner: Send + Sync {
    /// The stages, `add_layer` included (run for it).
    fn stages(&self) -> &'static [Stage];
    /// Every stage up to and including `clip_write` (the runner enters
    /// `clip_write` itself and writes into [`StageContext::staging`]).
    fn run(
        &self,
        plan: &AcquisitionPlan,
        descriptor: &DatasetDescriptor,
        cx: &mut StageContext<'_>,
    ) -> Result<RasterDelivered, SessionError>;
}

/// What a raster runner delivered.
pub(crate) struct RasterDelivered {
    /// A staged 8-bit RGB(A) GeoTIFF with its CRS and geotransform.
    pub geotiff: PathBuf,
    /// 3 or 4.
    pub bands: u32,
    pub assets: Vec<ResolvedAsset>,
    pub delivered_detail: Option<String>,
    pub delivered_area: GeographicBounds,
    pub transformations: Vec<String>,
    /// Anything but `Complete` is refused.
    pub completeness: Completeness,
    pub style: RasterStyle,
    pub imagery: Option<ImageryDelivered>,
}

/// A verified composite installed in a private store, not yet published.
pub(crate) struct PreparedRasterAcquisition {
    file: ManagedTerrainFile,
    store: TerrainAssetStore,
    style: RasterStyle,
    /// The layer's extent in lon/lat, for the first layer's view.
    lonlat: GeographicBounds,
}

fn verify(reason: impl Into<String>) -> SessionError {
    AcquisitionFailure::Verify {
        reason: reason.into(),
    }
    .into()
}

/// Check, hash and install `delivered`'s GeoTIFF (`clip_write`'s end) and
/// record the snapshot; see the module documentation.
pub(crate) fn prepare_raster_working_copy(
    plan: &AcquisitionPlan,
    descriptor: &DatasetDescriptor,
    delivered: RasterDelivered,
    cx: &StageContext<'_>,
) -> Result<(PreparedRasterAcquisition, SourceSnapshot), SessionError> {
    if delivered.completeness != Completeness::Complete {
        return Err(verify(
            "the delivered imagery is incomplete; nothing is added",
        ));
    }
    if !matches!(delivered.bands, 3 | 4) {
        return Err(verify(format!(
            "an imagery layer has 3 or 4 bands, not {}",
            delivered.bands
        )));
    }
    let path = delivered.geotiff.as_path();
    let bytes = std::fs::metadata(path)
        .map_err(|error| SessionError::Write {
            path: path.to_path_buf(),
            error,
        })?
        .len();
    if bytes > MAX_RASTER_ASSET_BYTES {
        return Err(AcquisitionFailure::SizeCap {
            bytes,
            cap: MAX_RASTER_ASSET_BYTES,
        }
        .into());
    }
    check_geotiff(path, delivered.bands)?;
    if cx.cancelled() {
        return Err(SessionError::Cancelled);
    }
    let sha256 =
        super::sha256_file(path).map_err(|e| verify(format!("reading the composite: {e}")))?;
    let file = ManagedTerrainFile {
        path: format!("assets/rasters/{sha256}.tif"),
        sha256,
        bytes,
    };
    let control = TerrainReadControl::with_cancellation(
        MAX_RASTER_ASSET_BYTES.max(1024 * 1024),
        cx.cancel_flag().clone(),
    )?;
    let store = TerrainAssetStore::new();
    store
        .import_file(path, Some(&file), &control)
        .map_err(|e| match e {
            SessionError::Terrain(carto_terrain::TerrainReadError::Cancelled) => {
                SessionError::Cancelled
            }
            other => other,
        })?;
    let snapshot = SourceSnapshot {
        dataset_id: plan.dataset_id.clone(),
        provider_id: plan.provider_id.clone(),
        release: plan.release.clone(),
        plan_id: plan.plan_id.clone(),
        requested_area: plan.area.clone(),
        delivered_area: Some(delivered.delivered_area),
        requested_detail: plan.requested_detail.clone(),
        delivered_detail: delivered.delivered_detail,
        delivered_count: None,
        completeness: delivered.completeness,
        resolved_assets: delivered.assets,
        transformations: delivered.transformations,
        feature_key: descriptor.feature_key.clone(),
        licence: plan.licence.clone(),
        attribution: plan.attribution.clone(),
        retrieved_on: utc_today(),
        credential: plan.credential.clone(),
        imagery: delivered.imagery,
    };
    Ok((
        PreparedRasterAcquisition {
            file,
            store,
            style: delivered.style,
            lonlat: delivered.delivered_area,
        },
        snapshot,
    ))
}

/// The composite GDAL reads back: `bands` Byte bands, georeferenced.
fn check_geotiff(path: &Path, bands: u32) -> Result<(), SessionError> {
    let info = carto_data::raster_info(path)
        .map_err(|e| verify(format!("the composite is not a readable GeoTIFF: {e}")))?;
    if info.bands != bands || info.band_type.as_deref() != Some("Byte") {
        return Err(verify(format!(
            "the composite has {} bands of {}, not {bands} Byte bands",
            info.bands,
            info.band_type.as_deref().unwrap_or("no type")
        )));
    }
    if info.geo_transform.is_none() || info.crs_wkt.as_deref().is_none_or(str::is_empty) {
        return Err(verify("the composite has no CRS or geotransform"));
    }
    Ok(())
}

/// `add_layer`: one Undo step "Add “<layer_name>”"; see the module
/// documentation.
pub(crate) fn commit_raster_acquisition(
    session: &mut Session,
    prepared: PreparedRasterAcquisition,
    snapshot: &SourceSnapshot,
    layer_name: &str,
) -> Result<LayerSummary, SessionError> {
    let PreparedRasterAcquisition {
        file,
        store,
        style,
        lonlat,
    } = prepared;
    // Rendering goes through the project database, as for imported rasters.
    session.ensure_raster_database()?;
    let mut layer = Layer::raster(
        layer_name,
        RasterSource::File {
            path: PathBuf::from(&file.path),
            managed: Some(file.clone()),
        },
        style,
    );
    layer.source = Some(LayerSource::Catalog {
        snapshot: serde_json::to_value(snapshot)?,
    });
    let id = layer.id;
    let view = if session.project.layers.is_empty() {
        carto_data::layer_window(
            Bbox::new(lonlat.west, lonlat.south, lonlat.east, lonlat.north),
            &session.project.crs.to_auth_string(),
            carto_catalog::AREA_CRS,
        )
        .filter(Bbox::is_valid)
        .map(|ext| ext.padded(0.05))
        .filter(Bbox::is_valid)
        .map(|extent| View {
            extent,
            ..session.project.view.clone()
        })
    } else {
        None
    };
    let mut assets = Some(
        session
            .terrain_assets
            .prepare_adoption(&store, std::slice::from_ref(&file))?,
    );
    let current_assets = &mut session.terrain_assets;
    let result = session.history.transaction_for_with_publication(
        &mut session.project,
        format!("Add “{layer_name}”"),
        None,
        |h, p| {
            h.execute(p, Box::new(AddLayer { layer, index: None }))?;
            if let Some(view) = view {
                h.execute(p, Box::new(SetView::new(view)))?;
            }
            Ok::<_, SessionError>(())
        },
        || {
            assets
                .take()
                .map(|assets| std::mem::replace(current_assets, assets))
        },
    );
    if result.is_err()
        && session.project.layer(id).is_some()
        && let Some(assets) = assets.take()
    {
        // Keep a partial publication's referenced file recoverable.
        session.terrain_assets = assets;
    }
    let (_, displaced) = result?;
    drop(displaced);
    drop(store);
    tracing::info!(layer = %id, "added catalog imagery layer");
    session.layer_summary_of(id)
}
