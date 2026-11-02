use super::*;
use gdal::{
    DriverManager,
    raster::{Buffer, GdalType, RasterCreationOptions},
    vector::{Geometry, OGRwkbGeometryType},
};
const TILE: usize = 256;

pub(super) fn polygon(spec: &RasterPreparation) -> Result<Option<Geometry>> {
    let Some(wkt) = &spec.polygon_wkt else {
        return Ok(None);
    };
    let geom = Geometry::from_wkt(wkt)?;
    if !matches!(
        geom.geometry_type(),
        OGRwkbGeometryType::wkbPolygon | OGRwkbGeometryType::wkbMultiPolygon
    ) || geom.is_empty()
        || !geom.is_valid()
    {
        return Err(fail(
            "Mask must be a nonempty, valid XY polygon or multipolygon in the target CRS",
        ));
    }
    let bbox = geom.envelope();
    if ![bbox.MinX, bbox.MinY, bbox.MaxX, bbox.MaxY]
        .iter()
        .all(|v| v.is_finite())
    {
        return Err(fail("Polygon mask has nonfinite coordinates"));
    }
    Ok(Some(geom))
}

fn create<T: GdalType>(
    path: &Path,
    size: [u32; 2],
    bands: usize,
    floating: bool,
) -> Result<Dataset> {
    let predictor = if floating {
        "PREDICTOR=3"
    } else {
        "PREDICTOR=2"
    };
    Ok(
        DriverManager::get_driver_by_name("GTiff")?.create_with_band_type_with_options::<T, _>(
            path,
            size[0] as usize,
            size[1] as usize,
            bands,
            &RasterCreationOptions::from_iter([
                "TILED=YES",
                "BLOCKXSIZE=256",
                "BLOCKYSIZE=256",
                "INTERLEAVE=BAND",
                "BIGTIFF=IF_SAFER",
                "COMPRESS=DEFLATE",
                "NUM_THREADS=1",
                predictor,
            ]),
        )?,
    )
}
fn mask_tile(
    poly: &Geometry,
    affine: [f64; 6],
    x: usize,
    y: usize,
    w: usize,
    h: usize,
) -> Result<Vec<u8>> {
    let mut mask =
        DriverManager::get_driver_by_name("MEM")?.create_with_band_type::<u8, _>("", w, h, 1)?;
    let mut g = affine;
    g[0] = (x as f64).mul_add(g[1], g[0]);
    g[3] = (y as f64).mul_add(g[5], g[3]);
    mask.set_geo_transform(&g)?;
    gdal::raster::rasterize(&mut mask, &[1], std::slice::from_ref(poly), &[1.], None)?;
    Ok(mask
        .rasterband(1)?
        .read_band_as::<u8>()?
        .into_shape_and_vec()
        .1)
}

pub(super) fn convert(
    plan: &RasterPreparationPlan,
    src: &Dataset,
    work: &Dataset,
    path: &Path,
    control: &TerrainReadControl,
    progress: &dyn Fn(f64),
) -> Result<Vec<BandResult>> {
    let size = plan.info.grid.size;
    let n = plan.info.bands.len();
    let mut out = match plan.spec.output_type {
        RasterSampleType::Uint8 => create::<u8>(path, size, n, false)?,
        RasterSampleType::Uint16 => create::<u16>(path, size, n, false)?,
        RasterSampleType::Int16 => create::<i16>(path, size, n, false)?,
        RasterSampleType::Uint32 => create::<u32>(path, size, n, false)?,
        RasterSampleType::Int32 => create::<i32>(path, size, n, false)?,
        RasterSampleType::Float32 => create::<f32>(path, size, n, true)?,
        RasterSampleType::Float64 => create::<f64>(path, size, n, true)?,
    };
    out.set_projection(&work.projection())?;
    out.set_geo_transform(&plan.info.grid.affine)?;
    let missing = match plan.spec.output_nodata {
        RasterMissing::Nan => f64::NAN,
        RasterMissing::Value { value } => value,
    };
    for (i, src_info) in plan.info.bands.iter().enumerate() {
        let mut dst = out.rasterband(i + 1)?;
        dst.set_no_data_value(Some(missing))?;
        if plan.spec.values == RasterValueMode::PreserveRaw {
            dst.set_scale(src_info.scale)?;
            dst.set_offset(src_info.offset)?;
        }
        dst.set_description(&src_info.description)?;
        let interp = src
            .rasterband(src_info.source_band as usize)?
            .color_interpretation();
        dst.set_color_interpretation(interp)?;
        let unit = CString::new(src_info.units.as_str()).map_err(fail)?;
        // SAFETY: GDAL copies a valid NUL-terminated unit string into the live band.
        if unsafe { gdal_sys::GDALSetRasterUnitType(dst.c_rasterband(), unit.as_ptr()) }
            != gdal_sys::CPLErr::CE_None
        {
            return Err(fail("Cannot preserve the band unit"));
        }
    }
    let poly = polygon(&plan.spec)?;
    let [w, h] = size.map(|v| v as usize);
    let mut results = vec![BandResult::default(); n];
    for y in (0..h).step_by(TILE) {
        for x in (0..w).step_by(TILE) {
            control.check_cancelled().map_err(fail)?;
            let (tw, th) = (TILE.min(w - x), TILE.min(h - y));
            let dims = (tw, th);
            let at = (x as isize, y as isize);
            let mask = poly
                .as_ref()
                .map(|poly| mask_tile(poly, plan.info.grid.affine, x, y, tw, th))
                .transpose()?;
            for (i, result) in results.iter_mut().enumerate() {
                let info = &plan.info.bands[i];
                let (_, mut values) = work
                    .rasterband(i + 1)?
                    .read_as::<f64>(at, dims, dims, None)?
                    .into_shape_and_vec();
                let density = if plan.spec.alpha == RasterAlphaPolicy::Coverage {
                    Some(
                        work.rasterband(n + i + 1)?
                            .read_as::<f64>(at, dims, dims, None)?,
                    )
                } else {
                    None
                };
                for (j, value) in values.iter_mut().enumerate() {
                    if value.is_nan()
                        || density.as_ref().is_some_and(|d| d.data()[j] <= 0.)
                        || mask.as_ref().is_some_and(|m| m[j] == 0)
                    {
                        *value = missing;
                        result.missing += 1;
                        continue;
                    }
                    let source_value = match plan.spec.values {
                        RasterValueMode::PreserveRaw => *value,
                        RasterValueMode::ApplyScaleOffset => value.mul_add(info.scale, info.offset),
                    };
                    let quantized=plan.spec.output_type.quantize(source_value).ok_or_else(||fail(format!("Band {} sample {} is outside the output datatype; choose a wider type",info.source_band,source_value)))?;
                    if quantized == missing {
                        return Err(fail(format!(
                            "Valid band {} value {quantized} collides with output nodata; choose another sentinel or a floating NaN",
                            info.source_band
                        )));
                    }
                    if quantized != source_value {
                        if !plan.spec.allow_rounding {
                            return Err(fail(format!(
                                "Band {} loses precision at output pixel ({}, {}); choose a wider type or allow and review rounding",
                                info.source_band,
                                x + j % tw,
                                y + j / tw
                            )));
                        }
                        result.rounded += 1;
                        result.max_rounding_error = result
                            .max_rounding_error
                            .max((source_value - quantized).abs());
                    }
                    result.stored_range = Some(
                        result
                            .stored_range
                            .map_or([quantized, quantized], |[lo, hi]| {
                                [lo.min(quantized), hi.max(quantized)]
                            }),
                    );
                    *value = quantized;
                    result.valid += 1;
                }
                out.rasterband(i + 1)?
                    .write(at, dims, &mut Buffer::new(dims, values))?;
            }
        }
        progress(0.7 + 0.29 * ((y + TILE).min(h) as f64 / h as f64));
    }
    out.flush_cache()?;
    out.close()?;
    Ok(results)
}
