//! Managed pixels and repeat tiles. No XML, names, file paths, or URLs from
//! the input are copied into a generated SVG tile.
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt::Write;

use carto_core::art::{
    path::to_svg_d,
    surface_paint::{ArtPattern, SurfacePaint},
};
use carto_data::placed_image::{
    PlacedImageInfo, decode_placed_image, extension, probe_placed_image,
};

use super::super::sha256_hex;
use super::{
    ArtKind, ArtNode, Converter, IDENTITY, Paint, SvgStatus, affine, art_name, compose, is_plain,
    subpaths_of,
};

/// Budget unique decoded pixels as well as the encoded XML. Charge an
/// attempted decode even on failure. Never keep decoded rasters here.
const MAX_PIXELS: u64 = 16 << 20;
const MAX_TILE_BYTES: usize = 1 << 20;

#[derive(Default)]
pub(super) struct Media {
    pub(super) assets: BTreeMap<String, Vec<u8>>,
    rasters: HashMap<String, PlacedImageInfo>,
    vector_samples: HashSet<(String, u64)>,
    pixels: u64,
    tile_bytes: usize,
}

impl Media {
    fn raster(&mut self, image: &usvg::Image) -> Option<(String, PlacedImageInfo)> {
        let bytes = match image.kind() {
            usvg::ImageKind::JPEG(b) | usvg::ImageKind::PNG(b) => b,
            _ => return None,
        };
        let hash = sha256_hex(bytes);
        if let Some(info) = self.rasters.get(&hash) {
            return Some((hash, info.clone()));
        }
        let info = probe_placed_image(bytes).ok()?;
        if image.size().width() != info.width as f32 || image.size().height() != info.height as f32
        {
            return None;
        }
        self.pixels = self
            .pixels
            .saturating_add(u64::from(info.width) * u64::from(info.height));
        if self.pixels > MAX_PIXELS {
            return None;
        }
        decode_placed_image(bytes).ok()?;
        self.rasters.insert(hash.clone(), info.clone());
        Some((hash, info))
    }
}

impl Converter<'_> {
    pub(super) fn image(&mut self, image: &usvg::Image, id: &str) -> Option<ArtNode> {
        self.seen.insert(id.to_owned());
        let Some((hash, info)) = self.media.raster(image) else {
            self.unsupported.push(self.entry(id, "image", SvgStatus::Skipped, "image",
                "The raster cannot be decoded within the image budget. Use a smaller 8-bit PNG or JPEG.".into(), None));
            return None;
        };
        let bytes = match image.kind() {
            usvg::ImageKind::JPEG(b) | usvg::ImageKind::PNG(b) => b,
            _ => return None,
        };
        let asset = format!("svg-{hash}.{}", extension(info.format));
        self.media
            .assets
            .entry(asset.clone())
            .or_insert_with(|| bytes.to_vec());
        // usvg places an image with the enclosing group's transform, including
        // meet/slice alignment. Keep the child's intrinsic pixel coordinates.
        let w = f64::from(info.width);
        let h = f64::from(info.height);
        let name = self
            .source(id)
            .and_then(|s| s.svg_id.as_deref())
            .map_or_else(|| "Image".to_owned(), |s| art_name(s, "Image"));
        let mut node = ArtNode::new(
            name,
            ArtKind::Image {
                source_name: asset.clone(),
                asset,
                sha256: hash,
                link: None,
                px: [info.width, info.height],
                crop_px: [0., 0., w, h],
                w,
                h,
                profile: info.profile,
            },
        );
        node.visible = image.is_visible();
        self.supported.push(self.entry(
            id,
            "image",
            SvgStatus::Editable,
            "image",
            format!(
                "Embedded {} × {} {}. Crop or move the placed image.",
                info.width, info.height, info.format
            ),
            None,
        ));
        Some(node)
    }

    pub(super) fn pattern(&mut self, pattern: &usvg::Pattern) -> Option<Paint> {
        let rect = pattern.rect();
        let (w, h) = (f64::from(rect.width()), f64::from(rect.height()));
        let placement = compose(&self.path_transform, &affine(pattern.transform()));
        let [a, b, c, d, x, y] = compose(
            &placement,
            &[1., 0., 0., 1., f64::from(rect.x()), f64::from(rect.y())],
        );
        let mut scale = a.hypot(b);
        // A native repeat tile supports uniform scale, rotation and origin.
        if (a - d).abs() > scale * 1e-5 || (b + c).abs() > scale * 1e-5 {
            return None;
        }
        let mut image_id = None;
        let (name, bytes) = if let [usvg::Node::Group(group)] = pattern.root().children()
            && let [usvg::Node::Image(image)] = group.children()
            && let usvg::ImageKind::PNG(bytes) = image.kind()
        {
            if !is_plain(group) || !image.is_visible() {
                return None;
            }
            let (hash, info) = self.media.raster(image)?;
            let ratio = w / f64::from(info.width);
            let expected = [ratio, 0., 0., ratio, 0., 0.];
            if (ratio * f64::from(info.height) - h).abs() > h * 1e-5
                || expected
                    .iter()
                    .zip(affine(group.transform()))
                    .any(|(u, v)| (u - v).abs() > ratio * 1e-5)
            {
                return None;
            }
            scale *= ratio;
            image_id = Some(group.id());
            (format!("svg-{hash}.png"), bytes.to_vec())
        } else {
            let bytes = vector_tile(pattern)?;
            let hash = sha256_hex(&bytes);
            (format!("svg-{hash}.svg"), bytes)
        };
        let paint = Paint::from_surface(SurfacePaint::Pattern(ArtPattern {
            asset: name.clone(),
            scale,
            origin_pt: [x, y],
            rotation_deg: b.atan2(a).to_degrees(),
        }));
        paint.validate().ok()?;
        if !self.media.assets.contains_key(&name) {
            self.media.tile_bytes = self.media.tile_bytes.saturating_add(bytes.len());
            if self.media.tile_bytes > super::super::MAX_SVG_BYTES {
                return None;
            }
        }
        // The renderer caches a vector sample for each distinct scale.
        // Charge its full sampling area before allocating even if a tiny
        // SVG repeats the same tile under many transformations.
        if name.ends_with(".svg")
            && self
                .media
                .vector_samples
                .insert((name.clone(), scale.to_bits()))
        {
            let sample = scale.max((4096. / w.max(h)).min(1.));
            let area = ((w * sample).ceil() * (h * sample).ceil()) as u64;
            self.media.pixels = self.media.pixels.saturating_add(area);
        }
        if self.media.pixels > MAX_PIXELS {
            return None;
        }
        // Check the actual artwork renderer's tile constraints including
        // maximum sampling size before accepting the pattern.
        let asset = carto_core::Asset::new(bytes);
        carto_render::validate_pattern_tile(&name, &asset, scale).ok()?;
        self.media
            .assets
            .entry(name)
            .or_insert_with(|| asset.bytes.to_vec());
        if let Some(id) = image_id {
            self.seen.insert(id.into());
        }
        if self
            .reported
            .insert(("repeat_tile", pattern.id().to_string()))
        {
            self.supported.push(self.entry(
                pattern.id(),
                "pattern",
                SvgStatus::Editable,
                "pattern",
                "Managed repeat tile with editable scale, origin and rotation.".into(),
                None,
            ));
        }
        Some(paint)
    }
}

/// Re-emit only normalized geometry and literal solid fills. SVG tile assets
/// are parsed again on later opens, so never store untrusted source markup.
fn vector_tile(pattern: &usvg::Pattern) -> Option<Vec<u8>> {
    let rect = pattern.rect();
    let (w, h) = (rect.width(), rect.height());
    let mut out = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{w}" height="{h}" viewBox="0 0 {w} {h}">"#
    );
    fn append(out: &mut String, group: &usvg::Group, parent: [f64; 6]) -> Option<()> {
        if !is_plain(group) {
            return None;
        }
        let transform = compose(&parent, &affine(group.transform()));
        for child in group.children() {
            match child {
                usvg::Node::Group(g) => append(out, g, transform)?,
                usvg::Node::Path(path) if path.is_visible() && path.stroke().is_none() => {
                    let fill = path.fill()?;
                    let usvg::Paint::Color(color) = fill.paint() else {
                        return None;
                    };
                    let (subpaths, dropped) = subpaths_of(path.data()).ok()?;
                    if dropped != 0 || subpaths.is_empty() {
                        return None;
                    }
                    let [a, b, c, d, x, y] = transform;
                    let rule = match fill.rule() {
                        usvg::FillRule::EvenOdd => "evenodd",
                        usvg::FillRule::NonZero => "nonzero",
                    };
                    write!(out, r##"<path transform="matrix({a} {b} {c} {d} {x} {y})" fill="#{:02x}{:02x}{:02x}" fill-opacity="{}" fill-rule="{rule}" d="{}"/>"##,
                           color.red, color.green, color.blue, fill.opacity().get(), to_svg_d(&subpaths)).ok()?;
                    if out.len() > MAX_TILE_BYTES {
                        return None;
                    }
                }
                _ => return None,
            }
        }
        Some(())
    }
    append(&mut out, pattern.root(), IDENTITY)?;
    out.push_str("</svg>");
    Some(out.into_bytes())
}
