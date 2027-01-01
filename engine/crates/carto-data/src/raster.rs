use std::collections::HashMap;
use std::ffi::CStr;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex, Once};

use carto_core::{Bbox, RasterSource, Resampling};
use gdal::cpl::CslStringList;
use gdal::errors::GdalError;
use gdal::raster::{Buffer, ColorInterpretation, GdalType, RasterBand, RasterCreationOptions};
use gdal::spatial_ref::{AxisMappingStrategy, CoordTransform, SpatialRef};
use gdal::{Dataset, DriverManager, Metadata};

use crate::DataError;

/// Process-wide defaults for range reads of remote rasters. Existing GDAL
/// configuration (including environment variables) always takes precedence.
/// No extension allow-list is set: signed and extensionless COG URLs work too.
pub fn configure_gdal() {
    crate::runtime::begin_use();
    static CONFIGURED: Once = Once::new();
    CONFIGURED.call_once(|| {
        let profile = carto_terrain::process_resources();
        let limit = profile.gdal_cache_mb.to_string();
        let mut options = vec![("GDAL_CACHEMAX", limit.as_str())];
        if let Some(root) = profile.temp_root.as_deref() {
            options.push(("CPL_TMPDIR", root));
        }
        for (key, value) in HTTP_DEFAULTS.iter().copied().chain(options) {
            // The sentinel distinguishes an unset option from an explicitly
            // empty one, which is also an override.
            if gdal::config::get_config_option(key, "__carto_unset__")
                .is_ok_and(|current| current == "__carto_unset__")
            {
                let _ = gdal::config::set_config_option(key, value);
            }
        }
    });
}

const HTTP_DEFAULTS: &[(&str, &str)] = &[
    ("GDAL_HTTP_MULTIRANGE", "YES"),
    ("GDAL_HTTP_MERGE_CONSECUTIVE_RANGES", "YES"),
    ("CPL_VSIL_CURL_CACHE_SIZE", "256000000"),
    ("VSI_CACHE", "TRUE"),
    ("VSI_CACHE_SIZE", "25000000"),
    ("GDAL_HTTP_CONNECTTIMEOUT", "10"),
    ("GDAL_HTTP_TIMEOUT", "30"),
    (
        "GDAL_HTTP_USERAGENT",
        concat!("BetterCartography/", env!("CARGO_PKG_VERSION")),
    ),
];

#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct RasterInfo {
    pub driver: String,
    pub width: usize,
    pub height: usize,
    pub bands: u32,
    /// GDAL's name of the first band's data type (`Byte`, `UInt16`, …),
    /// as `gdalinfo` prints it as `Type=`; `None` without bands.
    pub band_type: Option<String>,
    /// GDAL affine geotransform `[x0, dx, rx, y0, ry, dy]`.
    pub geo_transform: Option<[f64; 6]>,
    pub crs_wkt: Option<String>,
    /// The first band GDAL's colour interpretation calls alpha, if any.
    pub alpha_band: Option<u32>,
}

impl RasterInfo {
    /// Project the sampled raster footprint using metadata only. No dataset
    /// handle or image reads are needed, so prepared imports can cross threads.
    pub fn extent_in(&self, target_crs: &str) -> Option<Bbox> {
        const N: usize = 20;
        let gt = self.geo_transform?;
        let (w, h) = (self.width as f64, self.height as f64);
        let mut xs = Vec::with_capacity((N + 1) * (N + 1));
        let mut ys = Vec::with_capacity(xs.capacity());
        for i in 0..=N {
            for j in 0..=N {
                let (px, py) = (w * i as f64 / N as f64, h * j as f64 / N as f64);
                xs.push(gt[0] + px * gt[1] + py * gt[2]);
                ys.push(gt[3] + px * gt[4] + py * gt[5]);
            }
        }
        if let Some(src) = self.crs_wkt.as_deref().and_then(target_srs) {
            let target = target_srs(target_crs)?;
            if src != target {
                // A geographic, axis-aligned raster can reach a pole even
                // when the map's finite domain stops before it. PROJ returns
                // a huge finite Mercator coordinate for 90°, which makes a
                // fitted world almost invisible. Clip this footprint to the
                // same latitude limits used for vector layers before sampling.
                if src.is_geographic() && gt[2] == 0.0 && gt[4] == 0.0 {
                    let limits =
                        crate::domain::ProjectionDomain::for_crs(target_crs, 0.0, 1.0, 0.0)
                            .and_then(|d| d.latitude_limits());
                    if let Some((south, north)) = limits {
                        let degrees_per_unit = src.angular_units().to_degrees();
                        let (south, north) = (south / degrees_per_unit, north / degrees_per_unit);
                        if ys.iter().all(|&y| y < south) || ys.iter().all(|&y| y > north) {
                            return None;
                        }
                        for y in &mut ys {
                            *y = y.clamp(south, north);
                        }
                    }
                }
                let to_target = CoordTransform::new(&src, &target).ok()?;
                for k in 0..xs.len() {
                    let (x, y) = (&mut xs[k..=k], &mut ys[k..=k]);
                    if to_target.transform_coords(x, y, &mut []).is_err() {
                        xs[k] = f64::NAN;
                    }
                }
            }
        }
        let mut bbox: Option<Bbox> = None;
        for (x, y) in xs.into_iter().zip(ys) {
            if !(x.is_finite() && y.is_finite()) {
                continue;
            }
            let p = Bbox::new(x, y, x, y);
            match &mut bbox {
                Some(b) => b.expand_to_include(&p),
                None => bbox = Some(p),
            }
        }
        bbox
    }
}

/// What GDAL opens for a raster source: `http(s)://` URLs through
/// `/vsicurl/`, anything else as it is.
pub fn gdal_path(path: &Path) -> PathBuf {
    let s = path.to_string_lossy();
    if s.starts_with("http://") || s.starts_with("https://") {
        PathBuf::from(format!("/vsicurl/{s}"))
    } else {
        path.to_path_buf()
    }
}

pub fn raster_info(path: &Path) -> Result<RasterInfo, DataError> {
    let ds = open_raster(path)?;
    info_of(&ds)
}

/// EMPTY_DIR prevents HTTP directory and sidecar probes, but applying it
/// globally also hides local PNG/JPEG world files and external overviews.
/// Scope this default to remote opens, without replacing user configuration.
struct RemoteDirectoryPolicy(bool);

impl RemoteDirectoryPolicy {
    fn for_path(path: &Path) -> Self {
        const KEY: &str = "GDAL_DISABLE_READDIR_ON_OPEN";
        let path = path.to_string_lossy();
        let remote = path.starts_with("http://")
            || path.starts_with("https://")
            || path.starts_with("/vsicurl/");
        let set = remote
            && gdal::config::get_config_option(KEY, "__carto_unset__")
                .is_ok_and(|value| value == "__carto_unset__");
        if set {
            let _ = gdal::config::set_thread_local_config_option(KEY, "EMPTY_DIR");
        }
        Self(set)
    }
}
impl Drop for RemoteDirectoryPolicy {
    fn drop(&mut self) {
        if self.0 {
            let _ = gdal::config::clear_thread_local_config_option("GDAL_DISABLE_READDIR_ON_OPEN");
        }
    }
}

/// Open `path` ([`gdal_path`]) as a raster, read-only, with GDAL's reason in
/// the error rather than printed: a file that is missing, unreadable or
/// not a raster GDAL knows.
pub(crate) fn open_raster(path: &Path) -> Result<Dataset, GdalError> {
    // A linked local TIFF can be replaced after intake. Never let a VRT
    // masquerade as that TIFF on a later read. Keep world files visible.
    if path.is_absolute()
        && path
            .extension()
            .and_then(|s| s.to_str())
            .is_some_and(|s| s.eq_ignore_ascii_case("tif") || s.eq_ignore_ascii_case("tiff"))
    {
        let _pam = ThreadConfig::set("GDAL_PAM_ENABLED", "NO");
        return open_raster_with(path, Some(&["GTiff"]));
    }
    open_raster_with(path, None)
}

/// [`open_raster`] restricted to GDAL's GTiff driver, with directory listing
/// and VRT Python off (#347): for a remote COG read through the terrain
/// range shim, and for a managed raster the engine wrote. GDAL picks a
/// driver from the bytes, not the `.tif` name, so a served (or planted)
/// `<VRTDataset>`, or any other format that names further files or URLs,
/// would otherwise be opened and read its sources through GDAL's own
/// handlers: outside the shim's budget, cancel token and host, or over the
/// network from a file that claims to be local. A GTiff names no other
/// source.
pub(crate) fn open_geotiff_only(path: &Path) -> Result<Dataset, GdalError> {
    let _directory = ThreadConfig::set("GDAL_DISABLE_READDIR_ON_OPEN", "EMPTY_DIR");
    let _python = ThreadConfig::set("GDAL_VRT_ENABLE_PYTHON", "NO");
    open_raster_with(path, Some(&["GTiff"]))
}

/// A thread-local GDAL option, restored to its previous thread-local value
/// when dropped.
pub(crate) struct ThreadConfig {
    key: &'static str,
    previous: Option<String>,
}

impl ThreadConfig {
    pub(crate) fn set(key: &'static str, value: &str) -> Self {
        const UNSET: &str = "__carto_unset__";
        let previous = gdal::config::get_thread_local_config_option(key, UNSET)
            .ok()
            .filter(|v| v != UNSET);
        let _ = gdal::config::set_thread_local_config_option(key, value);
        Self { key, previous }
    }
}

impl Drop for ThreadConfig {
    fn drop(&mut self) {
        let _ = match &self.previous {
            Some(v) => gdal::config::set_thread_local_config_option(self.key, v),
            None => gdal::config::clear_thread_local_config_option(self.key),
        };
    }
}

fn open_raster_with(path: &Path, allowed_drivers: Option<&[&str]>) -> Result<Dataset, GdalError> {
    configure_gdal();
    let _directory_policy = RemoteDirectoryPolicy::for_path(path);
    let options = gdal::DatasetOptions {
        open_flags: gdal::GdalOpenFlags::GDAL_OF_RASTER
            | gdal::GdalOpenFlags::GDAL_OF_READONLY
            | gdal::GdalOpenFlags::GDAL_OF_VERBOSE_ERROR,
        allowed_drivers,
        ..Default::default()
    };
    // SAFETY: CPLQuietErrorHandler is a valid handler; GDAL still records
    // the last error for the message, and the handler is popped on this
    // thread right after the call (handlers are per thread).
    unsafe { gdal_sys::CPLPushErrorHandler(Some(gdal_sys::CPLQuietErrorHandler)) };
    let ds = Dataset::open_ex(gdal_path(path), options);
    unsafe { gdal_sys::CPLPopErrorHandler() };
    ds
}

pub(crate) fn info_of(ds: &Dataset) -> Result<RasterInfo, DataError> {
    let (width, height) = ds.raster_size();
    let bands = ds.raster_count() as u32;
    let band_type = (bands > 0)
        .then(|| ds.rasterband(1).map(|b| b.band_type().name()))
        .transpose()?;
    let geo_transform = ds.geo_transform().ok();
    let crs_wkt = ds
        .spatial_ref()
        .ok()
        .and_then(|s| s.to_wkt().ok())
        .filter(|w| !w.is_empty());
    let alpha_band = (1..=bands).find(|&b| {
        ds.rasterband(b as usize)
            .is_ok_and(|band| band.color_interpretation() == ColorInterpretation::AlphaBand)
    });
    Ok(RasterInfo {
        driver: ds.driver().short_name(),
        width,
        height,
        bands,
        band_type,
        geo_transform,
        crs_wkt,
        alpha_band,
    })
}

/// GDAL's own message in an error, without the wrapper's framing.
fn gdal_message(e: &GdalError) -> String {
    match e {
        GdalError::CplError { msg, .. } | GdalError::NullPointer { msg, .. } if !msg.is_empty() => {
            msg.trim().to_string()
        }
        e => e.to_string(),
    }
}

/// [`DataError::Raster`] for `path` with GDAL's message.
fn raster_error(path: &Path, e: &GdalError) -> DataError {
    DataError::Raster {
        path: path.display().to_string(),
        message: gdal_message(e),
    }
}

/// GDAL's last error on this thread, reset, as a [`GdalError`].
fn last_gdal_error() -> GdalError {
    // SAFETY: CPLGetLastErrorMsg returns a NUL-terminated string GDAL owns
    // for this thread, copied before CPLErrorReset frees it.
    let (number, msg) = unsafe {
        let msg = gdal_sys::CPLGetLastErrorMsg();
        let msg = if msg.is_null() {
            String::new()
        } else {
            CStr::from_ptr(msg).to_string_lossy().into_owned()
        };
        let number = gdal_sys::CPLGetLastErrorNo();
        gdal_sys::CPLErrorReset();
        (number, msg)
    };
    GdalError::CplError {
        class: gdal_sys::CPLErr::CE_Failure,
        number,
        msg,
    }
}

/// Values of some bands of a raster read for a rectangle of the map:
/// `width × height` samples a band, row-major from the top left, each the
/// value at the sample's centre. Outside the raster, and where a band holds
/// its nodata value (when the read honours it), the value is NaN.
#[derive(Debug, Clone, PartialEq)]
pub struct RasterWindow {
    pub width: usize,
    pub height: usize,
    /// One vector per band read, in the order asked for.
    pub bands: Vec<Vec<f32>>,
    /// Each band's nodata value, if it has one.
    pub nodata: Vec<Option<f32>>,
}

/// A raster opened for reading windows of it in the map CRS (#212). It
/// keeps the GDAL dataset (and with it GDAL's block cache for the file), so
/// a caller keeps readers between renders; a `Dataset` may move between
/// threads but not be shared, so the renderer keeps one per thread.
pub struct RasterReader {
    ds: ReaderDataset,
    /// The path as the layer has it.
    path: PathBuf,
    info: RasterInfo,
    /// The raster's CRS, in traditional GIS axis order; `None` when it has
    /// none, and is then taken to be in the map CRS.
    srs: Option<SpatialRef>,
    /// The local file's modification time and size when it was opened.
    stamp: Option<FileStamp>,
}

enum ReaderDataset {
    Gdal(Dataset),
    Pmtiles(Box<crate::raster_pmtiles::PmtilesRaster>),
}

/// A local file's modification time and size; `None` for a URL or a file
/// that cannot be read.
type FileStamp = (std::time::SystemTime, u64);

fn file_stamp(path: &Path) -> Option<FileStamp> {
    let meta = std::fs::metadata(path).ok()?;
    Some((meta.modified().ok()?, meta.len()))
}

/// Approximate band minimum and maximum, by path, file stamp and band,
/// computed once a process: GDAL reads an overview when there is one.
type StatisticsKey = (PathBuf, Option<FileStamp>, u32);
static STATISTICS: LazyLock<Mutex<HashMap<StatisticsKey, (f64, f64)>>> =
    LazyLock::new(Mutex::default);

impl RasterReader {
    /// Open a file or XYZ source, with the package's tile cache when saved.
    pub fn open_source(
        source: &RasterSource,
        package_dir: Option<&Path>,
    ) -> Result<Self, DataError> {
        if let RasterSource::Pmtiles { path_or_url, .. } = source {
            return Self::open_pmtiles(path_or_url);
        }
        let path = crate::xyz::raster_source_path(source, package_dir)?;
        // A managed raster is an engine-written GeoTIFF: open it as nothing
        // else, so a planted file cannot name further (remote) sources.
        if let RasterSource::File {
            managed: Some(_), ..
        } = source
        {
            return Self::open_geotiff(&path);
        }
        Self::open(&path)
    }

    /// Open the raster at `path` (an `http(s)://` URL through `/vsicurl/`).
    /// A file GDAL cannot open, or one without raster bands, is
    /// [`DataError::Raster`] with GDAL's message.
    pub fn open(path: &Path) -> Result<Self, DataError> {
        if path
            .to_string_lossy()
            .split(['?', '#'])
            .next()
            .is_some_and(|p| p.ends_with(".pmtiles"))
        {
            return Self::open_pmtiles(&path.to_string_lossy());
        }
        Self::from_opened(path, open_raster(path))
    }

    /// [`open`](Self::open), GTiff only (see [`open_geotiff_only`]): a
    /// remote COG behind the terrain range shim, or a managed raster. Any
    /// other format is [`DataError::Raster`].
    pub fn open_geotiff(path: &Path) -> Result<Self, DataError> {
        Self::from_opened(path, open_geotiff_only(path))
    }

    fn from_opened(path: &Path, ds: Result<Dataset, GdalError>) -> Result<Self, DataError> {
        let ds = ds.map_err(|e| raster_error(path, &e))?;
        if ds.raster_count() == 0 {
            return Err(DataError::Raster {
                path: path.display().to_string(),
                message: "it has no raster bands".into(),
            });
        }
        Self::from_dataset(path.to_path_buf(), ds)
    }

    pub(crate) fn from_dataset(path: PathBuf, ds: Dataset) -> Result<Self, DataError> {
        let info = info_of(&ds)?;
        let srs = ds.spatial_ref().ok().map(|mut s| {
            s.set_axis_mapping_strategy(AxisMappingStrategy::TraditionalGisOrder);
            s
        });
        Ok(RasterReader {
            ds: ReaderDataset::Gdal(ds),
            path: path.clone(),
            info,
            srs,
            stamp: file_stamp(&path),
        })
    }

    fn open_pmtiles(path: &str) -> Result<Self, DataError> {
        let archive = crate::raster_pmtiles::PmtilesRaster::open(path)?;
        let info = archive.info()?;
        let mut srs = SpatialRef::from_epsg(3857)?;
        srs.set_axis_mapping_strategy(AxisMappingStrategy::TraditionalGisOrder);
        Ok(Self {
            ds: ReaderDataset::Pmtiles(Box::new(archive)),
            path: path.into(),
            info,
            srs: Some(srs),
            stamp: file_stamp(Path::new(path)),
        })
    }

    fn dataset(&self) -> Result<&Dataset, DataError> {
        match &self.ds {
            ReaderDataset::Gdal(ds) => Ok(ds),
            ReaderDataset::Pmtiles(_) => Err(DataError::Other(
                "PMTiles windows need a tile mosaic".into(),
            )),
        }
    }

    /// Whether the file is still the one the reader opened: a local file
    /// that is gone, or was modified or replaced since, is not, and a
    /// reader kept between renders should be opened again. A URL always is.
    pub fn is_current(&self) -> bool {
        let s = self.path.to_string_lossy();
        if s.starts_with("http://") || s.starts_with("https://") || s.starts_with("<GDAL_WMS>") {
            return true;
        }
        self.stamp.is_some() && file_stamp(&self.path) == self.stamp
    }

    pub fn info(&self) -> &RasterInfo {
        &self.info
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The approximate minimum and maximum of `band` (1-based), nodata
    /// excluded, as GDAL computes them from an overview when there is one;
    /// computed once per path and band in the process.
    pub fn statistics(&self, band: u32) -> Result<(f64, f64), DataError> {
        if matches!(self.ds, ReaderDataset::Pmtiles(_)) && (1..=4).contains(&band) {
            return Ok((0.0, 255.0));
        }
        let key = (self.path.clone(), self.stamp, band);
        if let Some(stats) = STATISTICS.lock().ok().and_then(|s| s.get(&key).copied()) {
            return Ok(stats);
        }
        let b = self.band(band)?;
        let mm = b
            .compute_raster_min_max(true)
            .map_err(|e| raster_error(&self.path, &e))?;
        let stats = (mm.min, mm.max);
        if let Ok(mut s) = STATISTICS.lock() {
            s.insert(key, stats);
        }
        Ok(stats)
    }

    fn band(&self, band: u32) -> Result<RasterBand<'_>, DataError> {
        if band == 0 || band > self.info.bands {
            return Err(DataError::Raster {
                path: self.path.display().to_string(),
                message: format!("band {band} does not exist: it has {}", self.info.bands),
            });
        }
        self.dataset()?
            .rasterband(band as usize)
            .map_err(|e| raster_error(&self.path, &e))
    }

    /// The raster's extent in `target_crs`: a 21 × 21 grid over the raster,
    /// edges and corners included, mapped into it, points that do not map
    /// (beyond the projection's domain) left out. `None` without a
    /// geotransform or when no point maps.
    pub fn extent_in(&self, target_crs: &str) -> Option<Bbox> {
        self.info.extent_in(target_crs)
    }

    /// Read `bands` (1-based) for `extent` of the map in `target_crs`, as
    /// `width × height` samples ([`RasterWindow`]), resampled as asked.
    /// With `nodata`, each band's nodata value reads as NaN; without, it is
    /// an ordinary value.
    ///
    /// A north-up raster in the map CRS (or without one) is read straight
    /// from the dataset, the window in source pixels taken from the
    /// geotransform with fractional edges and clamped to the raster, and
    /// GDAL picks the overview whose resolution fits the samples. Another
    /// raster is warped into the window with `GDALWarp`, which picks the
    /// overview the same way and marks what lies outside the raster (or is
    /// nodata) in an alpha band, so the warped raster's edges are
    /// transparent however they curve.
    #[allow(clippy::too_many_arguments)]
    pub fn read_window(
        &self,
        target_crs: &str,
        extent: Bbox,
        width: usize,
        height: usize,
        bands: &[u32],
        resampling: Resampling,
        nodata: bool,
    ) -> Result<RasterWindow, DataError> {
        if let ReaderDataset::Pmtiles(archive) = &self.ds {
            return archive
                .read_window(target_crs, extent, width, height, bands, resampling, nodata);
        }
        if width == 0 || height == 0 || !extent.is_valid() {
            return Ok(RasterWindow {
                width,
                height,
                bands: vec![Vec::new(); bands.len()],
                nodata: vec![None; bands.len()],
            });
        }
        let gt = self.info.geo_transform.ok_or_else(|| DataError::Raster {
            path: self.path.display().to_string(),
            message: "it has no georeferencing".into(),
        })?;
        let mut nodata_values = Vec::with_capacity(bands.len());
        for &b in bands {
            nodata_values.push(self.band(b)?.no_data_value().map(|v| v as f32));
        }
        let target = target_srs(target_crs);
        let same_crs = match (&self.srs, &target) {
            (None, _) => true,
            (Some(src), Some(target)) => src == target,
            (Some(_), None) => {
                return Err(DataError::invalid_crs(
                    target_crs,
                    "PROJ does not recognise it",
                ));
            }
        };
        let north_up = gt[2] == 0.0 && gt[4] == 0.0 && gt[1] > 0.0 && gt[5] < 0.0;
        let window = if same_crs && north_up {
            self.read_direct(gt, extent, width, height, bands, resampling, nodata)?
        } else {
            let wkt = match (&self.srs, &target) {
                (Some(_), Some(t)) => Some(t.to_wkt()?),
                _ => None,
            };
            self.read_warped(
                wkt.as_deref(),
                extent,
                width,
                height,
                bands,
                resampling,
                nodata,
            )?
        };
        Ok(RasterWindow {
            width,
            height,
            bands: window,
            nodata: nodata_values,
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn read_direct(
        &self,
        gt: [f64; 6],
        extent: Bbox,
        width: usize,
        height: usize,
        bands: &[u32],
        resampling: Resampling,
        nodata: bool,
    ) -> Result<Vec<Vec<f32>>, DataError> {
        let (sw, sh) = (self.info.width as f64, self.info.height as f64);
        let ux = extent.width() / width as f64;
        let uy = extent.height() / height as f64;
        // The samples whose centres fall on the raster: the number of
        // centres before an edge `u` samples from the start.
        let before = |u: f64, n: usize| (u - 0.5).ceil().clamp(0.0, n as f64) as usize;
        let i0 = before((gt[0] - extent.min_x) / ux, width);
        let i1 = before((gt[0] + sw * gt[1] - extent.min_x) / ux, width);
        let j0 = before((extent.max_y - gt[3]) / uy, height);
        let j1 = before((extent.max_y - (gt[3] + sh * gt[5])) / uy, height);
        let mut out = vec![vec![f32::NAN; width * height]; bands.len()];
        if i1 <= i0 || j1 <= j0 {
            return Ok(out);
        }
        // Those samples' rectangle in source pixels, fractional.
        let sx0 = ((extent.min_x + i0 as f64 * ux - gt[0]) / gt[1]).clamp(0.0, sw);
        let sx1 = ((extent.min_x + i1 as f64 * ux - gt[0]) / gt[1]).clamp(0.0, sw);
        let sy0 = ((extent.max_y - j0 as f64 * uy - gt[3]) / gt[5]).clamp(0.0, sh);
        let sy1 = ((extent.max_y - j1 as f64 * uy - gt[3]) / gt[5]).clamp(0.0, sh);
        let (bw, bh) = (i1 - i0, j1 - j0);
        let window = [sx0, sy0, (sx1 - sx0).max(1e-9), (sy1 - sy0).max(1e-9)];
        tracing::debug!(
            path = %self.path.display(),
            window = ?window,
            buffer = ?(bw, bh),
            "raster read"
        );
        for (k, &b) in bands.iter().enumerate() {
            let band = self.band(b)?;
            let data = read_float_window(&band, window, (bw, bh), resampling)
                .map_err(|e| raster_error(&self.path, &e))?;
            let nd = if nodata { band.no_data_value() } else { None };
            let dst = &mut out[k];
            for row in 0..bh {
                let src = &data[row * bw..(row + 1) * bw];
                let start = (j0 + row) * width + i0;
                for (d, &v) in dst[start..start + bw].iter_mut().zip(src) {
                    *d = if nd.is_some_and(|nd| is_nodata(v, nd)) {
                        f32::NAN
                    } else {
                        v
                    };
                }
            }
        }
        Ok(out)
    }

    #[allow(clippy::too_many_arguments)]
    fn read_warped(
        &self,
        target_wkt: Option<&str>,
        extent: Bbox,
        width: usize,
        height: usize,
        bands: &[u32],
        resampling: Resampling,
        nodata: bool,
    ) -> Result<Vec<Vec<f32>>, DataError> {
        let ux = extent.width() / width as f64;
        let uy = extent.height() / height as f64;
        let driver = DriverManager::get_driver_by_name("MEM")?;
        let mut dst = driver.create_with_band_type::<f32, _>("", width, height, bands.len() + 1)?;
        dst.set_geo_transform(&[extent.min_x, ux, 0.0, extent.max_y, 0.0, -uy])?;
        if let Some(wkt) = target_wkt {
            dst.set_projection(wkt)?;
        }
        let mut args = CslStringList::new();
        let mut arg = |s: &str| args.add_string(s);
        for a in ["-r", warp_resampling(resampling), "-et", "0.125"] {
            arg(a)?;
        }
        // The bands asked for are data, an alpha band among them too; the
        // last band of the window is the alpha GDALWarp writes.
        arg("-nosrcalpha")?;
        arg("-dstalpha")?;
        if !nodata {
            arg("-srcnodata")?;
            arg("None")?;
        }
        for (k, b) in bands.iter().enumerate() {
            arg("-srcband")?;
            arg(&b.to_string())?;
            arg("-dstband")?;
            arg(&(k + 1).to_string())?;
        }
        tracing::debug!(
            path = %self.path.display(),
            extent = ?extent,
            buffer = ?(width, height),
            "raster warp"
        );
        // Outside a projection's valid area PROJ's inverse returns plausible
        // but wrong coordinates (as for the vector window, `window.rs`), so
        // a world raster would fill the whole view around Equal Earth's
        // outline. With the check, a sample whose source point does not map
        // back to it is left out. For this thread and this call only.
        gdal::config::set_thread_local_config_option("CHECK_WITH_INVERT_PROJ", "YES")?;
        let warped = (|| {
            if let Some(overview) = self.warp_overview_fallback(&dst) {
                args.add_string("-ovr")?;
                args.add_string(&overview.to_string())?;
            }
            self.warp_into(&dst, &args)
        })();
        gdal::config::clear_thread_local_config_option("CHECK_WITH_INVERT_PROJ")?;
        warped?;
        let read = |k: usize| -> Result<Vec<f32>, DataError> {
            Ok(dst
                .rasterband(k)?
                .read_band_as::<f32>()?
                .into_shape_and_vec()
                .1)
        };
        let alpha = read(bands.len() + 1)?;
        let mut out = Vec::with_capacity(bands.len());
        for k in 1..=bands.len() {
            let mut data = read(k)?;
            for (v, a) in data.iter_mut().zip(&alpha) {
                // Under half covered by the raster, or by its data.
                if *a < 127.5 {
                    *v = f32::NAN;
                }
            }
            out.push(data);
        }
        Ok(out)
    }

    /// GDAL AUTO estimates the source window from a 10×10 inverse grid.
    /// A zoomed-out view can place the entire projected raster between its
    /// samples. Only in that degenerate case, supplement it with source-grid
    /// points that project into the destination. Dividing their source span
    /// by the *whole* output size conservatively retains extra detail when
    /// the raster occupies only a small part of the viewport.
    fn warp_overview_fallback(&self, dst: &Dataset) -> Option<usize> {
        let band = self.band(1).ok()?;
        let count = band.overview_count().ok()?;
        if count == 0 {
            return None;
        }
        let source = self.dataset().ok()?;
        // SAFETY: both datasets outlive the transformer. Its point arrays
        // have matching lengths, and it is destroyed after the closure even
        // when no fallback can be established.
        unsafe {
            let transformer = gdal_sys::GDALCreateGenImgProjTransformer2(
                source.c_dataset(),
                dst.c_dataset(),
                std::ptr::null_mut(),
            );
            if transformer.is_null() {
                return None;
            }
            let selected = (|| {
                let (width, height) = dst.raster_size();
                let grid = |w: usize, h: usize, n: usize| {
                    (0..n)
                        .flat_map(move |i| {
                            (0..n).map(move |j| {
                                [
                                    w as f64 * i as f64 / (n - 1) as f64,
                                    h as f64 * j as f64 / (n - 1) as f64,
                                ]
                            })
                        })
                        .collect::<Vec<_>>()
                };
                let transform = |points: &[[f64; 2]], inverse: bool| {
                    let mut xs: Vec<_> = points.iter().map(|p| p[0]).collect();
                    let mut ys: Vec<_> = points.iter().map(|p| p[1]).collect();
                    let mut zs = vec![0.0; points.len()];
                    let mut success = vec![0; points.len()];
                    gdal_sys::GDALGenImgProjTransform(
                        transformer,
                        i32::from(inverse),
                        points.len() as i32,
                        xs.as_mut_ptr(),
                        ys.as_mut_ptr(),
                        zs.as_mut_ptr(),
                        success.as_mut_ptr(),
                    );
                    xs.into_iter()
                        .zip(ys)
                        .zip(success)
                        .map(|((x, y), valid)| {
                            (valid != 0 && x.is_finite() && y.is_finite()).then_some([x, y])
                        })
                        .collect::<Vec<_>>()
                };
                let bounds = |points: Vec<[f64; 2]>| {
                    points.into_iter().fold(None::<Bbox>, |bounds, [x, y]| {
                        let p = Bbox::new(x, y, x, y);
                        Some(match bounds {
                            Some(mut b) => {
                                b.expand_to_include(&p);
                                b
                            }
                            None => p,
                        })
                    })
                };
                let inverse = transform(&grid(width, height, 10), true);
                if bounds(inverse.into_iter().flatten().collect())
                    .is_some_and(|b| b.width() > 0.0 && b.height() > 0.0)
                {
                    // Preserve GDAL's normal AUTO policy, including close
                    // views where using the base pixels is intentional.
                    return None;
                }
                let points = grid(self.info.width, self.info.height, 21);
                let projected = transform(&points, false);
                let visible = points
                    .into_iter()
                    .zip(projected)
                    .filter_map(|(p, q)| {
                        q.filter(|q| {
                            q[0] >= 0.0
                                && q[1] >= 0.0
                                && q[0] <= width as f64
                                && q[1] <= height as f64
                        })
                        .map(|_| p)
                    })
                    .collect();
                let b = bounds(visible)?;
                let ratio = (b.width() / width as f64).min(b.height() / height as f64);
                let mut best = None;
                let mut best_factor = 1.0;
                for level in 0..count as usize {
                    let overview = band.overview(level).ok()?;
                    let factor = (self.info.width as f64 / overview.x_size() as f64)
                        .max(self.info.height as f64 / overview.y_size() as f64);
                    if factor > best_factor && factor <= ratio {
                        best = Some(level);
                        best_factor = factor;
                    }
                }
                best
            })();
            gdal_sys::GDALDestroyGenImgProjTransformer(transformer);
            selected
        }
    }

    /// `GDALWarp` of the raster into `dst` with the gdalwarp arguments
    /// `args`.
    fn warp_into(&self, dst: &Dataset, args: &CslStringList) -> Result<(), DataError> {
        // SAFETY: `args` is a NULL-terminated list GDAL copies from;
        // `src` and `dst` are open datasets that outlive the call, which
        // writes into `dst` and returns it (not a new handle) or NULL; the
        // options are freed once, after the call.
        unsafe {
            let options = gdal_sys::GDALWarpAppOptionsNew(args.as_ptr(), std::ptr::null_mut());
            if options.is_null() {
                return Err(raster_error(&self.path, &last_gdal_error()));
            }
            let mut src = self.dataset()?.c_dataset();
            let mut usage_error = 0;
            let out = gdal_sys::GDALWarp(
                std::ptr::null(),
                dst.c_dataset(),
                1,
                &mut src,
                options,
                &mut usage_error,
            );
            gdal_sys::GDALWarpAppOptionsFree(options);
            if out.is_null() {
                return Err(raster_error(&self.path, &last_gdal_error()));
            }
        }
        Ok(())
    }
}

/// Whether `v` is the nodata value `nodata`, as GDAL compares them.
fn is_nodata(v: f32, nodata: f64) -> bool {
    if nodata.is_nan() {
        v.is_nan()
    } else {
        v == nodata as f32
    }
}

/// The map CRS as GDAL takes it, in traditional GIS axis order.
fn target_srs(target_crs: &str) -> Option<SpatialRef> {
    let mut srs = crate::vector::quiet_spatial_ref(target_crs)?;
    srs.set_axis_mapping_strategy(AxisMappingStrategy::TraditionalGisOrder);
    Some(srs)
}

fn warp_resampling(r: Resampling) -> &'static str {
    match r {
        Resampling::Nearest => "near",
        Resampling::Bilinear => "bilinear",
        Resampling::Cubic => "cubic",
    }
}

/// `GDALRasterIOEx` of a fractional window of `band` (`[x, y, width,
/// height]` in source pixels) into `size` samples of `f32`: the `gdal`
/// crate's `read_as` takes whole pixels only, which would shift a zoomed-in
/// raster by up to a source pixel. A buffer smaller than the window makes
/// GDAL read the overview that fits.
fn read_float_window(
    band: &RasterBand,
    window: [f64; 4],
    size: (usize, usize),
    resampling: Resampling,
) -> Result<Vec<f32>, GdalError> {
    let (bw, bh) = size;
    let (xs, ys) = band.size();
    let x0 = window[0].floor().max(0.0);
    let y0 = window[1].floor().max(0.0);
    let x1 = (window[0] + window[2]).ceil().min(xs as f64).max(x0 + 1.0);
    let y1 = (window[1] + window[3]).ceil().min(ys as f64).max(y0 + 1.0);
    let alg = match resampling {
        Resampling::Nearest => gdal::raster::ResampleAlg::NearestNeighbour,
        Resampling::Bilinear => gdal::raster::ResampleAlg::Bilinear,
        Resampling::Cubic => gdal::raster::ResampleAlg::Cubic,
    };
    let mut data = vec![0f32; bw * bh];
    // SAFETY: an all-zero GDALRasterIOExtraArg is a valid (version 0)
    // argument block; version 1 reads only the fields set here. `data`
    // holds `bw × bh` f32s, which GDAL writes with the default spacing,
    // and the band outlives the call.
    let rv = unsafe {
        let mut extra: gdal_sys::GDALRasterIOExtraArg = std::mem::zeroed();
        extra.nVersion = 1;
        extra.eResampleAlg = alg.to_gdal();
        extra.bFloatingPointWindowValidity = 1;
        extra.dfXOff = window[0];
        extra.dfYOff = window[1];
        extra.dfXSize = window[2];
        extra.dfYSize = window[3];
        gdal_sys::GDALRasterIOEx(
            band.c_rasterband(),
            gdal_sys::GDALRWFlag::GF_Read,
            x0 as i32,
            y0 as i32,
            (x1 - x0) as i32,
            (y1 - y0) as i32,
            data.as_mut_ptr().cast(),
            bw as i32,
            bh as i32,
            f32::gdal_ordinal(),
            0,
            0,
            &mut extra,
        )
    };
    if rv != gdal_sys::CPLErr::CE_None {
        return Err(last_gdal_error());
    }
    Ok(data)
}

/// Compression of a GeoTIFF written by [`GeoTiffWriter`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TiffCompression {
    None,
    #[default]
    Lzw,
    Deflate,
}

impl TiffCompression {
    fn gdal_name(self) -> &'static str {
        match self {
            TiffCompression::None => "NONE",
            TiffCompression::Lzw => "LZW",
            TiffCompression::Deflate => "DEFLATE",
        }
    }
}

/// The WKT of a CRS definition (`EPSG:8857`, a PROJ string, WKT, …), parsed
/// without file or network access as [`validate_crs`](crate::validate_crs)
/// parses it: what a GeoTIFF or a `.prj` file carries.
pub fn crs_wkt(definition: &str) -> Result<String, DataError> {
    let srs = crate::vector::spatial_ref_without_io(definition)
        .ok_or_else(|| DataError::invalid_crs(definition, "PROJ does not recognise it"))?;
    Ok(srs.to_wkt()?)
}

/// The ESRI WKT (WKT1, ESRI names) of a CRS definition, parsed as by
/// [`crs_wkt`]: what a `.prj` next to a world file holds, as ArcGIS and
/// GDAL's own `.prj` files have it.
pub fn crs_esri_wkt(definition: &str) -> Result<String, DataError> {
    let srs = crate::vector::spatial_ref_without_io(definition)
        .ok_or_else(|| DataError::invalid_crs(definition, "PROJ does not recognise it"))?;
    srs.morph_to_esri()?;
    Ok(srs.to_wkt()?)
}

/// Write GDAL's auxiliary georeference for a private, freshly rendered PNG.
/// GDAL's PNG driver consumes a world file but does not consume an ESRI PRJ.
/// GDAL serializes the WKT, axis mapping and pixel-corner affine itself.
pub fn write_png_georeference(
    path: &Path,
    wkt: &str,
    affine: &[f64; 6],
) -> Result<PathBuf, DataError> {
    configure_gdal();
    let mut dataset = Dataset::open(path)?;
    let mut srs = SpatialRef::from_wkt(wkt)?;
    srs.set_axis_mapping_strategy(AxisMappingStrategy::TraditionalGisOrder);
    dataset.set_spatial_ref(&srs)?;
    dataset.set_geo_transform(affine)?;
    dataset.close()?;
    let companion = path.with_added_extension("aux.xml");
    if !companion.is_file() {
        return Err(DataError::Other(
            "GDAL could not write PNG georeferencing metadata. Enable GDAL PAM or choose GeoTIFF."
                .into(),
        ));
    }
    Ok(companion)
}

/// How a [`GeoTiffWriter`] lays its file out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GeoTiffLayout {
    pub width: u32,
    pub height: u32,
    /// A fourth, alpha band; without it the strips' alpha is dropped.
    pub alpha: bool,
    /// Bits per sample: 8 (`Byte` bands) or 16 (`UInt16`).
    pub bits: u8,
    pub compression: TiffCompression,
}

/// An RGB(A) GeoTIFF of 8 or 16 bits a sample written strip by strip
/// through GDAL's GTiff driver: tiled, compressed as asked (LZW and DEFLATE
/// with `PREDICTOR=2`, horizontal differencing, which shrinks a map's flat
/// fills further), BigTIFF when it could pass 4 GB (`BIGTIFF=IF_SAFER`), and
/// with the geotransform and CRS set at creation, so every TIFF it writes
/// is a GeoTIFF. With `alpha` the fourth band is unassociated (straight)
/// alpha, as in the strips' unpremultiplied RGBA.
pub struct GeoTiffWriter {
    ds: Dataset,
    layout: GeoTiffLayout,
    band8: Vec<u8>,
    band16: Vec<u16>,
}

impl GeoTiffWriter {
    /// Create `path`, replacing a file there. `geo_transform` is GDAL's
    /// `[x0, dx, 0, y0, 0, dy]`, from the top-left corner of the top-left
    /// pixel; `crs_wkt` is the map CRS as WKT ([`crs_wkt`]). Bits other
    /// than 8 and 16 are refused. `dpi` sets print resolution independently
    /// of the map's geotransform.
    pub fn create(
        path: &Path,
        layout: GeoTiffLayout,
        geo_transform: [f64; 6],
        crs_wkt: &str,
        dpi: f64,
    ) -> Result<Self, DataError> {
        if !(dpi.is_finite() && dpi > 0.0) {
            return Err(DataError::Other(
                "TIFF resolution must be a positive finite number of dots per inch".into(),
            ));
        }
        let driver = DriverManager::get_driver_by_name("GTiff")?;
        let mut options = vec![
            format!("COMPRESS={}", layout.compression.gdal_name()),
            "TILED=YES".to_string(),
            "BIGTIFF=IF_SAFER".to_string(),
            "PHOTOMETRIC=RGB".to_string(),
        ];
        if layout.compression != TiffCompression::None {
            options.push("PREDICTOR=2".to_string());
        }
        if layout.alpha {
            // Unassociated alpha, the strips' straight RGBA.
            options.push("ALPHA=NON-PREMULTIPLIED".to_string());
        }
        let options = RasterCreationOptions::from_iter(options);
        let bands = if layout.alpha { 4 } else { 3 };
        let (width, height) = (layout.width as usize, layout.height as usize);
        let mut ds = match layout.bits {
            8 => driver.create_with_band_type_with_options::<u8, _>(
                path, width, height, bands, &options,
            )?,
            16 => driver.create_with_band_type_with_options::<u16, _>(
                path, width, height, bands, &options,
            )?,
            bits => {
                return Err(DataError::Other(format!(
                    "a GeoTIFF export has 8 or 16 bits a sample, not {bits}"
                )));
            }
        };
        let colours = [
            ColorInterpretation::RedBand,
            ColorInterpretation::GreenBand,
            ColorInterpretation::BlueBand,
            ColorInterpretation::AlphaBand,
        ];
        for (i, colour) in colours.into_iter().take(bands).enumerate() {
            ds.rasterband(i + 1)?.set_color_interpretation(colour)?;
        }
        ds.set_geo_transform(&geo_transform)?;
        ds.set_projection(crs_wkt)?;
        // These supported dataset metadata items become baseline TIFF
        // tags, independent of the GeoTIFF model/pixel scale tags.
        let resolution = dpi.to_string();
        ds.set_metadata_item("TIFFTAG_XRESOLUTION", &resolution, "")?;
        ds.set_metadata_item("TIFFTAG_YRESOLUTION", &resolution, "")?;
        ds.set_metadata_item("TIFFTAG_RESOLUTIONUNIT", "2", "")?; // inch
        Ok(GeoTiffWriter {
            ds,
            layout,
            band8: Vec::new(),
            band16: Vec::new(),
        })
    }

    /// Write `height` rows of unpremultiplied RGBA (row-major, `width ×
    /// height × 4` samples) starting at row `y`: bytes at 8 bits, at 16
    /// native-endian `u16`s, two bytes each.
    pub fn write_strip(&mut self, y: u32, height: u32, rgba: &[u8]) -> Result<(), DataError> {
        let size = (self.layout.width as usize, height as usize);
        let cells = size
            .0
            .checked_mul(size.1)
            .ok_or_else(|| DataError::Other("TIFF strip dimensions overflow".into()))?;
        let sample_bytes = if self.layout.bits == 16 { 8 } else { 4 };
        if height == 0
            || y.checked_add(height)
                .is_none_or(|end| end > self.layout.height)
            || cells.checked_mul(sample_bytes) != Some(rgba.len())
        {
            return Err(DataError::Other(
                "TIFF strip is outside the image or has a mismatched sample count".into(),
            ));
        }
        let at = (0, y as isize);
        let bands = if self.layout.alpha { 4 } else { 3 };
        for b in 0..bands {
            let mut band = self.ds.rasterband(b + 1)?;
            if self.layout.bits == 16 {
                let mut data = std::mem::take(&mut self.band16);
                data.clear();
                let capacity_limit = data.capacity().max(cells.saturating_mul(2));
                data.try_reserve_exact(cells)
                    .map_err(|e| DataError::Other(e.to_string()))?;
                if data.capacity() > capacity_limit {
                    return Err(DataError::Other(
                        "TIFF channel allocator exceeds admitted capacity".into(),
                    ));
                }
                data.extend(
                    rgba.chunks_exact(8)
                        .map(|p| u16::from_ne_bytes([p[2 * b], p[2 * b + 1]])),
                );
                let mut buffer = Buffer::new(size, data);
                band.write(at, size, &mut buffer)?;
                self.band16 = buffer.into_shape_and_vec().1;
            } else {
                let mut data = std::mem::take(&mut self.band8);
                data.clear();
                let capacity_limit = data.capacity().max(cells.saturating_mul(2));
                data.try_reserve_exact(cells)
                    .map_err(|e| DataError::Other(e.to_string()))?;
                if data.capacity() > capacity_limit {
                    return Err(DataError::Other(
                        "TIFF channel allocator exceeds admitted capacity".into(),
                    ));
                }
                data.extend(rgba.chunks_exact(4).map(|p| p[b]));
                let mut buffer = Buffer::new(size, data);
                band.write(at, size, &mut buffer)?;
                self.band8 = buffer.into_shape_and_vec().1;
            }
        }
        // Write the strip's blocks out and drop them from GDAL's block
        // cache, which would otherwise hold the image up to GDAL_CACHEMAX
        // (5 % of RAM by default, 3 GB on a 64 GB Mac).
        self.ds.flush_cache()?;
        Ok(())
    }

    /// Flush and close the file.
    pub fn finish(self) -> Result<(), DataError> {
        let mut ds = self.ds;
        ds.flush_cache()?;
        Ok(ds.close()?)
    }
}

/// Write a one-band Float32 GeoTIFF of `width × height` samples (row-major
/// from the top left) with `geo_transform` and `crs_wkt`, `nodata` its
/// nodata value (NaN marks no data): a STAC band window as it was read
/// (#347), raw values, nothing rescaled. Tiled and DEFLATE-compressed with
/// the floating-point predictor (a window is mostly integer counts and NaN,
/// which compress well), through the GTiff driver.
pub fn write_float32_geotiff(
    path: &Path,
    width: usize,
    height: usize,
    geo_transform: [f64; 6],
    crs_wkt: &str,
    data: &[f32],
    nodata: f32,
) -> Result<(), DataError> {
    write_float32_grid(
        path,
        [width, height],
        geo_transform,
        crs_wkt,
        data.to_vec(),
        nodata,
        None,
    )
}

/// Store native height samples without allocating a second window. The
/// caller has already verified metres against the source's metadata.
pub fn write_metric_dem(
    path: &Path,
    size: [usize; 2],
    geo_transform: [f64; 6],
    crs_wkt: &str,
    data: Vec<f32>,
    nodata: f32,
) -> Result<(), DataError> {
    write_float32_grid(
        path,
        size,
        geo_transform,
        crs_wkt,
        data,
        nodata,
        Some(c"metre"),
    )
}

fn write_float32_grid(
    path: &Path,
    [width, height]: [usize; 2],
    geo_transform: [f64; 6],
    crs_wkt: &str,
    data: Vec<f32>,
    nodata: f32,
    unit: Option<&std::ffi::CStr>,
) -> Result<(), DataError> {
    if width == 0 || height == 0 || width.checked_mul(height) != Some(data.len()) {
        return Err(DataError::Other(
            "a Float32 GeoTIFF needs width × height samples".into(),
        ));
    }
    let driver = DriverManager::get_driver_by_name("GTiff")?;
    let options = RasterCreationOptions::from_iter([
        "TILED=YES",
        "COMPRESS=DEFLATE",
        "PREDICTOR=3",
        "NUM_THREADS=ALL_CPUS",
    ]);
    let mut ds =
        driver.create_with_band_type_with_options::<f32, _>(path, width, height, 1, &options)?;
    ds.set_geo_transform(&geo_transform)?;
    ds.set_projection(crs_wkt)?;
    {
        let mut band = ds.rasterband(1)?;
        band.set_no_data_value(Some(f64::from(nodata)))?;
        if let Some(unit) = unit {
            // SAFETY: GDAL copies the NUL-terminated unit during this call.
            // Both the borrowed raster band and unit outlive it.
            if unsafe { gdal_sys::GDALSetRasterUnitType(band.c_rasterband(), unit.as_ptr()) }
                != gdal_sys::CPLErr::CE_None
            {
                return Err(DataError::Other(
                    "could not set the elevation band unit".into(),
                ));
            }
        }
        let mut buffer = Buffer::new((width, height), data);
        band.write((0, 0), (width, height), &mut buffer)?;
    }
    ds.flush_cache()?;
    Ok(ds.close()?)
}

/// Small rasters written with GDAL's GTiff driver, for tests here and in
/// the crates above (no binary fixtures are committed).
#[doc(hidden)]
pub mod test_rasters {
    use std::path::Path;

    use gdal::DriverManager;
    use gdal::raster::Buffer;

    /// The gradient's side, in pixels, and its pixel size in degrees: it
    /// covers 0° to 32° east and north.
    pub const GRADIENT_SIDE: usize = 256;
    pub const GRADIENT_PIXEL: f64 = 0.125;
    pub const GRADIENT_NODATA: f64 = -9999.0;
    /// The top-left `NODATA_SIDE × NODATA_SIDE` pixels are nodata.
    pub const NODATA_SIDE: usize = 16;

    /// The gradient's value at a pixel: column plus row, 0 to 510.
    pub fn gradient_value(col: usize, row: usize) -> f32 {
        (col + row) as f32
    }

    /// A 256 × 256 Float32 GeoTIFF in EPSG:4326 over 0°–32° E, 0°–32° N,
    /// each pixel [`gradient_value`], the top-left 16 × 16 nodata (−9999),
    /// with nearest-neighbour overviews at 2 and 4.
    pub fn write_gradient(path: &Path) {
        let n = GRADIENT_SIDE;
        let driver = DriverManager::get_driver_by_name("GTiff").unwrap();
        let mut ds = driver
            .create_with_band_type::<f32, _>(path, n, n, 1)
            .unwrap();
        ds.set_geo_transform(&[0.0, GRADIENT_PIXEL, 0.0, 32.0, 0.0, -GRADIENT_PIXEL])
            .unwrap();
        ds.set_projection(&super::crs_wkt("EPSG:4326").unwrap())
            .unwrap();
        let data: Vec<f32> = (0..n * n)
            .map(|i| {
                let (col, row) = (i % n, i / n);
                if col < NODATA_SIDE && row < NODATA_SIDE {
                    GRADIENT_NODATA as f32
                } else {
                    gradient_value(col, row)
                }
            })
            .collect();
        {
            let mut band = ds.rasterband(1).unwrap();
            band.set_no_data_value(Some(GRADIENT_NODATA)).unwrap();
            band.write((0, 0), (n, n), &mut Buffer::new((n, n), data))
                .unwrap();
        }
        ds.build_overviews("NEAREST", &[2, 4], &[]).unwrap();
        ds.close().unwrap();
    }

    /// A 16 × 16 Float32 GeoTIFF in EPSG:2056 at 10 m from (2 600 000,
    /// 1 200 000), heights `(i − 50) · factor` metres rising row by row:
    /// the terrain tests' Swiss gradient, `factor` 1, and a steeper one for
    /// a DEM replacement on the same grid (#318).
    pub fn write_lv95_gradient(path: &Path, factor: f32) {
        let driver = DriverManager::get_driver_by_name("GTiff").unwrap();
        let mut ds = driver
            .create_with_band_type::<f32, _>(path, 16, 16, 1)
            .unwrap();
        ds.set_projection(&super::crs_wkt("EPSG:2056").unwrap())
            .unwrap();
        ds.set_geo_transform(&[2_600_000., 10., 0., 1_200_000., 0., -10.])
            .unwrap();
        let data: Vec<f32> = (0..256).map(|i| (i as f32 - 50.) * factor).collect();
        ds.rasterband(1)
            .unwrap()
            .write((0, 0), (16, 16), &mut Buffer::new((16, 16), data))
            .unwrap();
        ds.close().unwrap();
    }

    /// The RGB fixture's side, in pixels; it covers 0°–32° E and N.
    pub const RGB_SIDE: usize = 64;

    /// The RGB fixture's red, green and blue at a pixel: red rising to the
    /// east, green to the south, a constant blue.
    pub fn rgb_value(col: usize, row: usize) -> [u8; 3] {
        [(col * 4) as u8, (row * 4) as u8, 160]
    }

    /// A 64 × 64 three-band Byte GeoTIFF in EPSG:4326 over 0°–32° E and N,
    /// each pixel [`rgb_value`].
    pub fn write_rgb(path: &Path) {
        let n = RGB_SIDE;
        let driver = DriverManager::get_driver_by_name("GTiff").unwrap();
        let mut ds = driver
            .create_with_band_type::<u8, _>(path, n, n, 3)
            .unwrap();
        let px = 32.0 / n as f64;
        ds.set_geo_transform(&[0.0, px, 0.0, 32.0, 0.0, -px])
            .unwrap();
        ds.set_projection(&super::crs_wkt("EPSG:4326").unwrap())
            .unwrap();
        for c in 0..3 {
            let data: Vec<u8> = (0..n * n).map(|i| rgb_value(i % n, i / n)[c]).collect();
            ds.rasterband(c + 1)
                .unwrap()
                .write((0, 0), (n, n), &mut Buffer::new((n, n), data))
                .unwrap();
        }
        ds.close().unwrap();
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn remote_gdal_configuration_preserves_environment_overrides() {
        if std::env::var_os("CARTO_GDAL_CONFIG_CHILD").is_some() {
            super::configure_gdal();
            {
                let _remote = super::RemoteDirectoryPolicy::for_path(std::path::Path::new(
                    "https://example.test/cog",
                ));
                assert_eq!(
                    gdal::config::get_config_option("GDAL_DISABLE_READDIR_ON_OPEN", "unset")
                        .unwrap(),
                    "EMPTY_DIR"
                );
            }
            assert_eq!(
                gdal::config::get_config_option("GDAL_DISABLE_READDIR_ON_OPEN", "unset").unwrap(),
                "unset"
            );
            for &(key, default) in super::HTTP_DEFAULTS {
                let expected = if key == "GDAL_HTTP_TIMEOUT" {
                    "7"
                } else {
                    default
                };
                assert_eq!(
                    gdal::config::get_config_option(key, "missing").unwrap(),
                    expected
                );
            }
            assert_eq!(
                gdal::config::get_config_option("CPL_VSIL_CURL_ALLOWED_EXTENSIONS", "unset")
                    .unwrap(),
                "unset"
            );
            return;
        }
        let mut child = std::process::Command::new(std::env::current_exe().unwrap());
        child
            .args([
                "--exact",
                "raster::tests::remote_gdal_configuration_preserves_environment_overrides",
            ])
            .env("CARTO_GDAL_CONFIG_CHILD", "1")
            .env_remove("CPL_VSIL_CURL_ALLOWED_EXTENSIONS")
            .env_remove("GDAL_DISABLE_READDIR_ON_OPEN");
        for &(key, _) in super::HTTP_DEFAULTS {
            child.env_remove(key);
        }
        let out = child.env("GDAL_HTTP_TIMEOUT", "7").output().unwrap();
        assert!(
            out.status.success(),
            "{}\n{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
    }

    #[test]
    fn http_defaults_do_not_hide_local_world_files() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("local.png");
        let source = gdal::DriverManager::get_driver_by_name("MEM")
            .unwrap()
            .create_with_band_type::<u8, _>("", 8, 8, 1)
            .unwrap();
        source
            .create_copy(
                &gdal::DriverManager::get_driver_by_name("PNG").unwrap(),
                &path,
                &gdal::raster::RasterCreationOptions::default(),
            )
            .unwrap()
            .close()
            .unwrap();
        std::fs::write(path.with_extension("pgw"), "1\n0\n0\n-1\n20.5\n29.5\n").unwrap();
        let reader = super::RasterReader::open(&path).unwrap();
        assert_eq!(
            reader.info().geo_transform,
            Some([20.0, 1.0, 0.0, 30.0, 0.0, -1.0])
        );
    }

    /// Public COG used by GDAL's raster-info documentation. Opt in because
    /// this needs Internet access and a public service outside our control.
    #[test]
    #[ignore = "requires public Sentinel COG network access"]
    fn remote_cog_reads_an_overview_window() {
        let url = "https://sentinel-cogs.s3.us-west-2.amazonaws.com/sentinel-s2-l2a-cogs/36/Q/WD/2020/7/S2A_36QWD_20200701_0_L2A/TCI.tif";
        let reader = super::RasterReader::open(std::path::Path::new(url)).unwrap();
        assert!(reader.info().width > 1_000);
        let extent = reader.extent_in("EPSG:4326").unwrap();
        let window = reader
            .read_window(
                "EPSG:4326",
                extent,
                128,
                128,
                &[1, 2, 3],
                carto_core::Resampling::Bilinear,
                true,
            )
            .unwrap();
        assert_eq!(
            (window.width, window.height, window.bands.len()),
            (128, 128, 3)
        );
        assert!(
            window
                .bands
                .iter()
                .all(|band| band.iter().any(|value| value.is_finite()))
        );
    }

    use super::*;
    use gdal::Metadata;

    /// The level a pixel's channel `c` has: a red square with a
    /// transparent border, in `bits` (255 or 65 535 at full).
    fn sample(x: u32, y: u32, c: usize, bits: u8) -> u16 {
        let full = if bits == 16 { u16::MAX } else { 255 };
        let inside = (5..35).contains(&x) && (5..25).contains(&y);
        match c {
            0 | 3 if inside => full,
            // A ramp in green, to tell the 16-bit levels apart.
            1 if inside && bits == 16 => (x * 1000 + y) as u16,
            _ => 0,
        }
    }

    /// A 40×30 TIFF of [`sample`]'s picture, written in two strips.
    fn write(path: &Path, alpha: bool, bits: u8, compression: TiffCompression) {
        let (width, height) = (40u32, 30u32);
        let gt = [1000.0, 5.0, 0.0, 2000.0, 0.0, -5.0];
        let wkt = crs_wkt("EPSG:8857").unwrap();
        let layout = GeoTiffLayout {
            width,
            height,
            alpha,
            bits,
            compression,
        };
        let mut tiff = GeoTiffWriter::create(path, layout, gt, &wkt, 72.0).unwrap();
        for (y0, rows) in [(0, 16), (16, 14)] {
            let mut rgba = Vec::new();
            for y in y0..y0 + rows {
                for x in 0..width {
                    for c in 0..4 {
                        let v = sample(x, y, c, bits);
                        if bits == 16 {
                            rgba.extend(v.to_ne_bytes());
                        } else {
                            rgba.push(v as u8);
                        }
                    }
                }
            }
            tiff.write_strip(y0, rows, &rgba).unwrap();
        }
        tiff.finish().unwrap();
    }

    #[test]
    fn geotiffs_carry_size_bands_geotransform_and_crs() {
        let dir = tempfile::tempdir().unwrap();
        let mut sizes = Vec::new();
        for compression in [
            TiffCompression::None,
            TiffCompression::Lzw,
            TiffCompression::Deflate,
        ] {
            for alpha in [true, false] {
                let path = dir.path().join(format!("{compression:?}-{alpha}.tif"));
                write(&path, alpha, 8, compression);
                let info = raster_info(&path).unwrap();
                assert_eq!(info.driver, "GTiff");
                assert_eq!((info.width, info.height), (40, 30));
                assert_eq!(info.bands, if alpha { 4 } else { 3 });
                assert_eq!(info.band_type.as_deref(), Some("Byte"));
                assert_eq!(
                    info.geo_transform,
                    Some([1000.0, 5.0, 0.0, 2000.0, 0.0, -5.0])
                );
                let wkt = info.crs_wkt.unwrap();
                assert!(wkt.contains("Equal Earth"), "{wkt}");
                let ds = Dataset::open(&path).unwrap();
                let red = ds.rasterband(1).unwrap();
                let row = red.read_as::<u8>((0, 10), (40, 1), (40, 1), None).unwrap();
                assert_eq!(row.data()[2..7], [0, 0, 0, 255, 255]);
                // Horizontal differencing with either compression.
                let predictor = ds.metadata_item("PREDICTOR", "IMAGE_STRUCTURE");
                let expected = (compression != TiffCompression::None).then(|| "2".to_string());
                assert_eq!(predictor, expected, "{compression:?}");
                if alpha {
                    let a = ds.rasterband(4).unwrap();
                    assert_eq!(a.color_interpretation(), ColorInterpretation::AlphaBand);
                    sizes.push((compression, std::fs::metadata(&path).unwrap().len()));
                }
            }
        }
        let size = |c| sizes.iter().find(|(k, _)| *k == c).unwrap().1;
        assert!(size(TiffCompression::Lzw) < size(TiffCompression::None));
        assert!(size(TiffCompression::Deflate) < size(TiffCompression::None));
    }

    /// 16 bits: `UInt16` bands holding every level written, compressed or
    /// not; other depths are refused.
    #[test]
    fn sixteen_bit_geotiffs_keep_every_level() {
        let dir = tempfile::tempdir().unwrap();
        for compression in [TiffCompression::None, TiffCompression::Deflate] {
            let path = dir.path().join(format!("{compression:?}-16.tif"));
            write(&path, true, 16, compression);
            let info = raster_info(&path).unwrap();
            assert_eq!(info.bands, 4);
            assert_eq!(info.band_type.as_deref(), Some("UInt16"));
            let ds = Dataset::open(&path).unwrap();
            for (b, c) in [(1, 0), (2, 1), (4, 3)] {
                let band = ds.rasterband(b).unwrap();
                let all = band
                    .read_as::<u16>((0, 0), (40, 30), (40, 30), None)
                    .unwrap();
                let expected: Vec<u16> = (0..30)
                    .flat_map(|y| (0..40).map(move |x| sample(x, y, c, 16)))
                    .collect();
                assert!(all.data() == expected.as_slice(), "band {b}");
            }
        }
        let layout = GeoTiffLayout {
            width: 4,
            height: 4,
            alpha: false,
            bits: 12,
            compression: TiffCompression::Lzw,
        };
        let wkt = crs_wkt("EPSG:3857").unwrap();
        let err = GeoTiffWriter::create(&dir.path().join("12.tif"), layout, [0.0; 6], &wkt, 72.0)
            .err()
            .unwrap();
        assert!(err.to_string().contains("8 or 16 bits"), "{err}");
    }

    // The raster reader (#212) ----------------------------------------------

    use test_rasters::*;

    fn gradient(dir: &Path) -> RasterReader {
        let path = dir.join("gradient.tif");
        write_gradient(&path);
        RasterReader::open(&path).unwrap()
    }

    const WORLD: Bbox = Bbox {
        min_x: 0.0,
        min_y: 0.0,
        max_x: 32.0,
        max_y: 32.0,
    };

    /// The whole gradient read at 64 × 64 is its 4× downsample (from the
    /// overview), nodata reads as NaN, and without honouring nodata it is
    /// the value.
    #[test]
    fn a_downsampled_read_is_the_overview() {
        let dir = tempfile::tempdir().unwrap();
        let r = gradient(dir.path());
        assert_eq!(r.info().bands, 1);
        assert_eq!(r.info().alpha_band, None);
        let w = r
            .read_window("EPSG:4326", WORLD, 64, 64, &[1], Resampling::Nearest, true)
            .unwrap();
        assert_eq!((w.width, w.height, w.bands.len()), (64, 64, 1));
        assert_eq!(w.nodata, [Some(GRADIENT_NODATA as f32)]);
        for row in 0..64 {
            for col in 0..64 {
                let v = w.bands[0][row * 64 + col];
                if col < NODATA_SIDE / 4 && row < NODATA_SIDE / 4 {
                    assert!(v.is_nan(), "({col}, {row}) is nodata, read {v}");
                } else {
                    // The block's mean, within the nearest pick's offset.
                    let mean = gradient_value(col * 4, row * 4) + 3.0;
                    assert!((v - mean).abs() <= 3.0, "({col}, {row}): {v} vs {mean}");
                }
            }
        }
        let raw = r
            .read_window("EPSG:4326", WORLD, 64, 64, &[1], Resampling::Nearest, false)
            .unwrap();
        assert_eq!(raw.bands[0][0], GRADIENT_NODATA as f32);
    }

    /// Zoomed in, every source pixel covers whole samples, aligned to the
    /// fractional window: 2 × 2 pixels at 8 × 8 samples.
    #[test]
    fn a_zoomed_in_read_is_aligned_to_source_pixels() {
        let dir = tempfile::tempdir().unwrap();
        let r = gradient(dir.path());
        // Pixels (100, 50) and (101, 51) and the two between.
        let p = GRADIENT_PIXEL;
        let extent = Bbox::new(100.0 * p, 32.0 - 52.0 * p, 102.0 * p, 32.0 - 50.0 * p);
        let w = r
            .read_window("EPSG:4326", extent, 8, 8, &[1], Resampling::Nearest, true)
            .unwrap();
        for row in 0..8 {
            for col in 0..8 {
                let expected = gradient_value(100 + col / 4, 50 + row / 4);
                assert_eq!(w.bands[0][row * 8 + col], expected, "({col}, {row})");
            }
        }
    }

    /// The part of a window beyond the raster reads as NaN.
    #[test]
    fn a_window_partly_outside_is_nan_there() {
        let dir = tempfile::tempdir().unwrap();
        let r = gradient(dir.path());
        let extent = Bbox::new(-8.0, 0.0, 24.0, 32.0);
        let w = r
            .read_window("EPSG:4326", extent, 64, 64, &[1], Resampling::Nearest, true)
            .unwrap();
        for row in 0..64 {
            for col in 0..16 {
                assert!(w.bands[0][row * 64 + col].is_nan(), "({col}, {row})");
            }
            let v = w.bands[0][row * 64 + 40];
            // Sample 40 is 12° east: source column 96 to 99.
            let mean = gradient_value(96, row * 4) + 3.0;
            assert!((v - mean).abs() <= 3.0, "(40, {row}): {v} vs {mean}");
        }
    }

    /// Warped into Web Mercator, each sample holds the source pixel its
    /// centre maps back into (the inverse geotransform of its longitude
    /// and latitude), and samples beyond the raster are NaN.
    #[test]
    fn a_warped_read_puts_cells_where_they_belong() {
        let dir = tempfile::tempdir().unwrap();
        let r = gradient(dir.path());
        let mut wgs84 = SpatialRef::from_epsg(4326).unwrap();
        wgs84.set_axis_mapping_strategy(AxisMappingStrategy::TraditionalGisOrder);
        let mut merc = SpatialRef::from_epsg(3857).unwrap();
        merc.set_axis_mapping_strategy(AxisMappingStrategy::TraditionalGisOrder);
        let to_merc = CoordTransform::new(&wgs84, &merc).unwrap();
        let to_wgs84 = CoordTransform::new(&merc, &wgs84).unwrap();
        // 4° to 36° E (beyond the raster east of 32°), 4° to 28° N.
        let (mut xs, mut ys) = ([4.0, 36.0], [4.0, 28.0]);
        to_merc.transform_coords(&mut xs, &mut ys, &mut []).unwrap();
        let extent = Bbox::new(xs[0], ys[0], xs[1], ys[1]);
        // Finer than the raster, so no overview: 0.1° a sample.
        let (n, m) = (320usize, 240usize);
        let w = r
            .read_window("EPSG:3857", extent, n, m, &[1], Resampling::Nearest, true)
            .unwrap();
        let (ux, uy) = (extent.width() / n as f64, extent.height() / m as f64);
        let (mut exact, mut inside) = (0, 0);
        for row in 0..m {
            for col in 0..n {
                let mut x = [extent.min_x + (col as f64 + 0.5) * ux];
                let mut y = [extent.max_y - (row as f64 + 0.5) * uy];
                to_wgs84.transform_coords(&mut x, &mut y, &mut []).unwrap();
                let v = w.bands[0][row * n + col];
                let (sc, sr) = (x[0] / GRADIENT_PIXEL, (32.0 - y[0]) / GRADIENT_PIXEL);
                if sc > 256.5 {
                    assert!(v.is_nan(), "({col}, {row}) is east of the raster: {v}");
                    continue;
                }
                if sc >= 255.5 {
                    continue; // the edge
                }
                inside += 1;
                // The pixel the centre falls in, or a neighbour within the
                // warp's approximation (`-et 0.125`, a tenth of a pixel here).
                let near = |s: f64| [s - 0.15, s, s + 0.15].map(|s| s.max(0.0) as usize);
                let ok = near(sc)
                    .iter()
                    .any(|&c| near(sr).iter().any(|&r| gradient_value(c, r) == v));
                assert!(ok, "({col}, {row}): {v} is not pixel ({sc:.2}, {sr:.2})");
                exact += usize::from(v == gradient_value(sc as usize, sr as usize));
            }
        }
        assert!(exact * 10 >= inside * 7, "{exact} of {inside} exact");
    }

    #[test]
    fn projected_world_uses_overviews_but_close_views_keep_base_pixels() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("world.tif");
        let mut ds = DriverManager::get_driver_by_name("GTiff")
            .unwrap()
            .create_with_band_type::<u16, _>(&path, 1024, 512, 1)
            .unwrap();
        ds.set_geo_transform(&[-180.0, 360.0 / 1024.0, 0.0, 90.0, 0.0, -180.0 / 512.0])
            .unwrap();
        ds.set_projection(&crs_wkt("EPSG:4326").unwrap()).unwrap();
        ds.rasterband(1).unwrap().fill(100.0, None).unwrap();
        // Non-power-of-two sizes exercise actual overview dimensions.
        ds.build_overviews("NEAREST", &[3, 5, 9, 17], &[]).unwrap();
        let band = ds.rasterband(1).unwrap();
        for i in 0..band.overview_count().unwrap() {
            band.overview(i as usize)
                .unwrap()
                .fill(700.0 + 100.0 * f64::from(i), None)
                .unwrap();
        }
        ds.close().unwrap();
        let reader = RasterReader::open(&path).unwrap();
        let fitted = reader.extent_in("EPSG:3857").unwrap();
        assert!((fitted.max_x - 20_037_508.343).abs() < 1.0);
        assert!(fitted.min_y < -20_000_000.0 && fitted.min_y > -20_100_000.0);
        assert!(fitted.max_y > 20_000_000.0 && fitted.max_y < 20_100_000.0);
        assert_eq!(
            reader.extent_in("EPSG:4326"),
            Some(Bbox::new(-180.0, -90.0, 180.0, 90.0))
        );
        let equal_earth = reader.extent_in("EPSG:8857").unwrap();
        assert!(equal_earth.width() > 34_000_000.0 && equal_earth.width() < 35_000_000.0);
        assert!(equal_earth.height() > 16_000_000.0 && equal_earth.height() < 17_000_000.0);
        let mut polar = reader.info().clone();
        polar.geo_transform = Some([-180.0, 360.0 / 1024.0, 0.0, 90.0, 0.0, -1.0 / 512.0]);
        assert!(polar.extent_in("EPSG:3857").is_none());
        assert!(polar.extent_in("EPSG:8857").is_some());
        // A world raster's pole-inclusive Mercator fit from native COG
        // acceptance. Most of this viewport is outside the valid map.
        let extent = Bbox::new(-400172323.557, -266781549.038, 400172323.557, 266781549.038);
        let world = reader
            .read_window("EPSG:3857", extent, 96, 64, &[1], Resampling::Nearest, true)
            .unwrap();
        let values: Vec<_> = world.bands[0]
            .iter()
            .copied()
            .filter(|v| v.is_finite())
            .collect();
        assert!(!values.is_empty());
        assert!(
            values.iter().all(|&v| v == 800.0),
            "world read did not use the suitable overview"
        );
        let close = reader
            .read_window(
                "EPSG:3857",
                Bbox::new(0.0, 0.0, 100_000.0, 100_000.0),
                96,
                64,
                &[1],
                Resampling::Nearest,
                true,
            )
            .unwrap();
        assert!(close.bands[0].iter().all(|&v| v == 100.0));
        let edge = reader
            .read_window(
                "EPSG:3857",
                Bbox::new(20_000_000.0, 0.0, 20_100_000.0, 100_000.0),
                96,
                64,
                &[1],
                Resampling::Nearest,
                true,
            )
            .unwrap();
        assert!(edge.bands[0].contains(&100.0));
        assert!(edge.bands[0].iter().any(|v| v.is_nan()));
        assert!(edge.bands[0].iter().all(|v| v.is_nan() || *v == 100.0));
    }

    #[test]
    fn rgb_bands_read_together() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("rgb.tif");
        write_rgb(&path);
        let r = RasterReader::open(&path).unwrap();
        assert_eq!(r.info().bands, 3);
        let w = r
            .read_window(
                "EPSG:4326",
                WORLD,
                64,
                64,
                &[1, 2, 3],
                Resampling::Nearest,
                true,
            )
            .unwrap();
        assert_eq!(w.nodata, [None, None, None]);
        for (i, k) in [(0usize, 0usize), (63, 0), (10, 40), (63, 63)] {
            let rgb = rgb_value(i, k);
            for (c, band) in w.bands.iter().enumerate() {
                assert_eq!(band[k * 64 + i], f32::from(rgb[c]), "({i}, {k}) {c}");
            }
        }
        // Bands beyond the raster are an error.
        let err = r
            .read_window("EPSG:4326", WORLD, 4, 4, &[4], Resampling::Nearest, true)
            .unwrap_err();
        assert!(err.to_string().contains("band 4 does not exist"), "{err}");
    }

    #[test]
    fn extent_and_statistics() {
        let dir = tempfile::tempdir().unwrap();
        let r = gradient(dir.path());
        assert_eq!(r.extent_in("EPSG:4326"), Some(WORLD));
        let merc = r.extent_in("EPSG:3857").unwrap();
        assert!((merc.min_x).abs() < 1e-6 && (merc.max_x - 3_562_223.6).abs() < 1.0);
        assert!((merc.max_y - 3_763_310.6).abs() < 1.0, "{merc:?}");
        let (min, max) = r.statistics(1).unwrap();
        assert!((16.0..=24.0).contains(&min), "min {min}");
        assert!((500.0..=510.0).contains(&max), "max {max}");
        assert_eq!(r.statistics(1).unwrap(), (min, max), "cached");
    }

    /// A missing file is GDAL's message, naming the path.
    #[test]
    fn a_missing_raster_is_the_gdal_message() {
        let err = RasterReader::open(Path::new("/nonexistent/dem.tif"))
            .err()
            .unwrap()
            .to_string();
        assert!(
            err.starts_with("could not read /nonexistent/dem.tif: "),
            "{err}"
        );
        assert!(err.contains("No such file or directory"), "{err}");
        assert_eq!(
            gdal_path(Path::new("https://example.com/a.tif")),
            Path::new("/vsicurl/https://example.com/a.tif")
        );
    }
}
