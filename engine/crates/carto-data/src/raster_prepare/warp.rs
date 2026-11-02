//! Use GDAL's bounded chunk-and-warp executor with the actual pinned PROJ
//! object. A second CRS-to-CRS discovery inside GDAL would lose the reviewed
//! operation, its axis normalization and its immutable grid-resource leases.
use super::*;
use gdal::DriverManager;
use gdal::raster::RasterCreationOptions;
use std::{
    ffi::{c_int, c_void},
    ptr, slice,
};

struct WarpContext<'a> {
    projection: projection::Projection,
    source: [f64; 6],
    source_inverse: [f64; 6],
    target: [f64; 6],
    target_inverse: [f64; 6],
    control: &'a TerrainReadControl,
    progress: &'a dyn Fn(f64),
    band_index: usize,
    band_count: usize,
    failed: bool,
}

fn inverse(affine: &[f64; 6]) -> Result<[f64; 6]> {
    let mut result = [0.; 6];
    // SAFETY: both arrays contain the six coefficients required by GDAL.
    if unsafe { gdal_sys::GDALInvGeoTransform(affine.as_ptr(), result.as_mut_ptr()) } == 0
        || result.iter().any(|v| !v.is_finite())
    {
        return Err(fail("Raster grid has a singular or nonfinite affine"));
    }
    Ok(result)
}
fn apply(g: &[f64; 6], x: f64, y: f64) -> (f64, f64) {
    ((g[1] * x + g[2] * y) + g[0], (g[4] * x + g[5] * y) + g[3])
}

unsafe extern "C" fn transform(
    arg: *mut c_void,
    back: c_int,
    n: c_int,
    x: *mut f64,
    y: *mut f64,
    _z: *mut f64,
    ok: *mut c_int,
) -> c_int {
    if n <= 0 {
        return 1;
    }
    if arg.is_null() || x.is_null() || y.is_null() || ok.is_null() {
        return 0;
    }
    // SAFETY: the single-threaded GDAL warp owns these n-element arrays for
    // the callback, and its private context lives until the operation is freed.
    let (ctx, x, y, ok) = unsafe {
        (
            &mut *arg.cast::<WarpContext>(),
            slice::from_raw_parts_mut(x, n as usize),
            slice::from_raw_parts_mut(y, n as usize),
            slice::from_raw_parts_mut(ok, n as usize),
        )
    };
    if ctx.control.check_cancelled().is_err() {
        return 0;
    }
    let reverse = back != 0;
    let (before, after) = if reverse {
        (&ctx.target, &ctx.source_inverse)
    } else {
        (&ctx.source, &ctx.target_inverse)
    };
    for (x, y) in x.iter_mut().zip(y.iter_mut()) {
        (*x, *y) = apply(before, *x, *y);
    }
    // The fixed operation runs from target CRS to source CRS.
    let complete = ctx.projection.transform_world_batch(!reverse, x, y);
    for ((x, y), ok) in x.iter_mut().zip(y).zip(ok) {
        (*x, *y) = apply(after, *x, *y);
        *ok = c_int::from(x.is_finite() && y.is_finite());
        if *ok == 0 {
            ctx.failed = true;
        }
    }
    if !complete {
        ctx.failed = true;
    }
    c_int::from(complete)
}

unsafe extern "C" fn progress(
    f: f64,
    _message: *const std::ffi::c_char,
    data: *mut c_void,
) -> c_int {
    // SAFETY: same lifetime as transform(), on the same worker.
    let ctx = unsafe { &*data.cast::<WarpContext>() };
    if ctx.control.check_cancelled().is_err() {
        return 0;
    }
    // A panicking host callback must not unwind across GDAL's C stack.
    c_int::from(
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            (ctx.progress)(0.7 * (ctx.band_index as f64 + f.clamp(0., 1.)) / ctx.band_count as f64)
        }))
        .is_ok(),
    )
}

struct WarpOptions(*mut gdal_sys::GDALWarpOptions);
impl Drop for WarpOptions {
    fn drop(&mut self) {
        unsafe { gdal_sys::GDALDestroyWarpOptions(self.0) }
    }
}
struct WarpOperation(gdal_sys::GDALWarpOperationH);
impl Drop for WarpOperation {
    fn drop(&mut self) {
        unsafe { gdal_sys::GDALDestroyWarpOperation(self.0) }
    }
}

pub(super) fn run(
    plan: &RasterPreparationPlan,
    src: &Dataset,
    path: &Path,
    control: &TerrainReadControl,
    on_progress: &dyn Fn(f64),
) -> Result<Dataset> {
    let [w, h] = plan.info.grid.size;
    let n = plan.info.bands.len();
    let coverage = plan.spec.alpha == RasterAlphaPolicy::Coverage;
    let target = plan.info.grid.affine;
    let source = plan.info.source_affine;
    let mut dst = DriverManager::get_driver_by_name("GTiff")?
        .create_with_band_type_with_options::<f64, _>(
            path,
            w as usize,
            h as usize,
            if coverage { n * 2 } else { n },
            &RasterCreationOptions::from_iter([
                "TILED=YES",
                "INTERLEAVE=BAND",
                "SPARSE_OK=TRUE",
                "BIGTIFF=IF_SAFER",
                "COMPRESS=DEFLATE",
                "PREDICTOR=3",
                "NUM_THREADS=1",
            ]),
        )?;
    dst.set_geo_transform(&target)?;
    dst.set_projection(&raster::crs_wkt(&plan.spec.grid.crs.to_auth_string())?)?;
    let mut ctx = WarpContext {
        projection: projection::Projection::open(
            &plan.info.operation,
            [0., 1., 0., 0., 0., 1.],
            control,
        )
        .map_err(fail)?,
        source,
        target,
        source_inverse: inverse(&source)?,
        target_inverse: inverse(&target)?,
        control,
        progress: on_progress,
        band_index: 0,
        band_count: n,
        failed: false,
    };
    for (i, band) in plan.info.bands.iter().enumerate() {
        control.check_cancelled().map_err(fail)?;
        ctx.band_index = i;
        if !coverage {
            dst.rasterband(i + 1)?.set_no_data_value(Some(f64::NAN))?;
        }
        // SAFETY: GDAL allocates and frees its own options, including the
        // default 1-entry band arrays. Source, destination and both callbacks
        // outlive the synchronous single-threaded operation.
        unsafe {
            let p = gdal_sys::GDALCreateWarpOptions();
            if p.is_null() {
                return Err(fail("GDAL could not allocate analytical warp options"));
            }
            let _options = WarpOptions(p);
            gdal_sys::GDALWarpInitDefaultBandMapping(p, 1);
            *(*p).panSrcBands = band.source_band as c_int;
            *(*p).panDstBands = i as c_int + 1;
            (*p).hSrcDS = src.c_dataset();
            (*p).hDstDS = dst.c_dataset();
            (*p).dfWarpMemoryLimit = 32. * 1024. * 1024.;
            (*p).eWorkingDataType = gdal_sys::GDALDataType::GDT_Float64;
            (*p).eResampleAlg = match plan.sampling {
                RasterInterpolation::Nearest => gdal_sys::GDALResampleAlg::GRA_NearestNeighbour,
                RasterInterpolation::Bilinear => gdal_sys::GDALResampleAlg::GRA_Bilinear,
            };
            if let Some(missing) = band.nodata {
                let value = match missing {
                    RasterMissing::Nan => f64::NAN,
                    RasterMissing::Value { value } => value,
                };
                gdal_sys::GDALWarpInitSrcNoDataReal(p, value);
            }
            // GDAL blends partial source alpha into the destination pixel. With
            // an empty NaN buffer even a zero destination weight gives 0*NaN.
            // A separate zero-initialized density plane per output band keeps
            // valid fractional coverage numerically distinct from missing data.
            if coverage {
                (*p).nDstAlphaBand = (n + i + 1) as c_int;
            } else {
                gdal_sys::GDALWarpInitDstNoDataReal(p, f64::NAN);
            }
            if plan.spec.alpha == RasterAlphaPolicy::Coverage
                && plan.alpha_band != Some(band.source_band)
            {
                (*p).nSrcAlphaBand = plan.alpha_band.unwrap_or(0) as c_int;
            }
            for (name, value) in [
                (c"INIT_DEST", if coverage { c"0" } else { c"NO_DATA" }),
                (c"NUM_THREADS", c"1"),
                (c"OPTIMIZE_SIZE", c"FALSE"),
            ] {
                (*p).papszWarpOptions =
                    gdal_sys::CSLSetNameValue((*p).papszWarpOptions, name.as_ptr(), value.as_ptr());
            }
            (*p).pfnTransformer = Some(transform);
            (*p).pTransformerArg = ptr::from_mut(&mut ctx).cast();
            (*p).pfnProgress = Some(progress);
            (*p).pProgressArg = ptr::from_mut(&mut ctx).cast();
            let op = gdal_sys::GDALCreateWarpOperation(p);
            if op.is_null() {
                return Err(fail("GDAL refused the declared warp bands or masks"));
            }
            let _operation = WarpOperation(op);
            let status = gdal_sys::GDALChunkAndWarpImage(op, 0, 0, w as c_int, h as c_int);
            control.check_cancelled().map_err(fail)?;
            if ctx.failed {
                return Err(fail(
                    "Georeferencing failed within the pinned horizontal operation; check grid coverage and local projection resources",
                ));
            }
            if status != gdal_sys::CPLErr::CE_None {
                return Err(fail("GDAL could not finish the staged raster warp"));
            }
        }
    }
    dst.flush_cache()?;
    Ok(dst)
}
