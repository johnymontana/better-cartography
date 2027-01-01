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
//!
//! Two additions for #348, neither changing the stored path above:
//!
//! - A runner may accept a `Partial` delivery
//!   ([`RasterRunner::accepts_partial`], `false` by default): WMS/WMTS
//!   when the plan's `keep_partial` is set. Everything else stays refused.
//! - A live link ([`RasterLinkRunner`]): a runner that stores nothing
//!   delivers a [`RasterSource::OgcService`]; [`prepare_raster_link`]
//!   checks it and records the snapshot, and [`commit_raster_link`] adds
//!   the layer as one Undo step "Add “<name>”", as above but with no
//!   managed file.

use std::path::{Path, PathBuf};

use carto_catalog::{
    AcquisitionPlan, Completeness, DatasetDescriptor, GeographicBounds, ImageryDelivered,
    OgcImageryDelivery, ResolvedAsset, SourceSnapshot, Stage,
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
    /// Whether `plan` asked to publish a `Partial` delivery (#348's
    /// `keep_partial`); `false` unless a runner says otherwise, so a
    /// non-complete delivery is refused.
    fn accepts_partial(&self, _plan: &AcquisitionPlan) -> bool {
        false
    }
}

/// What a raster runner delivered.
pub(crate) struct RasterDelivered {
    /// A staged single-band class or RGB(A) GeoTIFF with its CRS and geotransform.
    pub geotiff: PathBuf,
    /// 3 or 4 for imagery, 1 for validated categorical grids.
    pub bands: u32,
    pub assets: Vec<ResolvedAsset>,
    pub delivered_detail: Option<String>,
    pub delivered_area: GeographicBounds,
    pub transformations: Vec<String>,
    /// Anything but `Complete` is refused, except a `Partial` naming what
    /// is missing when the runner [accepts it](RasterRunner::accepts_partial)
    /// for the plan (CAT-05A, as the terrain seam keeps one).
    pub completeness: Completeness,
    pub style: RasterStyle,
    /// A STAC composite's scenes, rule, stretch and grid (#347).
    pub imagery: Option<ImageryDelivered>,
    /// A WMS/WMTS image's request identity and what it delivered (#348).
    pub ogc_imagery: Option<OgcImageryDelivery>,
}

/// A verified composite installed in a private store, not yet published.
pub(crate) struct PreparedRasterAcquisition {
    pub(super) file: ManagedTerrainFile,
    pub(super) store: TerrainAssetStore,
    pub(super) style: RasterStyle,
    /// The layer's extent in lon/lat, for the first layer's view.
    pub(super) lonlat: GeographicBounds,
}

fn verify(reason: impl Into<String>) -> SessionError {
    AcquisitionFailure::Verify {
        reason: reason.into(),
    }
    .into()
}

/// Check, hash and install `delivered`'s GeoTIFF (`clip_write`'s end) and
/// record the snapshot; see the module documentation. `accept_partial` is
/// the runner's [`RasterRunner::accepts_partial`] for the plan.
pub(crate) fn prepare_raster_working_copy(
    plan: &AcquisitionPlan,
    descriptor: &DatasetDescriptor,
    delivered: RasterDelivered,
    accept_partial: bool,
    cx: &StageContext<'_>,
) -> Result<(PreparedRasterAcquisition, SourceSnapshot), SessionError> {
    // As the terrain seam keeps one: a Partial delivery is kept
    // deliberately (CAT-05A) only when it names what is missing; Unknown is
    // always refused.
    match &delivered.completeness {
        Completeness::Complete => {}
        Completeness::Partial { missing } if accept_partial && !missing.trim().is_empty() => {}
        _ => {
            return Err(verify(
                "the delivered imagery is incomplete; nothing is added",
            ));
        }
    }
    if descriptor.provider_id == "worldcover" {
        if delivered.bands != 1 || delivered.style != super::land_cover::style(&plan.dataset_id)? {
            return Err(verify(
                "WorldCover requires one raw class band with its edition legend.",
            ));
        }
    } else if !matches!(delivered.bands, 3 | 4) {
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
        firms: None,
        class_legend: carto_catalog::land_cover::legend(&plan.dataset_id)
            .filter(|l| l.kind == carto_catalog::land_cover::Kind::Classes)
            .map(|l| carto_core::raster_style::ClassLegend {
                dataset_id: l.id.clone(),
                classes: l.classes.clone(),
            }),
        survey: None,
        overture: None,
        lookout: None,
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
        transformations: with_envelope_note(delivered.transformations, plan),
        feature_key: descriptor.feature_key.clone(),
        licence: plan.licence.clone(),
        attribution: plan.attribution.clone(),
        retrieved_on: utc_today(),
        credential: plan.credential.clone(),
        imagery: delivered.imagery,
        ogc_imagery: delivered.ogc_imagery,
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
    publication: Option<&carto_core::command::CommitControl>,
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
    let view = first_layer_view(session, lonlat);
    let mut assets = Some(
        session
            .terrain_assets
            .prepare_adoption(&store, std::slice::from_ref(&file))?,
    );
    let current_assets = &mut session.terrain_assets;
    let result = session.history.transaction_for_with_job_publication(
        &mut session.project,
        format!("Add “{layer_name}”"),
        None,
        publication,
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

/// The view on `lonlat` when the project has no layer yet, as an import
/// sets it for a first layer.
fn first_layer_view(session: &Session, lonlat: GeographicBounds) -> Option<View> {
    if !session.project.layers.is_empty() {
        return None;
    }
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
}

/// One live-link strategy (#348's WMS/WMTS link): stores nothing, so it
/// has no `clip_write`.
pub(crate) trait RasterLinkRunner: Send + Sync {
    /// The stages, `add_layer` included (run for it).
    fn stages(&self) -> &'static [Stage];
    /// Every stage before `add_layer`.
    fn run(
        &self,
        plan: &AcquisitionPlan,
        descriptor: &DatasetDescriptor,
        cx: &mut StageContext<'_>,
    ) -> Result<RasterLinkDelivered, SessionError>;
}

/// What a live-link runner delivered: always complete (nothing is stored,
/// so nothing can be missing).
pub(crate) struct RasterLinkDelivered {
    /// A [`RasterSource::OgcService`]; the layer reads it as it is viewed.
    pub source: RasterSource,
    pub assets: Vec<ResolvedAsset>,
    pub delivered_detail: Option<String>,
    pub delivered_area: GeographicBounds,
    pub transformations: Vec<String>,
    pub style: RasterStyle,
    pub ogc_imagery: Option<OgcImageryDelivery>,
}

/// A checked live link, not yet published.
pub(crate) struct PreparedRasterLink {
    source: RasterSource,
    pub(super) style: RasterStyle,
    pub(super) lonlat: GeographicBounds,
}

/// Check `delivered`'s link without opening it (GDAL's WMS/WMTS drivers
/// would read the service outside the job's client) and record the
/// snapshot, as [`prepare_raster_working_copy`] does for a stored file.
pub(crate) fn prepare_raster_link(
    plan: &AcquisitionPlan,
    descriptor: &DatasetDescriptor,
    delivered: RasterLinkDelivered,
) -> Result<(PreparedRasterLink, SourceSnapshot), SessionError> {
    if !matches!(delivered.source, RasterSource::OgcService { .. }) {
        return Err(verify("a live imagery link is a WMS or WMTS service link"));
    }
    delivered.source.validate().map_err(verify)?;
    let snapshot = SourceSnapshot {
        firms: None,
        class_legend: None,
        survey: None,
        overture: None,
        lookout: None,
        dataset_id: plan.dataset_id.clone(),
        provider_id: plan.provider_id.clone(),
        release: plan.release.clone(),
        plan_id: plan.plan_id.clone(),
        requested_area: plan.area.clone(),
        delivered_area: Some(delivered.delivered_area),
        requested_detail: plan.requested_detail.clone(),
        delivered_detail: delivered.delivered_detail,
        delivered_count: None,
        completeness: Completeness::Complete,
        resolved_assets: delivered.assets,
        transformations: with_envelope_note(delivered.transformations, plan),
        feature_key: descriptor.feature_key.clone(),
        licence: plan.licence.clone(),
        attribution: plan.attribution.clone(),
        retrieved_on: utc_today(),
        credential: plan.credential.clone(),
        imagery: None,
        ogc_imagery: delivered.ogc_imagery,
    };
    Ok((
        PreparedRasterLink {
            source: delivered.source,
            style: delivered.style,
            lonlat: delivered.delivered_area,
        },
        snapshot,
    ))
}

/// `add_layer` of a live link: one Undo step "Add “<layer_name>”" adding
/// the layer (`Layer.source` the snapshot) and, for a first layer, the
/// view on its extent. No file is adopted.
pub(crate) fn commit_raster_link(
    session: &mut Session,
    prepared: PreparedRasterLink,
    snapshot: &SourceSnapshot,
    layer_name: &str,
) -> Result<LayerSummary, SessionError> {
    let PreparedRasterLink {
        source,
        style,
        lonlat,
    } = prepared;
    session.ensure_raster_database()?;
    let mut layer = Layer::raster(layer_name, source, style);
    layer.source = Some(LayerSource::Catalog {
        snapshot: serde_json::to_value(snapshot)?,
    });
    let id = layer.id;
    let view = first_layer_view(session, lonlat);
    session.history.transaction_for(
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
    )?;
    tracing::info!(layer = %id, "added catalog imagery link");
    session.layer_summary_of(id)
}

/// `transformations` and, when the plan's area has a shape (#778), the
/// note that a raster is cropped to its envelope only.
fn with_envelope_note(mut transformations: Vec<String>, plan: &AcquisitionPlan) -> Vec<String> {
    transformations.extend(crate::catalog_area::raster_envelope_note(&plan.area));
    transformations
}
