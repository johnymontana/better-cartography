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
    let srs = gdal::spatial_ref::SpatialRef::from_epsg(3857)
        .map_err(|_| invalid("Web Mercator unavailable"))?;
    let wkt = srs
        .to_wkt()
        .map_err(|_| invalid("Web Mercator unavailable"))?;
    let mut vrt = format!(
        "<VRTDataset rasterXSize=\"{width}\" rasterYSize=\"{height}\"><SRS>{}</SRS><GeoTransform>{left},{per_pixel},0,{top},0,{}</GeoTransform><VRTRasterBand dataType=\"Float64\" band=\"1\"><NoDataValue>nan</NoDataValue><UnitType>m</UnitType>",
        quick_xml::escape::escape(&wkt),
        -per_pixel
    );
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
                let px = u64::from(x - selection.min_x) * u64::from(*tile_size);
                let py = u64::from(y - selection.min_y) * u64::from(*tile_size);
                let path = quick_xml::escape::escape(
                    path.to_str()
                        .ok_or_else(|| invalid("terrain staging path is not UTF-8"))?,
                )
                .into_owned();
                vrt.push_str(&format!("<ComplexSource><SourceFilename relativeToVRT=\"0\" shared=\"0\">{path}</SourceFilename><SourceBand>1</SourceBand><SrcRect xOff=\"0\" yOff=\"0\" xSize=\"{tile_size}\" ySize=\"{tile_size}\"/><DstRect xOff=\"{px}\" yOff=\"{py}\" xSize=\"{tile_size}\" ySize=\"{tile_size}\"/><NODATA>nan</NODATA></ComplexSource>"));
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
    vrt.push_str("</VRTRasterBand></VRTDataset>");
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
}
