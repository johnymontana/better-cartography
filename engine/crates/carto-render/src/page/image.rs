//! Placed images on pages (#874): the group of one image node, its fill,
//! its pixels and its stroke, under the node's transform.
//!
//! The pixels are the package asset the node names
//! ([`SceneOptions::assets`](crate::SceneOptions::assets)), decoded once per
//! content (`carto_data::placed_image`) and kept in a process-wide cache
//! keyed by the asset's hash and length, bounded by [`CACHE_BYTES`], as
//! `crate::pattern` keeps pattern tiles. The whole source is one
//! [`ImageItem`] whose destination puts the crop on the node's `(0, 0)–(w,
//! h)` box ([`carto_core::art::image::source_box`]), inside a group clipped
//! to that box, so the canvas, a PNG and an SVG show the same cropped
//! pixels. An image whose asset is missing or does not decode draws its
//! fill and stroke and warns, as a map frame without data does.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock, PoisonError};

use carto_core::art::ArtNode;
use carto_core::art::image::{background_items, border_items, source_box};
use carto_core::assets::{Asset, Assets};
use carto_core::display_list::{Group, ImageItem, ImagePixels, Item, Path};

/// The decoded pixels kept between compiles, at most: 512 MB, a few large
/// photos, so a page redraw does not decode them again.
pub const CACHE_BYTES: usize = 512 << 20;

/// One decoded asset: its size and RGBA pixels, or why it does not decode.
type Decoded = Result<(u32, u32, ImagePixels), String>;

#[derive(Default)]
struct Cache {
    entries: HashMap<(u64, usize), Decoded>,
    bytes: usize,
}

/// The decoded pixels of `asset`, from the cache or decoded now.
fn decoded(asset: &Asset) -> Decoded {
    static CACHE: OnceLock<Mutex<Cache>> = OnceLock::new();
    let key = (asset.hash, asset.bytes.len());
    let cache = CACHE.get_or_init(Mutex::default);
    if let Some(hit) = cache
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .entries
        .get(&key)
    {
        return hit.clone();
    }
    // Decode outside the lock: another page may draw meanwhile.
    let result = carto_data::placed_image::decode_placed_image(&asset.bytes)
        .map(|p| (p.width, p.height, ImagePixels::from(p.rgba)))
        .map_err(|e| e.to_string());
    let size = result.as_ref().map_or(0, |(_, _, px)| px.len());
    let mut cache = cache.lock().unwrap_or_else(PoisonError::into_inner);
    if size > CACHE_BYTES {
        return result;
    }
    // Bound what is kept: obsolete revisions go together when it is full.
    if cache.bytes + size > CACHE_BYTES {
        cache.entries.clear();
        cache.bytes = 0;
    }
    if let Some(previous) = cache.entries.insert(key, result.clone()) {
        cache.bytes -= previous.map_or(0, |(_, _, px)| px.len());
    }
    cache.bytes += size;
    result
}

/// `(0, 0)–(w, h)`, the clip of the pixels.
fn box_path(w: f64, h: f64) -> Path {
    let (w, h) = (w as f32, h as f32);
    let mut p = Path::new();
    p.move_to([0.0, 0.0])
        .line_to([w, 0.0])
        .line_to([w, h])
        .line_to([0.0, h])
        .close();
    p
}

/// The fields of one image node the group needs.
pub(super) struct ImageNode<'a> {
    pub node: &'a ArtNode,
    pub asset: &'a str,
    pub px: [u32; 2],
    pub crop_px: [f64; 4],
    pub w: f64,
    pub h: f64,
}

/// The group of one visible, validated image node (see the module
/// documentation), and a warning in `warnings` when its pixels are not
/// drawn.
pub(super) fn image_group(f: &ImageNode<'_>, assets: &Assets, warnings: &mut Vec<String>) -> Group {
    let ImageNode {
        node,
        asset,
        px,
        crop_px,
        w,
        h,
    } = *f;
    let mut items = background_items(w, h, &node.appearance);
    let pixels = match assets.image_asset(&node.kind) {
        Some(a) => decoded(a).map_err(|e| format!("its asset “{asset}” does not decode: {e}")),
        None if matches!(
            node.kind,
            carto_core::art::ArtKind::Image { link: Some(_), .. }
        ) =>
        {
            Err(format!("its linked source “{asset}” is unavailable"))
        }
        None => Err(format!("its asset “{asset}” is not in the package")),
    };
    match pixels {
        Ok((width, height, rgba)) if [width, height] == px => {
            let [x0, y0, x1, y1] = source_box(px, crop_px, w, h);
            items.push(Item::Group(Group {
                clip: Some(box_path(w, h)),
                items: vec![Item::Image(ImageItem {
                    width,
                    height,
                    rgba,
                    dest: [x0 as f32, y0 as f32, (x1 - x0) as f32, (y1 - y0) as f32],
                })],
                ..Group::default()
            }));
        }
        Ok((width, height, _)) => warnings.push(format!(
            "image “{}”: its asset “{asset}” is {width}×{height} pixels, not the {}×{} it was \
             placed with; its pixels were not drawn",
            node.name, px[0], px[1]
        )),
        Err(why) => warnings.push(format!(
            "image “{}”: {why}; its pixels were not drawn",
            node.name
        )),
    }
    items.extend(border_items(w, h, &node.appearance));
    Group {
        name: Some(node.name.clone()),
        transform: node.transform.map(|v| v as f32),
        items,
        ..Group::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use carto_core::art::{ArtKind, Paint};
    use carto_core::style::Color;

    fn quadrants() -> Vec<u8> {
        carto_data::placed_image::test_images::quadrants("PNG", 8, 4, &[])
    }

    fn node(crop_px: [f64; 4], w: f64, h: f64) -> ArtNode {
        ArtNode::new(
            "Photo",
            ArtKind::Image {
                asset: "q.png".into(),
                sha256: "0".repeat(64),
                px: [8, 4],
                crop_px,
                w,
                h,
                profile: None,
                link: None,
                source_name: "q.png".into(),
            },
        )
    }

    fn group_of(n: &ArtNode, assets: &Assets, warnings: &mut Vec<String>) -> Group {
        let ArtKind::Image {
            asset,
            px,
            crop_px,
            w,
            h,
            ..
        } = &n.kind
        else {
            panic!()
        };
        image_group(
            &ImageNode {
                node: n,
                asset,
                px: *px,
                crop_px: *crop_px,
                w: *w,
                h: *h,
            },
            assets,
            warnings,
        )
    }

    /// The crop's right half fills the box: the source spans twice the box
    /// leftwards, clipped to the box.
    #[test]
    fn the_crop_maps_onto_the_box_under_a_clip_and_decodes_once() {
        let mut assets = Assets::new();
        assets.insert("q.png", quadrants()).unwrap();
        let mut n = node([4.0, 0.0, 4.0, 4.0], 40.0, 40.0);
        n.appearance = Appearance::fill(Paint::solid(Color::WHITE))
            .with_stroke(Some(carto_core::art::Stroke::solid(Color::BLACK, 1.0)));
        let mut warnings = Vec::new();
        let g = group_of(&n, &assets, &mut warnings);
        assert!(warnings.is_empty(), "{warnings:?}");
        let [Item::Path(_), Item::Group(pixels), Item::Path(_)] = g.items.as_slice() else {
            panic!("{:?}", g.items)
        };
        assert_eq!(
            pixels.clip.as_ref().unwrap().bounds(),
            Some([0.0, 0.0, 40.0, 40.0])
        );
        let [Item::Image(image)] = pixels.items.as_slice() else {
            panic!()
        };
        assert_eq!((image.width, image.height), (8, 4));
        assert_eq!(image.dest, [-40.0, 0.0, 80.0, 40.0]);
        // The same content is decoded once: the pixels are shared.
        let again = group_of(&n, &assets, &mut warnings);
        let Item::Group(p2) = &again.items[1] else {
            panic!()
        };
        let Item::Image(i2) = &p2.items[0] else {
            panic!()
        };
        assert_eq!(i2.rgba.cache_identity(), image.rgba.cache_identity());
    }

    use carto_core::art::Appearance;

    #[test]
    fn a_missing_or_broken_asset_draws_the_box_and_warns() {
        let mut n = node([0.0, 0.0, 8.0, 4.0], 80.0, 40.0);
        n.appearance = Appearance::fill(Paint::solid(Color::WHITE));
        let mut warnings = Vec::new();
        let g = group_of(&n, &Assets::new(), &mut warnings);
        assert_eq!(g.items.len(), 1, "the fill alone");
        assert!(
            warnings[0].contains("is not in the package"),
            "{warnings:?}"
        );
        let mut assets = Assets::new();
        assets.insert("q.png", b"\x89PNG broken".to_vec()).unwrap();
        group_of(&n, &assets, &mut warnings);
        assert!(warnings[1].contains("does not decode"), "{warnings:?}");
        // Another image under the same name: its size differs.
        let mut assets = Assets::new();
        assets
            .insert(
                "q.png",
                carto_data::placed_image::test_images::quadrants("PNG", 4, 4, &[]),
            )
            .unwrap();
        group_of(&n, &assets, &mut warnings);
        assert!(warnings[2].contains("not the 8×4"), "{warnings:?}");
    }
}
