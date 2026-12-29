//! Local single-file raster preparation. One worker, one output tile, eight
//! source windows and one strictly resolved transform for the entire grid.
use crate::{
    DataError,
    raster::{ThreadConfig, open_geotiff_only},
    terrain::projection,
};
use carto_core::{Crs, raster_preparation::*, terrain::ResolvedHorizontalOperation};
use carto_terrain::TerrainReadControl;
use gdal::{
    Dataset, DriverManager,
    raster::{Buffer, ColorInterpretation, RasterCreationOptions},
    spatial_ref::SpatialRef,
};
use std::{ffi::CString, path::Path};

pub mod cover;
pub mod sampling;
#[cfg(test)]
mod tests;
mod windows;

/// Allow for the source-window cache, one interleaved source block (at
/// most 16 MiB), destination buffers and temporary validity/alpha reads.
pub const WORKING_BYTES: u64 = 32 << 20;
type Result<T> = std::result::Result<T, DataError>;
fn invalid(error: impl std::fmt::Display) -> DataError {
    DataError::Other(error.to_string())
}

fn open(path: &Path) -> Result<Dataset> {
    if !path.is_absolute()
        || path
            .to_string_lossy()
            .get(..4)
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case("/vsi"))
        || !path.is_file()
        || !path
            .extension()
            .is_some_and(|s| matches!(s.to_ascii_lowercase().to_str(), Some("tif" | "tiff")))
    {
        return Err(invalid("Choose an existing local GeoTIFF layer"));
    }
    for suffix in [".msk", ".aux.xml", ".ovr"] {
        let mut companion = path.as_os_str().to_owned();
        companion.push(suffix);
        if Path::new(&companion).try_exists().map_err(invalid)? {
            return Err(invalid(
                "External masks, overviews and auxiliary metadata are unsupported. Use a self-contained GeoTIFF.",
            ));
        }
    }
    let _internal = ThreadConfig::set("GDAL_GEOREF_SOURCES", "INTERNAL");
    Ok(open_geotiff_only(path)?)
}

pub fn inspect(path: &Path) -> Result<RasterSourceFacts> {
    facts(&open(path)?)
}
fn facts(ds: &Dataset) -> Result<RasterSourceFacts> {
    let affine = ds.geo_transform()?;
    let srs = ds.spatial_ref()?;
    if srs.auth_name().as_deref() != Some("EPSG")
        || srs.auth_code()? <= 0
        || srs.axes_count() != 2
        || !(srs.is_projected() || srs.is_geographic())
        || !affine.iter().all(|n| n.is_finite())
        || affine[1] <= 0.
        || affine[5] >= 0.
        || affine[2] != 0.
        || affine[4] != 0.
        || !(1..=64).contains(&ds.raster_count())
    {
        return Err(invalid(
            "A north-up, EPSG-referenced GeoTIFF with 1 to 64 bands is required",
        ));
    }
    projection::reject_dynamic(&srs).map_err(invalid)?;
    let mut bands = vec![];
    for i in 1..=ds.raster_count() {
        let b = ds.rasterband(i)?;
        let (w, h) = b.block_size();
        let info = RasterBandFacts {
            band: i as u32,
            datatype: b.band_type().name(),
            nodata: b.no_data_value().map(|v| v.to_string()),
            scale: b.scale().unwrap_or(1.),
            offset: b.offset().unwrap_or(0.),
            unit: b.unit(),
            masked: !b.mask_flags()?.is_all_valid(),
            alpha: b.color_interpretation() == ColorInterpretation::AlphaBand,
        };
        if !matches!(
            info.datatype.as_str(),
            "Byte"
                | "UInt8"
                | "Int8"
                | "Int16"
                | "UInt16"
                | "Int32"
                | "UInt32"
                | "Float32"
                | "Float64"
        ) || b.color_table().is_some()
            || !info.scale.is_finite()
            || !info.offset.is_finite()
            || info.unit.len() > 128
            || w.saturating_mul(h).saturating_mul(ds.raster_count() * 8) > 16 << 20
        {
            return Err(invalid(format!(
                "Unsupported band {i}. Use numeric values up to 32-bit integers or 64-bit floats, no palette, finite scale/offset and source blocks under 16 MiB."
            )));
        }
        bands.push(info);
    }
    if bands.iter().filter(|b| b.alpha).count() > 1 {
        return Err(invalid("Multiple alpha bands are unsupported"));
    }
    let (w, h) = ds.raster_size();
    Ok(RasterSourceFacts {
        epsg: srs.auth_code()? as u32,
        size: [w as u32, h as u32],
        affine,
        bands,
    })
}

pub fn validate_input(input: &RasterSourceFacts, request: &RasterRequest) -> Result<u64> {
    let estimate = request.validate().map_err(invalid)?;
    if request
        .bands
        .iter()
        .any(|n| input.bands.get(*n as usize - 1).is_none_or(|b| b.alpha))
    {
        return Err(invalid(
            "Select existing non-alpha data bands. Alpha is read separately as validity.",
        ));
    }
    let target = SpatialRef::from_epsg(request.target_epsg)?;
    projection::reject_dynamic(&target).map_err(invalid)?;
    if target.axes_count() != 2 || !(target.is_geographic() || target.is_projected()) {
        return Err(invalid(
            "Choose a two-dimensional projected or geographic target CRS",
        ));
    }
    Ok(estimate)
}

pub struct Output {
    pub input: RasterSourceFacts,
    pub operation: Option<ResolvedHorizontalOperation>,
    pub valid_pixels: u64,
    pub rounded_samples: u64,
    pub ranges: Vec<[f64; 2]>,
    pub max_error: f64,
}

/// Write into a new location in a private staging directory. Callers own
/// removal of the entire staging directory on failure or cancellation.
pub fn prepare(
    path: &Path,
    dst: &Path,
    r: &RasterRequest,
    control: &TerrainReadControl,
    mut progress: impl FnMut(u64, u64),
) -> Result<Output> {
    let _reservation = control.reserve_bytes(WORKING_BYTES).map_err(invalid)?;
    let _single = ThreadConfig::set("GDAL_NUM_THREADS", "1");
    let _internal = ThreadConfig::set("GDAL_TIFF_INTERNAL_MASK", "YES");
    let ds = open(path)?;
    let input = facts(&ds)?;
    validate_input(&input, r)?;
    if dst.try_exists().map_err(invalid)? {
        return Err(invalid("The staging file already exists"));
    }
    let operation = if r.target_epsg == input.epsg {
        None
    } else {
        let target = Crs::Epsg {
            code: r.target_epsg,
        };
        let area = projection::locate_bounds(&target, r.extent()).map_err(invalid)?;
        Some(
            projection::resolve_in_area(
                &target,
                &Crs::Epsg { code: input.epsg },
                control,
                area,
                projection::Selection::WholeExtent,
            )
            .map_err(invalid)?
            .0,
        )
    };
    let projection = operation
        .as_ref()
        .map(|op| projection::Projection::open(op, input.affine, control))
        .transpose()
        .map_err(invalid)?;
    let mut result = Output {
        input,
        operation,
        valid_pixels: 0,
        rounded_samples: 0,
        max_error: 0.,
        ranges: vec![[f64::INFINITY, f64::NEG_INFINITY]; r.bands.len()],
    };
    let out = create(dst, r, &result.input)?;
    let mut source = windows::Windows::new(&ds, &result.input, r);
    let [width, height] = r.size;
    for y in (0..height).step_by(TILE as usize) {
        let h = (height - y).min(TILE);
        for x in (0..width).step_by(TILE as usize) {
            let w = (width - x).min(TILE);
            let n = (w * h) as usize;
            let mut values = vec![vec![r.nodata; n]; r.bands.len()];
            let mut mask = vec![0u8; n];
            for row in 0..h {
                control.check_cancelled().map_err(invalid)?;
                let py = r.origin[1] - (f64::from(y + row) + 0.5) * r.resolution[1];
                let crossings = r.polygon.as_ref().map(|ring| windows::crossings(ring, py));
                for col in 0..w {
                    let px = r.origin[0] + (f64::from(x + col) + 0.5) * r.resolution[0];
                    if crossings
                        .as_ref()
                        .is_some_and(|v| v.partition_point(|a| *a <= px) % 2 == 0)
                    {
                        continue;
                    }
                    let gt = result.input.affine;
                    let point = if let Some(p) = &projection {
                        p.processing_to_source([px, py]).map_err(invalid)?
                    } else {
                        [(px - gt[0]) / gt[1], (py - gt[3]) / gt[5]]
                    };
                    let Some(samples) = source.sample(point)? else {
                        continue;
                    };
                    let idx = (row * w + col) as usize;
                    mask[idx] = 255;
                    result.valid_pixels += 1;
                    for (i, &band) in r.bands.iter().enumerate() {
                        let b = &result.input.bands[band as usize - 1];
                        let raw = samples[i];
                        let v = if r.scaling == RasterScaling::Apply {
                            raw * b.scale + b.offset
                        } else {
                            raw
                        };
                        let stored=r.datatype.convert(v).ok_or_else(||invalid(format!("Band {band} value {v} exceeds the output range. Choose a wider type.")))?;
                        if stored == r.nodata {
                            return Err(invalid(format!(
                                "Nodata collides with valid band {band} value {stored}. Choose another sentinel."
                            )));
                        }
                        if stored != v {
                            if r.categorical {
                                return Err(invalid(
                                    "Category codes would lose precision. Choose a wider type.",
                                ));
                            }
                            result.rounded_samples += 1;
                            result.max_error = result.max_error.max((stored - v).abs());
                        }
                        let range = &mut result.ranges[i];
                        range[0] = range[0].min(stored);
                        range[1] = range[1].max(stored);
                        values[i][idx] = stored;
                    }
                }
            }
            let offset = (x as isize, y as isize);
            let shape = (w as usize, h as usize);
            for (i, v) in values.into_iter().enumerate() {
                out.rasterband(i + 1)?
                    .write(offset, shape, &mut Buffer::new(shape, v))?;
            }
            if r.write_mask {
                out.rasterband(1)?.open_mask_band()?.write(
                    offset,
                    shape,
                    &mut Buffer::new(shape, mask),
                )?;
            }
            progress(
                u64::from(y) * u64::from(width) + u64::from(x + w) * u64::from(h),
                u64::from(width) * u64::from(height),
            );
        }
    }
    out.close()?;
    control.check_cancelled().map_err(invalid)?;
    if result.valid_pixels == 0 {
        return Err(invalid(
            "No valid pixels in this crop. Check the grid, polygon and source masks.",
        ));
    }
    let reopened = open(dst)?;
    let written = facts(&reopened)?;
    if written.epsg != r.target_epsg
        || written.size != r.size
        || written.affine != r.affine()
        || written.bands.len() != r.bands.len()
        || r.write_mask && !reopened.rasterband(1)?.mask_flags()?.is_per_dataset()
        || written.bands.iter().zip(&r.bands).any(|(b, number)| {
            let original = &result.input.bands[*number as usize - 1];
            let (scale, offset) = if r.scaling == RasterScaling::Apply {
                (1., 0.)
            } else {
                (original.scale, original.offset)
            };
            b.unit != original.unit
                || b.scale != scale
                || b.offset != offset
                || b.alpha
                || b.nodata.as_deref().and_then(|s| s.parse::<f64>().ok()) != Some(r.nodata)
        })
    {
        return Err(invalid(
            "The written GeoTIFF failed grid or band metadata verification",
        ));
    }
    Ok(result)
}

fn create(dst: &Path, r: &RasterRequest, input: &RasterSourceFacts) -> Result<Dataset> {
    let driver = DriverManager::get_driver_by_name("GTiff")?;
    let options = RasterCreationOptions::from_iter([
        "TILED=YES",
        "BLOCKXSIZE=128",
        "BLOCKYSIZE=128",
        "COMPRESS=DEFLATE",
        "NUM_THREADS=1",
        "BIGTIFF=NO",
        "PHOTOMETRIC=MINISBLACK",
        "ALPHA=NO",
    ]);
    let [w, h] = r.size.map(|v| v as usize);
    let n = r.bands.len();
    let mut out = match r.datatype {
        RasterPrecision::UInt8 => {
            driver.create_with_band_type_with_options::<u8, _>(dst, w, h, n, &options)?
        }
        RasterPrecision::Int16 => {
            driver.create_with_band_type_with_options::<i16, _>(dst, w, h, n, &options)?
        }
        RasterPrecision::Float32 => {
            driver.create_with_band_type_with_options::<f32, _>(dst, w, h, n, &options)?
        }
        RasterPrecision::Float64 => {
            driver.create_with_band_type_with_options::<f64, _>(dst, w, h, n, &options)?
        }
    };
    out.set_geo_transform(&r.affine())?;
    out.set_spatial_ref(&SpatialRef::from_epsg(r.target_epsg)?)?;
    for (i, &band) in r.bands.iter().enumerate() {
        let info = &input.bands[band as usize - 1];
        let mut b = out.rasterband(i + 1)?;
        b.set_no_data_value(Some(r.nodata))?;
        if r.scaling == RasterScaling::Preserve {
            b.set_scale(info.scale)?;
            b.set_offset(info.offset)?;
        }
        if !info.unit.is_empty() {
            let unit = CString::new(info.unit.as_str()).map_err(invalid)?;
            // SAFETY: both the borrowed band handle and the unit string live
            // throughout the synchronous GDAL call, which copies the string.
            if unsafe { gdal_sys::GDALSetRasterUnitType(b.c_rasterband(), unit.as_ptr()) }
                != gdal_sys::CPLErr::CE_None
            {
                return Err(invalid("GDAL cannot preserve the source unit"));
            }
        }
    }
    if r.write_mask {
        out.rasterband(1)?.create_mask_band(true)?;
    }
    Ok(out)
}
