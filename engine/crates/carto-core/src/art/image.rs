//! The placed-image kind (#874): a PNG, JPEG or TIFF kept as a package
//! asset (`carto_core::assets`, by its plain name under `assets/`) and
//! drawn into a `w` × `h` point box spanning `(0, 0)–(w, h)` in the node's
//! own space, showing the `crop_px` rectangle of its source pixels.
//!
//! The node records what it was placed from, so a reader can tell the
//! asset it needs without opening it: the asset's sha256 (identical bytes
//! placed twice share one asset), the source's size in pixels, the ICC
//! profile it carries (its name, recorded only: colour-managed drawing is
//! a later slice) and the file name it was placed from.
//!
//! The crop maps onto the box: source pixel `(x, y)` is at local
//! `((x − cx) · w / cw, (y − cy) · h / ch)` for `crop_px = [cx, cy, cw, ch]`,
//! and the box clips what lies outside it. The page compiler
//! (`carto_render::page`) draws the pixels between the node's fill (under
//! transparent pixels) and its stroke (a border over them), as a map frame
//! draws its map. The effective resolution on the page is
//! [`effective_ppi`].

use super::{Appearance, ArtError, ArtField, MAX_ART_EXTENT_PT, transform::Affine};
use crate::display_list::Item;
use serde::{Deserialize, Serialize};

/// A link refers to a file grant held by the host that obtained it. Moving
/// the project to another account does not grant access to any local path.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ImageLink {
    pub bookmark: uuid::Uuid,
    pub last_hash: String,
    pub portability: ImagePortability,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ImagePortability {
    Permitted,
    Restricted,
    Unknown,
}

/// The longest side of a placed image, in pixels: the largest texture the
/// Metal canvas draws in one piece.
pub const MAX_IMAGE_SIDE_PX: u32 = 16_384;
/// The most pixels a placed image may have: 100 megapixels, 400 MB once
/// decoded to RGBA (an A0 sheet at 300 ppi is about 139 Mpx, A1 70 Mpx).
/// Six times the 4096 × 4096 cap of a map service image.
pub const MAX_IMAGE_PIXELS: u64 = 100_000_000;
/// The smallest crop side, in source pixels.
pub const MIN_CROP_PX: f64 = 1.0;
/// The longest source file name or profile name a node records, in bytes.
pub const MAX_IMAGE_TEXT_BYTES: usize = 255;

/// The asset kinds (`carto_core::assets::Asset::kind`) an image node may
/// name.
pub const IMAGE_ASSET_KINDS: [&str; 3] = ["png", "jpeg", "tiff"];

fn printable(s: &str) -> bool {
    !s.trim().is_empty() && s.len() <= MAX_IMAGE_TEXT_BYTES && !s.chars().any(char::is_control)
}

/// The fields of an image node, borrowed for [`validate`].
pub(super) struct ImageFields<'a> {
    pub asset: &'a str,
    pub sha256: &'a str,
    pub link: Option<&'a ImageLink>,
    pub px: [u32; 2],
    pub crop_px: [f64; 4],
    pub w: f64,
    pub h: f64,
    pub profile: Option<&'a str>,
    pub source_name: &'a str,
}

/// The asset a plain name of an image kind; the sha256 64 lowercase hex
/// digits; the source 1 to [`MAX_IMAGE_SIDE_PX`] pixels a side and at
/// most [`MAX_IMAGE_PIXELS`]; the crop finite, inside the source and at
/// least [`MIN_CROP_PX`] a side; the box more than 0 and at most
/// [`MAX_ART_EXTENT_PT`] a side; the names printable.
pub(super) fn validate(f: &ImageFields<'_>) -> Result<(), ArtError> {
    if !crate::assets::is_plain_name(f.asset)
        || !IMAGE_ASSET_KINDS.contains(&crate::assets::Asset::kind(f.asset))
    {
        return Err(ArtError::new(
            ArtField::Asset,
            format!(
                "an image's asset must be the plain name of a PNG, JPEG or TIFF asset, not {:?}",
                f.asset
            ),
        ));
    }
    if f.sha256.len() != 64
        || !f
            .sha256
            .chars()
            .all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c))
    {
        return Err(ArtError::new(
            ArtField::Sha256,
            "an image's sha256 must be 64 lowercase hexadecimal digits",
        ));
    }
    if let Some(link) = f.link
        && (link.bookmark.is_nil() || link.last_hash != f.sha256)
    {
        return Err(ArtError::new(
            ArtField::Sha256,
            "a linked image needs a nonempty bookmark and the digest of its last accepted source",
        ));
    }
    let [pw, ph] = f.px;
    if !(1..=MAX_IMAGE_SIDE_PX).contains(&pw)
        || !(1..=MAX_IMAGE_SIDE_PX).contains(&ph)
        || u64::from(pw) * u64::from(ph) > MAX_IMAGE_PIXELS
    {
        return Err(ArtError::new(
            ArtField::Px,
            format!(
                "an image is 1 to {MAX_IMAGE_SIDE_PX} pixels a side and at most \
                 {MAX_IMAGE_PIXELS} pixels, not {pw}×{ph}"
            ),
        ));
    }
    let [cx, cy, cw, ch] = f.crop_px;
    let inside = f.crop_px.iter().all(|v| v.is_finite())
        && cx >= 0.0
        && cy >= 0.0
        && cw >= MIN_CROP_PX
        && ch >= MIN_CROP_PX
        && cx + cw <= f64::from(pw)
        && cy + ch <= f64::from(ph);
    if !inside {
        return Err(ArtError::new(
            ArtField::CropPx,
            format!(
                "an image's crop [x, y, w, h] must lie inside its {pw}×{ph} pixels and be at \
                 least {MIN_CROP_PX} pixel a side, not {cx}, {cy}, {cw}, {ch}"
            ),
        ));
    }
    let side = |v: f64| v.is_finite() && v > 0.0 && v <= MAX_ART_EXTENT_PT;
    if !(side(f.w) && side(f.h)) {
        return Err(ArtError::new(
            ArtField::SizePt,
            format!(
                "an image's width and height must be more than 0 and at most \
                 {MAX_ART_EXTENT_PT} pt, not {}×{}",
                f.w, f.h
            ),
        ));
    }
    if f.link.is_some() && !crate::assets::is_plain_name(f.source_name) {
        return Err(ArtError::new(
            ArtField::SourceName,
            "a linked image stores only a plain source file name",
        ));
    }
    if !printable(f.source_name) {
        return Err(ArtError::new(
            ArtField::SourceName,
            format!(
                "an image's source name must be 1–{MAX_IMAGE_TEXT_BYTES} bytes of printable text"
            ),
        ));
    }
    if f.profile.is_some_and(|p| !printable(p)) {
        return Err(ArtError::new(
            ArtField::Profile,
            format!(
                "an image's profile name must be 1–{MAX_IMAGE_TEXT_BYTES} bytes of printable text"
            ),
        ));
    }
    Ok(())
}

/// `[x, y]` source pixels per inch on the page of an image whose crop is
/// `crop_px` drawn in a `w` × `h` box under `transform`: the crop's width
/// over the box's page width in inches, `cw / (w · |(a, b)| / 72)`, and
/// likewise down with `|(c, d)|`. A rotation leaves it; a scale changes it.
pub fn effective_ppi(transform: &Affine, crop_px: [f64; 4], w: f64, h: f64) -> [f64; 2] {
    let [width, height] = page_size(transform, w, h);
    [crop_px[2] * 72.0 / width, crop_px[3] * 72.0 / height]
}

/// `[width, height]` in points of a `w` × `h` box on the page under
/// `transform`: each side's length after the transform.
pub fn page_size(transform: &Affine, w: f64, h: f64) -> [f64; 2] {
    let [a, b, c, d, _, _] = *transform;
    [w * a.hypot(b), h * c.hypot(d)]
}

/// The whole source image in the node's own space: `[x0, y0, x1, y1]` of
/// where its pixels `(0, 0)–px` lie when `crop_px` fills `(0, 0)–(w, h)`.
pub fn source_box(px: [u32; 2], crop_px: [f64; 4], w: f64, h: f64) -> [f64; 4] {
    let (sx, sy) = (w / crop_px[2], h / crop_px[3]);
    let x0 = -crop_px[0] * sx;
    let y0 = -crop_px[1] * sy;
    [
        x0,
        y0,
        x0 + f64::from(px[0]) * sx,
        y0 + f64::from(px[1]) * sy,
    ]
}

/// The image's fill alone: what shows through transparent pixels.
pub fn background_items(w: f64, h: f64, appearance: &Appearance) -> Vec<Item> {
    super::frame::background_items(w, h, appearance)
}

/// The image's stroke alone: a border drawn over the pixels.
pub fn border_items(w: f64, h: f64, appearance: &Appearance) -> Vec<Item> {
    super::frame::neatline_items(w, h, appearance)
}

/// What an image draws without its pixels: its fill and its stroke, as a
/// rectangle draws them. `carto_render::page` puts the pixels between the
/// two.
pub(super) fn to_items(w: f64, h: f64, appearance: &Appearance) -> Vec<Item> {
    let mut items = background_items(w, h, appearance);
    items.extend(border_items(w, h, appearance));
    items
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::art::{ArtKind, ArtNode, IDENTITY, PT_PER_MM};

    const SHA: &str = "9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08";

    pub(crate) fn image(w: f64, h: f64) -> ArtNode {
        ArtNode::new(
            "Photo",
            ArtKind::Image {
                asset: "photo.jpg".into(),
                sha256: SHA.into(),
                px: [945, 630],
                crop_px: [0.0, 0.0, 945.0, 630.0],
                w,
                h,
                profile: None,
                link: None,
                source_name: "photo.jpg".into(),
            },
        )
    }

    #[test]
    fn an_image_round_trips_as_documented_json_and_refuses_unknown_fields() {
        let node = image(80.0 * PT_PER_MM, 53.0 * PT_PER_MM);
        node.validate().unwrap();
        let json = serde_json::to_value(&node.kind).unwrap();
        assert_eq!(json["type"], "image");
        assert_eq!(json["px"], serde_json::json!([945, 630]));
        assert_eq!(json["crop_px"], serde_json::json!([0.0, 0.0, 945.0, 630.0]));
        let back: ArtKind = serde_json::from_value(json.clone()).unwrap();
        assert_eq!(back, node.kind);
        // The profile is optional on read.
        let mut plain = json.clone();
        plain.as_object_mut().unwrap().remove("profile");
        assert!(serde_json::from_value::<ArtKind>(plain).is_ok());
        let mut extra = json;
        extra["linked"] = true.into();
        assert!(serde_json::from_value::<ArtKind>(extra).is_err(), "#913's");
        assert_eq!(node.kind.kind_name(), "image");
        assert_eq!(node.kind.noun(), "image");
        assert_eq!(
            node.local_bounds(),
            [0.0, 0.0, node_w(&node), node_h(&node)]
        );
    }

    fn node_w(n: &ArtNode) -> f64 {
        match n.kind {
            ArtKind::Image { w, .. } => w,
            _ => unreachable!(),
        }
    }

    fn node_h(n: &ArtNode) -> f64 {
        match n.kind {
            ArtKind::Image { h, .. } => h,
            _ => unreachable!(),
        }
    }

    #[test]
    fn bad_values_are_refused_at_their_field() {
        let field = |f: &dyn Fn(&mut ArtKind)| {
            let mut n = image(100.0, 50.0);
            f(&mut n.kind);
            n.validate().unwrap_err().field
        };
        macro_rules! with {
            ($($p:ident),* => $e:expr) => {
                |k: &mut ArtKind| {
                    if let ArtKind::Image { $($p),*, .. } = k {
                        $e
                    }
                }
            };
        }
        assert_eq!(
            field(&with!(asset => *asset = "../x.jpg".into())),
            ArtField::Asset
        );
        assert_eq!(
            field(&with!(asset => *asset = "pin.svg".into())),
            ArtField::Asset
        );
        assert_eq!(
            field(&with!(sha256 => *sha256 = "ABC".into())),
            ArtField::Sha256
        );
        assert_eq!(field(&with!(px => *px = [0, 10])), ArtField::Px);
        assert_eq!(field(&with!(px => *px = [16_385, 1])), ArtField::Px);
        assert_eq!(field(&with!(px => *px = [16_000, 16_000])), ArtField::Px);
        assert_eq!(
            field(&with!(crop_px => *crop_px = [1.0, 0.0, 945.0, 630.0])),
            ArtField::CropPx
        );
        assert_eq!(
            field(&with!(crop_px => *crop_px = [0.0, 0.0, 0.5, 630.0])),
            ArtField::CropPx
        );
        assert_eq!(
            field(&with!(crop_px => *crop_px = [f64::NAN, 0.0, 9.0, 9.0])),
            ArtField::CropPx
        );
        assert_eq!(field(&with!(w => *w = 0.0)), ArtField::SizePt);
        assert_eq!(field(&with!(h => *h = 1e9)), ArtField::SizePt);
        assert_eq!(
            field(&with!(source_name => *source_name = "a\nb".into())),
            ArtField::SourceName
        );
        assert_eq!(
            field(&with!(profile => *profile = Some(String::new()))),
            ArtField::Profile
        );
        // A crop of any part inside the pixels is fine.
        let mut n = image(100.0, 50.0);
        if let ArtKind::Image { crop_px, .. } = &mut n.kind {
            *crop_px = [100.5, 30.0, 844.5, 600.0];
        }
        n.validate().unwrap();
    }

    /// 945 px across 80 mm is 300 ppi; a uniform scale by 2 halves it, a
    /// rotation leaves it.
    #[test]
    fn effective_ppi_follows_the_box_and_the_transform() {
        let w = 80.0 * PT_PER_MM;
        let crop = [0.0, 0.0, 945.0, 630.0];
        let h = w * 630.0 / 945.0;
        let [x, y] = effective_ppi(&IDENTITY, crop, w, h);
        assert!(
            (x - 300.0).abs() < 0.1 && (y - 300.0).abs() < 0.1,
            "{x}, {y}"
        );
        let [x2, _] = effective_ppi(&[2.0, 0.0, 0.0, 2.0, 0.0, 0.0], crop, w, h);
        assert!((x2 - x / 2.0).abs() < 1e-9);
        let (c, s) = (30f64.to_radians().cos(), 30f64.to_radians().sin());
        let [xr, yr] = effective_ppi(&[c, s, -s, c, 0.0, 0.0], crop, w, h);
        assert!((xr - x).abs() < 1e-9 && (yr - y).abs() < 1e-9);
        assert_eq!(
            page_size(&[2.0, 0.0, 0.0, 3.0, 5.0, 5.0], 10.0, 10.0),
            [20.0, 30.0]
        );
        // The source box of a centre crop extends past the box both ways.
        assert_eq!(
            source_box([100, 50], [25.0, 10.0, 50.0, 30.0], 100.0, 60.0),
            [-50.0, -20.0, 150.0, 80.0]
        );
    }
}
