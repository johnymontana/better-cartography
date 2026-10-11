//! Raster archive tiles are decoded to RGBA, mosaicked only for the requested
//! viewport, then read/warped by the ordinary GDAL raster path.
use crate::pmtiles::{PmtilesReader, TileType, tile_id};
use crate::tiles::{MERCATOR_WIDTH, TileCoord, tiles_for_window};
use crate::{DataError, RasterInfo, RasterReader, RasterWindow};
use carto_core::{Bbox, Resampling};
use gdal::raster::{Buffer, ColorInterpretation};
use gdal::spatial_ref::SpatialRef;
use gdal::{Dataset, DriverManager};
use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
const MAX_DECODED_BYTES: usize = 256 * 1024 * 1024;
const MAX_MOSAIC_PIXELS: usize = 16_777_216;
struct Tile {
    size: usize,
    channels: [Vec<u8>; 4],
}
type Cache = VecDeque<(u64, Arc<Tile>)>;
pub(crate) struct PmtilesRaster {
    archive: PmtilesReader,
    tile_size: usize,
    cache: RefCell<Cache>,
    decodes: Cell<usize>,
}
fn error(message: impl std::fmt::Display) -> DataError {
    DataError::Other(format!("PMTiles raster: {message}"))
}
impl PmtilesRaster {
    pub(crate) fn open(path: &str) -> Result<Self, DataError> {
        let archive = PmtilesReader::open(path)?;
        if archive.info().tile_type == TileType::Mvt {
            return Err(error(
                "this archive contains vector tiles; choose a source layer",
            ));
        }
        let (id, bytes) = archive.first_tile()?;
        let tile = Arc::new(decode(bytes)?);
        let tile_size = tile.size;
        Ok(Self {
            archive,
            tile_size,
            cache: RefCell::new(VecDeque::from([(id, tile)])),
            decodes: Cell::new(1),
        })
    }
    pub(crate) fn info(&self) -> Result<RasterInfo, DataError> {
        let half = MERCATOR_WIDTH / 2.0;
        let b = self.archive.info().bounds;
        let lat = |v: f64| v.clamp(-85.0511287798066, 85.0511287798066).to_radians();
        let y = |v: f64| {
            (std::f64::consts::FRAC_PI_4 + lat(v) / 2.0).tan().ln() * half / std::f64::consts::PI
        };
        let left = b.min_x / 180.0 * half;
        let right = b.max_x / 180.0 * half;
        let bottom = y(b.min_y);
        let top = y(b.max_y);
        let resolution = MERCATOR_WIDTH
            / (self.tile_size as f64 * 2f64.powi(i32::from(self.archive.info().max_zoom)));
        Ok(RasterInfo {
            driver: "PMTiles".into(),
            width: ((right - left) / resolution).ceil().max(1.0) as usize,
            height: ((top - bottom) / resolution).ceil().max(1.0) as usize,
            bands: 4,
            band_type: Some("Byte".into()),
            geo_transform: Some([left, resolution, 0.0, top, 0.0, -resolution]),
            crs_wkt: Some(SpatialRef::from_epsg(3857)?.to_wkt()?),
            alpha_band: Some(4),
        })
    }
    fn tile(&self, coord: TileCoord) -> Result<Option<Arc<Tile>>, DataError> {
        let id = tile_id(coord.z, coord.x, coord.y)?;
        {
            let mut cache = self.cache.borrow_mut();
            if let Some(i) = cache.iter().position(|(key, _)| *key == id) {
                let entry = cache.remove(i).expect("cached tile");
                let tile = entry.1.clone();
                cache.push_back(entry);
                return Ok(Some(tile));
            }
        }
        let Some(bytes) = self.archive.tile(coord.z, coord.x, coord.y)? else {
            return Ok(None);
        };
        let tile = Arc::new(decode(bytes)?);
        if tile.size != self.tile_size {
            return Err(error("tiles have inconsistent dimensions"));
        }
        self.decodes.set(self.decodes.get() + 1);
        let mut cache = self.cache.borrow_mut();
        cache.push_back((id, tile.clone()));
        while cache.len() > 256
            || cache.len() * self.tile_size * self.tile_size * 4 > MAX_DECODED_BYTES
        {
            cache.pop_front();
        }
        Ok(Some(tile))
    }
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn read_window(
        &self,
        target_crs: &str,
        extent: Bbox,
        width: usize,
        height: usize,
        bands: &[u32],
        resampling: Resampling,
        nodata: bool,
    ) -> Result<RasterWindow, DataError> {
        for b in bands {
            if !(1..=4).contains(b) {
                return Err(error(format!("band {b} does not exist: it has 4")));
            }
        }
        let empty = || RasterWindow {
            width,
            height,
            bands: vec![vec![f32::NAN; width.saturating_mul(height)]; bands.len()],
            nodata: vec![None; bands.len()],
        };
        if width == 0 || height == 0 || !extent.is_valid() {
            return Ok(empty());
        }
        let half = MERCATOR_WIDTH / 2.0;
        let world = Bbox::new(-half, -half, half, half);
        let window = crate::layer_window(extent, "EPSG:3857", target_crs).unwrap_or(world);
        let cx = (extent.min_x + extent.max_x) / 2.0;
        let cy = (extent.min_y + extent.max_y) / 2.0;
        let step = (extent.width() / width as f64).max(extent.height() / height as f64);
        let sample = crate::transform_points(
            &[[cx, cy], [cx + step, cy], [cx, cy + step]],
            target_crs,
            "EPSG:3857",
        );
        let metres = sample[0]
            .and_then(|a| {
                sample[1..]
                    .iter()
                    .flatten()
                    .map(|b| (b[0] - a[0]).hypot(b[1] - a[1]))
                    .filter(|m| m.is_finite() && *m > 0.0)
                    .reduce(f64::max)
            })
            .unwrap_or(window.width() / width as f64);
        let info = self.archive.info();
        let zoom = (MERCATOR_WIDTH / (metres * self.tile_size as f64))
            .log2()
            .round()
            .clamp(f64::from(info.min_zoom), f64::from(info.max_zoom)) as u8;
        let coords = tiles_for_window(window, zoom, info.min_zoom);
        if coords.is_empty() {
            return Ok(empty());
        }
        let min_x = coords.iter().map(|c| c.x).min().unwrap();
        let max_x = coords.iter().map(|c| c.x).max().unwrap();
        let min_y = coords.iter().map(|c| c.y).min().unwrap();
        let max_y = coords.iter().map(|c| c.y).max().unwrap();
        let w = (max_x - min_x + 1) as usize * self.tile_size;
        let h = (max_y - min_y + 1) as usize * self.tile_size;
        if w.checked_mul(h).is_none_or(|n| n > MAX_MOSAIC_PIXELS) {
            return Err(error("requested tile mosaic exceeds 16 million pixels"));
        }
        let mut mosaic = DriverManager::get_driver_by_name("MEM")?
            .create_with_band_type::<u8, _>("", w, h, 4)?;
        let first = TileCoord {
            z: coords[0].z,
            x: min_x,
            y: min_y,
        }
        .bounds();
        let pixel = first.width() / self.tile_size as f64;
        mosaic.set_geo_transform(&[first.min_x, pixel, 0.0, first.max_y, 0.0, -pixel])?;
        mosaic.set_spatial_ref(&SpatialRef::from_epsg(3857)?)?;
        for (i, kind) in [
            ColorInterpretation::RedBand,
            ColorInterpretation::GreenBand,
            ColorInterpretation::BlueBand,
            ColorInterpretation::AlphaBand,
        ]
        .into_iter()
        .enumerate()
        {
            let mut band = mosaic.rasterband(i + 1)?;
            band.fill(0.0, None)?;
            band.set_color_interpretation(kind)?;
        }
        for coord in coords {
            if let Some(tile) = self.tile(coord)? {
                let offset = (
                    ((coord.x - min_x) as usize * self.tile_size) as isize,
                    ((coord.y - min_y) as usize * self.tile_size) as isize,
                );
                for (i, values) in tile.channels.iter().enumerate() {
                    mosaic.rasterband(i + 1)?.write(
                        offset,
                        (self.tile_size, self.tile_size),
                        &mut Buffer::new((self.tile_size, self.tile_size), values.clone()),
                    )?;
                }
            }
        }
        let reader = RasterReader::from_dataset(PathBuf::from("PMTiles mosaic"), mosaic)?;
        // Reading alpha explicitly preserves both image transparency and the
        // empty tiles in a same-CRS direct read, as well as a warped read.
        let mut requested = bands.to_vec();
        requested.push(4);
        let mut result = reader.read_window(
            target_crs, extent, width, height, &requested, resampling, nodata,
        )?;
        let alpha = result.bands.pop().expect("requested alpha");
        result.nodata.pop();
        for (values, band) in result.bands.iter_mut().zip(bands) {
            if *band != 4 {
                for (value, alpha) in values.iter_mut().zip(&alpha) {
                    if !alpha.is_finite() || *alpha <= 0.0 {
                        *value = f32::NAN;
                    }
                }
            }
        }
        Ok(result)
    }
}
fn decode(mut bytes: Vec<u8>) -> Result<Tile, DataError> {
    static ID: AtomicU64 = AtomicU64::new(0);
    let path = format!(
        "/vsimem/carto-pmtiles-{}-{}",
        std::process::id(),
        ID.fetch_add(1, Ordering::Relaxed)
    );
    let _file = gdal::vsi::create_mem_file_from_ref(&path, &mut bytes)?;
    let ds = Dataset::open(&path)?;
    let (w, h) = ds.raster_size();
    if w == 0 || w != h || w > 4096 || ds.raster_count() == 0 || ds.raster_count() > 4 {
        return Err(error(
            "tiles must be square images up to 4096 pixels with one to four bands",
        ));
    }
    let first = ds.rasterband(1)?;
    let mut channels: [Vec<u8>; 4] =
        std::array::from_fn(|i| vec![if i == 3 { 255 } else { 0 }; w * h]);
    if let Some(palette) = first.color_table() {
        let indices = first.read_band_as::<u8>()?;
        for (i, index) in indices.data().iter().enumerate() {
            let color = palette
                .entry_as_rgb(*index as usize)
                .ok_or_else(|| error("missing palette color"))?;
            for (channel, value) in channels
                .iter_mut()
                .zip([color.r, color.g, color.b, color.a])
            {
                channel[i] = value.clamp(0, 255) as u8;
            }
        }
    } else {
        let count = ds.raster_count();
        let gray = count <= 2;
        for (i, channel) in channels.iter_mut().enumerate() {
            let source = if i == 3 {
                if count == 2 || count == 4 {
                    Some(count)
                } else {
                    None
                }
            } else if gray {
                Some(1)
            } else {
                Some(i + 1)
            };
            if let Some(source) = source {
                *channel = ds
                    .rasterband(source)?
                    .read_band_as::<u8>()?
                    .into_shape_and_vec()
                    .1;
            }
        }
    }
    Ok(Tile { size: w, channels })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pmtiles::test_archives;
    fn archive(max_zoom: u8, size: u32) -> (tempfile::TempDir, PathBuf) {
        let mut tiles = Vec::new();
        for z in 0..=max_zoom {
            for x in 0..1 << z {
                for y in 0..1 << z {
                    tiles.push((z, x, y, carto_testkit::tiles::png(u32::from(z), x, y, size)));
                }
            }
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("raster.pmtiles");
        std::fs::write(
            &path,
            test_archives::archive(
                TileType::Png,
                &tiles,
                serde_json::json!({"attribution":"Fixture"}),
            ),
        )
        .unwrap();
        (dir, path)
    }
    #[test]
    fn raster_windows_warp_and_reuse_decoded_tiles() {
        let (_dir, path) = archive(2, 64);
        let reader = PmtilesRaster::open(path.to_str().unwrap()).unwrap();
        assert_eq!(reader.info().unwrap().alpha_band, Some(4));
        let half = MERCATOR_WIDTH / 2.0;
        let world = Bbox::new(-half, -half, half, half);
        let a = reader
            .read_window(
                "EPSG:3857",
                world,
                128,
                128,
                &[1, 2, 3, 4],
                Resampling::Nearest,
                true,
            )
            .unwrap();
        assert!(a.bands[0].contains(&0.0), "opaque black stays data");
        assert!(a.bands[3].iter().all(|v| *v == 255.0));
        let count = reader.decodes.get();
        let b = reader
            .read_window(
                "EPSG:3857",
                world,
                128,
                128,
                &[1, 2, 3, 4],
                Resampling::Nearest,
                true,
            )
            .unwrap();
        assert_eq!(reader.decodes.get(), count);
        assert_eq!(a.bands, b.bands);
        let warped = reader
            .read_window(
                "EPSG:8857",
                Bbox::new(-18e6, -8.5e6, 18e6, 8.5e6),
                128,
                64,
                &[1, 2, 3, 4],
                Resampling::Bilinear,
                true,
            )
            .unwrap();
        assert!(warped.bands[0].iter().any(|v| v.is_finite()));
        assert!(warped.bands[0].iter().any(|v| v.is_nan()));
        let standard = RasterReader::open(&path).unwrap();
        assert_eq!(standard.info().driver, "PMTiles");
        assert!(standard.is_current());
    }
    #[test]
    fn missing_raster_tiles_are_transparent_and_cache_is_bounded() {
        let (_dir, path) = archive(5, 8);
        let reader = PmtilesRaster::open(path.to_str().unwrap()).unwrap();
        for x in 0..9 {
            for y in 0..32 {
                reader.tile(TileCoord { z: 5, x, y }).unwrap();
            }
        }
        assert_eq!(reader.cache.borrow().len(), 256);
        let before = reader.decodes.get();
        reader.tile(TileCoord { z: 5, x: 0, y: 0 }).unwrap();
        assert_eq!(reader.decodes.get(), before + 1);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sparse.pmtiles");
        std::fs::write(
            &path,
            test_archives::archive(
                TileType::Png,
                &[(1, 0, 0, carto_testkit::tiles::png(1, 0, 0, 16))],
                serde_json::json!({}),
            ),
        )
        .unwrap();
        let reader = PmtilesRaster::open(path.to_str().unwrap()).unwrap();
        let tile = TileCoord { z: 1, x: 1, y: 1 };
        let out = reader
            .read_window(
                "EPSG:3857",
                tile.bounds(),
                16,
                16,
                &[1, 4],
                Resampling::Nearest,
                true,
            )
            .unwrap();
        assert!(out.bands[0].iter().all(|v| v.is_nan()));
        assert!(out.bands[1].iter().all(|v| *v == 0.0));
    }
}
