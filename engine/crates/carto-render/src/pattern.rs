//! Decoded pattern tiles shared by scenes; SVG parsing shares the marker cache.
use crate::{raster, svg_symbol};
use carto_core::display_list::{DisplayList, ImageData, Item, PathItem, Stroke};
use carto_core::{Asset, Color};
use skia_safe::{AlphaType, ColorType, Data, ImageInfo, images, surfaces};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

type Tile = Arc<Result<ImageData, String>>;
type Cache = HashMap<(String, u64, u64), Tile>;

pub(crate) fn tile_for(name: &str, asset: &Asset, scale: f64) -> Tile {
    static CACHE: OnceLock<Mutex<Cache>> = OnceLock::new();
    let key = (
        name.to_owned(),
        asset.hash,
        if Asset::kind(name) == "svg" {
            scale.to_bits()
        } else {
            0
        },
    );
    let mut cache = CACHE
        .get_or_init(Mutex::default)
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    if let Some(tile) = cache.get(&key) {
        return tile.clone();
    }
    let tile = Arc::new(decode(name, asset, scale));
    // Bound obsolete asset revisions retained across document edits.
    if cache.len() >= 128 {
        cache.clear();
    }
    cache.insert(key, tile.clone());
    tile
}

fn size(w: f32, h: f32) -> Result<(u32, u32), String> {
    if !w.is_finite() || !h.is_finite() || w <= 0.0 || h <= 0.0 || w > 4096.0 || h > 4096.0 {
        return Err("pattern tile must be between 1 and 4096 pixels per side".into());
    }
    Ok((w.ceil() as u32, h.ceil() as u32))
}

pub(crate) fn decode(name: &str, asset: &Asset, scale: f64) -> Result<ImageData, String> {
    if Asset::kind(name) == "svg" {
        let parsed = svg_symbol::symbol_for(name, asset);
        let symbol = parsed.as_ref().as_ref().map_err(ToString::to_string)?;
        let long = symbol.native_size * scale as f32;
        let (width, height) = size(symbol.width * long, symbol.height * long)?;
        let mut dl = DisplayList::default();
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
