use std::collections::VecDeque;
use std::ffi::{c_char, c_void};
use std::path::Path;
use std::sync::Arc;

use carto_core::Crs;
use carto_core::terrain::{
    TerrainAssumption, TerrainBand, TerrainNodata, TerrainSampleType, TerrainSource,
    TerrainSourceId, VerticalReference, VerticalUnit,
};
use carto_terrain::{TerrainMemoryReservation, TerrainReadControl, TerrainReadError};
use gdal::Dataset;
use gdal::raster::{ColorInterpretation, GdalDataType, GdalType, RasterBand};

use super::range_vsi::RemoteObject;
use super::util::{QuietErrors, ThreadOption};
use super::{
    HeightStatistics, Result, StatsMode, TerrainSourceInfo, TerrainSourceRequest, checked_len,
    invalid,
};

#[derive(Clone, Copy)]
struct NativeWindow {
    x: u64,
    y: u64,
    width: usize,
    height: usize,
}

struct Block {
    x: u64,
    y: u64,
    width: usize,
    height: usize,
    values: Vec<f64>,
    valid: Vec<bool>,
    _memory: TerrainMemoryReservation,
}

/// Dataset/transform instances are deliberately worker-owned, never shared.
pub(crate) struct NativeRaster {
    pub dataset: Dataset,
    pub info: TerrainSourceInfo,
    remote: Option<Arc<RemoteObject>>,
    cache: VecDeque<Block>,
    block_size: [usize; 2],
    native_scratch_bytes: u64,
    control: TerrainReadControl,
}
impl NativeRaster {
    pub fn open(
        path: &Path,
        remote: Option<Arc<RemoteObject>>,
        request: &TerrainSourceRequest,
        native_scratch_bytes: u64,
        control: &TerrainReadControl,
    ) -> Result<Self> {
        control.check_cancelled()?;
        crate::raster::configure_gdal();
        let _quiet = QuietErrors::new();
        let _directory = ThreadOption::set(
            "GDAL_DISABLE_READDIR_ON_OPEN",
            if remote.is_some() {
                "EMPTY_DIR"
            } else {
                "FALSE"
            },
        )?;
        let _python = ThreadOption::set("GDAL_VRT_ENABLE_PYTHON", "NO")?;
        let dataset = Dataset::open_ex(
            path,
            gdal::DatasetOptions {
                open_flags: gdal::GdalOpenFlags::GDAL_OF_READONLY
                    | gdal::GdalOpenFlags::GDAL_OF_RASTER,
                allowed_drivers: Some(if remote.is_some() {
                    &["GTiff"]
                } else {
                    &["GTiff", "VRT"]
                }),
                open_options: Some(&["NUM_THREADS=1"]),
                ..Default::default()
            },
        )
        .map_err(|_| {
            remote
                .as_ref()
                .and_then(|r| r.check().err())
                .unwrap_or_else(|| {
                    invalid("could not open numeric GeoTIFF/COG or VRT elevation source")
                })
        })?;
        if let Some(remote) = &remote {
            remote.check()?;
        }
        let info = inspect_dataset(&dataset, request)?;
        let band = dataset
            .rasterband(request.band as usize)
            .map_err(|_| invalid("selected elevation band is unavailable"))?;
        let (bw, bh) = band.block_size();
        // A small requested window may still require native decompression of
        // an enormous strip. Refuse that hidden allocation before RasterIO.
        let native_bytes = band.band_type().bytes() as u64;
        checked_len(bw as u64, bh as u64, native_bytes.max(1), control)?;
        // Our decoded windows are independent of native block layout. Reading
        // exact samples at 1:1 never asks GDAL for imagery resampling/overviews.
        let block_size = [bw.clamp(1, 256), bh.clamp(1, 256)];
        Ok(Self {
            dataset,
            info,
            remote,
            cache: VecDeque::new(),
            block_size,
            native_scratch_bytes,
            control: control.clone(),
        })
    }
    pub fn check(&self) -> Result<()> {
        self.control.check_cancelled()?;
        if let Some(remote) = &self.remote {
            remote.check()?;
        }
        Ok(())
    }
    pub fn sample(&mut self, x: i64, y: i64) -> Result<Option<f64>> {
        self.check()?;
        let [width, height] = self.info.source.size.expect("inspected raster dimensions");
        if x < 0 || y < 0 || x as u64 >= width || y as u64 >= height {
            return Ok(None);
        }
        let (x, y) = (x as u64, y as u64);
        let bx = x / self.block_size[0] as u64 * self.block_size[0] as u64;
        let by = y / self.block_size[1] as u64 * self.block_size[1] as u64;
        let index = if let Some(i) = self.cache.iter().position(|b| b.x == bx && b.y == by) {
            i
        } else {
            while self.cache.len() >= 8 {
                self.cache.pop_back();
            }
            // Evict our retained decoded values before failing an allocation;
            // cache warmth must never decide whether a valid request fits.
            let w = (width - bx).min(self.block_size[0] as u64) as usize;
            let h = (height - by).min(self.block_size[1] as u64) as usize;
            let required = self
                .native_bytes(bx, by, w, h)?
                .checked_add((w * h * 17) as u64)
                .ok_or_else(|| invalid("decoded block scratch overflow"))?;
            while !self.cache.is_empty() && self.control.check_bytes(required).is_err() {
                self.cache.pop_back();
            }
            if self.control.check_bytes(required).is_err()
                && let Some(remote) = &self.remote
            {
                remote.clear_cache();
            }
            let first = self
                .read_block(bx, by, w, h)
                .map_err(|error| self.check().err().unwrap_or(error));
            let block = if matches!(first, Err(TerrainReadError::BudgetExceeded { .. })) {
                self.clear_cache();
                self.read_block(bx, by, w, h)
                    .map_err(|error| self.check().err().unwrap_or(error))?
            } else {
                first?
            };
            self.cache.push_front(block);
            0
        };
        if index != 0 {
            let block = self.cache.remove(index).expect("known block");
            self.cache.push_front(block);
        }
        let block = &self.cache[0];
        let row = (y - block.y) as usize;
        debug_assert!(row < block.height);
        let i = row * block.width + (x - block.x) as usize;
        Ok(block.valid[i].then_some(block.values[i]))
    }
    pub(crate) fn clear_cache(&mut self) {
        self.cache.clear();
        if let Some(remote) = &self.remote {
            remote.clear_cache();
        }
    }
    fn native_bytes(&self, x: u64, y: u64, width: usize, height: usize) -> Result<u64> {
        if self.info.driver == "VRT" {
            Ok(self.native_scratch_bytes)
        } else {
            tiff_scratch(&self.dataset, Some((x, y, width, height)), &self.control)
        }
    }
    fn read_block(&self, x: u64, y: u64, width: usize, height: usize) -> Result<Block> {
        let _native_memory = self
            .control
            .reserve_bytes(self.native_bytes(x, y, width, height)?)?;
        // GDAL VRT sourced bands recursively flush their private source bands.
        // Drop on both success and error before releasing the scratch charge.
        let _flush = FlushCache(self.dataset.c_dataset());
        let count = checked_len(width as u64, height as u64, 9, &self.control)?;
        let memory = self.control.reserve_bytes((count * 9) as u64)?;
        let band = self
            .dataset
            .rasterband(self.info.source.band.band as usize)
            .map_err(|_| invalid("selected elevation band is unavailable"))?;
        let spec = &self.info.source.band;
        let metres = spec.vertical_unit.metres_per_unit().ok_or_else(|| {
            invalid(
                "source vertical unit is unknown; approve an explicit unit before reading heights",
            )
        })?;
        let _quiet = QuietErrors::new();
        let mut valid = super::filled_buffer(count, true)?;
        let window = NativeWindow {
            x,
            y,
            width,
            height,
        };
        let raw = match band.band_type() {
            GdalDataType::UInt8 => decode::<u8>(&band, window, spec, &mut valid, &self.control)?,
            GdalDataType::Int8 => decode::<i8>(&band, window, spec, &mut valid, &self.control)?,
            GdalDataType::UInt16 => decode::<u16>(&band, window, spec, &mut valid, &self.control)?,
            GdalDataType::Int16 => decode::<i16>(&band, window, spec, &mut valid, &self.control)?,
            GdalDataType::UInt32 => decode::<u32>(&band, window, spec, &mut valid, &self.control)?,
            GdalDataType::Int32 => decode::<i32>(&band, window, spec, &mut valid, &self.control)?,
            GdalDataType::UInt64 => decode::<u64>(&band, window, spec, &mut valid, &self.control)?,
            GdalDataType::Int64 => decode::<i64>(&band, window, spec, &mut valid, &self.control)?,
            GdalDataType::Float32 => decode::<f32>(&band, window, spec, &mut valid, &self.control)?,
            GdalDataType::Float64 => decode::<f64>(&band, window, spec, &mut valid, &self.control)?,
            _ => return Err(invalid("unsupported elevation sample type")),
        };
        let mut values = raw;
        let flags = band
            .mask_flags()
            .map_err(|_| invalid("could not inspect source validity mask"))?;
        if !flags.is_all_valid()
            && !(flags.is_nodata() && !flags.is_per_dataset() && !flags.is_alpha())
        {
            let mask = band
                .open_mask_band()
                .map_err(|_| invalid("could not open source validity mask"))?;
            let _mask_memory = self.control.reserve_bytes(count as u64)?;
            let bytes = read_typed::<u8>(&mask, x, y, width, height, &self.control)?;
            for (v, m) in valid.iter_mut().zip(bytes) {
                *v &= m != 0;
            }
        }
        for i in 0..count {
            if valid[i] {
                values[i] = (values[i] * spec.scale + spec.offset) * metres;
                if !values[i].is_finite() {
                    return Err(invalid("scaled elevation is nonfinite"));
                }
            } else {
                values[i] = f64::NAN;
            }
        }
        self.check()?;
        Ok(Block {
            x,
            y,
            width,
            height,
            values,
            valid,
            _memory: memory,
        })
    }
    pub fn statistics(&mut self, mode: StatsMode) -> Result<Option<HeightStatistics>> {
        if mode == StatsMode::None {
            return Ok(None);
        }
        if self.info.source.band.vertical_unit == VerticalUnit::Unknown {
            return Ok(None);
        }
        let [width, height] = self.info.source.size.expect("inspected dimensions");
        let total = width
            .checked_mul(height)
            .ok_or_else(|| invalid("source size overflow"))?;
        let count = match mode {
            StatsMode::None => 0,
            StatsMode::Full => total,
            StatsMode::Sampled { max_samples } if max_samples > 0 && max_samples <= 1_000_000 => {
                total.min(max_samples as u64)
            }
            _ => return Err(invalid("sample count must be 1..=1000000")),
        };
        let mut stats = HeightStatistics {
            mode,
            sampled_positions: 0,
            valid_samples: 0,
            minimum_metres: None,
            maximum_metres: None,
            mean_metres: None,
        };
        let mut mean = 0.0;
        for i in 0..count {
            self.check()?;
            let position = if count <= 1 {
                total / 2
            } else {
                ((i as u128) * (total - 1) as u128 / (count - 1) as u128) as u64
            };
            stats.sampled_positions += 1;
            if let Some(value) =
                self.sample((position % width) as i64, (position / width) as i64)?
            {
                stats.valid_samples += 1;
                stats.minimum_metres = Some(stats.minimum_metres.map_or(value, |v| v.min(value)));
                stats.maximum_metres = Some(stats.maximum_metres.map_or(value, |v| v.max(value)));
                let weight = 1.0 / stats.valid_samples as f64;
                let difference = value - mean;
                mean = if difference.is_finite() {
                    mean + difference * weight
                } else {
                    mean * (1.0 - weight) + value * weight
                };
                if !mean.is_finite() {
                    return Err(invalid("height statistics exceed finite numeric range"));
                }
            }
        }
        stats.mean_metres = (stats.valid_samples > 0).then_some(mean);
        Ok(Some(stats))
    }
}

fn inspect_dataset(dataset: &Dataset, request: &TerrainSourceRequest) -> Result<TerrainSourceInfo> {
    if request.band == 0 || request.band as usize > dataset.raster_count() {
        return Err(invalid("selected numeric band does not exist"));
    }
    let band = dataset
        .rasterband(request.band as usize)
        .map_err(|_| invalid("selected numeric band unavailable"))?;
    if !matches!(
        band.color_interpretation(),
        ColorInterpretation::Undefined | ColorInterpretation::GrayIndex
    ) {
        return Err(invalid(
            "selected band is a color/alpha channel; configure a packed terrain encoding explicitly",
        ));
    }
    let sample_type = match band.band_type() {
        GdalDataType::UInt8 => TerrainSampleType::UInt8,
        GdalDataType::Int8 => TerrainSampleType::Int8,
        GdalDataType::UInt16 => TerrainSampleType::UInt16,
        GdalDataType::Int16 => TerrainSampleType::Int16,
        GdalDataType::UInt32 => TerrainSampleType::UInt32,
        GdalDataType::Int32 => TerrainSampleType::Int32,
        GdalDataType::UInt64 => TerrainSampleType::UInt64,
        GdalDataType::Int64 => TerrainSampleType::Int64,
        GdalDataType::Float32 => TerrainSampleType::Float32,
        GdalDataType::Float64 => TerrainSampleType::Float64,
        _ => {
            return Err(invalid(
                "unsupported complex or unknown numeric sample type",
            ));
        }
    };
    let nodata = match sample_type {
        TerrainSampleType::UInt64 => band
            .no_data_value_u64()
            .map_or(TerrainNodata::None, TerrainNodata::UInt64),
        TerrainSampleType::Int64 => band
            .no_data_value_i64()
            .map_or(TerrainNodata::None, TerrainNodata::Int64),
        _ => match band.no_data_value() {
            None => TerrainNodata::None,
            Some(v) if v.is_nan() => TerrainNodata::Nan,
            Some(v) if v.is_finite() => TerrainNodata::Value(v),
            Some(_) => {
                return Err(invalid(
                    "nonfinite nodata sentinel is unsupported except NaN",
                ));
            }
        },
    };
    let raw_unit = band.unit();
    let detected = match raw_unit.trim().to_ascii_lowercase().as_str() {
        "m" | "metre" | "metres" | "meter" | "meters" => VerticalUnit::Metres,
        "ft" | "foot" | "feet" | "international foot" => VerticalUnit::InternationalFeet,
        "us survey foot" | "us_survey_foot" | "us survey feet" | "ft_us" => {
            VerticalUnit::UsSurveyFeet
        }
        _ => VerticalUnit::Unknown,
    };
    let mut provenance = request.provenance.clone();
    let vertical_unit = request.vertical_unit.unwrap_or(detected);
    if let Some(unit) = request.vertical_unit {
        provenance.assumptions.push(TerrainAssumption {
            field: "vertical_unit".into(),
            value: format!("{unit:?}"),
            reason: "explicit caller-approved unit override".into(),
        });
    }
    let detected_srs = dataset.spatial_ref().ok();
    // GDAL stores coordinate epoch separately from the CRS. Even WKT2 export
    // drops it, so reject before serialization or a caller's CRS override can
    // turn a time-dependent dataset into apparently static coordinates.
    if detected_srs
        .as_ref()
        .is_some_and(|srs| unsafe { gdal_sys::OSRGetCoordinateEpoch(srs.to_c_hsrs()) != 0.0 })
    {
        return Err(TerrainReadError::InvalidTransform(
            "epoch-tagged elevation dataset requires explicit epoch support".into(),
        ));
    }
    let detected_definition = detected_srs
        .as_ref()
        .map(super::projection::wkt2)
        .transpose()?;
    let horizontal_crs = if let Some(crs) = &request.horizontal_crs {
        provenance.assumptions.push(TerrainAssumption {
            field: "horizontal_crs".into(),
            value: crs.to_auth_string(),
            reason: "explicit caller-approved CRS override".into(),
        });
        Some(crs.clone())
    } else {
        detected_definition
            .clone()
            .map(|definition| Crs::Proj { definition })
    };
    let vertical_reference = match (&detected_srs, detected_definition) {
        (Some(srs), Some(name)) if srs.is_compound() || srs.is_vertical() => {
            VerticalReference::Named { name }
        }
        _ => VerticalReference::Unknown,
    };
    let size = dataset.raster_size();
    let scale = band.scale().unwrap_or(1.0);
    let offset = band.offset().unwrap_or(0.0);
    if !scale.is_finite() || !offset.is_finite() {
        return Err(invalid("band scale/offset must be finite"));
    }
    let mut warnings = Vec::new();
    if vertical_unit == VerticalUnit::Unknown {
        warnings.push("Source vertical unit is unknown; approve an explicit unit before preparing or reporting metre statistics.".into());
    }
    if horizontal_crs.is_none() {
        warnings.push("Source CRS is unknown; approve its horizontal CRS before preparing.".into());
    }
    let geo_transform = dataset.geo_transform().ok();
    if geo_transform.is_none() {
        warnings.push(
            "Source has no affine georeferencing; ground-coordinate preparation is unavailable."
                .into(),
        );
    }
    Ok(TerrainSourceInfo {
        source: TerrainSource {
            id: TerrainSourceId::new(),
            location: request.location.clone(),
            revision: None,
            horizontal_crs,
            geo_transform,
            size: Some([size.0 as u64, size.1 as u64]),
            band: TerrainBand {
                band: request.band,
                sample_type: Some(sample_type),
                scale,
                offset,
                nodata,
                vertical_unit,
                vertical_reference,
            },
            provenance,
            preparation: None,
        },
        driver: dataset.driver().short_name(),
        raw_unit,
        statistics: None,
        warnings,
    })
}

trait Raw: Copy + Default + GdalType {
    fn number(self) -> f64;
    fn missing(self, nodata: TerrainNodata) -> bool;
}
macro_rules! ordinary {($($t:ty),*)=>{$(impl Raw for $t {
    fn number(self)->f64{self as f64}
    fn missing(self,n:TerrainNodata)->bool { let v=self as f64; !v.is_finite() || match n { TerrainNodata::Value(s)=>v==s,TerrainNodata::Int64(s)=>v==s as f64,TerrainNodata::UInt64(s)=>v==s as f64,TerrainNodata::Nan=>v.is_nan(),TerrainNodata::None=>false } }
})*};}
ordinary!(u8, i8, u16, i16, u32, i32, f32, f64);
impl Raw for u64 {
    fn number(self) -> f64 {
        self as f64
    }
    fn missing(self, n: TerrainNodata) -> bool {
        matches!(n,TerrainNodata::UInt64(v) if self==v)
    }
}
impl Raw for i64 {
    fn number(self) -> f64 {
        self as f64
    }
    fn missing(self, n: TerrainNodata) -> bool {
        matches!(n,TerrainNodata::Int64(v) if self==v)
    }
}
fn decode<T: Raw>(
    band: &RasterBand<'_>,
    window: NativeWindow,
    spec: &TerrainBand,
    valid: &mut [bool],
    control: &TerrainReadControl,
) -> Result<Vec<f64>> {
    let NativeWindow {
        x,
        y,
        width,
        height,
    } = window;
    let _raw_memory = control.reserve_bytes((width * height * size_of::<T>()) as u64)?;
    let raw = read_typed::<T>(band, x, y, width, height, control)?;
    let mut values = super::buffer(raw.len())?;
    for (i, value) in raw.into_iter().enumerate() {
        valid[i] = !value.missing(spec.nodata);
        values.push(value.number());
    }
    Ok(values)
}
unsafe extern "C" fn progress(_: f64, _: *const c_char, user: *mut c_void) -> i32 {
    if user.is_null() {
        return 0;
    }
    i32::from(
        unsafe { &*user.cast::<TerrainReadControl>() }
            .check_cancelled()
            .is_ok(),
    )
}
fn read_typed<T: Copy + Default + GdalType>(
    band: &RasterBand<'_>,
    x: u64,
    y: u64,
    width: usize,
    height: usize,
    control: &TerrainReadControl,
) -> Result<Vec<T>> {
    control.check_cancelled()?;
    let mut values = super::filled_buffer(width * height, T::default())?;
    let mut options = gdal_sys::GDALRasterIOExtraArg {
        nVersion: 1,
        eResampleAlg: gdal_sys::GDALRIOResampleAlg::GRIORA_NearestNeighbour,
        pfnProgress: Some(progress),
        pProgressData: (control as *const TerrainReadControl).cast_mut().cast(),
        bFloatingPointWindowValidity: 0,
        dfXOff: 0.0,
        dfYOff: 0.0,
        dfXSize: 0.0,
        dfYSize: 0.0,
        bUseOnlyThisScale: 1,
        bOperateInBufType: 0,
    };
    let bx = i32::try_from(x).map_err(|_| invalid("source pixel exceeds GDAL addressing"))?;
    let by = i32::try_from(y).map_err(|_| invalid("source pixel exceeds GDAL addressing"))?;
    let bw =
        i32::try_from(width).map_err(|_| invalid("source block width exceeds GDAL addressing"))?;
    let bh = i32::try_from(height)
        .map_err(|_| invalid("source block height exceeds GDAL addressing"))?;
    let result = unsafe {
        gdal_sys::GDALRasterIOEx(
            band.c_rasterband(),
            gdal_sys::GDALRWFlag::GF_Read,
            bx,
            by,
            bw,
            bh,
            values.as_mut_ptr().cast(),
            bw,
            bh,
            T::gdal_ordinal(),
            0,
            0,
            &mut options,
        )
    };
    control.check_cancelled()?;
    if result != gdal_sys::CPLErr::CE_None {
        return Err(TerrainReadError::Io(
            "native elevation block read failed".into(),
        ));
    }
    Ok(values)
}

/// Conservative bound for a 256-square exact native request: all intersected
/// blocks, a second codec/input workspace, internal mask and small codec state.
/// A VRT sums its bounded leaf graph before any reading; large graphs can be
/// explicitly refused by a small job cap instead of changing output validity.
pub(crate) fn scratch_bound(path: &Path, control: &TerrainReadControl) -> Result<u64> {
    let _quiet = QuietErrors::new();
    let _directory = ThreadOption::set("GDAL_DISABLE_READDIR_ON_OPEN", "EMPTY_DIR")?;
    let dataset = Dataset::open_ex(
        path,
        gdal::DatasetOptions {
            open_flags: gdal::GdalOpenFlags::GDAL_OF_READONLY | gdal::GdalOpenFlags::GDAL_OF_RASTER,
            allowed_drivers: Some(&["GTiff"]),
            open_options: Some(&["NUM_THREADS=1"]),
            ..Default::default()
        },
    )
    .map_err(|_| invalid("could not inspect bounded native TIFF block layout"))?;
    tiff_scratch(&dataset, None, control)
}
fn tiff_scratch(
    dataset: &Dataset,
    window: Option<(u64, u64, usize, usize)>,
    control: &TerrainReadControl,
) -> Result<u64> {
    let mut bytes = 64 * 1024u64;
    for index in 1..=dataset.raster_count() {
        control.check_cancelled()?;
        let band = dataset
            .rasterband(index)
            .map_err(|_| invalid("native TIFF band unavailable"))?;
        let (bw, bh) = band.block_size();
        if bw == 0 || bh == 0 {
            return Err(invalid("native TIFF has invalid block dimensions"));
        }
        // Pixel-interleaved TIFF decoders may decode every band even when
        // RasterIO requests one; account all sample planes conservatively.
        let blocks = if let Some((x, y, width, height)) = window {
            ((x + width as u64 - 1) / (bw as u64) - x / (bw as u64) + 1)
                * ((y + height as u64 - 1) / (bh as u64) - y / (bh as u64) + 1)
        } else {
            (256u64.div_ceil(bw as u64) + 1) * (256u64.div_ceil(bh as u64) + 1)
        };
        let size = (bw as u64)
            .checked_mul(bh as u64)
            .and_then(|n| n.checked_mul((band.band_type().bytes() as u64).max(1) + 1))
            .and_then(|n| n.checked_mul(blocks))
            .and_then(|n| n.checked_mul(2))
            .ok_or_else(|| invalid("native TIFF scratch bound overflow"))?;
        bytes = bytes
            .checked_add(size)
            .ok_or_else(|| invalid("native TIFF scratch bound overflow"))?;
    }
    Ok(bytes)
}
struct FlushCache(gdal_sys::GDALDatasetH);
impl Drop for FlushCache {
    fn drop(&mut self) {
        unsafe { gdal_sys::GDALFlushCache(self.0) };
    }
}
