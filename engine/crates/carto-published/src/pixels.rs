//! Bounded tile codecs and reference rendering for the draft Reader.
use crate::Reader;
use anyhow::{Context, Result, bail, ensure};
use carto_core::schema::published::{
    compose::{check_premultiplied, compose_tile},
    manifest::{PlaneRole, Sheet},
    tiles::{MAX_TILE_BYTES, TILE_PX, tile_size},
};
use flate2::{Compression, Decompress, FlushDecompress, Status, write::DeflateEncoder};
use jpeg_encoder::{ColorType, Encoder, SamplingFactor};
use std::collections::{HashMap, HashSet};
use std::io::{Cursor, Write};
use zune_jpeg::{
    JpegDecoder, SampleRatios,
    zune_core::{bytestream::ZCursor, colorspace::ColorSpace, options::DecoderOptions},
};

const JPEG: u8 = 0;
const PNG: u8 = 1;
const RGBA8P: u8 = 2;
const SOLID: u8 = 3;
const A8: u8 = 4;

fn rgb(width: u32, height: u32, rgba: &[u8]) -> Result<Vec<u8>> {
    ensure!(
        width > 0
            && height > 0
            && u64::from(width) * u64::from(height) == (rgba.len() / 4) as u64
            && rgba.len().is_multiple_of(4),
        "invalid RGBA dimensions"
    );
    let mut rgb = Vec::with_capacity(rgba.len() / 4 * 3);
    for pixel in rgba.chunks_exact(4) {
        ensure!(pixel[3] == 255, "opaque plane contains transparency");
        rgb.extend_from_slice(&pixel[..3]);
    }
    Ok(rgb)
}

fn png_rgb(width: u32, height: u32, rgb: &[u8]) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    let mut encoder = png::Encoder::new(&mut bytes, width, height);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_source_srgb(png::SrgbRenderingIntent::Perceptual);
    let mut writer = encoder.write_header()?;
    writer.write_image_data(rgb)?;
    writer.finish()?;
    Ok(bytes)
}

/// Encode opaque RGBA input as 8-bit RGB PNG without premultiplication.
pub fn encode_png(width: u32, height: u32, rgba: &[u8]) -> Result<Vec<u8>> {
    png_rgb(width, height, &rgb(width, height, rgba)?)
}

fn jpeg(width: u32, height: u32, rgb: &[u8]) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    let mut encoder = Encoder::new(&mut bytes, 90);
    encoder.set_sampling_factor(SamplingFactor::F_1_1);
    encoder.encode(rgb, width.try_into()?, height.try_into()?, ColorType::Rgb)?;
    Ok(bytes)
}

/// PM-09. High quality picks the smaller of Q90 4:4:4 JPEG and RGB PNG.
/// Solid tiles store one RGBA pixel. The fourth byte is always 255.
pub fn encode_opaque(
    width: u32,
    height: u32,
    rgba: &[u8],
    lossless: bool,
) -> Result<(u8, Vec<u8>)> {
    ensure!(width <= TILE_PX && height <= TILE_PX, "oversize tile");
    let rgb = rgb(width, height, rgba)?;
    if rgba.chunks_exact(4).all(|pixel| pixel == &rgba[..4]) {
        return Ok((SOLID, rgba[..4].to_vec()));
    }
    let png = png_rgb(width, height, &rgb)?;
    if !lossless {
        let jpeg = jpeg(width, height, &rgb)?;
        if jpeg.len() < png.len() {
            return Ok((JPEG, jpeg));
        }
    }
    Ok((PNG, png))
}

pub fn deflate(raw: &[u8]) -> Result<Vec<u8>> {
    let mut encoder = DeflateEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(raw)?;
    Ok(encoder.finish()?)
}

fn inflate(data: &[u8], expected: usize) -> Result<Vec<u8>> {
    let mut raw = vec![0; expected];
    let mut stream = Decompress::new(false);
    let status = stream.decompress(data, &mut raw, FlushDecompress::Finish)?;
    ensure!(
        status == Status::StreamEnd
            && stream.total_in() == data.len() as u64
            && stream.total_out() == expected as u64,
        "tile must contain exactly one complete raw DEFLATE stream of the declared size"
    );
    Ok(raw)
}

fn decode_png(data: &[u8], exact: Option<[u32; 2]>, opaque: bool) -> Result<Vec<u8>> {
    let mut cursor = Cursor::new(data);
    let mut decoder = png::Decoder::new_with_limits(&mut cursor, png::Limits { bytes: 20 << 20 });
    decoder.set_ignore_text_chunk(true);
    decoder.set_ignore_iccp_chunk(true);
    let header = decoder.read_header_info()?;
    let size = [header.width, header.height];
    ensure!(
        size.iter().all(|n| (1..=2048).contains(n))
            && exact.is_none_or(|expected| size == expected),
        "invalid PNG dimensions"
    );
    let channels = match header.color_type {
        png::ColorType::Rgb => 3,
        png::ColorType::Rgba if !opaque => 4,
        _ => bail!("invalid PNG colour type"),
    };
    ensure!(
        header.bit_depth == png::BitDepth::Eight,
        "expected 8-bit PNG"
    );
    let len = header.width as usize * header.height as usize * channels;
    let mut reader = decoder.read_info()?;
    ensure!(
        reader.info().animation_control.is_none()
            && reader.info().frame_control.is_none()
            && reader.info().trns.is_none()
            && reader.output_buffer_size() == Some(len),
        "invalid or animated PNG"
    );
    let mut decoded = vec![0; len];
    let info = reader.next_frame(&mut decoded)?;
    ensure!(info.buffer_size() == len, "wrong PNG payload size");
    reader.finish()?;
    ensure!(
        cursor.position() == data.len() as u64,
        "bytes after PNG end"
    );
    Ok(decoded)
}

/// Asset PNGs can carry alpha. Limit allocation before decoding even when
/// the thumbnail has no exact dimensions declared in the manifest.
pub fn verify_png(data: &[u8], exact: Option<[u32; 2]>) -> Result<()> {
    decode_png(data, exact, false).map(drop)
}

fn decode_jpeg(data: &[u8], [width, height]: [u32; 2]) -> Result<Vec<u8>> {
    ensure!(data.ends_with(&[0xff, 0xd9]), "missing JPEG end marker");
    let settings = DecoderOptions::new_safe()
        .set_strict_mode(true)
        .set_max_width(width as usize)
        .set_max_height(height as usize)
        .jpeg_set_out_colorspace(ColorSpace::RGB);
    let mut decoder = JpegDecoder::new_with_options(ZCursor::new(data), settings);
    decoder.decode_headers()?;
    let info = decoder.info().context("missing JPEG frame")?;
    let len = (width * height * 3) as usize;
    ensure!(
        u32::from(info.width) == width && u32::from(info.height) == height
        && info.components == 3
        && info.sample_ratio == SampleRatios::None
        // zune-jpeg exposes the field, but its baseline variant's type is private.
        && info.sof == Default::default()
        && decoder.output_buffer_size() == Some(len),
        "expected a baseline 4:4:4 JPEG at the declared size"
    );
    let mut rgb = vec![0; len];
    decoder.decode_into(&mut rgb)?;
    Ok(rgb)
}

/// Decode from the validated role and the cropped size of the tile. The
/// result is either A8 (frame mask) or premultiplied RGBA8 (colour planes).
pub fn decode_tile(role: PlaneRole, size: [u32; 2], codec: u8, data: &[u8]) -> Result<Vec<u8>> {
    ensure!(data.len() <= MAX_TILE_BYTES, "tile exceeds 4 MiB");
    ensure!(
        size.iter().all(|n| (1..=TILE_PX).contains(n)),
        "invalid tile dimensions"
    );
    let count = (size[0] * size[1]) as usize;
    match (role, codec) {
        (PlaneRole::Base, SOLID) => {
            ensure!(
                data.len() == 4 && data[3] == 255,
                "expected one opaque RGBA pixel"
            );
            Ok(data.repeat(count))
        }
        (PlaneRole::Base, JPEG | PNG) => {
            let rgb = if codec == JPEG {
                decode_jpeg(data, size)?
            } else {
                decode_png(data, Some(size), true)?
            };
            Ok(rgb
                .chunks_exact(3)
                .flat_map(|c| [c[0], c[1], c[2], 255])
                .collect())
        }
        (PlaneRole::Group | PlaneRole::AlwaysOn, RGBA8P) => {
            let rgba = inflate(data, count * 4)?;
            check_premultiplied(&rgba)?;
            Ok(rgba)
        }
        (PlaneRole::Mask, A8) => inflate(data, count),
        _ => bail!("codec {codec} is invalid for {role:?}"),
    }
}

fn sparse(role: PlaneRole) -> bool {
    matches!(role, PlaneRole::Group | PlaneRole::AlwaysOn)
}

impl Reader {
    /// Validate even the tiles of groups that are off. After checking every
    /// coordinate and uniqueness, counts prove coverage without allocating a
    /// bitmap the size of each level.
    pub(crate) fn verify_pixels(&self) -> Result<()> {
        let mut counts = HashMap::new();
        for sheet in &self.manifest.sheets {
            for plane in &sheet.planes {
                for level in &sheet.levels {
                    let key = (plane.plane, level.level);
                    ensure!(
                        counts
                            .insert(key, (plane.role, level.size_px, 0u32))
                            .is_none(),
                        "ambiguous plane and level"
                    );
                }
            }
        }
        let mut query = self.db.prepare(
            "SELECT plane, level, col, row, codec, data FROM tiles ORDER BY plane, level, col, row",
        )?;
        let mut rows = query.query([])?;
        let mut previous = None;
        while let Some(row) = rows.next()? {
            let (plane, level, col, y): (u32, u32, u32, u32) =
                (row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?);
            let key = (plane, level, col, y);
            ensure!(
                previous.is_none_or(|p| key > p),
                "duplicate or unordered tile {key:?}"
            );
            previous = Some(key);
            let (role, size, count) = counts
                .get_mut(&(plane, level))
                .context("unknown tile plane or level")?;
            let tile = tile_size(*size, col, y).context("tile outside level")?;
            decode_tile(*role, tile, row.get(4)?, row.get_ref(5)?.as_blob()?)
                .with_context(|| format!("invalid tile {key:?}"))?;
            *count += 1;
        }
        for (key, (role, [w, h], count)) in counts {
            ensure!(
                sparse(role) || count == w.div_ceil(TILE_PX) * h.div_ceil(TILE_PX),
                "incomplete tile coverage for plane and level {key:?}"
            );
        }
        Ok(())
    }

    /// Render to an opaque PNG. The optional [x, y, width, height] rectangle
    /// is in level pixels. To bound the reference renderer's output allocation,
    /// use `--rect` for a viewport of at most 64 Mi pixels on a larger sheet.
    pub fn render(
        &self,
        sheet: u32,
        level: u32,
        rect: Option<[u32; 4]>,
        hidden: &HashSet<String>,
    ) -> Result<Vec<u8>> {
        let sheet = self
            .manifest
            .sheets
            .iter()
            .find(|s| s.id == sheet)
            .context("unknown sheet")?;
        let size = sheet
            .levels
            .iter()
            .find(|l| l.level == level)
            .context("unknown level")?
            .size_px;
        ensure!(
            hidden
                .iter()
                .all(|id| self.manifest.groups.iter().any(|g| &g.id == id)),
            "unknown toggle group"
        );
        let [x, y, w, h] = rect.unwrap_or([0, 0, size[0], size[1]]);
        let right = x.checked_add(w).context("render x overflow")?;
        let bottom = y.checked_add(h).context("render y overflow")?;
        ensure!(
            w != 0 && h != 0 && right <= size[0] && bottom <= size[1],
            "rectangle outside level"
        );
        ensure!(
            u64::from(w) * u64::from(h) <= 64 * 1024 * 1024,
            "render over 64 Mi pixels, use --rect for a smaller viewport"
        );

        let mut rgb = vec![0; (w * h * 3) as usize];
        let mut query = self.db.prepare(
            "SELECT codec, data FROM tiles WHERE plane=? AND level=? AND col=? AND row=?",
        )?;
        for row in y / TILE_PX..bottom.div_ceil(TILE_PX) {
            for col in x / TILE_PX..right.div_ceil(TILE_PX) {
                let tile = tile_size(size, col, row).context("tile outside level")?;
                let rgba = compose_tile(tile, &sheet.compose, hidden, |plane| {
                    load_plane(&mut query, sheet, [plane, level, col, row], tile)
                })?;
                let [ox, oy] = [col * TILE_PX, row * TILE_PX];
                let x0 = x.max(ox);
                let x1 = right.min(ox + tile[0]);
                for line in y.max(oy)..bottom.min(oy + tile[1]) {
                    let from = (((line - oy) * tile[0] + x0 - ox) * 4) as usize;
                    let to = (((line - y) * w + x0 - x) * 3) as usize;
                    let n = (x1 - x0) as usize;
                    let src = rgba[from..from + 4 * n].chunks_exact(4);
                    for (pixel, dest) in src.zip(rgb[to..to + 3 * n].chunks_exact_mut(3)) {
                        ensure!(pixel[3] == 255, "missing opaque background");
                        dest.copy_from_slice(&pixel[..3]);
                    }
                }
            }
        }
        png_rgb(w, h, &rgb)
    }
}

fn load_plane(
    query: &mut rusqlite::Statement<'_>,
    sheet: &Sheet,
    key: [u32; 4],
    tile: [u32; 2],
) -> Result<Vec<u8>> {
    let role = sheet
        .planes
        .iter()
        .find(|p| p.plane == key[0])
        .context("unknown plane")?
        .role;
    let mut rows = query.query(key)?;
    if let Some(row) = rows.next()? {
        let decoded = decode_tile(role, tile, row.get(0)?, row.get_ref(1)?.as_blob()?)?;
        ensure!(rows.next()?.is_none(), "duplicate tile");
        Ok(decoded)
    } else {
        ensure!(sparse(role), "missing required tile {key:?}");
        Ok(vec![0; (tile[0] * tile[1] * 4) as usize])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use carto_core::schema::published::{
        schema,
        tiles::{level_for, zoom_limits},
    };
    use rusqlite::{Connection, params};
    use serde_json::json;

    #[test]
    fn rgba_and_mask_require_a_single_exact_stream() -> Result<()> {
        let raw: Vec<_> = (0..=255u8).flat_map(|a| [a, a / 2, 0, a]).collect();
        let data = deflate(&raw)?;
        let decode = |bytes: &[u8]| decode_tile(PlaneRole::Group, [16, 16], RGBA8P, bytes);
        assert_eq!(decode(&data)?, raw);
        assert!(decode(&data[..data.len() - 1]).is_err());
        assert!(decode(&[data.as_slice(), &[0]].concat()).is_err());
        assert!(decode(&deflate(&vec![0; raw.len() + 1])?).is_err());
        assert!(decode(&deflate(&raw[..raw.len() - 1])?).is_err());
        assert!(decode(&vec![0; MAX_TILE_BYTES + 1]).is_err());
        assert!(
            decode_tile(
                PlaneRole::Group,
                [1, 1],
                RGBA8P,
                &deflate(&[100, 0, 0, 30])?
            )
            .is_err()
        );
        assert!(decode_tile(PlaneRole::Base, [16, 16], RGBA8P, &data).is_err());
        let mask = vec![135; 512 * 512];
        let mask_stream = deflate(&mask)?;
        assert_eq!(
            decode_tile(PlaneRole::Mask, [512, 512], A8, &mask_stream)?,
            mask
        );
        assert!(decode_tile(PlaneRole::Mask, [1, 1], A8, &mask_stream).is_err());
        Ok(())
    }

    #[test]
    fn opaque_codecs_check_format_and_edge_size() -> Result<()> {
        let pix = [12, 34, 56, 255];
        let base = PlaneRole::Base;
        let solid = encode_opaque(1, 2, &pix.repeat(2), true)?;
        assert_eq!(solid, (SOLID, pix.to_vec()));
        assert_eq!(decode_tile(base, [1, 2], SOLID, &pix)?, pix.repeat(2));
        assert!(decode_tile(base, [1, 2], SOLID, &[12, 34, 56, 254]).is_err());
        assert!(encode_opaque(1, 1, &[1, 2, 3, 4], true).is_err());

        let mut noise = 0x5eed_u32;
        let rgba: Vec<_> = (0..127 * 65)
            .flat_map(|_| {
                noise ^= noise << 13;
                noise ^= noise >> 17;
                noise ^= noise << 5;
                [noise as u8, (noise >> 8) as u8, (noise >> 16) as u8, 255]
            })
            .collect();
        let (codec, mut png) = encode_opaque(127, 65, &rgba, true)?;
        assert_eq!(codec, PNG);
        assert_eq!(decode_tile(base, [127, 65], PNG, &png)?, rgba);
        assert!(decode_tile(base, [128, 65], PNG, &png).is_err());
        png.push(0);
        assert!(decode_tile(base, [127, 65], PNG, &png).is_err());

        let (codec, jpeg) = encode_opaque(127, 65, &rgba, false)?;
        assert_eq!(codec, JPEG);
        assert_eq!(decode_tile(base, [127, 65], JPEG, &jpeg)?.len(), rgba.len());
        assert!(decode_tile(base, [65, 127], JPEG, &jpeg).is_err());
        assert!(decode_tile(base, [127, 65], JPEG, &jpeg[..jpeg.len() - 2]).is_err());
        let mut sampled = Vec::new();
        let mut encoder = Encoder::new(&mut sampled, 90);
        encoder.set_sampling_factor(SamplingFactor::F_2_2);
        encoder.encode(&rgb(127, 65, &rgba)?, 127, 65, ColorType::Rgb)?;
        assert!(decode_tile(base, [127, 65], JPEG, &sampled).is_err());
        Ok(())
    }

    #[test]
    fn asset_alpha_is_allowed_but_animation_and_wrong_dimensions_are_rejected() -> Result<()> {
        let make = |animated| -> Result<_> {
            let mut bytes = Vec::new();
            let mut encoder = png::Encoder::new(&mut bytes, 1, 1);
            encoder.set_color(png::ColorType::Rgba);
            if animated {
                encoder.set_animated(1, 0)?;
            }
            let mut writer = encoder.write_header()?;
            writer.write_image_data(&[123, 64, 55, 128])?;
            writer.finish()?;
            Ok(bytes)
        };
        let asset = make(false)?;
        verify_png(&asset, None)?;
        assert!(verify_png(&asset, Some([132, 84])).is_err());
        assert!(decode_tile(PlaneRole::Base, [1, 1], PNG, &asset).is_err());
        assert!(verify_png(&make(true)?, None).is_err());
        let wide = encode_png(2049, 1, &[1, 2, 3, 255].repeat(2049))?;
        assert!(verify_png(&wide, None).is_err());
        Ok(())
    }

    // Exercise tile addressing independently of fixture generation. Four tiles
    // intersect the requested 2x2 crop. Only the 1x1 edge has an overlay.
    #[test]
    fn crop_crosses_four_tiles_and_sparse_overlay_can_be_hidden() -> Result<()> {
        let db = Connection::open_in_memory()?;
        db.execute_batch(schema::DDL)?;
        let id = uuid::Uuid::nil();
        let manifest = serde_json::from_value(json!({
            "format":{"major":1,"minor":0},"requires":[],"optional":[],
            "map":{"map_id":id,"profile_id":id,"document_id":id,"build_id":id,"sequence":1,
                "fingerprint":"","title":"Crop","published_at":"2027-01-01T00:00:00Z","content_language":"en"},
            "writer":{"engine":"test","proj":"9.8.1","min_reader":"1.0"},
            "color":{"space":"srgb","bits":8},"tile_px":512,
            "groups":[{"id":"river","name":"River","default_on":true}],
            "label_policy":"placed_all_on","sheets":[{
                "id":1,"kind":"view","name":"Crop","unit":"pt","size":[42.75,42.75],
                "reference_scale":1000,"background":"#ffffff","level_choice":"density","max_upsample":2,
                "levels":[{"level":0,"kind":"built","design_scale":1000,"px_per_unit":12,"size_px":[513,513]}],
                "planes":[{"plane":1,"role":"base","alpha":false},{"plane":2,"role":"group","group":"river","alpha":true}],
                "compose":[{"plane":1},{"plane":2,"if":"river"}],"frames":[],"pick":[]
            }],"legend":[],"credits":{"on_map":[],"full":[]},"onward_sharing":"allowed",
            "findings":[],"integrity":schema::integrity(false)
        }))?;
        let reader = Reader { db, manifest };
        let sheet = &reader.manifest.sheets[0];
        assert_eq!(zoom_limits(sheet, 3.0), Some([4.0, 8.0]));
        assert_eq!(zoom_limits(sheet, 2.0), Some([6.0, 12.0]));
        assert_eq!(level_for(sheet, 24.0, 0.), Some(0));
        for (col, row, red) in [(0, 0, 1u8), (1, 0, 2), (0, 1, 3), (1, 1, 4)] {
            reader.db.execute(
                "INSERT INTO tiles VALUES(1,0,?1,?2,3,?3)",
                params![col, row, [red, 0, 0, 255].as_slice()],
            )?;
        }
        reader.db.execute(
            "INSERT INTO tiles VALUES(2,0,1,1,2,?1)",
            [deflate(&[0, 0, 128, 128])?],
        )?;
        reader.verify_pixels()?;
        let crop = |hidden| -> Result<_> {
            let png = reader.render(1, 0, Some([511, 511, 2, 2]), &hidden)?;
            decode_png(&png, Some([2, 2]), true)
        };
        assert_eq!(
            crop(HashSet::new())?,
            [1, 0, 0, 2, 0, 0, 3, 0, 0, 2, 0, 128]
        );
        assert_eq!(
            crop(HashSet::from(["river".into()]))?,
            [1, 0, 0, 2, 0, 0, 3, 0, 0, 4, 0, 0]
        );
        for rect in [[0, 0, 0, 1], [0, 512, 2, 2], [u32::MAX, 1, 2, 2]] {
            assert!(reader.render(1, 0, Some(rect), &HashSet::new()).is_err());
        }
        reader
            .db
            .execute("UPDATE tiles SET col=2 WHERE plane=2", [])?;
        assert!(reader.verify_pixels().is_err());
        reader.db.execute("DELETE FROM tiles WHERE col>0", [])?;
        assert!(reader.verify_pixels().is_err());
        Ok(())
    }
}
