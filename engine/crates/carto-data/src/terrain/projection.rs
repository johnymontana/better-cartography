//! Fixed horizontal operations. Native PROJ objects stay on the provider worker.
use std::collections::BTreeMap;
use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::fs::File;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use carto_core::terrain::{ProcessingGrid, ResolvedHorizontalOperation, TerrainProjectionResource};
use carto_core::{Bbox, Crs};
use carto_terrain::sampling::MappedFootprint;
use carto_terrain::{TerrainMemoryReservation, TerrainReadControl, TerrainReadError};
use gdal::spatial_ref::{AxisMappingStrategy, CoordTransform, SpatialRef};

use super::acquire::sha_file;
use super::util::QuietErrors;
use super::{Result, TerrainInputIdentity, TerrainRestoreFailure, invalid};

// Public PROJ C ABI; libproj is already a GDAL runtime dependency in development
// and the private preview bundle. No second projection implementation/client.
unsafe extern "C" {
    fn proj_context_create() -> *mut c_void;
    fn proj_context_destroy(context: *mut c_void) -> *mut c_void;
    fn proj_context_set_search_paths(
        context: *mut c_void,
        count: c_int,
        paths: *const *const c_char,
    );
    fn proj_context_set_enable_network(context: *mut c_void, enabled: c_int) -> c_int;
    fn proj_context_set_file_finder(
        context: *mut c_void,
        finder: Option<
            unsafe extern "C" fn(*mut c_void, *const c_char, *mut c_void) -> *const c_char,
        >,
        data: *mut c_void,
    );
    fn proj_grid_get_info_from_database(
        context: *mut c_void,
        name: *const c_char,
        full: *mut *const c_char,
        package: *mut *const c_char,
        url: *mut *const c_char,
        direct: *mut c_int,
        license: *mut c_int,
        available: *mut c_int,
    ) -> c_int;
    fn proj_context_get_database_path(context: *mut c_void) -> *const c_char;
    fn proj_log_func(
        context: *mut c_void,
        data: *mut c_void,
        logger: Option<unsafe extern "C" fn(*mut c_void, c_int, *const c_char)>,
    );
    fn proj_create(context: *mut c_void, definition: *const c_char) -> *mut c_void;
    fn proj_create_operation_factory_context(
        context: *mut c_void,
        authority: *const c_char,
    ) -> *mut c_void;
    fn proj_operation_factory_context_destroy(factory: *mut c_void);
    fn proj_operation_factory_context_set_area_of_interest(
        context: *mut c_void,
        factory: *mut c_void,
        west: f64,
        south: f64,
        east: f64,
        north: f64,
    );
    fn proj_operation_factory_context_set_spatial_criterion(
        context: *mut c_void,
        factory: *mut c_void,
        criterion: c_int,
    );
    fn proj_operation_factory_context_set_allow_ballpark_transformations(
        context: *mut c_void,
        factory: *mut c_void,
        allow: c_int,
    );
    fn proj_operation_factory_context_set_grid_availability_use(
        context: *mut c_void,
        factory: *mut c_void,
        availability: c_int,
    );
    fn proj_create_operations(
        context: *mut c_void,
        source: *const c_void,
        target: *const c_void,
        factory: *const c_void,
    ) -> *mut c_void;
    fn proj_list_get_count(list: *const c_void) -> c_int;
    fn proj_list_get(context: *mut c_void, list: *const c_void, index: c_int) -> *mut c_void;
    fn proj_list_destroy(list: *mut c_void);
    fn proj_create_crs_to_crs_from_pj(
        context: *mut c_void,
        source: *const c_void,
        target: *const c_void,
        area: *mut c_void,
        options: *const *const c_char,
    ) -> *mut c_void;
    fn proj_normalize_for_visualization(context: *mut c_void, object: *const c_void)
    -> *mut c_void;
    fn proj_get_type(object: *const c_void) -> c_int;
    fn proj_crs_get_geodetic_crs(context: *mut c_void, object: *const c_void) -> *mut c_void;
    fn proj_crs_get_datum(context: *mut c_void, object: *const c_void) -> *mut c_void;
    fn proj_crs_get_datum_ensemble(context: *mut c_void, object: *const c_void) -> *mut c_void;
    fn proj_destroy(object: *mut c_void) -> *mut c_void;
    fn proj_area_create() -> *mut c_void;
    fn proj_area_destroy(area: *mut c_void);
    fn proj_area_set_bbox(area: *mut c_void, west: f64, south: f64, east: f64, north: f64);
    fn proj_as_proj_string(
        context: *mut c_void,
        object: *const c_void,
        kind: c_int,
        options: *const *const c_char,
    ) -> *const c_char;
    fn proj_trans_bounds(
        context: *mut c_void,
        object: *mut c_void,
        direction: c_int,
        xmin: f64,
        ymin: f64,
        xmax: f64,
        ymax: f64,
        out_xmin: *mut f64,
        out_ymin: *mut f64,
        out_xmax: *mut f64,
        out_ymax: *mut f64,
        densify: c_int,
    ) -> c_int;
    fn proj_trans_generic(
        object: *mut c_void,
        direction: c_int,
        x: *mut f64,
        sx: usize,
        nx: usize,
        y: *mut f64,
        sy: usize,
        ny: usize,
        z: *mut f64,
        sz: usize,
        nz: usize,
        t: *mut f64,
        st: usize,
        nt: usize,
    ) -> usize;
    fn proj_errno_reset(object: *const c_void) -> c_int;
    fn proj_errno(object: *const c_void) -> c_int;
    fn proj_coordoperation_get_accuracy(context: *mut c_void, operation: *const c_void) -> f64;
    fn proj_get_area_of_use(
        context: *mut c_void,
        operation: *const c_void,
        west: *mut f64,
        south: *mut f64,
        east: *mut f64,
        north: *mut f64,
        name: *mut *const c_char,
    ) -> c_int;
    fn proj_coordoperation_get_grid_used_count(
        context: *mut c_void,
        object: *const c_void,
    ) -> c_int;
    fn proj_coordoperation_get_grid_used(
        context: *mut c_void,
        object: *const c_void,
        index: c_int,
        name: *mut *const c_char,
        full: *mut *const c_char,
        package: *mut *const c_char,
        url: *mut *const c_char,
        direct: *mut c_int,
        license: *mut c_int,
        available: *mut c_int,
    ) -> c_int;
}
unsafe extern "C" fn quiet(_: *mut c_void, _: c_int, _: *const c_char) {}
struct Context(*mut c_void, Option<Vec<CString>>);
impl Context {
    fn new() -> Result<Self> {
        let paths = crate::runtime::projection_search_paths()
            .map_err(|error| invalid(error.to_string()))?;
        let context = unsafe { proj_context_create() };
        if context.is_null() {
            return Err(invalid("PROJ context creation failed"));
        }
        let result = Self(context, paths);
        unsafe {
            proj_context_set_enable_network(context, 0);
            proj_log_func(context, std::ptr::null_mut(), Some(quiet));
            if let Some(paths) = &result.1 {
                let pointers: Vec<_> = paths.iter().map(|path| path.as_ptr()).collect();
                // PROJ copies strings into this context. The owned originals are
                // retained for diagnostics, never borrowed from proj_info().
                proj_context_set_search_paths(context, pointers.len() as c_int, pointers.as_ptr());
            }
        }
        Ok(result)
    }
    fn grid(&self, name: &str) -> Result<PathBuf> {
        let name = CString::new(name).map_err(|_| invalid("invalid projection resource name"))?;
        let mut full = std::ptr::null();
        let mut available = 0;
        let ok = unsafe {
            proj_grid_get_info_from_database(
                self.0,
                name.as_ptr(),
                &mut full,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                &mut available,
            )
        };
        if ok == 0 || available == 0 || full.is_null() {
            return Err(invalid(format!(
                "Required projection grid '{}' is unavailable in the installed local PROJ resources. Restore the recorded grid with its exact hash and restart the app before retrying. Automatic downloading and alternate transforms are not used.",
                name.to_string_lossy()
            )));
        }
        Ok(PathBuf::from(
            unsafe { CStr::from_ptr(full) }
                .to_str()
                .map_err(|_| invalid("projection resource path is not UTF-8"))?,
        ))
    }
    fn database(&self) -> Result<PathBuf> {
        let path = unsafe { proj_context_get_database_path(self.0) };
        if path.is_null() {
            let locations = self.1.as_ref().map_or_else(
                || "native context defaults (no explicit startup override)".to_owned(),
                |paths| {
                    paths
                        .iter()
                        .map(|path| {
                            Path::new(path.to_string_lossy().as_ref())
                                .join("proj.db")
                                .display()
                                .to_string()
                        })
                        .collect::<Vec<_>>()
                        .join(", ")
                },
            );
            return Err(invalid(format!(
                "Required local projection resource proj.db is unavailable (lookup: {}). Restore the recorded PROJ installation and restart the app before retrying; no alternate transform is selected.",
                locations
            )));
        }
        Ok(PathBuf::from(
            unsafe { CStr::from_ptr(path) }
                .to_str()
                .map_err(|_| invalid("PROJ resource path is not UTF-8"))?,
        ))
    }
}
impl Drop for Context {
    fn drop(&mut self) {
        unsafe { proj_context_destroy(self.0) };
    }
}
struct Object(*mut c_void);
impl Object {
    fn new(context: &Context, definition: &str) -> Result<Self> {
        let definition =
            CString::new(definition).map_err(|_| invalid("projection definition contains NUL"))?;
        let object = unsafe { proj_create(context.0, definition.as_ptr()) };
        if object.is_null() {
            Err(invalid("cannot create horizontal projection"))
        } else {
            Ok(Self(object))
        }
    }
}
impl Drop for Object {
    fn drop(&mut self) {
        unsafe { proj_destroy(self.0) };
    }
}

pub(super) fn wkt2(srs: &SpatialRef) -> Result<String> {
    let mut text = std::ptr::null_mut();
    let options = [c"FORMAT=WKT2_2019".as_ptr(), std::ptr::null()];
    let status =
        unsafe { gdal_sys::OSRExportToWktEx(srs.to_c_hsrs(), &mut text, options.as_ptr()) };
    let result = if status != 0 || text.is_null() {
        Err(invalid(
            "cannot export horizontal CRS without losing datum metadata",
        ))
    } else {
        unsafe { CStr::from_ptr(text) }
            .to_str()
            .map(str::to_owned)
            .map_err(|_| invalid("horizontal CRS metadata is not UTF-8"))
    };
    unsafe { gdal_sys::VSIFree(text.cast()) };
    result
}
pub(crate) fn reject_dynamic(srs: &SpatialRef) -> Result<()> {
    if unsafe { gdal_sys::OSRGetCoordinateEpoch(srs.to_c_hsrs()) } != 0.0 {
        return Err(TerrainReadError::InvalidTransform(
            "epoch-tagged terrain CRS requires explicit epoch support".into(),
        ));
    }
    // GDAL IsDynamic treats the WGS84 ensemble as dynamic. The ensemble is not
    // a named realization/epoch and remains useful for static horizontal maps.
    // Inspect the actual datum type, preserving ensemble metadata with WKT2.
    let context = Context::new()?;
    let crs = Object::new(&context, &wkt2(srs)?)?;
    let geodetic = unsafe { proj_crs_get_geodetic_crs(context.0, crs.0) };
    let geodetic = (!geodetic.is_null()).then_some(Object(geodetic));
    let reference = geodetic.as_ref().unwrap_or(&crs);
    let ensemble = unsafe { proj_crs_get_datum_ensemble(context.0, reference.0) };
    if !ensemble.is_null() {
        drop(Object(ensemble));
        return Ok(());
    }
    let datum = unsafe { proj_crs_get_datum(context.0, reference.0) };
    if datum.is_null() {
        return Err(invalid("cannot establish a static terrain datum"));
    }
    let datum = Object(datum);
    // Public PJ_TYPE enum: dynamic geodetic=4, dynamic vertical=6.
    if matches!(unsafe { proj_get_type(datum.0) }, 4 | 6) {
        return Err(TerrainReadError::InvalidTransform(
            "dynamic terrain reference frame requires explicit epoch support; choose a static horizontal CRS".into()));
    }
    Ok(())
}
fn validate_static_pipeline(pipeline: &str) -> Result<()> {
    // Epochs are deliberately unresolved in this provider version. Also refuse
    // optional resource fallbacks: every used grid must be pinned and present.
    for token in pipeline.split_whitespace() {
        let (key, value) = token
            .trim_start_matches('+')
            .split_once('=')
            .unwrap_or((token, ""));
        if matches!(
            key,
            "t_epoch"
                | "t_final"
                | "t_obs"
                | "dt"
                | "dx"
                | "dy"
                | "dz"
                | "drx"
                | "dry"
                | "drz"
                | "ds"
        ) || (key == "proj" && matches!(value, "deformation" | "defmodel" | "velocitygrid"))
            || (matches!(key, "grids" | "nadgrids" | "geoidgrids") && value.contains('@'))
        {
            return Err(TerrainReadError::InvalidTransform(
                "terrain requires a static horizontal operation with mandatory pinned resources; epoch-dependent or optional-grid operations are unsupported".into()));
        }
    }
    Ok(())
}

pub(crate) fn horizontal(crs: &Crs) -> Result<Crs> {
    let _quiet = QuietErrors::new();
    let mut srs = crate::vector::quiet_spatial_ref(&crs.to_auth_string())
        .ok_or_else(|| TerrainReadError::InvalidTransform("source CRS is invalid".into()))?;
    reject_dynamic(&srs)?;
    unsafe {
        gdal_sys::OSRStripVertical(srs.to_c_hsrs());
        gdal_sys::OSRDemoteTo2D(srs.to_c_hsrs(), std::ptr::null());
    }
    srs.set_axis_mapping_strategy(AxisMappingStrategy::TraditionalGisOrder);
    Ok(Crs::Proj {
        definition: wkt2(&srs)?,
    })
}
pub(crate) fn validate_grid(grid: &ProcessingGrid) -> Result<()> {
    grid.validate()
        .map_err(|e| TerrainReadError::InvalidConfiguration(e.to_string()))?;
    let srs = SpatialRef::from_definition(&grid.crs.to_auth_string())
        .map_err(|_| invalid("processing CRS is invalid"))?;
    reject_dynamic(&srs)?;
    if !srs.is_projected() || (srs.linear_units() - 1.0).abs() > 1e-12 {
        return Err(TerrainReadError::InvalidConfiguration(
            "processing grid must have projected metre XY coordinates".into(),
        ));
    }
    Ok(())
}
enum Purpose {
    Display,
    Local,
    EdgeRaster,
}

// A date-line tile's outer half pixel and the metre-grid rounding can
// place samples just over the seam. This exception is only for north-up
// WGS84 rasters adjacent to it and the corresponding WGS84 UTM zones.
// Never use it to choose a regional datum shift or wrap a vector mask.
fn edge_raster(grid: &Crs, source: &Crs, affine: [f64; 6]) -> bool {
    matches!(
        grid,
        Crs::Epsg {
            code: 32601 | 32660 | 32701 | 32760
        }
    ) && (174.0..=180.01).contains(&affine[0].abs())
        && affine[1] > 0.0
        && affine[1] <= 0.01
        && affine[2] == 0.0
        && affine[4] == 0.0
        && affine[5] < 0.0
        && SpatialRef::from_definition(&source.to_auth_string()).is_ok_and(|s| {
            s.is_geographic()
                && s.auth_name().as_deref() == Some("EPSG")
                && s.auth_code().ok() == Some(4326)
        })
}

fn area(grid: &ProcessingGrid, purpose: Purpose, margin_m: f64) -> Result<Bbox> {
    let mut source = SpatialRef::from_definition(&grid.crs.to_auth_string())
        .map_err(|_| invalid("processing CRS unavailable"))?;
    let mut target = SpatialRef::from_epsg(4326).map_err(|_| invalid("WGS84 unavailable"))?;
    source.set_axis_mapping_strategy(AxisMappingStrategy::TraditionalGisOrder);
    target.set_axis_mapping_strategy(AxisMappingStrategy::TraditionalGisOrder);
    let transform = CoordTransform::new(&source, &target)
        .map_err(|_| invalid("processing region cannot be located in WGS84"))?;
    let mut extent = grid.extent().map_err(|e| invalid(e.to_string()))?;
    extent.min_x -= margin_m;
    extent.min_y -= margin_m;
    extent.max_x += margin_m;
    extent.max_y += margin_m;
    let mut result = Bbox::new(
        f64::INFINITY,
        f64::INFINITY,
        f64::NEG_INFINITY,
        f64::NEG_INFINITY,
    );
    let mut near_seam = true;
    for row in 0..=8 {
        for col in 0..=8 {
            let mut x = [extent.min_x + (extent.max_x - extent.min_x) * f64::from(col) / 8.0];
            let mut y = [extent.min_y + (extent.max_y - extent.min_y) * f64::from(row) / 8.0];
            transform.transform_coords(&mut x,&mut y,&mut []).map_err(|_|TerrainReadError::InvalidTransform("processing extent crosses an unsupported projection domain; choose a compact valid region".into()))?;
            if !x[0].is_finite() || !y[0].is_finite() || x[0].abs() > 180.0 || y[0].abs() > 90.0 {
                return Err(invalid(
                    "processing extent is outside the horizontal transform domain",
                ));
            }
            near_seam &= x[0].abs() >= 174.0;
            result.min_x = result.min_x.min(x[0]);
            result.max_x = result.max_x.max(x[0]);
            result.min_y = result.min_y.min(y[0]);
            result.max_y = result.max_y.max(y[0]);
        }
    }
    let wrapped = matches!(purpose, Purpose::Display)
        || (near_seam && matches!(purpose, Purpose::EdgeRaster));
    if wrapped && result.max_x - result.min_x > 180.0 {
        // Use a conservative complete longitude AOI instead of selecting
        // a local operation from wrapped samples. The executable operation
        // must still be a single pinned static pipeline.
        result.min_x = -180.0;
        result.max_x = 180.0;
    } else if result.max_x - result.min_x > 180.0 {
        return Err(invalid(
            "antimeridian-spanning terrain preparation needs a split processing region",
        ));
    }
    Ok(result)
}

pub(crate) fn resolve(
    grid: &ProcessingGrid,
    source: &Crs,
    control: &TerrainReadControl,
) -> Result<ResolvedHorizontalOperation> {
    validate_grid(grid)?;
    control.check_cancelled()?;
    let aoi = area(grid, Purpose::Local, 0.)?;
    resolve_in_area(&grid.crs, source, control, aoi, Selection::Terrain).map(|resolved| resolved.0)
}

pub(super) fn resolve_raster(
    grid: &ProcessingGrid,
    source: &Crs,
    affine: [f64; 6],
    control: &TerrainReadControl,
) -> Result<ResolvedHorizontalOperation> {
    if !edge_raster(&grid.crs, source, affine) {
        return resolve(grid, source, control);
    }
    validate_grid(grid)?;
    control.check_cancelled()?;
    let aoi = area(grid, Purpose::EdgeRaster, 0.)?;
    resolve_in_area(&grid.crs, source, control, aoi, Selection::Terrain).map(|resolved| resolved.0)
}

/// Mask rings and their inverse clip must share one static operation. PROJ's
/// point-wise chooser cannot be serialized where regional grids overlap.
/// Rank operations covering the entire grid before checking local resources,
/// so a missing high-accuracy grid never selects a lower-accuracy substitute.
pub(super) fn resolve_mask(
    grid: &ProcessingGrid,
    source: &Crs,
    control: &TerrainReadControl,
) -> Result<ResolvedHorizontalOperation> {
    validate_grid(grid)?;
    control.check_cancelled()?;
    resolve_in_area(
        &grid.crs,
        source,
        control,
        // source_clip_polygon inverse-projects a one-cell halo.
        area(grid, Purpose::Local, grid.resolution_m)?,
        Selection::WholeExtent,
    )
    .map(|resolved| resolved.0)
}

pub(super) fn resolve_display(
    grid: &ProcessingGrid,
    map_crs: &Crs,
    control: &TerrainReadControl,
) -> Result<ResolvedHorizontalOperation> {
    validate_grid(grid)?;
    control.check_cancelled()?;
    resolve_in_area(
        &grid.crs,
        map_crs,
        control,
        area(grid, Purpose::Display, 0.)?,
        Selection::Terrain,
    )
    .map(|resolved| resolved.0)
}

pub(crate) enum Selection {
    Terrain,
    WholeExtent,
}
fn strict_operation(
    context: &Context,
    from: &Object,
    to: &Object,
    aoi: Option<Bbox>,
) -> Result<Object> {
    let area = if let Some(aoi) = aoi {
        let area = unsafe { proj_area_create() };
        if area.is_null() {
            return Err(invalid("PROJ area allocation failed"));
        }
        unsafe { proj_area_set_bbox(area, aoi.min_x, aoi.min_y, aoi.max_x, aoi.max_y) };
        area
    } else {
        std::ptr::null_mut()
    };
    let options = [
        c"ALLOW_BALLPARK=NO".as_ptr(),
        c"ONLY_BEST=YES".as_ptr(),
        std::ptr::null(),
    ];
    let raw =
        unsafe { proj_create_crs_to_crs_from_pj(context.0, from.0, to.0, area, options.as_ptr()) };
    if !area.is_null() {
        unsafe { proj_area_destroy(area) };
    }
    if raw.is_null() {
        return Err(TerrainReadError::InvalidTransform("no available accurate horizontal operation for this region; install required PROJ resources or choose another explicit CRS".into()));
    }
    Ok(Object(raw))
}

/// Locate an input envelope to choose a fixed measurement operation. This
/// provisional transform uses the same offline context and no-ballpark / best
/// available accuracy policy. Only the subsequently pinned pipeline measures
/// actual vertices. Densify all edges when the source CRS is projected.
pub(crate) fn locate_bounds(horizontal: &Crs, bounds: Bbox) -> Result<Bbox> {
    let ctx = Context::new()?;
    let from = Object::new(&ctx, &horizontal.to_auth_string())?;
    let to = Object::new(&ctx, "EPSG:4326")?;
    let op = strict_operation(&ctx, &from, &to, None)?;
    let norm = unsafe { proj_normalize_for_visualization(ctx.0, op.0) };
    if norm.is_null() {
        return Err(invalid("cannot normalize source envelope axes"));
    }
    let norm = Object(norm);
    let mut out = Bbox::new(0., 0., 0., 0.);
    let ok = unsafe {
        proj_trans_bounds(
            ctx.0,
            norm.0,
            1,
            bounds.min_x,
            bounds.min_y,
            bounds.max_x,
            bounds.max_y,
            &mut out.min_x,
            &mut out.min_y,
            &mut out.max_x,
            &mut out.max_y,
            21,
        )
    };
    if ok == 0 {
        return Err(invalid(
            "cannot locate source extent with the required local horizontal operation; verify the declared CRS and installed PROJ grids",
        ));
    }
    Ok(out)
}

/// Select a single published operation over the entire AOI. With multiple
/// regional transformations PROJ's dynamic chooser cannot serialize one fixed
/// pipeline. Rank candidates as if all grids exist, then verify the winner's
/// local resources; a missing grid cannot promote a less accurate substitute.
fn whole_extent_operation(
    context: &Context,
    from: &Object,
    to: &Object,
    aoi: Bbox,
) -> Result<Object> {
    let ctx = context.0;
    let factory = unsafe { proj_create_operation_factory_context(ctx, std::ptr::null()) };
    if factory.is_null() {
        return Err(invalid("cannot create local coordinate operation factory"));
    }
    // Public PROJ enum values from proj.h.
    const STRICT_CONTAINMENT: c_int = 0;
    const IGNORE_GRID_AVAILABILITY_WHEN_RANKING: c_int = 2;
    let raw = unsafe {
        proj_operation_factory_context_set_area_of_interest(
            ctx, factory, aoi.min_x, aoi.min_y, aoi.max_x, aoi.max_y,
        );
        proj_operation_factory_context_set_spatial_criterion(ctx, factory, STRICT_CONTAINMENT);
        proj_operation_factory_context_set_allow_ballpark_transformations(ctx, factory, 0);
        proj_operation_factory_context_set_grid_availability_use(
            ctx,
            factory,
            IGNORE_GRID_AVAILABILITY_WHEN_RANKING,
        );
        let list = proj_create_operations(ctx, from.0, to.0, factory);
        proj_operation_factory_context_destroy(factory);
        if list.is_null() {
            std::ptr::null_mut()
        } else {
            let op = if proj_list_get_count(list) > 0 {
                proj_list_get(ctx, list, 0)
            } else {
                std::ptr::null_mut()
            };
            proj_list_destroy(list);
            op
        }
    };
    if raw.is_null() {
        return Err(invalid(
            "no non-ballpark horizontal operation covers the entire extent; split the extent or select a different CRS",
        ));
    }
    Ok(Object(raw))
}

/// Direction is from `from_crs` to `source`. The terrain provider maps processing
/// coordinates to source pixels; measurement callers pass the natural forward pair.
pub(crate) fn resolve_in_area(
    from_crs: &Crs,
    source: &Crs,
    control: &TerrainReadControl,
    aoi: Bbox,
    selection: Selection,
) -> Result<(ResolvedHorizontalOperation, Option<f64>, Option<Bbox>)> {
    let context = Context::new()?;
    let from = Object::new(&context, &horizontal(from_crs)?.to_auth_string())?;
    let to = Object::new(&context, &source.to_auth_string())?;
    let operation = match selection {
        Selection::Terrain => strict_operation(&context, &from, &to, Some(aoi))?,
        Selection::WholeExtent => whole_extent_operation(&context, &from, &to, aoi)?,
    };
    let normal = unsafe { proj_normalize_for_visualization(context.0, operation.0) };
    if normal.is_null() {
        return Err(invalid("cannot normalize horizontal coordinate axis order"));
    }
    let normalized = Object(normal);
    let definition = unsafe { proj_as_proj_string(context.0, normalized.0, 0, std::ptr::null()) };
    if definition.is_null() {
        return Err(TerrainReadError::InvalidTransform("region requires multiple dynamic coordinate operations; split the region or choose an explicit source/processing CRS pair".into()));
    }
    let pipeline = unsafe { CStr::from_ptr(definition) }
        .to_str()
        .map_err(|_| invalid("invalid horizontal pipeline encoding"))?
        .to_owned();
    validate_static_pipeline(&pipeline)?;
    if pipeline.contains("http:") || pipeline.contains("https:") {
        return Err(invalid(
            "horizontal operation must use offline verified resources",
        ));
    }
    let mut grids = Vec::new();
    let count = unsafe { proj_coordoperation_get_grid_used_count(context.0, operation.0) };
    for i in 0..count {
        control.check_cancelled()?;
        let mut name = std::ptr::null();
        let mut full = std::ptr::null();
        let mut package = std::ptr::null();
        let mut url = std::ptr::null();
        let (mut direct, mut license, mut available) = (0, 0, 0);
        let ok = unsafe {
            proj_coordoperation_get_grid_used(
                context.0,
                operation.0,
                i,
                &mut name,
                &mut full,
                &mut package,
                &mut url,
                &mut direct,
                &mut license,
                &mut available,
            )
        };
        if ok == 0 || name.is_null() {
            return Err(invalid(
                "cannot identify a required local horizontal projection grid; restore the installed PROJ resources before retrying",
            ));
        }
        let name = unsafe { CStr::from_ptr(name) }
            .to_str()
            .map_err(|_| invalid("projection resource name is not UTF-8"))?
            .to_owned();
        if Path::new(&name).file_name().and_then(|v| v.to_str()) != Some(name.as_str()) {
            return Err(invalid("projection grid must use a resource basename"));
        }
        if available == 0 || full.is_null() {
            return Err(invalid(format!(
                "Required horizontal projection grid '{name}' is unavailable offline. Install the required grid in the local PROJ resources and restart before retrying."
            )));
        }
        let full = Path::new(
            unsafe { CStr::from_ptr(full) }
                .to_str()
                .map_err(|_| invalid("projection resource path is not UTF-8"))?,
        );
        grids.push(TerrainProjectionResource {
            name,
            sha256: sha_file(full, control)?,
            managed_file: None,
        });
    }
    let mut major = 0;
    let mut minor = 0;
    let mut patch = 0;
    unsafe { gdal_sys::OSRGetPROJVersion(&mut major, &mut minor, &mut patch) };
    let accuracy = unsafe { proj_coordoperation_get_accuracy(context.0, operation.0) };
    let mut bounds = Bbox::new(0., 0., 0., 0.);
    let has_bounds = unsafe {
        proj_get_area_of_use(
            context.0,
            operation.0,
            &mut bounds.min_x,
            &mut bounds.min_y,
            &mut bounds.max_x,
            &mut bounds.max_y,
            std::ptr::null_mut(),
        )
    };
    Ok((
        ResolvedHorizontalOperation {
            source_crs: source.clone(),
            processing_crs: from_crs.clone(),
            pipeline,
            area_of_interest_wgs84: aoi,
            source_epoch: None,
            processing_epoch: None,
            proj_version: format!("{major}.{minor}.{patch}"),
            proj_db_sha256: sha_file(&context.database()?, control)?,
            grids,
        },
        (accuracy >= 0. && accuracy.is_finite()).then_some(accuracy),
        (has_bounds != 0).then_some(bounds),
    ))
}

struct ResourcePaths {
    files: BTreeMap<Vec<u8>, CString>,
    denied: CString,
}
unsafe extern "C" fn pinned_file(
    _: *mut c_void,
    name: *const c_char,
    data: *mut c_void,
) -> *const c_char {
    // The boxed table outlives its context; callbacks only borrow stable C strings.
    if name.is_null() || data.is_null() {
        return std::ptr::null();
    }
    let table = unsafe { &*data.cast::<ResourcePaths>() };
    let name = unsafe { CStr::from_ptr(name) }.to_bytes();
    table.files.get(name).unwrap_or(&table.denied).as_ptr()
}
// This is a disk staging ceiling, independent of the job's live memory cap.
// Exceeding it is an explicit preparation error, never an approximate operation.
const MAX_PROJECTION_RESOURCE_BYTES: u64 = 512 * 1024 * 1024;
const MAX_PROJECTION_GRIDS: usize = 64;
const MAX_PROJECTION_METADATA_BYTES: u64 = 1024 * 1024;

// Runtime safety state only: native SQLite/PROJ handles may remain unusable after
// a resource is removed or renamed, even when its exact bytes are restored. Never
// clear another worker's native caches or change process-wide configuration.
// These fixed digests retain no paths/native handles and use 4 KiB process memory.
// The scope is recorded identity, not pathname: another copy of the same identity
// conservatively requires restart too. Overflow refuses all future pinned opens.
const MAX_FAILED_RESOURCES: usize = 128;
struct FailedResources {
    identities: [[u8; 32]; MAX_FAILED_RESOURCES],
    len: usize,
    overflow: bool,
}
impl FailedResources {
    const fn new() -> Self {
        Self {
            identities: [[0; 32]; MAX_FAILED_RESOURCES],
            len: 0,
            overflow: false,
        }
    }
    fn contains(&self, identity: &[u8; 32]) -> bool {
        self.identities[..self.len].contains(identity)
    }
    fn record(&mut self, identity: [u8; 32]) {
        if self.contains(&identity) {
            return;
        }
        if self.len == MAX_FAILED_RESOURCES {
            self.overflow = true;
        } else {
            self.identities[self.len] = identity;
            self.len += 1;
        }
    }
}
static FAILED_RESOURCES: Mutex<FailedResources> = Mutex::new(FailedResources::new());
fn resource_identity(version: &str, name: &str, expected: &str) -> [u8; 32] {
    use sha2::{Digest, Sha256};
    let mut hash = Sha256::new();
    for value in [version, name] {
        hash.update((value.len() as u64).to_le_bytes());
        hash.update(value.as_bytes());
    }
    // Core validation has checked the hexadecimal digest; its case is immaterial.
    for byte in expected.bytes() {
        hash.update([byte.to_ascii_lowercase()]);
    }
    hash.finalize().into()
}
fn require_restart_if_failed(identity: &[u8; 32], path: &Path) -> Result<()> {
    let (failed, overflow) = {
        let state = FAILED_RESOURCES.lock().unwrap_or_else(|e| e.into_inner());
        (state.contains(identity), state.overflow)
    };
    if overflow {
        return Err(invalid(format!(
            "Projection resource safety tracking reached its fixed limit. Restart the app before opening any terrain projection resources, including {}. No alternate transform is selected.",
            path.display()
        )));
    }
    if failed {
        return Err(invalid(format!(
            "Projection resource {} now matches its recorded hash. Restart the app before retrying because this resource was missing or changed earlier in this session. No alternate transform is selected.",
            path.display()
        )));
    }
    Ok(())
}

#[repr(C)]
#[derive(Default)]
struct GridLayout {
    largest_decoded: u64,
    directory_buffers: u64,
    largest_encoded: u64,
    directories: u64,
}
unsafe extern "C" {
    fn carto_terrain_projection_grid(
        path: *const c_char,
        file_bytes: u64,
        cancelled: unsafe extern "C" fn(*mut c_void) -> c_int,
        user: *mut c_void,
        layout: *mut GridLayout,
    ) -> c_int;
}
unsafe extern "C" fn grid_cancelled(user: *mut c_void) -> c_int {
    let control = unsafe { &*user.cast::<TerrainReadControl>() };
    c_int::from(control.check_cancelled().is_err())
}
// Keep equal to projection_grid.c's TIFFOpenExt cumulative allocation ceiling;
// the extra 64 KiB covers options, callback state and the bounded IFD stack.
const GRID_INSPECTION_BYTES: u64 = 8 * 1024 * 1024 + 64 * 1024;
const AUDITED_GRID_PROJ_VERSION: &str = "9.8.1";
fn grid_memory_bound(path: &Path, control: &TerrainReadControl) -> Result<u64> {
    control.check_cancelled()?;
    let bytes = std::fs::metadata(path)
        .map_err(|_| invalid("pinned projection grid unavailable"))?
        .len();
    let name = CString::new(path.to_string_lossy().as_bytes())
        .map_err(|_| invalid("invalid pinned projection path"))?;
    let mut layout = GridLayout::default();
    let inspection = control.reserve_bytes(GRID_INSPECTION_BYTES)?;
    let result = unsafe {
        carto_terrain_projection_grid(
            name.as_ptr(),
            bytes,
            grid_cancelled,
            (control as *const TerrainReadControl).cast_mut().cast(),
            &mut layout,
        )
    };
    drop(inspection);
    control.check_cancelled()?;
    if result != 1 {
        return Err(invalid(
            "projection grid requires bounded 2D GeoTIFF main-chain directories, numeric samples, NONE/LZW/DEFLATE compression and blocks no larger than 16 MiB",
        ));
    }
    // PROJ 9.8.1 grids.cpp: target 12 cached vectors. lru_cache.hpp permits
    // elasticity 10 and inserts before pruning, so peak is 23, not 12.
    // Each IFD retains one decode vector; floating-point prediction may need
    // one more block. LZW/DEFLATE have fixed-size codec state (1 MiB allowance).
    // Two encoded blocks cover libtiff's input workspace; the conservative 16x
    // file-size allowance per IFD covers tag/strile tables and parsed metadata.
    // IFDs can share the same tag offsets but retain separate parsed copies.
    // This covers operation-dependent grid allocations, not SQLite/process
    // baselines or allocator overhead measured separately by #320.
    layout
        .largest_decoded
        .checked_mul(24)
        .and_then(|n| n.checked_add(layout.directory_buffers))
        .and_then(|n| n.checked_add(layout.largest_encoded.checked_mul(2)?))
        .and_then(|n| n.checked_add(bytes.checked_mul(16)?.checked_mul(layout.directories)?))
        .and_then(|n| n.checked_add(1024 * 1024))
        .map(|n| n.max(GRID_INSPECTION_BYTES))
        .ok_or_else(|| invalid("projection grid memory bound overflow"))
}
struct PinnedResources {
    _metadata: TerrainMemoryReservation,
    _native_grids: TerrainMemoryReservation,
    paths: Box<ResourcePaths>,
    _directory: tempfile::TempDir,
}
impl PinnedResources {
    fn admit_metadata(
        resolved: &ResolvedHorizontalOperation,
        control: &TerrainReadControl,
    ) -> Result<TerrainMemoryReservation> {
        control.check_cancelled()?;
        if resolved.grids.len() > MAX_PROJECTION_GRIDS {
            return Err(invalid(
                "horizontal operation exceeds 64 pinned grid resources",
            ));
        }
        if resolved.grids.iter().any(|grid| grid.name.len() > 255) {
            return Err(invalid("projection resource basenames exceed 255 bytes"));
        }
        // Count borrowed metadata without building a serialization buffer or
        // the validator's name set. The existing restore limit is 1 MiB for
        // the whole source, so its operation cannot exceed that bound.
        let bytes = super::acquire::encoded_size(resolved, MAX_PROJECTION_METADATA_BYTES)?;
        // Cover validation/name sets, pipeline/C-string copies and both pinned
        // path-map entries. Retain this admission for the projection lifetime.
        control.reserve_bytes(bytes * 4 + (resolved.grids.len() as u64 + 1) * 4096)
    }
    fn copy_verified(
        source: &Path,
        target: &Path,
        expected: &str,
        control: &TerrainReadControl,
        maximum_bytes: u64,
    ) -> Result<u64> {
        use sha2::{Digest, Sha256};
        control.check_cancelled()?;
        let metadata =
            std::fs::metadata(source).map_err(|_| invalid(format!("Projection resource is unavailable: {}. Restore the exact recorded local resource and restart the app before retrying.", source.display())))?;
        if !metadata.is_file() || metadata.len() == 0 || metadata.len() > maximum_bytes {
            return Err(invalid(
                "projection resources require nonempty regular files totalling at most 512 MiB per operation",
            ));
        }
        let _memory = control.reserve_bytes(64 * 1024)?;
        let mut input =
            File::open(source).map_err(|_| invalid(format!("Projection resource is unavailable: {}. Restore the exact recorded local resource and restart the app before retrying.", source.display())))?;
        let mut output = File::create(target)
            .map_err(|_| TerrainReadError::Io("cannot stage projection resource".into()))?;
        let mut buffer = super::filled_buffer(64 * 1024, 0u8)?;
        let mut hash = Sha256::new();
        let mut copied = 0u64;
        loop {
            control.check_cancelled()?;
            let n = input
                .read(&mut buffer)
                .map_err(|_| TerrainReadError::Io("projection resource read failed".into()))?;
            if n == 0 {
                break;
            }
            copied = copied
                .checked_add(n as u64)
                .ok_or_else(|| invalid("projection resource size overflow"))?;
            if copied > metadata.len() {
                return Err(TerrainReadError::SourceChanged(
                    "projection resource grew while pinning".into(),
                ));
            }
            hash.update(&buffer[..n]);
            output
                .write_all(&buffer[..n])
                .map_err(|_| TerrainReadError::Io("projection resource staging failed".into()))?;
        }
        if copied != metadata.len()
            || !format!("{:x}", hash.finalize()).eq_ignore_ascii_case(expected)
        {
            return Err(TerrainReadError::SourceChanged(format!(
                "Projection resource differs from its recorded identity: {} (expected SHA-256 {expected}). Restore that exact local resource and restart the app before retrying.",
                source.display()
            )));
        }
        output
            .flush()
            .map_err(|_| TerrainReadError::Io("projection resource staging failed".into()))?;
        Ok(copied)
    }
    #[cfg(test)]
    fn prepare(
        context: &Context,
        resolved: &ResolvedHorizontalOperation,
        control: &TerrainReadControl,
    ) -> Result<Self> {
        let metadata = Self::admit_metadata(resolved, control)?;
        Self::prepare_observed(context, resolved, control, metadata, &mut None)
    }
    fn prepare_observed(
        context: &Context,
        resolved: &ResolvedHorizontalOperation,
        control: &TerrainReadControl,
        metadata: TerrainMemoryReservation,
        failure: &mut Option<TerrainInputIdentity>,
    ) -> Result<Self> {
        if !resolved.grids.is_empty() && resolved.proj_version != AUDITED_GRID_PROJ_VERSION {
            return Err(invalid(format!(
                "bounded projection grid execution currently requires audited PROJ {AUDITED_GRID_PROJ_VERSION}",
            )));
        }
        let directory = tempfile::Builder::new()
            .prefix("carto-terrain-proj-")
            .tempdir()
            .map_err(|_| {
                TerrainReadError::Io("cannot create projection resource staging".into())
            })?;
        let mut paths = ResourcePaths {
            files: BTreeMap::new(),
            denied: CString::new(
                directory
                    .path()
                    .join("unlisted-resource")
                    .to_string_lossy()
                    .as_bytes(),
            )
            .map_err(|_| invalid("invalid projection staging path"))?,
        };
        let mut remaining = MAX_PROJECTION_RESOURCE_BYTES;
        let mut pin = |name: &str, source: Result<PathBuf>, expected: &str| -> Result<()> {
            if name.len() > 255
                || Path::new(name).file_name().and_then(|n| n.to_str()) != Some(name)
            {
                return Err(invalid("projection resources must use basenames"));
            }
            if paths.files.contains_key(name.as_bytes()) {
                return Err(invalid("duplicate projection resource basename"));
            }
            let identity = resource_identity(&resolved.proj_version, name, expected);
            let result = (|| -> Result<()> {
                let target = directory.path().join(name);
                let verified = (|| -> Result<PathBuf> {
                    let source = source?;
                    remaining -=
                        Self::copy_verified(&source, &target, expected, control, remaining)?;
                    Ok(source)
                })();
                if matches!(
                    &verified,
                    Err(TerrainReadError::InvalidSource(_) | TerrainReadError::SourceChanged(_))
                ) {
                    // Only source lookup/byte-integrity failures mark the set.
                    // Cancellation, budget and private staging I/O do not.
                    FAILED_RESOURCES
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .record(identity);
                }
                let source = verified?;
                control.check_cancelled()?;
                require_restart_if_failed(&identity, &source)?;
                let target = CString::new(target.to_string_lossy().as_bytes())
                    .map_err(|_| invalid("invalid projection staging path"))?;
                paths.files.insert(name.as_bytes().to_vec(), target.clone());
                paths.files.insert(target.as_bytes().to_vec(), target);
                Ok(())
            })();
            if matches!(
                &result,
                Err(TerrainReadError::InvalidSource(_) | TerrainReadError::SourceChanged(_))
            ) {
                *failure = Some(TerrainInputIdentity::ProjectionResource {
                    version: resolved.proj_version.clone(),
                    name: name.into(),
                    sha256: expected.into(),
                });
            }
            result
        };
        pin("proj.db", context.database(), &resolved.proj_db_sha256)?;
        for grid in &resolved.grids {
            if grid.managed_file.is_some() {
                return Err(invalid(
                    "managed projection grids require a package resolver before execution",
                ));
            }
            pin(&grid.name, context.grid(&grid.name), &grid.sha256)?;
        }
        // A pipeline can instantiate a grid in more than one operation, or
        // repeat a resource within one comma-separated grid list. Charge every
        // resource for at least all explicit references and all operations;
        // this does not rely on PROJ deduplicating repeated filenames.
        let operations = resolved
            .pipeline
            .split_whitespace()
            .filter(|part| part.trim_start_matches('+').starts_with("proj="))
            .count()
            .max(1) as u64;
        let references = resolved
            .pipeline
            .split_whitespace()
            .filter_map(|part| part.trim_start_matches('+').split_once('='))
            .filter(|(key, _)| matches!(*key, "grids" | "nadgrids" | "geoidgrids"))
            .flat_map(|(_, value)| value.split(','))
            .filter(|name| !name.is_empty())
            .count() as u64;
        let instances = operations.max(references);
        let mut native_bytes = 0u64;
        for grid in &resolved.grids {
            let bound = grid_memory_bound(&directory.path().join(&grid.name), control)?;
            native_bytes = bound
                .checked_mul(instances)
                .and_then(|n| native_bytes.checked_add(n))
                .ok_or_else(|| invalid("projection operation memory bound overflow"))?;
        }
        // Reserve before Object::new: PROJ can open grids eagerly or lazily.
        let native_grids = control.reserve_bytes(native_bytes)?;
        Ok(Self {
            _metadata: metadata,
            _native_grids: native_grids,
            paths: Box::new(paths),
            _directory: directory,
        })
    }
    fn bind(&self, context: &Context) {
        unsafe {
            proj_context_set_file_finder(
                context.0,
                Some(pinned_file),
                (&*self.paths as *const ResourcePaths).cast_mut().cast(),
            );
        }
    }
}

pub(crate) struct Projection {
    operation: Object,
    _context: Context,
    _resources: PinnedResources,
    inverse: [f64; 6],
    origin: [f64; 2],
    wrap_longitude: bool,
}
impl Projection {
    pub fn open(
        resolved: &ResolvedHorizontalOperation,
        affine: [f64; 6],
        control: &TerrainReadControl,
    ) -> Result<Self> {
        Self::open_detailed(resolved, affine, control).map_err(|failure| failure.error)
    }
    pub(super) fn open_detailed(
        resolved: &ResolvedHorizontalOperation,
        affine: [f64; 6],
        control: &TerrainReadControl,
    ) -> std::result::Result<Self, Box<TerrainRestoreFailure>> {
        let mut failure = None;
        let result = (|| -> Result<Self> {
            let metadata = PinnedResources::admit_metadata(resolved, control)?;
            resolved.validate().map_err(|e| invalid(e.to_string()))?;
            validate_static_pipeline(&resolved.pipeline)?;
            if resolved.source_epoch.is_some() || resolved.processing_epoch.is_some() {
                return Err(invalid(
                    "terrain epoch-dependent operations are not supported",
                ));
            }
            let mut major = 0;
            let mut minor = 0;
            let mut patch = 0;
            unsafe { gdal_sys::OSRGetPROJVersion(&mut major, &mut minor, &mut patch) };
            if resolved.proj_version != format!("{major}.{minor}.{patch}") {
                failure = Some(TerrainInputIdentity::ProjectionResource {
                    version: resolved.proj_version.clone(),
                    name: "proj.db".into(),
                    sha256: resolved.proj_db_sha256.clone(),
                });
                return Err(TerrainReadError::SourceChanged(format!(
                    "PROJ version differs from the recorded version {} (installed {major}.{minor}.{patch}). Restore the recorded PROJ installation, or import a new terrain layer using the current resources. No alternate transform is selected.",
                    resolved.proj_version
                )));
            }
            let resolver = Context::new()?;
            let resources = PinnedResources::prepare_observed(
                &resolver,
                resolved,
                control,
                metadata,
                &mut failure,
            )?;
            let context = Context::new()?;
            resources.bind(&context);
            let operation = Object::new(&context, &resolved.pipeline)?;
            let mut inverse = [0.0; 6];
            if unsafe { gdal_sys::GDALInvGeoTransform(affine.as_ptr(), inverse.as_mut_ptr()) } == 0
                || inverse.iter().any(|x| !x.is_finite())
            {
                return Err(invalid("source affine is singular or nonfinite"));
            }
            Ok(Self {
                operation,
                _context: context,
                _resources: resources,
                inverse,
                origin: [affine[0], affine[3]],
                wrap_longitude: resolved.area_of_interest_wgs84.min_x == -180.
                    && resolved.area_of_interest_wgs84.max_x == 180.
                    && edge_raster(&resolved.processing_crs, &resolved.source_crs, affine),
            })
        })();
        result.map_err(|error| {
            Box::new(TerrainRestoreFailure {
                error,
                dependency: failure,
            })
        })
    }
    fn map(&self, point: [f64; 2]) -> Result<[f64; 2]> {
        let (mut x, mut y) = (point[0], point[1]);
        let mut unknown_time = f64::INFINITY;
        unsafe {
            proj_errno_reset(self.operation.0);
            proj_trans_generic(
                self.operation.0,
                1,
                &mut x,
                size_of::<f64>(),
                1,
                &mut y,
                size_of::<f64>(),
                1,
                std::ptr::null_mut(),
                0,
                0,
                &mut unknown_time,
                size_of::<f64>(),
                1,
            );
        }
        if unsafe { proj_errno(self.operation.0) } != 0 || !x.is_finite() || !y.is_finite() {
            return Err(TerrainReadError::InvalidTransform(
                "sample is outside the fixed horizontal operation domain".into(),
            ));
        }
        let a = self.inverse;
        let (mut x, y) = (x - self.origin[0], y - self.origin[1]);
        // Keep a footprint continuous in source-pixel space, including
        // after reopening a document. Do not clamp out-of-bounds samples.
        if self.wrap_longitude && x.abs() > 180. {
            x -= 360. * x.signum();
        }
        let result = [a[1] * x + a[2] * y, a[4] * x + a[5] * y];
        if result.iter().any(|x| !x.is_finite()) {
            return Err(invalid("source pixel coordinate is nonfinite"));
        }
        Ok(result)
    }
    /// Processing world to source world, using an identity source affine.
    pub(crate) fn processing_to_source(&self, point: [f64; 2]) -> Result<[f64; 2]> {
        self.map(point)
    }
    /// Inverse of the pinned processing-to-source operation, for vector masks.
    /// Returns processing-world coordinates; does not apply the raster affine.
    pub(crate) fn source_to_processing(&self, point: [f64; 2]) -> Result<[f64; 2]> {
        let (mut x, mut y) = (point[0], point[1]);
        let mut time = f64::INFINITY;
        unsafe {
            proj_errno_reset(self.operation.0);
            proj_trans_generic(
                self.operation.0,
                -1,
                &mut x,
                size_of::<f64>(),
                1,
                &mut y,
                size_of::<f64>(),
                1,
                std::ptr::null_mut(),
                0,
                0,
                &mut time,
                size_of::<f64>(),
                1,
            );
        }
        if unsafe { proj_errno(self.operation.0) } != 0 || !x.is_finite() || !y.is_finite() {
            return Err(TerrainReadError::InvalidTransform(
                "vector mask vertex is outside its fixed operation domain".into(),
            ));
        }
        Ok([x, y])
    }
    pub fn footprint(
        &self,
        grid: &ProcessingGrid,
        column: i64,
        row: i64,
    ) -> Result<MappedFootprint> {
        let center = grid
            .center(column, row)
            .map_err(|e| invalid(e.to_string()))?;
        // Each corner is evaluated from its own absolute grid address, avoiding
        // caller-window origin or repeated step accumulation.
        let corner = |dx: f64, dy: f64| {
            self.map([
                grid.origin[0] + (column as f64 + dx) * grid.resolution_m,
                grid.origin[1] - (row as f64 + dy) * grid.resolution_m,
            ])
        };
        Ok(MappedFootprint {
            center: self.map(center)?,
            corners: [
                corner(0.0, 0.0)?,
                corner(1.0, 0.0)?,
                corner(1.0, 1.0)?,
                corner(0.0, 1.0)?,
            ],
            edge_midpoints: [
                corner(0.5, 0.0)?,
                corner(1.0, 0.5)?,
                corner(0.5, 1.0)?,
                corner(0.0, 0.5)?,
            ],
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn grid() -> ProcessingGrid {
        ProcessingGrid {
            crs: Crs::Epsg { code: 32632 },
            origin: [500_000.0, 5_200_000.0],
            resolution_m: 2.0,
            width: 32,
            height: 32,
        }
    }

    #[test]
    fn tetons_water_selects_a_single_offline_operation_or_names_the_missing_grid() {
        let control = TerrainReadControl::new(128 << 20).unwrap();
        let grid = ProcessingGrid {
            crs: Crs::Epsg { code: 26912 },
            origin: [499_875., 4_866_555.],
            resolution_m: 240.,
            width: 169,
            height: 232,
        };
        let source = horizontal(&Crs::Epsg { code: 4326 }).unwrap();
        let op = match resolve_mask(&grid, &source, &control) {
            Ok(op) => op,
            Err(TerrainReadError::InvalidSource(reason))
                if reason.contains("us_noaa_wyhpgn.tif")
                    && reason.contains("unavailable offline") =>
            {
                return;
            }
            Err(e) => panic!("{e}"),
        };
        assert_eq!(op.grids.len(), 1);
        assert_eq!(op.grids[0].name, "us_noaa_wyhpgn.tif");
        assert!(op.pipeline.contains("hgridshift"));
        assert_eq!(op, resolve_mask(&grid, &source, &control).unwrap());
        let opened = Projection::open(&op, [0., 1., 0., 0., 0., 1.], &control);
        if op.proj_version != AUDITED_GRID_PROJ_VERSION {
            assert!(
                matches!(opened, Err(TerrainReadError::InvalidSource(reason))
                if reason.contains("requires audited PROJ"))
            );
            return;
        }
        let transform = opened.unwrap();
        for point in [[499_635., 4_866_795.], [540_675., 4_810_635.]] {
            let source = transform.processing_to_source(point).unwrap();
            let back = transform.source_to_processing(source).unwrap();
            assert!((point[0] - back[0]).hypot(point[1] - back[1]) < 0.001);
        }
    }

    #[test]
    fn edge_raster_keeps_western_half_post_continuous_without_wrapping_other_operations() {
        let grid = ProcessingGrid {
            crs: Crs::Epsg { code: 32601 },
            origin: [358_500., 7_211_900.],
            resolution_m: 30.,
            width: 8,
            height: 8,
        };
        let affine = [-180.0005, 0.001, 0., 65.0005, 0., -0.001];
        let control = TerrainReadControl::new(16 * 1024 * 1024).unwrap();
        let source = horizontal(&Crs::WGS84).unwrap();
        assert!(resolve(&grid, &source, &control).is_err());
        assert!(!edge_raster(&grid.crs, &Crs::Epsg { code: 4269 }, affine));
        let operation = resolve_raster(&grid, &source, affine, &control).unwrap();
        let projected = Projection::open(&operation, affine, &control).unwrap();
        // Independent WGS84 to UTM 1N controls for ±179.9998° at 65°.
        for (xy, col) in [
            ([358562.14728, 7211811.75518], 0.3),
            ([358580.99332, 7211810.86004], 0.7),
        ] {
            let [x, y] = projected.map(xy).unwrap();
            assert!((x - col).abs() < 1e-5 && (y - 0.5).abs() < 1e-5, "{x}, {y}");
        }
    }

    #[test]
    fn recorded_operation_admission_precedes_validation_and_native_resource_lookup() {
        let resource = TerrainProjectionResource {
            name: "bounded.tif".into(),
            sha256: "a".repeat(64),
            managed_file: None,
        };
        let mut resolved = ResolvedHorizontalOperation {
            source_crs: Crs::Epsg { code: 32632 },
            processing_crs: Crs::Epsg { code: 32632 },
            pipeline: "+proj=noop".into(),
            area_of_interest_wgs84: Bbox {
                min_x: 8.,
                min_y: 46.,
                max_x: 9.,
                max_y: 47.,
            },
            source_epoch: None,
            processing_epoch: None,
            proj_version: "0.0.0".into(),
            proj_db_sha256: "b".repeat(64),
            grids: vec![resource; MAX_PROJECTION_GRIDS + 1],
        };
        let affine = [0., 1., 0., 0., 0., -1.];
        let tiny = TerrainReadControl::new(1).unwrap();
        let failure = |resolved: &ResolvedHorizontalOperation, control: &TerrainReadControl| {
            match Projection::open_detailed(resolved, affine, control) {
                Ok(_) => panic!("unadmitted operation reached execution"),
                Err(failure) => failure,
            }
        };
        let too_many = failure(&resolved, &tiny);
        assert!(
            matches!(too_many.error, TerrainReadError::InvalidSource(message) if message.contains("64 pinned grid"))
        );
        assert!(too_many.dependency.is_none());
        resolved.grids.truncate(MAX_PROJECTION_GRIDS);
        // These duplicate names would fail core validation. The tiny ledger
        // must refuse first, before that validator allocates its name set or
        // native lookup diagnoses the deliberately different PROJ version.
        let no_budget = failure(&resolved, &tiny);
        assert!(matches!(
            no_budget.error,
            TerrainReadError::BudgetExceeded { .. }
        ));
        assert!(no_budget.dependency.is_none());
        assert_eq!(tiny.used_bytes(), 0);
        resolved.grids.truncate(1);
        resolved.grids[0].name = "x".repeat(256);
        assert!(
            matches!(failure(&resolved, &tiny).error, TerrainReadError::InvalidSource(message) if message.contains("255 bytes"))
        );
        resolved.grids.clear();
        resolved.pipeline = "x".repeat(MAX_PROJECTION_METADATA_BYTES as usize + 1);
        let oversized = failure(&resolved, &tiny);
        assert!(
            matches!(oversized.error, TerrainReadError::InvalidSource(message) if message.contains("bounded size limit"))
        );
        assert!(oversized.dependency.is_none());
        assert_eq!(tiny.used_bytes(), 0);
        tiny.cancel();
        assert!(matches!(
            failure(&resolved, &tiny).error,
            TerrainReadError::Cancelled
        ));
    }

    #[test]
    fn failed_projection_identities_are_isolated_and_never_evicted() {
        let mut state = FailedResources::new();
        let first = resource_identity("9.8.1", "proj.db", &"a".repeat(64));
        let same = resource_identity("9.8.1", "proj.db", &"A".repeat(64));
        let other = resource_identity("9.8.1", "local-grid.tif", &"a".repeat(64));
        state.record(first);
        assert!(state.contains(&same));
        assert!(!state.contains(&other));
        state.record(same);
        assert_eq!(state.len, 1);
        for index in 1..MAX_FAILED_RESOURCES {
            state.record(resource_identity(
                "9.8.1",
                &format!("grid-{index}"),
                &"b".repeat(64),
            ));
        }
        assert!(!state.overflow);
        state.record(other);
        assert!(state.overflow);
        assert_eq!(state.len, MAX_FAILED_RESOURCES);
        assert!(state.contains(&first));
    }

    #[test]
    fn default_context_lookup_survives_concurrent_native_version_queries() {
        const CHILD: &str = "CARTO_490_DEFAULT_CONTEXT_CHILD";
        if std::env::var_os(CHILD).is_none() {
            let output = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "terrain::projection::tests::default_context_lookup_survives_concurrent_native_version_queries",
                    "--nocapture",
                ])
                .env(CHILD, "1")
                .env_remove("PROJ_DATA")
                .env_remove("PROJ_LIB")
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{}\n{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
            assert!(String::from_utf8_lossy(&output.stdout).contains("running 1 test"));
            return;
        }
        // No GDAL search-path setter: that would bypass the original vulnerable
        // default-getter branch. All native objects remain local to their thread.
        assert!(crate::runtime::projection_search_paths().unwrap().is_none());
        let expected = Context::new().unwrap().database().unwrap();
        let control = TerrainReadControl::new(64 << 20).unwrap();
        let original_hash = sha_file(&expected, &control).unwrap();
        let mut version = (0, 0, 0);
        unsafe { gdal_sys::OSRGetPROJVersion(&mut version.0, &mut version.1, &mut version.2) };
        let start = std::sync::Barrier::new(2);
        std::thread::scope(|scope| {
            let churn = scope.spawn(|| {
                start.wait();
                // Bounded work, not a latency assertion or a guaranteed scheduler
                // interleaving. The retained installed-native probe proves red.
                for _ in 0..1_000_000 {
                    let mut actual = (0, 0, 0);
                    unsafe {
                        gdal_sys::OSRGetPROJVersion(&mut actual.0, &mut actual.1, &mut actual.2)
                    };
                    assert_eq!(actual, version);
                }
            });
            start.wait();
            for index in 0..2_000 {
                let context = Context::new().unwrap();
                assert!(context.1.is_none());
                assert_eq!(context.database().unwrap(), expected, "lookup {index}");
            }
            churn.join().unwrap();
        });
        assert_eq!(Context::new().unwrap().database().unwrap(), expected);
        assert_eq!(sha_file(&expected, &control).unwrap(), original_hash);
    }

    #[cfg(not(windows))]
    #[test]
    fn startup_projection_paths_preserve_precedence_and_refuse_fallback() {
        const CHILD: &str = "CARTO_490_CONFIG_CHILD";
        const PRIVATE: &str = "CARTO_490_CONFIG_PRIVATE";
        let Ok(mode) = std::env::var(CHILD) else {
            let installed = Context::new().unwrap().database().unwrap();
            let private = tempfile::tempdir().unwrap();
            std::fs::copy(installed, private.path().join("proj.db")).unwrap();
            let paths = format!(
                ":{}::{}:",
                private.path().join("first-missing").display(),
                private.path().display()
            );
            for mode in ["data", "lib", "cpl", "missing", "empty", "too-many"] {
                let mut command = std::process::Command::new(std::env::current_exe().unwrap());
                command.args([
                    "--exact",
                    "terrain::projection::tests::startup_projection_paths_preserve_precedence_and_refuse_fallback",
                    "--nocapture",
                ]).env(CHILD, mode).env(PRIVATE, private.path())
                    .env_remove("PROJ_DATA").env_remove("PROJ_LIB");
                match mode {
                    "data" => {
                        command
                            .env("PROJ_DATA", &paths)
                            .env("PROJ_LIB", "/must-not-use-proj-lib");
                    }
                    "lib" => {
                        command.env("PROJ_LIB", &paths);
                    }
                    "cpl" => {
                        command.env("PROJ_DATA", "/must-not-use-env-proj-data");
                    }
                    "missing" => {
                        command
                            .env("PROJ_DATA", private.path().join("absent"))
                            .env("PROJ_LIB", private.path());
                    }
                    "empty" => {
                        command.env("PROJ_DATA", "").env("PROJ_LIB", private.path());
                    }
                    "too-many" => {
                        command.env("PROJ_DATA", vec!["/unavailable"; 129].join(":"));
                    }
                    _ => unreachable!(),
                }
                let output = command.output().unwrap();
                assert!(
                    output.status.success(),
                    "{mode}: {}\n{}",
                    String::from_utf8_lossy(&output.stdout),
                    String::from_utf8_lossy(&output.stderr)
                );
                assert!(String::from_utf8_lossy(&output.stdout).contains("running 1 test"));
            }
            return;
        };
        let private = PathBuf::from(std::env::var_os(PRIVATE).unwrap());
        if mode == "cpl" {
            // Process-local startup configuration, before any native/runtime use.
            gdal::config::set_config_option("PROJ_DATA", private.to_str().unwrap()).unwrap();
        }
        if matches!(mode.as_str(), "empty" | "too-many") {
            let error = match Context::new() {
                Ok(_) => panic!("invalid override accepted"),
                Err(error) => error,
            };
            assert!(
                error.to_string().contains("1 to 128 local search paths"),
                "{error}"
            );
            return;
        }
        let context = Context::new().unwrap();
        if mode == "missing" {
            let error = context.database().unwrap_err().to_string();
            assert!(
                error.contains(private.join("absent/proj.db").to_str().unwrap()),
                "{error}"
            );
            assert!(error.contains("restart"), "{error}");
            return;
        }
        let expected = if mode == "cpl" {
            vec![private.clone()]
        } else {
            vec![private.join("first-missing"), private.clone()]
        };
        assert_eq!(
            context.1.as_ref().unwrap(),
            &expected
                .iter()
                .map(|path| CString::new(path.to_str().unwrap()).unwrap())
                .collect::<Vec<_>>()
        );
        assert_eq!(context.database().unwrap(), private.join("proj.db"));
        // GDAL independently consumes the same startup option and can parse CRS.
        assert!(SpatialRef::from_epsg(2056).is_ok());
    }

    #[test]
    fn private_database_missing_precedes_crs_parsing() {
        const CHILD: &str = "CARTO_476_PRIVATE_PROJ";
        const COLD: &str = "CARTO_476_RESTORED_PROJ";
        let private = match std::env::var_os(CHILD) {
            Some(path) => PathBuf::from(path),
            None => {
                // Only the subprocess owns its GDAL search path. No globally
                // installed resource is changed, and no optional grid is needed.
                let control = TerrainReadControl::new(64 << 20).unwrap();
                let installed = Context::new().unwrap().database().unwrap();
                let original_hash = sha_file(&installed, &control).unwrap();
                let private = tempfile::tempdir().unwrap();
                std::fs::copy(&installed, private.path().join("proj.db")).unwrap();
                for cold in [false, true] {
                    let mut command = std::process::Command::new(std::env::current_exe().unwrap());
                    command
                        .args([
                            "--exact",
                            "terrain::projection::tests::private_database_missing_precedes_crs_parsing",
                            "--nocapture",
                        ])
                        .env(CHILD, private.path())
                        .env("PROJ_DATA", private.path())
                        .env_remove("PROJ_LIB");
                    if cold {
                        command.env(COLD, "1");
                    }
                    let output = command.output().unwrap();
                    assert!(
                        output.status.success(),
                        "cold={cold}: {}\n{}",
                        String::from_utf8_lossy(&output.stdout),
                        String::from_utf8_lossy(&output.stderr)
                    );
                    assert!(String::from_utf8_lossy(&output.stdout).contains("running 1 test"));
                }
                assert_eq!(sha_file(&installed, &control).unwrap(), original_hash);
                assert_eq!(
                    sha_file(&private.path().join("proj.db"), &control).unwrap(),
                    original_hash
                );
                return;
            }
        };
        let control = TerrainReadControl::new(64 << 20).unwrap();
        // The same startup configuration is consumed by GDAL and private PROJ
        // contexts. No raw GDAL setter or parent-process environment mutation.
        assert_eq!(
            Context::new().unwrap().database().unwrap(),
            private.join("proj.db")
        );
        if std::env::var_os(COLD).is_some() {
            // The second process uses the exact saved descriptors and local
            // paths. It does not import, select a new operation or alter files.
            let receipt = std::fs::read(private.join("recorded.json")).unwrap();
            let (sources, grid, preprocessing, display): (
                Vec<carto_core::terrain::TerrainSource>,
                ProcessingGrid,
                carto_core::terrain::TerrainPreprocessing,
                ResolvedHorizontalOperation,
            ) = serde_json::from_slice(&receipt).unwrap();
            let resolver = super::super::TerrainResolver {
                package_dir: Some(private.clone()),
                ..Default::default()
            };
            let restored = super::super::reopen_elevation_sources(
                &sources,
                &grid,
                &preprocessing,
                &resolver,
                &control,
            )
            .unwrap();
            assert_eq!(restored.sources()[0].source, sources[0]);
            Projection::open(&display, [0., 1., 0., 0., 0., 1.], &control).unwrap();
            for code in [2056, 4326, 3857] {
                assert!(SpatialRef::from_epsg(code).is_ok());
            }
            assert_eq!(
                std::fs::read(private.join("recorded.json")).unwrap(),
                receipt
            );
            return;
        }
        let mut grid = grid();
        grid.crs = Crs::Epsg { code: 2056 };
        grid.origin = [2_620_000., 1_120_000.];
        let input = private.join("source.tif");
        let mut raster = gdal::DriverManager::get_driver_by_name("GTiff")
            .unwrap()
            .create_with_band_type::<f32, _>(&input, 32, 32, 1)
            .unwrap();
        raster
            .set_spatial_ref(&SpatialRef::from_epsg(2056).unwrap())
            .unwrap();
        raster
            .set_geo_transform(&[grid.origin[0], 2., 0., grid.origin[1], 0., -2.])
            .unwrap();
        raster
            .rasterband(1)
            .unwrap()
            .write(
                (0, 0),
                (32, 32),
                &mut gdal::raster::Buffer::new((32, 32), vec![42f32; 1024]),
            )
            .unwrap();
        raster.close().unwrap();
        let mut source = super::super::TerrainSourceRequest::linked(input.to_str().unwrap());
        source.vertical_unit = Some(carto_core::terrain::VerticalUnit::Metres);
        let preprocessing = carto_core::terrain::TerrainPreprocessing {
            resampling: carto_core::terrain::TerrainResampling::FootprintCubicV1(
                carto_core::terrain::FootprintCubicV1 {
                    max_axis_samples: 256,
                    max_contributors: 65_536,
                    max_stencil_residual_px: 0.01,
                },
            ),
            void_fill: None,
        };
        let prepared = super::super::prepare_elevation_sources(
            &super::super::TerrainPrepareRequest {
                sources: vec![source],
                grid: grid.clone(),
                preprocessing: preprocessing.clone(),
            },
            &super::super::TerrainResolver::default(),
            &control,
        )
        .unwrap();
        let sources: Vec<_> = prepared
            .sources()
            .iter()
            .map(|info| info.source.clone())
            .collect();
        let expected = sources[0]
            .preparation
            .as_ref()
            .unwrap()
            .horizontal_operation
            .clone();
        assert_eq!(
            Context::new().unwrap().database().unwrap(),
            private.join("proj.db")
        );
        let expected_display = resolve_display(&grid, &Crs::Epsg { code: 3857 }, &control).unwrap();
        std::fs::create_dir_all(private.join("assets/terrain")).unwrap();
        let manifest = &sources[0].preparation.as_ref().unwrap().dependency_manifest;
        std::fs::copy(
            prepared.staging_root().join(&manifest.path),
            private.join(&manifest.path),
        )
        .unwrap();
        std::fs::write(
            private.join("recorded.json"),
            serde_json::to_vec(&(&sources, &grid, &preprocessing, &expected_display)).unwrap(),
        )
        .unwrap();
        let identity =
            resource_identity(&expected.proj_version, "proj.db", &expected.proj_db_sha256);
        assert!(!FAILED_RESOURCES.lock().unwrap().contains(&identity));
        // Neither cancellation nor admission pressure records an integrity failure.
        let cancelled = TerrainReadControl::new(2 << 20).unwrap();
        cancelled.cancel();
        let tiny = TerrainReadControl::new(1).unwrap();
        for control in [&cancelled, &tiny] {
            let failure = Projection::open_detailed(&expected, [0., 1., 0., 0., 0., 1.], control)
                .err()
                .unwrap();
            assert!(matches!(
                failure.error,
                TerrainReadError::Cancelled | TerrainReadError::BudgetExceeded { .. }
            ));
            assert!(failure.dependency.is_none());
            assert!(!FAILED_RESOURCES.lock().unwrap().contains(&identity));
        }
        std::fs::rename(private.join("proj.db"), private.join("proj.db.original")).unwrap();
        let resolver = super::super::TerrainResolver {
            package_dir: Some(prepared.staging_root().to_path_buf()),
            ..Default::default()
        };
        // Reproduce a pool worker whose first GDAL lookup happens while the
        // database is absent. Keep that SAME thread alive across exact restore;
        // testing only this already-warm parent context misses the stale lookup.
        let (failed_tx, failed_rx) = std::sync::mpsc::channel();
        let (restored_tx, restored_rx) = std::sync::mpsc::channel();
        std::thread::scope(|scope| {
            let (worker_grid, worker_sources, worker_resolver, worker_control) =
                (&grid, &sources, &resolver, &control);
            let worker_path = private.join("proj.db");
            let worker_preprocessing = &preprocessing;
            let worker = scope.spawn(move || {
                for code in [2056, 4326, 3857] {
                    assert!(SpatialRef::from_epsg(code).is_err());
                }
                failed_tx.send(()).unwrap();
                restored_rx
                    .recv_timeout(std::time::Duration::from_secs(10))
                    .unwrap();
                // SQLite may invalidate a live file descriptor after a rename.
                // The supported recovery is a fresh process, not a cache reset.
                let restored = super::super::reopen_elevation_sources_detailed(
                    worker_sources, worker_grid, worker_preprocessing, worker_resolver, worker_control,
                ).expect_err("a restored resource remains restart-required in this process");
                let message = restored.error.to_string();
                assert!(message.contains(worker_path.to_str().unwrap()), "{message}");
                assert!(message.contains("now matches its recorded hash"), "{message}");
                assert!(message.contains("Restart the app"), "{message}");
                assert!(!message.contains("processing CRS is invalid"), "{message}");
                assert!(matches!(restored.dependency, Some(TerrainInputIdentity::ProjectionResource { name, .. }) if name == "proj.db"));
            });
            failed_rx
                .recv_timeout(std::time::Duration::from_secs(10))
                .unwrap();
            let failure = super::super::reopen_elevation_sources_detailed(
                &sources,
                &grid,
                &preprocessing,
                &resolver,
                &control,
            )
            .expect_err("missing database must refuse reopening");
            assert!(
                failure.error.to_string().contains("proj.db"),
                "{}",
                failure.error
            );
            assert!(failure.error.to_string().contains("Restore"));
            assert!(
                !failure
                    .error
                    .to_string()
                    .contains("processing CRS is invalid")
            );
            assert_eq!(
                failure.dependency,
                Some(TerrainInputIdentity::ProjectionResource {
                    version: expected.proj_version.clone(),
                    name: "proj.db".into(),
                    sha256: expected.proj_db_sha256.clone(),
                })
            );

            assert!(failure.error.to_string().contains("restart the app"));
            assert!(FAILED_RESOURCES.lock().unwrap().contains(&identity));
            std::fs::rename(private.join("proj.db.original"), private.join("proj.db")).unwrap();
            restored_tx.send(()).unwrap();
            worker.join().unwrap();
        });
    }

    #[test]
    fn projection_requires_metric_static_crs_and_explicit_static_operation() {
        let mut g = grid();
        validate_grid(&g).unwrap();
        for code in [4326, 3857, 32631] {
            horizontal(&Crs::Epsg { code }).unwrap();
            let srs = SpatialRef::from_epsg(code).unwrap();
            reject_dynamic(&srs).unwrap();
        }
        g.crs = Crs::Epsg { code: 4326 };
        assert!(validate_grid(&g).is_err());
        g.crs = Crs::Epsg { code: 2277 }; // US survey foot projected coordinates.
        assert!(validate_grid(&g).is_err());
        assert!(horizontal(&Crs::Epsg { code: 7912 }).is_err()); // ITRF2014 dynamic frame.
        let epoch = SpatialRef::from_epsg(32632).unwrap();
        unsafe { gdal_sys::OSRSetCoordinateEpoch(epoch.to_c_hsrs(), 2020.0) };
        assert!(reject_dynamic(&epoch).is_err());
        assert!(validate_static_pipeline("+proj=helmert +x=1 +y=2 +z=3").is_ok());
        for definition in [
            "+proj=helmert +dx=0.1 +t_epoch=2010",
            "+proj=deformation +grids=velocity.tif",
            "+proj=hgridshift +grids=@optional.tif",
            "+proj=hgridshift +grids=required.tif +t_final=now",
        ] {
            assert!(validate_static_pipeline(definition).is_err());
        }
    }

    #[test]
    fn fixed_operation_maps_absolute_centres_and_rejects_version_and_domain_changes() {
        let control = TerrainReadControl::new(4 * 1024 * 1024).unwrap();
        let g = grid();
        let source = horizontal(&g.crs).unwrap();
        let resolved = resolve(&g, &source, &control).unwrap();
        let affine = [g.origin[0], 2.0, 0.0, g.origin[1], 0.0, -2.0];
        let projection = Projection::open(&resolved, affine, &control).unwrap();
        for (column, row) in [(0, 0), (31, 31), (17, 3), (0, 0)] {
            let mapped = projection.footprint(&g, column, row).unwrap();
            assert_eq!(mapped.center, [column as f64 + 0.5, row as f64 + 0.5]);
            assert_eq!(mapped.corners[0], [column as f64, row as f64]);
        }
        let mut different = resolved.clone();
        different.proj_version = "0.0.0".into();
        assert!(matches!(
            Projection::open(&different, affine, &control),
            Err(TerrainReadError::SourceChanged(_))
        ));
        different = resolved;
        different.pipeline = "+proj=merc +ellps=WGS84".into();
        let mercator = Projection::open(&different, affine, &control).unwrap();
        assert!(matches!(
            mercator.map([0.0, 2.0]),
            Err(TerrainReadError::InvalidTransform(_))
        ));
        assert!(control.used_bytes() > 0);
        drop(projection);
        drop(mercator);
        assert_eq!(control.used_bytes(), 0);
    }

    #[test]
    fn resource_copies_bind_hashes_to_bytes_and_deny_unlisted_lazy_reads() {
        let control = TerrainReadControl::new(1024 * 1024).unwrap();
        let directory = tempfile::tempdir().unwrap();
        let original = directory.path().join("source.grid");
        let staged = directory.path().join("pinned.grid");
        std::fs::write(&original, b"original projection resource").unwrap();
        let hash = sha_file(&original, &control).unwrap();
        assert!(PinnedResources::copy_verified(&original, &staged, &hash, &control, 1).is_err());
        assert!(!staged.exists());
        let cancelled = TerrainReadControl::new(1024 * 1024).unwrap();
        cancelled.cancel();
        assert!(matches!(
            PinnedResources::copy_verified(&original, &staged, &hash, &cancelled, 1024),
            Err(TerrainReadError::Cancelled)
        ));
        assert!(!staged.exists());
        PinnedResources::copy_verified(&original, &staged, &hash, &control, 1024).unwrap();
        std::fs::write(&original, b"changed after preparation").unwrap();
        assert_eq!(
            std::fs::read(&staged).unwrap(),
            b"original projection resource"
        );
        assert!(matches!(
            PinnedResources::copy_verified(
                &original,
                &directory.path().join("wrong"),
                &hash,
                &control,
                1024
            ),
            Err(TerrainReadError::SourceChanged(_))
        ));
        let pinned = CString::new(staged.to_str().unwrap()).unwrap();
        let mut table = Box::new(ResourcePaths {
            files: BTreeMap::from([(b"known.grid".to_vec(), pinned.clone())]),
            denied: CString::new(directory.path().join("denied").to_str().unwrap()).unwrap(),
        });
        let data = (&mut *table as *mut ResourcePaths).cast();
        let known = unsafe { pinned_file(std::ptr::null_mut(), c"known.grid".as_ptr(), data) };
        assert_eq!(unsafe { CStr::from_ptr(known) }, pinned.as_c_str());
        let unknown =
            unsafe { pinned_file(std::ptr::null_mut(), c"not-listed.grid".as_ptr(), data) };
        assert_eq!(unsafe { CStr::from_ptr(unknown) }, table.denied.as_c_str());
        assert_eq!(control.used_bytes(), 0);
    }

    #[test]
    fn missing_and_changed_projection_diagnostics_name_the_exact_local_resource() {
        let control = TerrainReadControl::new(1024 * 1024).unwrap();
        let directory = tempfile::tempdir().unwrap();
        let original = directory.path().join("required-local.grid");
        let target = directory.path().join("private-copy.grid");
        let missing =
            PinnedResources::copy_verified(&original, &target, &"a".repeat(64), &control, 1024)
                .unwrap_err();
        assert!(matches!(missing, TerrainReadError::InvalidSource(_)));
        let text = missing.to_string();
        assert!(text.contains(original.to_str().unwrap()));
        assert!(text.contains(
            "Restore the exact recorded local resource and restart the app before retrying"
        ));
        std::fs::write(&original, b"different resource").unwrap();
        let changed =
            PinnedResources::copy_verified(&original, &target, &"a".repeat(64), &control, 1024)
                .unwrap_err();
        assert!(matches!(changed, TerrainReadError::SourceChanged(_)));
        let text = changed.to_string();
        assert!(text.contains(original.to_str().unwrap()));
        assert!(text.contains(&"a".repeat(64)));
        assert!(
            text.contains("Restore that exact local resource and restart the app before retrying")
        );
        let unavailable = Context::new()
            .unwrap()
            .grid("carto-test-required-grid-not-installed-476.tif")
            .unwrap_err()
            .to_string();
        assert!(unavailable.contains("carto-test-required-grid-not-installed-476.tif"));
        assert!(
            unavailable.contains("Automatic downloading and alternate transforms are not used")
        );
        assert_eq!(control.used_bytes(), 0);
    }

    #[test]
    fn grid_resolution_uses_the_context_search_path_and_pinned_copy_survives_source_changes() {
        let control = TerrainReadControl::new(128 * 1024 * 1024).unwrap();
        let normal = Context::new().unwrap();
        // This fixture is part of installed/bundled PROJ data, not a network fetch.
        let Ok(original_grid) = normal.grid("us_noaa_conus.tif") else {
            eprintln!("skipped projection grid identity test: optional PROJ conus grid absent");
            return;
        };
        let database = normal.database().unwrap();
        let custom = tempfile::tempdir().unwrap();
        let custom_grid = custom.path().join("us_noaa_conus.tif");
        std::fs::copy(original_grid, &custom_grid).unwrap();
        let context = Context::new().unwrap();
        let search = [
            CString::new(custom.path().to_str().unwrap()).unwrap(),
            CString::new(database.parent().unwrap().to_str().unwrap()).unwrap(),
        ];
        let pointers = search.iter().map(|s| s.as_ptr()).collect::<Vec<_>>();
        unsafe { proj_context_set_search_paths(context.0, 2, pointers.as_ptr()) };
        assert_eq!(context.grid("us_noaa_conus.tif").unwrap(), custom_grid);
        let mut resolved = resolve(&grid(), &horizontal(&grid().crs).unwrap(), &control).unwrap();
        resolved.grids = vec![TerrainProjectionResource {
            name: "us_noaa_conus.tif".into(),
            sha256: sha_file(&custom_grid, &control).unwrap(),
            managed_file: None,
        }];
        let too_small = TerrainReadControl::new(GRID_INSPECTION_BYTES).unwrap();
        if resolved.proj_version != AUDITED_GRID_PROJ_VERSION {
            let error = match PinnedResources::prepare(&context, &resolved, &too_small) {
                Ok(_) => panic!("unaudited native projection grid execution was admitted"),
                Err(error) => error,
            };
            assert!(
                matches!(&error, TerrainReadError::InvalidSource(message)
                    if message == &format!("bounded projection grid execution currently requires audited PROJ {AUDITED_GRID_PROJ_VERSION}")),
                "{error}"
            );
            assert_eq!(too_small.used_bytes(), 0);
            assert_eq!(control.used_bytes(), 0);
            eprintln!(
                "skipped native projection grid-execution qualification: installed PROJ {}; audited PROJ {AUDITED_GRID_PROJ_VERSION} is required",
                resolved.proj_version
            );
            return;
        }
        assert!(matches!(
            PinnedResources::prepare(&context, &resolved, &too_small),
            Err(TerrainReadError::BudgetExceeded { .. })
        ));
        assert_eq!(too_small.used_bytes(), 0);
        let pinned = PinnedResources::prepare(&context, &resolved, &control).unwrap();
        assert!(control.used_bytes() >= GRID_INSPECTION_BYTES);
        let mut repeated = resolved.clone();
        repeated.pipeline = "+proj=hgridshift +grids=us_noaa_conus.tif,us_noaa_conus.tif".into();
        let repeated = PinnedResources::prepare(&context, &repeated, &control).unwrap();
        assert_eq!(
            repeated._native_grids.bytes(),
            2 * pinned._native_grids.bytes(),
            "duplicate references within one operation own separate native caches"
        );
        drop(repeated);
        std::fs::write(&custom_grid, b"replaced while worker is alive").unwrap();
        let executable = Context::new().unwrap();
        pinned.bind(&executable);
        let pipeline =
            Object::new(&executable, "+proj=hgridshift +grids=us_noaa_conus.tif").unwrap();
        let mut x = -100.0_f64.to_radians();
        let mut y = 40.0_f64.to_radians();
        unsafe {
            assert_eq!(
                proj_trans_generic(
                    pipeline.0,
                    1,
                    &mut x,
                    8,
                    1,
                    &mut y,
                    8,
                    1,
                    std::ptr::null_mut(),
                    0,
                    0,
                    std::ptr::null_mut(),
                    0,
                    0
                ),
                1
            );
            assert_eq!(proj_errno(pipeline.0), 0);
        }
        assert!(x.is_finite() && y.is_finite());
        assert!(PinnedResources::prepare(&context, &resolved, &control).is_err());
        drop(pipeline);
        drop(executable);
        drop(pinned);
        assert_eq!(control.used_bytes(), 0);
    }

    #[test]
    fn projection_grid_inspection_bounds_decode_cache_and_rejects_unsupported_layouts() {
        use gdal::raster::{Buffer, RasterCreationOptions};
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("small-compressed.tif");
        let driver = gdal::DriverManager::get_driver_by_name("GTiff").unwrap();
        let options = RasterCreationOptions::from_iter([
            "COMPRESS=DEFLATE",
            "TILED=YES",
            "BLOCKXSIZE=256",
            "BLOCKYSIZE=256",
        ]);
        let mut dataset = driver
            .create_with_band_type_with_options::<f32, _>(&path, 256, 256, 2, &options)
            .unwrap();
        for band in 1..=2 {
            dataset
                .rasterband(band)
                .unwrap()
                .write(
                    (0, 0),
                    (256, 256),
                    &mut Buffer::new((256, 256), vec![0f32; 256 * 256]),
                )
                .unwrap();
        }
        dataset.flush_cache().unwrap();
        drop(dataset);
        let control = TerrainReadControl::new(128 * 1024 * 1024).unwrap();
        let bound = grid_memory_bound(&path, &control).unwrap();
        let file_bytes = std::fs::metadata(&path).unwrap().len();
        assert!(
            file_bytes < 64 * 1024,
            "compression fixture is small on disk"
        );
        assert!(
            bound >= 25 * 256 * 256 * 2 * 4,
            "decoded cache admission must not use compressed file size"
        );
        assert_eq!(control.used_bytes(), 0);
        let held = control.reserve_bytes(bound).unwrap();
        assert_eq!(control.used_bytes(), bound);
        drop(held);
        assert_eq!(control.used_bytes(), 0);

        // A second main-chain directory has its own retained decode buffer.
        // Inspect all directories, including images GDAL need not expose as
        // ordinary raster overviews.
        let append = RasterCreationOptions::from_iter([
            "APPEND_SUBDATASET=YES",
            "COMPRESS=DEFLATE",
            "TILED=YES",
            "BLOCKXSIZE=128",
            "BLOCKYSIZE=128",
        ]);
        let mut second = driver
            .create_with_band_type_with_options::<f32, _>(&path, 128, 128, 1, &append)
            .unwrap();
        second
            .rasterband(1)
            .unwrap()
            .write(
                (0, 0),
                (128, 128),
                &mut Buffer::new((128, 128), vec![0f32; 128 * 128]),
            )
            .unwrap();
        second.flush_cache().unwrap();
        drop(second);
        let name = CString::new(path.to_str().unwrap()).unwrap();
        let mut layout = GridLayout::default();
        let inspection = control.reserve_bytes(GRID_INSPECTION_BYTES).unwrap();
        assert_eq!(
            unsafe {
                carto_terrain_projection_grid(
                    name.as_ptr(),
                    std::fs::metadata(&path).unwrap().len(),
                    grid_cancelled,
                    (&control as *const TerrainReadControl).cast_mut().cast(),
                    &mut layout,
                )
            },
            1
        );
        drop(inspection);
        assert_eq!(layout.directories, 2);
        assert_eq!(layout.directory_buffers, 256 * 256 * 2 * 4 + 128 * 128 * 4);
        assert!(grid_memory_bound(&path, &control).unwrap() > bound);

        let tiny = TerrainReadControl::new(1024 * 1024).unwrap();
        assert!(matches!(
            grid_memory_bound(&path, &tiny),
            Err(TerrainReadError::BudgetExceeded { .. })
        ));
        assert_eq!(tiny.used_bytes(), 0);
        let cancelled = TerrainReadControl::new(128 * 1024 * 1024).unwrap();
        cancelled.cancel();
        assert!(matches!(
            grid_memory_bound(&path, &cancelled),
            Err(TerrainReadError::Cancelled)
        ));
        assert_eq!(cancelled.used_bytes(), 0);

        let oversized = directory.path().join("oversized-block.tif");
        let options = RasterCreationOptions::from_iter([
            "TILED=YES",
            "BLOCKXSIZE=2048",
            "BLOCKYSIZE=2048",
            "SPARSE_OK=YES",
        ]);
        drop(
            driver
                .create_with_band_type_with_options::<f64, _>(&oversized, 2048, 2048, 1, &options)
                .unwrap(),
        );
        assert!(grid_memory_bound(&oversized, &control).is_err());
        let unsupported = directory.path().join("unsupported.grid");
        std::fs::write(&unsupported, b"not a TIFF grid").unwrap();
        assert!(grid_memory_bound(&unsupported, &control).is_err());
        assert_eq!(control.used_bytes(), 0);
    }
}
