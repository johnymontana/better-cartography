//! Map imagery is a private, lossless band selection with an admitted affine and CRS.
use super::{
    FrozenIntake, IntakeCrs, IntakeFormat, IntakeLimits, offline::Offline, open_dataset, problem,
};
use crate::DataError;
use gdal::Dataset;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeSet,
    ffi::{CStr, CString, c_char, c_int, c_void},
    path::{Path, PathBuf},
    ptr,
};
use tempfile::TempDir;

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RasterSelection {
    pub member: String,
    /// One-based source bands, in the requested output order. Omitted keeps all.
    pub bands: Option<Vec<usize>>,
    pub missing_crs: Option<String>,
    /// Numeric bands retain source values, units and NoData; the first selected
    /// band displays as gray, with subsequent bands available for processing.
    #[serde(default)]
    pub display: RasterDisplay,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum RasterDisplay {
    #[default]
    Preserve,
    NumericBands,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct RasterMaterialization {
    pub member: String,
    pub bands: Vec<usize>,
    pub size: [usize; 2],
    pub transform: [f64; 6],
    pub crs: IntakeCrs,
    pub uncompressed_bytes: u64,
    pub display: RasterDisplay,
}

pub struct StagedIntakeRaster {
    directory: TempDir,
    pub manifest: RasterMaterialization,
}
impl StagedIntakeRaster {
    pub fn path(&self) -> PathBuf {
        self.directory.path().join("selected.tif")
    }
}

struct TranslateOptions(*mut gdal_sys::GDALTranslateOptions);
impl Drop for TranslateOptions {
    fn drop(&mut self) {
        unsafe { gdal_sys::GDALTranslateOptionsFree(self.0) }
    }
}

struct Progress<'a> {
    update: &'a mut dyn FnMut(f64) -> bool,
    cancelled: bool,
}
unsafe extern "C" fn tick(done: f64, _message: *const c_char, state: *mut c_void) -> c_int {
    // GDALTranslate is synchronous and GDAL_NUM_THREADS=1. Prevent unwinding into GDAL.
    let state = unsafe { &mut *state.cast::<Progress<'_>>() };
    if !state.cancelled {
        state.cancelled =
            !std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| (state.update)(done)))
                .unwrap_or(false);
    }
    i32::from(!state.cancelled)
}

pub(super) fn no_data(band: &gdal::raster::RasterBand<'_>) -> Option<String> {
    use gdal::raster::GdalDataType;
    match band.band_type() {
        GdalDataType::UInt64 => band.no_data_value_u64().map(|n| n.to_string()),
        GdalDataType::Int64 => band.no_data_value_i64().map(|n| n.to_string()),
        _ => band.no_data_value().map(|n| n.to_string()),
    }
}

impl FrozenIntake {
    pub fn prepare_raster(
        &self,
        selection: &RasterSelection,
        scratch: &Path,
        progress: &mut dyn FnMut(f64) -> bool,
    ) -> Result<StagedIntakeRaster, DataError> {
        self.prepare_raster_bounded(
            selection,
            scratch,
            IntakeLimits::default().total_bytes,
            progress,
        )
    }
    pub fn prepare_raster_bounded(
        &self,
        selection: &RasterSelection,
        scratch: &Path,
        remaining: u64,
        progress: &mut dyn FnMut(f64) -> bool,
    ) -> Result<StagedIntakeRaster, DataError> {
        let _offline = Offline::enter()?;
        let path = self.dataset_path(&selection.member)?;
        let format = IntakeFormat::of(&path)
            .filter(|f| f.is_raster())
            .ok_or_else(|| problem("Select a GeoTIFF or georeferenced image"))?;
        let source = open_dataset(&path, format, &mut || progress(0.0))?;
        let transform = source.geo_transform().map_err(|_| {
            problem("Raster has no map transform. Use Place Image in Layout for page artwork.")
        })?;
        let determinant = transform[1] * transform[5] - transform[2] * transform[4];
        if !transform.iter().all(|v| v.is_finite()) || !determinant.is_finite() || determinant == 0.
        {
            return Err(problem("Raster geotransform is non-finite or singular"));
        }
        let srs = match (
            self.raster_crs(&source, &selection.member)?,
            &selection.missing_crs,
        ) {
            (Some(s), None) => s,
            (None, Some(s)) => crate::vector::spatial_ref_without_io(s)
                .filter(|s| s.is_projected() || s.is_geographic())
                .ok_or_else(|| problem("Choose a self-contained geographic or projected CRS"))?,
            (None, None) => {
                return Err(problem("Choose a source CRS for this georeferenced raster"));
            }
            _ => {
                return Err(problem(
                    "Raster has a declared CRS; it cannot be relabelled",
                ));
            }
        };
        let count = source.raster_count();
        if count == 0 || count > 2048 {
            return Err(problem("Raster needs between one and 2048 source bands"));
        }
        let bands = selection
            .bands
            .clone()
            .unwrap_or_else(|| (1..=count).collect());
        if bands.is_empty()
            || bands.len() > count
            || bands.iter().any(|&b| b == 0 || b > count)
            || bands.iter().collect::<BTreeSet<_>>().len() != bands.len()
        {
            return Err(problem("Choose distinct valid one-based source bands"));
        }
        let [width, height] = source.raster_size().into();
        let first = source.rasterband(bands[0])?;
        let data_type = first.band_type();
        let sentinel = no_data(&first);
        let bytes = (width as u64)
            .checked_mul(height as u64)
            .and_then(|n| n.checked_mul(bands.len() as u64))
            .and_then(|n| n.checked_mul(u64::from(data_type.bits().div_ceil(8))))
            .filter(|n| *n > 0 && *n <= remaining.min(IntakeLimits::default().total_bytes))
            .ok_or_else(|| problem("Selected bands exceed the uncompressed raster byte budget"))?;
        // Translation and the content-addressed copy temporarily coexist.
        super::source::check_space(scratch, bytes.saturating_mul(2))?;
        let mut args = vec![
            "-of".into(),
            "GTiff".into(),
            "-co".into(),
            "COMPRESS=DEFLATE".into(),
            "-co".into(),
            "TILED=YES".into(),
            "-ovr".into(),
            "NONE".into(),
            "-a_srs".into(),
            srs.to_wkt()?,
        ];
        for &n in &bands {
            let b = source.rasterband(n)?;
            if b.band_type() != data_type || no_data(&b) != sentinel {
                return Err(problem(
                    "Selected bands have different types or NoData sentinels. Import compatible bands separately to preserve their samples.",
                ));
            }
            args.extend(["-b".into(), n.to_string()]);
        }
        if selection.display == RasterDisplay::NumericBands {
            let mut roles = vec!["undefined"; bands.len()];
            roles[0] = "gray";
            args.extend(["-colorinterp".into(), roles.join(",")]);
        }
        if !progress(0.) {
            return Err(problem("Local intake cancelled"));
        }
        let directory = tempfile::Builder::new()
            .prefix("carto-intake-raster-")
            .tempdir_in(scratch)
            .map_err(problem)?;
        let destination = directory.path().join("selected.tif");
        let destination_c =
            CString::new(destination.as_os_str().as_encoded_bytes()).map_err(problem)?;
        let params: Vec<_> = args
            .into_iter()
            .map(CString::new)
            .collect::<Result<_, _>>()
            .map_err(problem)?;
        let mut pointers: Vec<_> = params
            .iter()
            .map(|s| s.as_ptr().cast_mut())
            .chain(std::iter::once(ptr::null_mut()))
            .collect();
        let options = TranslateOptions(unsafe {
            gdal_sys::GDALTranslateOptionsNew(pointers.as_mut_ptr(), ptr::null_mut())
        });
        if options.0.is_null() {
            return Err(problem("GDAL rejected the selected band options"));
        }
        let mut state = Progress {
            update: progress,
            cancelled: false,
        };
        let mut usage = 0;
        let raw = unsafe {
            gdal_sys::GDALTranslateOptionsSetProgress(
                options.0,
                Some(tick),
                (&mut state as *mut Progress<'_>).cast(),
            );
            gdal_sys::GDALTranslate(
                destination_c.as_ptr(),
                source.c_dataset(),
                options.0,
                &mut usage,
            )
        };
        if !raw.is_null() {
            unsafe { Dataset::from_c_dataset(raw) }.close()?;
        }
        if state.cancelled {
            return Err(problem("Local intake cancelled"));
        }
        if raw.is_null() || usage != 0 {
            let message =
                unsafe { CStr::from_ptr(gdal_sys::CPLGetLastErrorMsg()) }.to_string_lossy();
            return Err(problem(format!(
                "GDAL could not prepare map imagery: {message}"
            )));
        }
        let output = open_dataset(&destination, IntakeFormat::GeoTiff, &mut || progress(1.0))?;
        if output.raster_size() != (width, height)
            || output.geo_transform()? != transform
            || output.spatial_ref()? != srs
            || output.raster_count() != bands.len()
        {
            return Err(problem(
                "Prepared raster failed its dimensions, affine, bands or CRS round trip",
            ));
        }
        for (index, band) in bands.iter().enumerate() {
            let original = source.rasterband(*band)?;
            let saved = output.rasterband(index + 1)?;
            if original.band_type() != saved.band_type()
                || no_data(&original) != no_data(&saved)
                || original.unit() != saved.unit()
                || original.scale().unwrap_or(1.) != saved.scale().unwrap_or(1.)
                || original.offset().unwrap_or(0.) != saved.offset().unwrap_or(0.)
            {
                return Err(problem(format!(
                    "Band {band} cannot be preserved by the managed GeoTIFF adapter"
                )));
            }
        }
        drop(output);
        if std::fs::read_dir(directory.path())
            .map_err(problem)?
            .count()
            != 1
        {
            return Err(problem(
                "These band roles or metadata require an external sidecar. Select compatible bands, choose numeric-band display, or export a self-contained raster.",
            ));
        }
        if !progress(1.) {
            return Err(problem("Local intake cancelled"));
        }
        Ok(StagedIntakeRaster {
            directory,
            manifest: RasterMaterialization {
                member: selection.member.clone(),
                bands,
                size: [width, height],
                transform,
                crs: IntakeCrs::read(srs)?,
                uncompressed_bytes: bytes,
                display: selection.display,
            },
        })
    }
}
