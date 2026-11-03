//! Decoded pattern tiles shared by scenes; SVG parsing shares the marker cache.
use crate::{raster, svg_symbol};
use carto_core::display_list::{DisplayList, ImageData, Item, PathItem, Stroke};
use carto_core::{Asset, Assets, Color, art::AppearanceSlot};
use skia_safe::{AlphaType, ColorType, Data, ImageInfo, images, surfaces};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

type Tile = Arc<Result<ImageData, String>>;
struct DecodedTile {
    pixels: Tile,
    has_ink: OnceLock<bool>,
}
type Cache = HashMap<(String, u64, u64, bool), Arc<DecodedTile>>;

pub(crate) fn tile_for(name: &str, asset: &Asset, scale: f64) -> Tile {
    cached_tile(name, asset, scale, false).pixels.clone()
}

fn cached_tile(
    name: &str,
    asset: &Asset,
    scale: f64,
    fill_sample_extent: bool,
) -> Arc<DecodedTile> {
    static CACHE: OnceLock<Mutex<Cache>> = OnceLock::new();
    let key = (
        name.to_owned(),
        asset.hash,
        if Asset::kind(name) == "svg" {
            scale.to_bits()
        } else {
            0
        },
        fill_sample_extent,
    );
    let mut cache = CACHE
        .get_or_init(Mutex::default)
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    if let Some(tile) = cache.get(&key) {
        return tile.clone();
    }
    let tile = Arc::new(DecodedTile {
        pixels: Arc::new(decode_tile(name, asset, scale, fill_sample_extent)),
        has_ink: OnceLock::new(),
    });
    // Bound obsolete asset revisions retained across document edits.
    if cache.len() >= 128 {
        cache.clear();
    }
    cache.insert(key, tile.clone());
    tile
}

/// The repeat period is the source size times its requested physical scale.
/// Integer sampling dimensions are independent of those two physical sides.
pub(crate) fn artwork_tile(
    name: &str,
    asset: &Asset,
    scale: f64,
) -> Result<(ImageData, [f64; 2]), String> {
    let (tile, placement) = placed_tile(name, asset, scale)?;
    Ok((tile.pixels.as_ref().clone()?, placement))
}

fn placed_tile(
    name: &str,
    asset: &Asset,
    scale: f64,
) -> Result<(Arc<DecodedTile>, [f64; 2]), String> {
    if Asset::kind(name) != "svg" {
        return Ok((cached_tile(name, asset, scale, false), [scale, scale]));
    }
    let parsed = svg_symbol::symbol_for(name, asset);
    let symbol = parsed.as_ref().as_ref().map_err(ToString::to_string)?;
    let natural_width = f64::from(symbol.width * symbol.native_size);
    let natural_height = f64::from(symbol.height * symbol.native_size);
    // Retain source detail when repeating a small tile at print resolution.
    let sampling_scale = scale.max((4096. / natural_width.max(natural_height)).min(1.));
    let tile = cached_tile(name, asset, sampling_scale, true);
    let image = tile.pixels.as_ref().as_ref().map_err(Clone::clone)?;
    let sx = natural_width * scale / f64::from(image.width);
    let sy = natural_height * scale / f64::from(image.height);
    Ok((tile, [sx, sy]))
}

/// Whether any part of this enabled artwork paint can deposit ink. Layout
/// collisions and print preflight use the same stops and sampled package tile
/// as page compilation. Scan each decoded tile's alpha channel at most once.
pub fn artwork_slot_has_ink(slot: &AppearanceSlot, assets: &Assets) -> bool {
    if !slot.enabled || slot.opacity <= 0. {
        return false;
    }
    if let Some(gradient) = slot.paint.gradient() {
        return gradient
            .stops
            .iter()
            .any(|stop| Color::from(&stop.color).a > 0);
    }
    if let Some(pattern) = slot.paint.pattern() {
        return assets
            .get(&pattern.asset)
            .and_then(|asset| placed_tile(&pattern.asset, asset, pattern.scale).ok())
            .is_some_and(|(tile, _)| {
                *tile.has_ink.get_or_init(|| {
                    tile.pixels
                        .as_ref()
                        .as_ref()
                        .is_ok_and(|image| image.rgba.chunks_exact(4).any(|px| px[3] > 0))
                })
            });
    }
    slot.paint.color().a > 0
}

pub fn validate_pattern_tile(name: &str, asset: &Asset, scale: f64) -> Result<(), String> {
    artwork_tile(name, asset, scale).map(|_| ())
}

fn size(w: f32, h: f32) -> Result<(u32, u32), String> {
    if !w.is_finite() || !h.is_finite() || w <= 0.0 || h <= 0.0 || w > 4096.0 || h > 4096.0 {
        return Err("pattern tile must be between 1 and 4096 pixels per side".into());
    }
    Ok((w.ceil() as u32, h.ceil() as u32))
}

pub(crate) fn decode(name: &str, asset: &Asset, scale: f64) -> Result<ImageData, String> {
    decode_tile(name, asset, scale, false)
}

fn decode_tile(
    name: &str,
    asset: &Asset,
    scale: f64,
    fill_sample_extent: bool,
) -> Result<ImageData, String> {
    if Asset::kind(name) == "svg" {
        let parsed = svg_symbol::symbol_for(name, asset);
        let symbol = parsed.as_ref().as_ref().map_err(ToString::to_string)?;
        let long = symbol.native_size * scale as f32;
        let (width, height) = size(symbol.width * long, symbol.height * long)?;
        let mut dl = DisplayList::default();
        if fill_sample_extent {
            // Fill the complete sample rectangle, including when the requested
            // dimensions round up by different fractions in each direction.
            dl.root.transform = [
                width as f32 / (symbol.width * long),
                0.,
                0.,
                height as f32 / (symbol.height * long),
                0.,
                0.,
            ];
        }
        for p in symbol.place(
            [symbol.width * long / 2.0, symbol.height * long / 2.0],
            long,
            0.0,
            None,
            None,
        ) {
            dl.root.push(Item::Path(PathItem {
                path: p.path,
                fill: p.fill.map(Into::into),
                feature: None,
                stroke: p.stroke.map(|s| Stroke {
                    paint: s.color.into(),
                    width: s.width,
                    cap: s.cap,
                    join: s.join,
                    dash: s.dash,
                }),
            }));
        }
        let rgba = raster::render_rgba(&dl, width, height, Some(Color::TRANSPARENT))
            .map_err(|e| e.to_string())?;
        return Ok(ImageData {
            width,
            height,
            rgba: rgba.into(),
        });
    }
    if Asset::kind(name) != "png" {
        return Err("pattern assets must be PNG or SVG".into());
    }
    let image = images::deferred_from_encoded_data(Data::new_copy(&asset.bytes), None)
        .ok_or("could not decode PNG")?;
    let (width, height) = size(image.width() as f32, image.height() as f32)?;
    let info = ImageInfo::new(
        (width as i32, height as i32),
        ColorType::RGBA8888,
        AlphaType::Unpremul,
        None,
    );
    let mut surface = surfaces::raster_n32_premul((width as i32, height as i32))
        .ok_or("could not allocate pattern surface")?;
    surface.canvas().clear(skia_safe::Color::TRANSPARENT);
    surface.canvas().draw_image(&image, (0.0, 0.0), None);
    let mut rgba = vec![0; width as usize * height as usize * 4];
    if !surface.read_pixels(&info, &mut rgba, width as usize * 4, (0, 0)) {
        return Err("could not read PNG pixels".into());
    }
    Ok(ImageData {
        width,
        height,
        rgba: rgba.into(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn svg_tiles_share_cache_and_follow_scale_and_asset_changes() {
        let svg=Asset::new(br##"<svg xmlns="http://www.w3.org/2000/svg" width="80" height="40" viewBox="0 0 8 4"><rect width="8" height="4" fill="#ff0000"/></svg>"##.to_vec());
        let a = tile_for("tile.svg", &svg, 1.0);
        assert!(Arc::ptr_eq(&a, &tile_for("tile.svg", &svg, 1.0)));
        let image = a.as_ref().as_ref().unwrap();
        assert_eq!((image.width, image.height), (8, 4));
        assert_eq!(&image.rgba[..4], &[255, 0, 0, 255]);
        let b = tile_for("tile.svg", &svg, 2.0);
        let image = b.as_ref().as_ref().unwrap();
        assert_eq!((image.width, image.height), (16, 8));
        let invalid = Asset::new(b"broken SVG".to_vec());
        assert!(tile_for("tile.svg", &invalid, 1.0).is_err());
        assert!(tile_for("tile.svg", &svg, 1000.0).is_err());
    }
}
