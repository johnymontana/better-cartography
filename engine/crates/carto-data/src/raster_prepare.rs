//! Analytical preparation of a reusable, aligned GeoTIFF. Inputs are private
//! self-contained snapshots. Neither a viewport nor a styled map is sampled.
mod output;
mod warp;
use crate::{DataError, raster, terrain::projection};
use carto_core::{Bbox, Crs, raster_preparation::*};
use carto_terrain::TerrainReadControl;
use gdal::{
    Dataset, Metadata,
    raster::{ColorInterpretation, GdalDataType},
    spatial_ref::SpatialRef,
};

use sha2::{Digest, Sha256};
use std::{
    ffi::CString,
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
};
type Result<T> = std::result::Result<T, DataError>;
fn fail(msg: impl ToString) -> DataError {
    DataError::Other(msg.to_string())
}

pub struct RasterPreparationPlan {
    pub info: PreparedRasterInfo,
    spec: RasterPreparation,
    input: PathBuf,
    sampling: RasterInterpolation,
    alpha_band: Option<u32>,
    source_stamp: crate::terrain::FileStamp,
}

pub struct PreparedRasterFile {
    _stage: tempfile::TempDir,
    pub file: PathBuf,
    pub snapshot: PathBuf,
    pub sha256: String,
    pub bytes: u64,
    pub samples: Vec<BandResult>,
}

pub(crate) fn fingerprint(
    input: &Path,
    mut copy: Option<&mut fs::File>,
    control: &TerrainReadControl,
) -> Result<(String, u64)> {
    let mut file = fs::File::open(input).map_err(fail)?;
    if !file.metadata().map_err(fail)?.is_file() {
        return Err(fail("Raster input must be a regular local file"));
    }
    let mut hash = Sha256::new();
    let mut count = 0u64;
    let mut buf = vec![0u8; 256 * 1024];
    loop {
        control.check_cancelled().map_err(fail)?;
        let n = file.read(&mut buf).map_err(fail)?;
        if n == 0 {
            break;
        }
        hash.update(&buf[..n]);
        if let Some(out) = copy.as_mut() {
            out.write_all(&buf[..n]).map_err(fail)?
        }
        count = count
            .checked_add(n as u64)
            .ok_or_else(|| fail("Source size overflow"))?;
    }
    Ok((format!("{:x}", hash.finalize()), count))
}

pub fn source_digest(input: &Path, control: &TerrainReadControl) -> Result<String> {
    self_contained(input)?;
    Ok(fingerprint(input, None, control)?.0)
}

pub(crate) fn self_contained(input: &Path) -> Result<()> {
    if input.as_os_str().as_encoded_bytes().starts_with(b"/vsi")
        || !fs::metadata(input).map_err(fail)?.is_file()
    {
        return Err(fail(
            "Select a regular local GeoTIFF before preparing a raster",
        ));
    }
    for suffix in [".aux.xml", ".msk"] {
        let mut name = input.as_os_str().to_owned();
        name.push(suffix);
        if Path::new(&name).try_exists().map_err(fail)? {
            return Err(fail(format!(
                "The source has an external {suffix} sidecar. Supply a self-contained GeoTIFF with its georeferencing, band metadata and masks inside the file."
            )));
        }
    }
    Ok(())
}

pub(crate) fn available_bytes(dir: &Path) -> Result<u64> {
    use std::os::unix::ffi::OsStrExt;
    let path = CString::new(dir.as_os_str().as_bytes()).map_err(fail)?;
    let mut status = std::mem::MaybeUninit::uninit();
    // SAFETY: statvfs initializes this owned buffer on success.
    if unsafe { libc::statvfs(path.as_ptr(), status.as_mut_ptr()) } != 0 {
        return Err(fail(std::io::Error::last_os_error()));
    }
    let status = unsafe { status.assume_init() };
    Ok(
        u64::try_from(u128::from(status.f_bavail) * u128::from(status.f_frsize))
            .unwrap_or(u64::MAX),
    )
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum ValidityReader {
    Warp,
    Sample,
}
fn band_info(ds: &Dataset, n: u32, reader: ValidityReader) -> Result<PreparedBandInfo> {
    let b = ds.rasterband(n as usize)?;
    let flags = b.mask_flags()?;
    if !flags.is_all_valid() && !flags.is_per_dataset() && !flags.is_nodata() {
        return Err(fail(format!(
            "Band {n} uses a separate per-band mask which this analytical warp cannot faithfully preserve"
        )));
    }
    if !matches!(
        b.band_type(),
        GdalDataType::UInt8
            | GdalDataType::Int8
            | GdalDataType::UInt16
            | GdalDataType::Int16
            | GdalDataType::UInt32
            | GdalDataType::Int32
            | GdalDataType::Float32
            | GdalDataType::Float64
    ) {
        return Err(fail(format!(
            "Band {n} uses {} which cannot be prepared exactly through the Float64 working grid",
            b.band_type().name()
        )));
    }
    let raw = unsafe { b.c_rasterband() };
    // GTiff may carry an inline palette, category names or a raster attribute
    // table. Do not silently drop a category legend while preserving its codes.
    if b.color_table().is_some()
        || unsafe {
            !gdal_sys::GDALGetDefaultRAT(raw).is_null()
                || !gdal_sys::GDALGetRasterCategoryNames(raw).is_null()
        }
    {
        return Err(fail(format!(
            "Band {n} has a palette, category names or attribute table which this output cannot preserve"
        )));
    }
    let scale = b.scale().unwrap_or(1.);
    let offset = b.offset().unwrap_or(0.);
    if !scale.is_finite() || !offset.is_finite() {
        return Err(fail(format!("Band {n} has nonfinite scale or offset")));
    }
    let nodata = match b.no_data_value() {
        None => None,
        Some(v) if v.is_nan() => Some(RasterMissing::Nan),
        Some(value) if value.is_finite() => Some(RasterMissing::Value { value }),
        _ => {
            return Err(fail(format!(
                "Band {n} declares an infinite nodata sentinel"
            )));
        }
    };
    if reader == ValidityReader::Warp
        && flags.is_per_dataset()
        && !flags.is_alpha()
        && nodata.is_some()
    {
        return Err(fail(format!(
            "Band {n} declares both a dataset mask and nodata; normalize this source before warping so neither validity rule is lost"
        )));
    }
    Ok(PreparedBandInfo {
        source_band: n,
        omitted_metadata: b
            .metadata_domains()
            .into_iter()
            .filter_map(|domain| {
                let items = b.metadata_domain(&domain)?;
                if items.is_empty() {
                    return None;
                }
                let label = if domain.is_empty() {
                    "default"
                } else {
                    &domain
                };
                Some(format!("{label} ({} entries)", items.len()))
            })
            .take(32)
            .collect(),
        data_type: b.band_type().name(),
        description: b.description()?,
        units: b.unit(),
        scale,
        offset,
        nodata,
        color_interpretation: b.color_interpretation().name(),
        mask: if flags.is_alpha() {
            "alpha"
        } else if flags.is_per_dataset() {
            "dataset"
        } else if flags.is_nodata() {
            "nodata"
        } else {
            "all_valid"
        }
        .into(),
    })
}

/// Metadata that controls the warp must come from the exact bytes that were
/// fingerprinted. A changed file between metadata lookup and hashing can
/// otherwise pair one geotransform with a different sequence of pixels.
#[derive(PartialEq)]
pub(crate) struct SourceHeader {
    pub(crate) crs: Crs,
    pub(crate) affine: [f64; 6],
    pub(crate) size: [u32; 2],
    pub(crate) bands: Vec<PreparedBandInfo>,
    pub(crate) alpha_band: Option<u32>,
}

pub(crate) fn source_header(
    ds: &Dataset,
    selected: &[u32],
    alpha: RasterAlphaPolicy,
    reader: ValidityReader,
) -> Result<SourceHeader> {
    if !ds.gcps().is_empty()
        || ["RPC", "GEOLOCATION"].iter().any(|domain| {
            ds.metadata_domain(domain)
                .is_some_and(|items| !items.is_empty())
        })
    {
        return Err(fail(
            "This dataset has GCP, RPC or geolocation-array referencing. Supply an explicitly affine GeoTIFF before raster preparation.",
        ));
    }
    let source_affine = ds.geo_transform()?;
    if source_affine.iter().any(|v| !v.is_finite()) {
        return Err(fail("Source affine has nonfinite coefficients"));
    }
    let source_ref = ds.spatial_ref().map_err(|_| {
        fail("Source has no usable CRS. Assign the correct source CRS before preparing this grid.")
    })?;
    if source_ref.is_compound() {
        return Err(fail(
            "Source has a compound CRS. Separate its horizontal operation and declared vertical band metadata before preparing this raster.",
        ));
    }
    let source_crs = projection::horizontal(&Crs::parse_auth_string(
        &projection::wkt2(&source_ref).map_err(fail)?,
    ))
    .map_err(fail)?;
    if ds.raster_count() > 1024 {
        return Err(fail("The source exceeds the 1,024-band inspection limit"));
    }
    let bands = selected
        .iter()
        .map(|&n| band_info(ds, n, reader))
        .collect::<Result<Vec<_>>>()?;
    let mut alpha_band = None;
    for n in 1..=ds.raster_count() {
        if ds.rasterband(n)?.color_interpretation() == ColorInterpretation::AlphaBand
            && alpha_band.replace(n as u32).is_some()
        {
            return Err(fail("More than one source alpha band is ambiguous"));
        }
    }
    if alpha == RasterAlphaPolicy::Coverage && alpha_band.is_none() {
        return Err(fail(
            "Coverage weighting requires a declared source alpha band",
        ));
    }
    let (w, h) = ds.raster_size();
    Ok(SourceHeader {
        crs: source_crs,
        affine: source_affine,
        size: [w as u32, h as u32],
        bands,
        alpha_band,
    })
}

fn covers(srs: &SpatialRef, area: Bbox) -> bool {
    srs.area_of_use().is_none_or(|bounds| {
        crate::measurement::contains(
            Bbox::new(
                bounds.west_lon_degree,
                bounds.south_lat_degree,
                bounds.east_lon_degree,
                bounds.north_lat_degree,
            ),
            area,
        )
    })
}

impl RasterPreparationPlan {
    pub fn inspect(
        input: &Path,
        spec: RasterPreparation,
        control: &TerrainReadControl,
    ) -> Result<Self> {
        let (grid, sampling) = spec.validate().map_err(fail)?;
        control.check_cancelled().map_err(fail)?;
        self_contained(input)?;
        let source_stamp = crate::terrain::FileStamp::read(input).map_err(fail)?;
        raster::configure_gdal();
        let ds = raster::open_geotiff_only(input)?;
        let source = source_header(&ds, &spec.bands, spec.alpha, ValidityReader::Warp)?;
        let target_ref = crate::vector::quiet_spatial_ref(&spec.grid.crs.to_auth_string())
            .ok_or_else(|| fail("Target CRS is invalid"))?;
        if target_ref.is_compound() || !(target_ref.is_projected() || target_ref.is_geographic()) {
            return Err(fail("Choose a two-dimensional horizontal target CRS"));
        }
        let target = projection::horizontal(&spec.grid.crs).map_err(fail)?;
        let aoi = projection::locate_bounds(&target, spec.grid.extent).map_err(fail)?;
        if !covers(&target_ref, aoi) || !covers(&ds.spatial_ref()?, aoi) {
            return Err(fail(
                "The source or target CRS area of use does not cover the requested grid",
            ));
        }
        let (operation, _, domain) = projection::resolve_in_area(
            &spec.grid.crs,
            &source.crs,
            control,
            aoi,
            projection::Selection::WholeExtent,
        )
        .map_err(fail)?;
        if domain.is_some_and(|domain| !crate::measurement::contains(domain, aoi)) {
            return Err(fail(
                "The pinned horizontal operation does not cover the complete grid",
            ));
        }
        let (source_sha256, source_bytes) = fingerprint(input, None, control)?;
        let staging_bytes = spec
            .staging_bytes()
            .map_err(fail)?
            .checked_add(
                source_bytes
                    .checked_mul(2)
                    .ok_or_else(|| fail("Source snapshot size overflow"))?,
            )
            .ok_or_else(|| fail("Snapshot and output byte estimate overflowed"))?;
        output::polygon(&spec)?;
        source_stamp.check().map_err(fail)?;
        Ok(Self {
            info: PreparedRasterInfo {
                source_sha256,
                source_bytes,
                source_size: source.size,
                source_affine: source.affine,
                source_crs: source.crs,
                grid,
                operation,
                bands: source.bands,
                staging_bytes,
            },
            spec,
            input: input.to_owned(),
            sampling,
            alpha_band: source.alpha_band,
            source_stamp,
        })
    }

    pub fn spec(&self) -> &RasterPreparation {
        &self.spec
    }
    pub fn check_identity(&self) -> Result<()> {
        self.source_stamp.check().map_err(fail)
    }
    pub fn check_source(&self, control: &TerrainReadControl) -> Result<()> {
        self_contained(&self.input)?;
        if fingerprint(&self.input, None, control)?
            != (self.info.source_sha256.clone(), self.info.source_bytes)
        {
            return Err(fail(
                "Raster source changed since preparation. Review its new snapshot before adding this result.",
            ));
        }
        Ok(())
    }
    pub fn execute(
        &self,
        staging_root: &Path,
        disk_budget: u64,
        control: &TerrainReadControl,
        progress: &dyn Fn(f64),
    ) -> Result<PreparedRasterFile> {
        let available = available_bytes(staging_root)?.min(disk_budget);
        if self.info.staging_bytes > available {
            return Err(fail(format!(
                "Preparation needs {} bytes of temporary space; {} are available",
                self.info.staging_bytes, available
            )));
        }
        let stage = tempfile::tempdir_in(staging_root).map_err(fail)?;
        self_contained(&self.input)?;
        let snapshot = stage.path().join("source.tif");
        let (sha, bytes) = fingerprint(
            &self.input,
            Some(&mut fs::File::create_new(&snapshot).map_err(fail)?),
            control,
        )?;
        if sha != self.info.source_sha256 || bytes != self.info.source_bytes {
            return Err(fail(
                "Source changed before execution. Inspect the new source snapshot.",
            ));
        }
        // Charge the warp workspace plus the TIFF codec's native block layout.
        // A single compressed strip can be larger than the requested window.
        let codec_bytes = crate::terrain::tiff_scratch_bound(&snapshot, control).map_err(fail)?;
        let memory = codec_bytes
            .checked_add(64 * 1024 * 1024)
            .ok_or_else(|| fail("Native raster working-set estimate overflowed"))?;
        let _reservation = control.reserve_bytes(memory).map_err(fail)?;
        let src = raster::open_geotiff_only(&snapshot)?;
        let header = source_header(
            &src,
            &self.spec.bands,
            self.spec.alpha,
            ValidityReader::Warp,
        )?;
        if header.crs != self.info.source_crs
            || header.affine != self.info.source_affine
            || header.size != self.info.source_size
            || header.bands != self.info.bands
            || header.alpha_band != self.alpha_band
        {
            return Err(fail(
                "Snapshot band metadata or georeferencing differs from the reviewed plan",
            ));
        }
        let analytic = stage.path().join("work.tif");
        let warped = warp::run(self, &src, &analytic, control, progress)?;
        let file = stage.path().join("result.tif");
        let samples = output::convert(self, &src, &warped, &file, control, progress)?;
        drop(warped);
        drop(src);
        fs::remove_file(analytic).map_err(fail)?;
        self.check_identity()?;
        self_contained(&file)?;
        let (sha256, bytes) = fingerprint(&file, None, control)?;
        progress(1.);
        Ok(PreparedRasterFile {
            _stage: stage,
            file,
            snapshot,
            sha256,
            bytes,
            samples,
        })
    }
}

#[cfg(test)]
mod tests;

/// A read-only source inspection for the native grid editor. Unsupported band
/// metadata stays visible even when another band can be prepared.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
pub struct RasterSourceInfo {
    pub size: [u32; 2],
    pub affine: [f64; 6],
    pub crs: Crs,
    pub bands: Vec<InspectedBand>,
}
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum InspectedBand {
    Available { band: PreparedBandInfo },
    Unsupported { source_band: u32, reason: String },
}

pub fn inspect_source(path: &Path, control: &TerrainReadControl) -> Result<RasterSourceInfo> {
    self_contained(path)?;
    let ds = raster::open_geotiff_only(path)?;
    let (w, h) = ds.raster_size();
    if ds.raster_count() > 1024 {
        return Err(fail("This source exceeds the 1,024-band inspection limit"));
    }
    let srs = ds.spatial_ref()?;
    let crs = srs
        .authority()
        .ok()
        .map_or_else(|| projection::wkt2(&srs), Ok)
        .map_err(fail)?;
    let mut bands = Vec::new();
    for n in 1..=ds.raster_count() as u32 {
        control.check_cancelled().map_err(fail)?;
        bands.push(match band_info(&ds, n, ValidityReader::Warp) {
            Ok(band) => InspectedBand::Available { band },
            Err(e) => InspectedBand::Unsupported {
                source_band: n,
                reason: e.to_string(),
            },
        });
    }
    Ok(RasterSourceInfo {
        size: [w as u32, h as u32],
        affine: ds.geo_transform()?,
        crs: Crs::parse_auth_string(&crs),
        bands,
    })
}
