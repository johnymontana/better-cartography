//! Packed heights are losslessly decoded before GDAL sees numeric source pixels.
use std::fs;
use std::io::Cursor;
use std::path::Path;
use std::sync::Arc;

use carto_core::terrain::{
    ManagedTerrainFile, SourceRevision, TerrainDependency, TerrainDependencyManifest,
    TerrainDependencyState, TerrainEncoding, TerrainLocation, TerrainTileAddress, VerticalUnit,
};
use carto_terrain::{TerrainReadControl, TerrainReadError};
use gdal::raster::{Buffer, RasterCreationOptions};
use gdal::{DriverManager, Metadata};

use super::acquire::{AcquiredSource, resolve_url, sha_bytes};
use super::{Result, TerrainResolver, TerrainSourceRequest, TerrainTileSelection, http, invalid};

const WORLD: f64 = 40_075_016.685_578_49;
impl TerrainTileSelection {
    pub(crate) fn validate(&self, min_zoom: u8, max_zoom: u8) -> Result<()> {
        if self.zoom < min_zoom
            || self.zoom > max_zoom
            || self.zoom > 22
            || self.min_x > self.max_x
            || self.min_y > self.max_y
            || self.max_x >= 1u32 << self.zoom
            || self.max_y >= 1u32 << self.zoom
        {
            return Err(invalid("invalid bounded terrain XYZ selection"));
        }
        let count =
            (u64::from(self.max_x - self.min_x) + 1) * (u64::from(self.max_y - self.min_y) + 1);
        if count > 4096 {
            return Err(invalid(
                "terrain tile acquisition exceeds 4096 members; select a smaller region or coarser source zoom",
            ));
        }
        Ok(())
    }
}

pub(crate) fn acquire_tiles(
    request: &TerrainSourceRequest,
    resolver: &TerrainResolver,
    staging: &Path,
    control: &TerrainReadControl,
) -> Result<AcquiredSource> {
    acquire_tiles_pinned(request, resolver, staging, control, None)
}
pub(crate) fn acquire_tiles_pinned(
    request: &TerrainSourceRequest,
    resolver: &TerrainResolver,
    staging: &Path,
    control: &TerrainReadControl,
    pinned: Option<&TerrainDependencyManifest>,
) -> Result<AcquiredSource> {
    let TerrainLocation::TerrainTiles {
        template,
        encoding,
        min_zoom,
        max_zoom,
        tile_size,
    } = &request.location
    else {
        return Err(invalid("expected terrain tile source"));
    };
    if request.band != 1
        || request
            .vertical_unit
            .is_some_and(|u| u != VerticalUnit::Metres)
    {
        return Err(invalid(
            "packed terrain encodings produce metre elevations and use band 1",
        ));
    }
    request
        .location
        .validate()
        .map_err(|e| invalid(e.to_string()))?;
    if let Some(crs) = &request.horizontal_crs {
        let requested = gdal::spatial_ref::SpatialRef::from_definition(&crs.to_auth_string())
            .map_err(|_| invalid("invalid packed terrain horizontal CRS"))?;
        let expected = gdal::spatial_ref::SpatialRef::from_epsg(3857)
            .map_err(|_| invalid("Web Mercator unavailable"))?;
        if requested != expected {
            return Err(invalid(
                "XYZ terrain coordinates are EPSG:3857; a conflicting horizontal CRS override is not permitted",
            ));
        }
    }
    let selection=request.tile_selection.ok_or_else(||invalid("terrain tile inspection/preparation needs explicit bounded tile_selection (zoom and inclusive XYZ coverage)"))?;
    selection.validate(*min_zoom, *max_zoom)?;
    let per_pixel = WORLD / (f64::from(1u32 << selection.zoom) * f64::from(*tile_size));
    let width = u64::from(selection.max_x - selection.min_x + 1) * u64::from(*tile_size);
    let height = u64::from(selection.max_y - selection.min_y + 1) * u64::from(*tile_size);
    if width > i32::MAX as u64 || height > i32::MAX as u64 {
        return Err(invalid(
            "terrain mosaic dimensions exceed native addressing",
        ));
    }
    let left = -WORLD / 2.0 + f64::from(selection.min_x) * f64::from(*tile_size) * per_pixel;
    let top = WORLD / 2.0 - f64::from(selection.min_y) * f64::from(*tile_size) * per_pixel;
    let mut placed: Vec<PlacedTile> = Vec::new();
    let metadata_size = super::acquire::encoded_size(request, 64 * 1024)?;
    let tile_count = u64::from(selection.max_x - selection.min_x + 1)
        * u64::from(selection.max_y - selection.min_y + 1);
    let metadata = Arc::new(control.reserve_bytes((metadata_size * 4 + 4096) * tile_count)?);
    let mut native_scratch_bytes = 4 * 256 * 256 * 8;
    let mut members = Vec::new();
    let mut identity = Vec::new();
    for y in selection.min_y..=selection.max_y {
        for x in selection.min_x..=selection.max_x {
            control.check_cancelled()?;
            let url = template
                .replace("{z}", &selection.zoom.to_string())
                .replace("{x}", &x.to_string())
                .replace("{y}", &y.to_string());
            let key = format!("{}/{x}/{y}", selection.zoom);
            let member = pinned.and_then(|m| m.members.iter().find(|v| v.key == key));
            let cached = member.and_then(|m| match &m.state {
                TerrainDependencyState::Present {
                    managed_file: Some(file),
                    ..
                } => Some(file),
                _ => None,
            });
            let missing = member.and_then(|m| match m.state {
                TerrainDependencyState::Missing { http_status } => Some(http_status),
                _ => None,
            });
            let mut cached_memory = None;
            let cached_bytes = if let Some(file) = cached {
                let path = super::acquire::local_path(
                    &TerrainLocation::Managed { file: file.clone() },
                    resolver,
                )?;
                if file.bytes > http::MAX_PAYLOAD as u64 {
                    return Err(invalid("managed terrain PNG exceeds transport bound"));
                }
                cached_memory = Some(control.reserve_bytes(file.bytes)?);
                let bytes = super::acquire::read_pinned_file(&path, file, control)?;
                Some(bytes)
            } else {
                None
            };
            let payload = if cached.is_none() && missing.is_none() {
                Some(http::fetch(
                    &resolve_url(&url, resolver)?,
                    None,
                    None,
                    http::MAX_PAYLOAD,
                    control,
                )?)
            } else {
                None
            };
            let bytes = cached_bytes
                .as_deref()
                .or_else(|| payload.as_ref().map(|p| p.bytes.as_slice()))
                .unwrap_or_default();
            let missing = missing.or_else(|| payload.as_ref().and_then(|p| p.missing));
            let state = if let Some(status) = missing {
                identity.extend_from_slice(format!("{key}:missing:{status}\n").as_bytes());
                TerrainDependencyState::Missing {
                    http_status: status,
                }
            } else {
                if bytes.is_empty() {
                    return Err(invalid(
                        "empty successful terrain PNG response has no verifiable missing status",
                    ));
                }
                let hash = sha_bytes(bytes);
                identity.extend_from_slice(format!("{key}:{hash}\n").as_bytes());
                let managed_file = ManagedTerrainFile {
                    path: format!("assets/terrain/{hash}.png"),
                    sha256: hash.clone(),
                    bytes: bytes.len() as u64,
                };
                let raw = staging.join(&managed_file.path);
                fs::create_dir_all(raw.parent().expect("terrain PNG parent"))
                    .map_err(|_| invalid("could not stage immutable terrain PNG"))?;
                fs::write(&raw, bytes)
                    .map_err(|_| invalid("could not stage immutable terrain PNG"))?;
                let filename = format!("tile-{hash}.tif");
                let path = staging.join(&filename);
                decode_to_tiff(bytes, *encoding, *tile_size, &path, control)?;
                native_scratch_bytes += super::native::scratch_bound(&path, control)?;
                control.check_bytes(native_scratch_bytes)?;
                placed.push(PlacedTile {
                    path,
                    px: u64::from(x - selection.min_x) * u64::from(*tile_size),
                    py: u64::from(y - selection.min_y) * u64::from(*tile_size),
                });
                TerrainDependencyState::Present {
                    revision: SourceRevision::Sha256 { value: hash },
                    managed_file: Some(managed_file),
                }
            };
            drop(cached_bytes);
            drop(cached_memory);
            members.push(TerrainDependency {
                key,
                parent: None,
                location: TerrainLocation::Https { url },
                tile: Some(TerrainTileAddress {
                    zoom: selection.zoom,
                    x,
                    y,
                }),
                state,
                provenance: request.provenance.clone(),
            });
        }
    }
    let vrt = mosaic_vrt(
        &MosaicGrid {
            left,
            top,
            per_pixel,
            width,
            height,
        },
        &placed,
        u64::from(*tile_size),
        (0, 0, width, height),
        "Float64",
    )?;
    let revision = SourceRevision::Sha256 {
        value: sha_bytes(&identity),
    };
    if request
        .expected_revision
        .as_ref()
        .is_some_and(|expected| expected != &revision)
    {
        return Err(TerrainReadError::SourceChanged(
            "terrain tile members changed; refresh the acquisition".into(),
        ));
    }
    let path = staging.join(format!("tiles-{}.vrt", sha_bytes(vrt.as_bytes())));
    fs::write(&path, vrt).map_err(|_| invalid("could not stage numeric terrain tile mosaic"))?;
    Ok(AcquiredSource {
        path,
        native_scratch_bytes,
        revision: Some(revision),
        members: Arc::new(members),
        remotes: Vec::new(),
        locals: Arc::new(Vec::new()),
        metadata: Arc::new(vec![metadata]),
    })
}
fn decode_to_tiff(
    bytes: &[u8],
    encoding: TerrainEncoding,
    size: u32,
    path: &Path,
    control: &TerrainReadControl,
) -> Result<()> {
    control.check_cancelled()?;
    if !size.is_power_of_two() || size > 4096 {
        return Err(invalid(
            "packed terrain tile dimensions exceed the supported bound",
        ));
    }
    let count = (size as usize) * (size as usize);
    // The PNG decoder's own allowance is additional to caller-owned output.
    // Keep all three decode allocations charged while they coexist.
    let decoder_bytes = count * 8 + 64 * 1024;
    let decoder_memory = control.reserve_bytes(decoder_bytes as u64)?;
    let mut decoder = png::Decoder::new(Cursor::new(bytes));
    decoder.set_limits(png::Limits {
        bytes: decoder_bytes,
    });
    decoder.set_transformations(png::Transformations::IDENTITY);
    let mut reader = decoder
        .read_info()
        .map_err(|_| invalid("invalid packed terrain PNG"))?;
    if reader.info().width != size
        || reader.info().height != size
        || reader.info().bit_depth != png::BitDepth::Eight
        || !matches!(
            reader.info().color_type,
            png::ColorType::Rgb | png::ColorType::Rgba
        )
    {
        return Err(invalid(
            "packed terrain needs exact-size 8-bit RGB/RGBA PNG channels",
        ));
    }
    if reader.info().frame_control.as_ref().is_some_and(|frame| {
        frame.width != size || frame.height != size || frame.x_offset != 0 || frame.y_offset != 0
    }) {
        return Err(invalid(
            "packed terrain PNG must provide a complete first frame",
        ));
    }
    let len = reader
        .output_buffer_size()
        .ok_or_else(|| invalid("terrain PNG output size overflow"))?;
    if len > count * 4 {
        return Err(invalid("terrain PNG output exceeds decoded byte limit"));
    }
    let raw_memory = control.reserve_bytes(len as u64)?;
    let mut raw = super::filled_buffer(len, 0)?;
    let channels = if reader.info().color_type == png::ColorType::Rgba {
        4
    } else {
        3
    };
    let stride = size as usize * channels;
    let mut next_row = 0;
    loop {
        control.check_cancelled()?;
        let Some(row) = reader
            .next_interlaced_row()
            .map_err(|_| invalid("corrupt packed terrain PNG"))?
        else {
            break;
        };
        match row.interlace() {
            png::InterlaceInfo::Null(_) => {
                let start = next_row * stride;
                let output = raw
                    .get_mut(start..start + stride)
                    .ok_or_else(|| invalid("terrain PNG row exceeds dimensions"))?;
                if output.len() != row.data().len() {
                    return Err(invalid("terrain PNG row has invalid channel data"));
                }
                output.copy_from_slice(row.data());
                next_row += 1;
            }
            png::InterlaceInfo::Adam7(info) => {
                png::expand_interlaced_row(
                    &mut raw,
                    stride,
                    row.data(),
                    info,
                    (channels * 8) as u8,
                );
            }
        }
    }
    let _height_memory = control.reserve_bytes((count * size_of::<f64>()) as u64)?;
    let mut heights = super::buffer(count)?;
    for p in raw.chunks_exact(channels) {
        control.check_cancelled()?;
        let height = if channels == 4 && p[3] == 0 {
            f64::NAN
        } else {
            match encoding {
                TerrainEncoding::Terrarium => {
                    f64::from(p[0]) * 256.0 + f64::from(p[1]) + f64::from(p[2]) / 256.0 - 32768.0
                }
                TerrainEncoding::MapboxTerrainRgb => {
                    -10000.0
                        + (f64::from(p[0]) * 65536.0 + f64::from(p[1]) * 256.0 + f64::from(p[2]))
                            * 0.1
                }
            }
        };
        heights.push(height);
    }
    if heights.len() != count {
        return Err(invalid("terrain PNG did not decode all samples"));
    }
    // No decoder or RGB allocation survives into native TIFF staging.
    drop(reader);
    drop(raw);
    drop(raw_memory);
    drop(decoder_memory);
    control.check_cancelled()?;

    const BLOCK: usize = 256;
    let block_size = (size as usize).min(BLOCK);
    let _block_memory =
        control.reserve_bytes((block_size * block_size * size_of::<f64>()) as u64)?;
    let mut block = Buffer::new(
        (block_size, block_size),
        super::filled_buffer(block_size * block_size, 0.0f64)?,
    );
    // Reserve 4 MiB for bounded 512 KiB GDAL/libtiff block copies and small
    // IFD state (at most 256 blocks). Uncompressed temporary storage avoids
    // codec workspace. This conservative admission allowance is separate from
    // our copy buffer; it is not a measurement of whole-process RSS. Flush
    // every block so GDAL cache ownership never grows to the whole tile.
    let native_bytes = 4 * 1024 * 1024;
    let _native_memory = control.reserve_bytes(native_bytes)?;
    let _quiet = super::util::QuietErrors::new();
    let driver = DriverManager::get_driver_by_name("GTiff")
        .map_err(|_| invalid("GeoTIFF driver unavailable"))?;
    let options = RasterCreationOptions::from_iter([
        "TILED=YES",
        "BLOCKXSIZE=256",
        "BLOCKYSIZE=256",
        "COMPRESS=NONE",
        "NUM_THREADS=1",
    ]);
    let mut dataset = driver
        .create_with_band_type_with_options::<f64, _>(
            path,
            size as usize,
            size as usize,
            1,
            &options,
        )
        .map_err(|_| invalid("could not stage numeric terrain tile"))?;
    {
        let mut band = dataset
            .rasterband(1)
            .map_err(|_| invalid("numeric terrain band unavailable"))?;
        band.set_no_data_value(Some(f64::NAN))
            .map_err(|_| invalid("could not set terrain validity"))?;
        band.set_metadata_item("UNITTYPE", "m", "")
            .map_err(|_| invalid("could not record terrain units"))?;
    }
    let side = size as usize;
    // Power-of-two tile sizes divide the fixed block size or are a multiple
    // of it, so every write has exactly this bounded rectangular shape.
    for y in (0..side).step_by(block_size) {
        for x in (0..side).step_by(block_size) {
            control.check_cancelled()?;
            for row in 0..block_size {
                control.check_cancelled()?;
                let start = (y + row) * side + x;
                block.data_mut()[row * block_size..(row + 1) * block_size]
                    .copy_from_slice(&heights[start..start + block_size]);
            }
            dataset
                .rasterband(1)
                .map_err(|_| invalid("numeric terrain band unavailable"))?
                .write(
                    (x as isize, y as isize),
                    (block_size, block_size),
                    &mut block,
                )
                .map_err(|_| invalid("could not write numeric terrain tile block"))?;
            dataset
                .flush_cache()
                .map_err(|_| invalid("could not flush numeric terrain tile block"))?;
            control.check_cancelled()?;
        }
    }
    dataset
        .close()
        .map_err(|_| invalid("could not finalize numeric terrain tile"))?;
    control.check_cancelled()?;
    Ok(())
}

/// A decoded tile, placed at pixel (`px`, `py`) of a mosaic.
struct PlacedTile {
    path: std::path::PathBuf,
    px: u64,
    py: u64,
}

/// A mosaic's whole grid in EPSG:3857: top-left corner, pixel size, size.
struct MosaicGrid {
    left: f64,
    top: f64,
    per_pixel: f64,
    width: u64,
    height: u64,
}

/// The VRT of `tiles` (each `size` pixels square) on `grid`, limited to the
/// pixel `window` (x, y, width, height) of it: whole pixels copied by
/// SrcRect/DstRect, never resampled. The one place both the terrain-tile
/// source (`acquire_tiles_pinned`) and the catalog mosaic
/// ([`write_terrarium_mosaic`]) build a tile VRT.
fn mosaic_vrt(
    grid: &MosaicGrid,
    tiles: &[PlacedTile],
    size: u64,
    window: (u64, u64, u64, u64),
    data_type: &str,
) -> Result<String> {
    let (wx, wy, ww, wh) = window;
    if ww == 0 || wh == 0 || wx + ww > grid.width || wy + wh > grid.height {
        return Err(invalid("terrain mosaic window lies outside its tiles"));
    }
    let srs = gdal::spatial_ref::SpatialRef::from_epsg(3857)
        .map_err(|_| invalid("Web Mercator unavailable"))?;
    let wkt = srs
        .to_wkt()
        .map_err(|_| invalid("Web Mercator unavailable"))?;
    let left = grid.left + wx as f64 * grid.per_pixel;
    let top = grid.top - wy as f64 * grid.per_pixel;
    let mut vrt = format!(
        "<VRTDataset rasterXSize=\"{ww}\" rasterYSize=\"{wh}\"><SRS>{}</SRS><GeoTransform>{left},{},0,{top},0,{}</GeoTransform><VRTRasterBand dataType=\"{data_type}\" band=\"1\"><NoDataValue>nan</NoDataValue><UnitType>m</UnitType>",
        quick_xml::escape::escape(&wkt),
        grid.per_pixel,
        -grid.per_pixel
    );
    for tile in tiles {
        // The part of the tile inside the window, in tile and window pixels.
        let x0 = tile.px.max(wx);
        let y0 = tile.py.max(wy);
        let x1 = (tile.px + size).min(wx + ww);
        let y1 = (tile.py + size).min(wy + wh);
        if x0 >= x1 || y0 >= y1 {
            continue;
        }
        let path = quick_xml::escape::escape(
            tile.path
                .to_str()
                .ok_or_else(|| invalid("terrain staging path is not UTF-8"))?,
        )
        .into_owned();
        let (sx, sy, w, h) = (x0 - tile.px, y0 - tile.py, x1 - x0, y1 - y0);
        let (dx, dy) = (x0 - wx, y0 - wy);
        vrt.push_str(&format!("<ComplexSource><SourceFilename relativeToVRT=\"0\" shared=\"0\">{path}</SourceFilename><SourceBand>1</SourceBand><SrcRect xOff=\"{sx}\" yOff=\"{sy}\" xSize=\"{w}\" ySize=\"{h}\"/><DstRect xOff=\"{dx}\" yOff=\"{dy}\" xSize=\"{w}\" ySize=\"{h}\"/><NODATA>nan</NODATA></ComplexSource>"));
    }
    vrt.push_str("</VRTRasterBand></VRTDataset>");
    Ok(vrt)
}

/// Decode one Terrarium PNG tile of `tile_size` pixels to a numeric
/// GeoTIFF of metres (`R·256 + G + B/256 − 32768`; a transparent pixel is
/// NaN) at `out_tif`, with the same decoder the terrain-tile source uses.
/// A PNG that is not exactly `tile_size` square, 8-bit RGB or RGBA is
/// refused.
pub fn decode_terrarium_tile(
    png: &[u8],
    tile_size: u32,
    out_tif: &Path,
    control: &TerrainReadControl,
) -> Result<()> {
    decode_to_tiff(png, TerrainEncoding::Terrarium, tile_size, out_tif, control)
}

/// [`decode_terrarium_tile`] for either packed encoding (#318's offline
/// preparation of a Terrarium or Mapbox Terrain-RGB template), with the
/// same decoder the terrain-tile source uses.
pub fn decode_terrain_tile(
    png: &[u8],
    encoding: TerrainEncoding,
    tile_size: u32,
    out_tif: &Path,
    control: &TerrainReadControl,
) -> Result<()> {
    decode_to_tiff(png, encoding, tile_size, out_tif, control)
}

/// One decoded tile of a [`write_terrarium_mosaic`] mosaic.
#[derive(Debug, Clone, PartialEq)]
pub struct TerrariumTile {
    pub zoom: u8,
    pub x: u32,
    pub y: u32,
    /// The tile decoded by [`decode_terrarium_tile`].
    pub tif: std::path::PathBuf,
}

/// The GeoTIFF [`write_terrarium_mosaic`] wrote.
#[derive(Debug, Clone, PartialEq)]
pub struct TerrariumMosaic {
    pub path: std::path::PathBuf,
    /// EPSG:3857 `[min_x, min_y, max_x, max_y]` of its pixels.
    pub bounds_3857: [f64; 4],
    /// The tiles' own pixel size, metres in EPSG:3857.
    pub resolution_m: f64,
    pub width: u64,
    pub height: u64,
}

/// Mosaic decoded tiles of one zoom into one tiled Float32 GeoTIFF in
/// EPSG:3857 (DEFLATE, floating-point predictor, nodata NaN, unit metres)
/// at `out`. With `crop_3857` (`[min_x, min_y, max_x, max_y]`) only the
/// whole pixels that rectangle touches are kept: a pixel-aligned window of
/// the tiles, never resampled. Tiles absent from `tiles` are NaN.
pub fn write_terrarium_mosaic(
    tiles: &[TerrariumTile],
    tile_size: u32,
    crop_3857: Option<[f64; 4]>,
    out: &Path,
    control: &TerrainReadControl,
) -> Result<TerrariumMosaic> {
    control.check_cancelled()?;
    let Some(first) = tiles.first() else {
        return Err(invalid("a terrain mosaic needs at least one tile"));
    };
    let zoom = first.zoom;
    if zoom > 22 || tiles.iter().any(|t| t.zoom != zoom) || !tile_size.is_power_of_two() {
        return Err(invalid("a terrain mosaic needs tiles of one zoom and size"));
    }
    let size = u64::from(tile_size);
    let min_x = tiles.iter().map(|t| t.x).min().unwrap_or(0);
    let max_x = tiles.iter().map(|t| t.x).max().unwrap_or(0);
    let min_y = tiles.iter().map(|t| t.y).min().unwrap_or(0);
    let max_y = tiles.iter().map(|t| t.y).max().unwrap_or(0);
    let per_pixel = WORLD / (f64::from(1u32 << zoom) * f64::from(tile_size));
    let grid = MosaicGrid {
        left: -WORLD / 2.0 + f64::from(min_x) * f64::from(tile_size) * per_pixel,
        top: WORLD / 2.0 - f64::from(min_y) * f64::from(tile_size) * per_pixel,
        per_pixel,
        width: u64::from(max_x - min_x + 1) * size,
        height: u64::from(max_y - min_y + 1) * size,
    };
    let placed: Vec<PlacedTile> = tiles
        .iter()
        .map(|t| PlacedTile {
            path: t.tif.clone(),
            px: u64::from(t.x - min_x) * size,
            py: u64::from(t.y - min_y) * size,
        })
        .collect();
    // The whole pixels the crop touches; a bound on a pixel edge keeps only
    // the pixel inside (with a tolerance for the projection's rounding).
    let window = match crop_3857 {
        None => (0, 0, grid.width, grid.height),
        Some([x0, y0, x1, y1]) => {
            const EDGE: f64 = 1e-6;
            let col = |x: f64| (x - grid.left) / per_pixel;
            let row = |y: f64| (grid.top - y) / per_pixel;
            let clamp = |v: f64, max: u64| v.clamp(0.0, max as f64) as u64;
            let c0 = clamp((col(x0) + EDGE).floor(), grid.width);
            let c1 = clamp((col(x1) - EDGE).ceil(), grid.width);
            let r0 = clamp((row(y1) + EDGE).floor(), grid.height);
            let r1 = clamp((row(y0) - EDGE).ceil(), grid.height);
            if c1 <= c0 || r1 <= r0 {
                return Err(invalid("the crop does not overlap the terrain tiles"));
            }
            (c0, r0, c1 - c0, r1 - r0)
        }
    };
    let (wx, wy, ww, wh) = window;
    if ww > i32::MAX as u64 || wh > i32::MAX as u64 {
        return Err(invalid(
            "terrain mosaic dimensions exceed native addressing",
        ));
    }
    let vrt = mosaic_vrt(&grid, &placed, size, window, "Float32")?;
    // GDAL's block copies and the DEFLATE workspace; the cells themselves
    // stream from the decoded tiles a block at a time.
    let _native = control.reserve_bytes(16 * 1024 * 1024)?;
    let _quiet = super::util::QuietErrors::new();
    let vrt_path = out.with_extension("vrt");
    fs::write(&vrt_path, &vrt).map_err(|_| invalid("could not stage the terrain mosaic"))?;
    let result = (|| {
        let source = gdal::Dataset::open(&vrt_path)
            .map_err(|_| invalid("could not open the staged terrain mosaic"))?;
        control.check_cancelled()?;
        let driver = DriverManager::get_driver_by_name("GTiff")
            .map_err(|_| invalid("GeoTIFF driver unavailable"))?;
        let options = RasterCreationOptions::from_iter([
            "TILED=YES",
            "BLOCKXSIZE=256",
            "BLOCKYSIZE=256",
            "COMPRESS=DEFLATE",
            "PREDICTOR=3",
            "NUM_THREADS=1",
        ]);
        source
            .create_copy(&driver, out, &options)
            .map_err(|_| invalid("could not write the terrain mosaic"))?
            .close()
            .map_err(|_| invalid("could not finalize the terrain mosaic"))?;
        control.check_cancelled()
    })();
    let _ = fs::remove_file(&vrt_path);
    if let Err(error) = result {
        let _ = fs::remove_file(out);
        return Err(error);
    }
    let left = grid.left + wx as f64 * per_pixel;
    let top = grid.top - wy as f64 * per_pixel;
    Ok(TerrariumMosaic {
        path: out.to_path_buf(),
        bounds_3857: [
            left,
            top - wh as f64 * per_pixel,
            left + ww as f64 * per_pixel,
            top,
        ],
        resolution_m: per_pixel,
        width: ww,
        height: wh,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use carto_testkit::terrain::rgba_png;

    #[test]
    fn packed_staging_accounts_decoder_and_native_blocks_without_changing_boundary_heights() {
        const SIZE: usize = 512;
        let pixels: Vec<_> = (0..SIZE * SIZE)
            .map(|i| {
                let (x, y) = (i % SIZE, i / SIZE);
                [
                    128 + (x / 256) as u8,
                    (y % 256) as u8,
                    ((x + y) % 256) as u8,
                    if (x, y) == (256, 256) { 0 } else { 255 },
                ]
            })
            .collect();
        let png = rgba_png(SIZE as u32, SIZE as u32, &pixels);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("staged.tif");
        // The old 13-bytes/pixel allowance incorrectly admitted this job.
        // Simultaneous decoder + RGBA + Float64 storage requires more.
        let tight = TerrainReadControl::new(4 * 1024 * 1024).unwrap();
        assert!(matches!(
            decode_to_tiff(&png, TerrainEncoding::Terrarium, SIZE as u32, &path, &tight),
            Err(TerrainReadError::BudgetExceeded { .. })
        ));
        assert_eq!(tight.used_bytes(), 0);
        assert!(
            !path.exists(),
            "a refused decode must not publish a staged TIFF"
        );

        let control = TerrainReadControl::new(8 * 1024 * 1024).unwrap();
        decode_to_tiff(
            &png,
            TerrainEncoding::Terrarium,
            SIZE as u32,
            &path,
            &control,
        )
        .unwrap();
        assert_eq!(control.used_bytes(), 0);
        assert!(control.peak_bytes() <= control.max_bytes());
        let dataset = gdal::Dataset::open(&path).unwrap();
        for (x, y) in [
            (0, 0),
            (255, 255),
            (256, 255),
            (255, 256),
            (256, 256),
            (511, 511),
        ] {
            let sample = dataset
                .rasterband(1)
                .unwrap()
                .read_as::<f64>((x as isize, y as isize), (1, 1), (1, 1), None)
                .unwrap();
            let p = pixels[y * SIZE + x];
            if p[3] == 0 {
                assert!(sample.data()[0].is_nan());
            } else {
                let expected = (i64::from(p[0]) * 65536 + i64::from(p[1]) * 256 + i64::from(p[2])
                    - 8388608) as f64
                    / 256.0;
                assert_eq!(
                    sample.data()[0].to_bits(),
                    expected.to_bits(),
                    "block edge {x},{y}"
                );
            }
        }
    }

    fn fixture_tile(name: &str) -> Vec<u8> {
        carto_testkit::catalog::fixtures::read(name)
    }

    fn read_all(path: &Path) -> (Vec<f64>, (usize, usize), [f64; 6]) {
        let dataset = gdal::Dataset::open(path).unwrap();
        let size = dataset.raster_size();
        let band = dataset.rasterband(1).unwrap();
        assert_eq!(band.band_type(), gdal::raster::GdalDataType::Float32);
        assert!(band.no_data_value().unwrap().is_nan());
        let data = band
            .read_as::<f64>((0, 0), size, size, None)
            .unwrap()
            .data()
            .to_vec();
        (data, size, dataset.geo_transform().unwrap())
    }

    /// The four z2 fixture tiles of the north-western quarter decode to
    /// their manifest heights and mosaic into one EPSG:3857 grid at the
    /// tiles' own pixel size; a crop keeps whole pixels, unresampled.
    #[test]
    fn terrarium_mosaic_keeps_tile_heights_and_crops_pixel_aligned() {
        let dir = tempfile::tempdir().unwrap();
        let control = TerrainReadControl::new(64 * 1024 * 1024).unwrap();
        let mut tiles = Vec::new();
        for (x, y, height) in [(0, 0, 200.25), (1, 0, 210.0), (0, 1, 220.0), (1, 1, 230.0)] {
            let tif = dir.path().join(format!("2-{x}-{y}.tif"));
            let png = fixture_tile(&format!("tiles/terrarium/2/{x}/{y}.png"));
            decode_terrarium_tile(&png, 16, &tif, &control).unwrap();
            let (data, _, _) = {
                let d = gdal::Dataset::open(&tif).unwrap();
                let size = d.raster_size();
                let v = d
                    .rasterband(1)
                    .unwrap()
                    .read_as::<f64>((0, 0), size, size, None)
                    .unwrap()
                    .data()
                    .to_vec();
                (v, size, ())
            };
            assert!(data.iter().all(|v| *v == height), "{x}/{y}");
            tiles.push(TerrariumTile { zoom: 2, x, y, tif });
        }
        let out = dir.path().join("mosaic.tif");
        let mosaic = write_terrarium_mosaic(&tiles, 16, None, &out, &control).unwrap();
        assert_eq!((mosaic.width, mosaic.height), (32, 32));
        assert_eq!(mosaic.resolution_m, WORLD / 64.0);
        assert_eq!(mosaic.bounds_3857, [-WORLD / 2.0, 0.0, 0.0, WORLD / 2.0]);
        let (data, size, gt) = read_all(&out);
        assert_eq!(size, (32, 32));
        assert_eq!(
            gt,
            [
                -WORLD / 2.0,
                WORLD / 64.0,
                0.0,
                WORLD / 2.0,
                0.0,
                -WORLD / 64.0
            ]
        );
        assert_eq!(data[0], 200.25);
        assert_eq!(data[31], 210.0);
        assert_eq!(data[31 * 32], 220.0);
        assert_eq!(data[32 * 32 - 1], 230.0);
        assert_eq!(control.used_bytes(), 0);
        // A crop across the tile seam keeps the whole pixels it touches.
        let px = WORLD / 64.0;
        let crop = [
            -WORLD / 4.0 - 2.5 * px,
            WORLD / 4.0 - 1.5 * px,
            -WORLD / 4.0 + 1.5 * px,
            WORLD / 4.0 + 3.0 * px,
        ];
        let cropped = dir.path().join("cropped.tif");
        let c = write_terrarium_mosaic(&tiles, 16, Some(crop), &cropped, &control).unwrap();
        assert_eq!((c.width, c.height), (5, 5));
        assert_eq!(c.resolution_m, px, "not resampled");
        let (data, size, gt) = read_all(&cropped);
        assert_eq!(size, (5, 5));
        assert_eq!(gt[1], px);
        assert_eq!(gt[0], -WORLD / 4.0 - 3.0 * px);
        assert_eq!(gt[3], WORLD / 4.0 + 3.0 * px);
        assert_eq!(data[0], 200.25);
        assert_eq!(data[4], 210.0);
        assert_eq!(data[20], 220.0);
        assert_eq!(data[24], 230.0);
        // A crop outside the tiles is refused, and nothing is left behind.
        let outside = dir.path().join("outside.tif");
        assert!(
            write_terrarium_mosaic(&tiles, 16, Some([1.0, 1.0, 2.0, 2.0]), &outside, &control)
                .is_err()
        );
        assert!(!outside.exists());
    }

    /// The z1 fixture tiles meet at the antimeridian-to-prime-meridian
    /// seam with 100 m to the west and −12.5 m (below sea level) to the east.
    #[test]
    fn terrarium_mosaic_joins_z1_tiles_at_the_seam() {
        let dir = tempfile::tempdir().unwrap();
        let control = TerrainReadControl::new(64 * 1024 * 1024).unwrap();
        let tiles: Vec<TerrariumTile> = [(0u32, 100.0), (1, -12.5)]
            .iter()
            .map(|&(x, height)| {
                let tif = dir.path().join(format!("1-{x}-0.tif"));
                let png = fixture_tile(&format!("tiles/terrarium/1/{x}/0.png"));
                decode_terrarium_tile(&png, 16, &tif, &control).unwrap();
                let _ = height;
                TerrariumTile {
                    zoom: 1,
                    x,
                    y: 0,
                    tif,
                }
            })
            .collect();
        let out = dir.path().join("seam.tif");
        let mosaic = write_terrarium_mosaic(&tiles, 16, None, &out, &control).unwrap();
        assert_eq!((mosaic.width, mosaic.height), (32, 16));
        let (data, _, _) = read_all(&out);
        for row in 0..16 {
            assert_eq!(data[row * 32 + 15], 100.0, "row {row} west of the seam");
            assert_eq!(data[row * 32 + 16], -12.5, "row {row} east of the seam");
        }
        // A corrupt or wrong-size tile is refused by the decoder.
        let bad = dir.path().join("bad.tif");
        assert!(decode_terrarium_tile(b"not a png", 16, &bad, &control).is_err());
        let png = fixture_tile("tiles/terrarium/1/0/0.png");
        assert!(decode_terrarium_tile(&png, 256, &bad, &control).is_err());
    }
}
