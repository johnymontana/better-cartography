//! Placed images on pages (#874): put a PNG, JPEG or TIFF on a page, read
//! it back with its effective resolution, and crop it. Each edit is one
//! undo step through `AddArt` or `SetArt`; the CLI (`carto art add image`,
//! `carto art crop`, `carto art get`), the FFI (`Engine.art_add_image`,
//! `Engine.art_image_get`, `Engine.art_image_set`) and the `art.image.*`
//! rows call these.
//!
//! The file is probed first (`carto_data::placed_image`: only the PNG,
//! JPEG and GTiff drivers, 8-bit samples, at most 16384 pixels a side and
//! 100 megapixels), so nothing is added for a file that cannot be placed.
//! Its bytes become a package asset ([`Session::add_asset`], as File ▸
//! Import Symbol… adds one): identical bytes placed twice share one asset
//! (`Assets::find_identical_where`, among assets with an image's name),
//! and the node records the asset's sha256.
//! Adding the asset is not an undo step, as an imported symbol's is not;
//! undoing the placement removes the node and leaves the asset, which no
//! node then draws (relinking, replacing and collecting unused assets are
//! #913's).
//!
//! A crop is `[x, y, w, h]` in source pixels. By default it keeps the
//! pixels' size and place on the page: the box grows or shrinks with the
//! crop and moves by what was cut from the top or left, so what stays
//! visible does not move ([`ImagePatch::keep_scale`]); without it the box
//! keeps its size and the crop is stretched to fill it.

use std::path::Path;

use carto_core::Appearance;
use carto_core::art::{
    ArtKind, ArtNode, IDENTITY, MAX_ART_EXTENT_PT, MAX_ITEMS_PER_PAGE, Stroke, image as core_image,
};
use carto_core::assets::Asset;
use carto_core::color::PaintRef;
use carto_core::command::{AddArt, ArtPatch, DEFAULT_STROKE_WIDTH_PT, SetArt};
use carto_data::placed_image::{PlacedImageInfo, extension, probe_placed_image};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::{ArtRecord, invalid, refused};
use crate::{Session, SessionError, ValidationProblem};

/// The largest file a placed image is read from: 512 MiB, more than the
/// 400 MB of an uncompressed 100-megapixel RGBA TIFF.
pub const MAX_IMAGE_FILE_BYTES: u64 = 512 << 20;

/// The resolution a file that declares none is placed at: 72 pixels per
/// inch, one pixel a point.
pub const DEFAULT_IMAGE_PPI: f64 = 72.0;

/// A new placed image: the file it is read from, and optionally where its
/// top-left corner goes, its size, crop, name, fill, stroke and position
/// among the page's items.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ImageSpec {
    /// An absolute path to a PNG, JPEG or TIFF file.
    pub path: String,
    /// The file's stem ("photo" for `photo.jpg`) when absent.
    #[serde(default)]
    pub name: Option<String>,
    /// `[x, y]` of the top-left corner from the trim box's top-left, y
    /// down, in points; the margin box's top-left when absent.
    #[serde(default)]
    pub at_pt: Option<[f64; 2]>,
    /// The box's width in points. With `height_pt` the crop is stretched
    /// to that box; alone, the height follows the crop's aspect.
    #[serde(default)]
    pub width_pt: Option<f64>,
    /// The box's height in points; see `width_pt`. When both are absent
    /// the crop is at the resolution the file declares (72 ppi when it
    /// declares none), shrunk to fit the page's margin box.
    #[serde(default)]
    pub height_pt: Option<f64>,
    /// `[x, y, w, h]` of the source pixels shown; the whole image when
    /// absent.
    #[serde(default)]
    pub crop_px: Option<[f64; 4]>,
    /// Drawn under transparent pixels; none when absent.
    #[serde(default)]
    pub fill: Option<PaintRef>,
    /// A border over the pixels; none when absent.
    #[serde(default)]
    pub stroke: Option<PaintRef>,
    /// The border's width; 1 pt when a stroke colour is given without it.
    #[serde(default)]
    pub stroke_width_pt: Option<f64>,
    /// Zero-based position among the page's items (bottom first); on top
    /// when absent.
    #[serde(default)]
    pub index: Option<usize>,
}

/// A new crop for a placed image.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ImagePatch {
    /// `[x, y, w, h]` of the source pixels shown, inside the image and at
    /// least one pixel a side.
    pub crop_px: [f64; 4],
    /// Keep the pixels' size and place on the page: the box takes the
    /// crop's size at the current scale and moves by what is cut from its
    /// top and left. `true` when absent; `false` keeps the box and
    /// stretches the crop to fill it.
    #[serde(default = "keep_scale_by_default")]
    pub keep_scale: bool,
}

fn keep_scale_by_default() -> bool {
    true
}

/// What `art.image.get` adds to an image's record.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ImageDetails {
    /// The package asset's plain name under `assets/`.
    pub asset: String,
    /// Whether the package holds that asset; a missing one draws the box
    /// alone, with a warning.
    pub asset_present: bool,
    /// The asset's sha256, 64 lowercase hex digits.
    pub sha256: String,
    /// `[width, height]` of the source in pixels.
    pub px: [u32; 2],
    /// `[x, y, w, h]` of the source pixels shown.
    pub crop_px: [f64; 4],
    /// `[width, height]` of the box on the page in points, through
    /// `page_transform`.
    pub size_pt: [f64; 2],
    /// `[x, y]` source pixels per inch on the page: the crop over the
    /// box's page size (300 for 945 pixels across 80 mm).
    pub effective_ppi: [f64; 2],
    /// `[a, b, c, d, e, f]` from the node's own space to the page: its
    /// transform composed with those of the groups it is in (#855), the
    /// node's own transform at the page's top level.
    pub page_transform: [f64; 6],
    /// The name of the ICC profile the source carries; recorded only, the
    /// pixels are drawn without colour management (M5-24).
    pub profile: Option<String>,
    /// The file name the image was placed from.
    pub source_name: String,
}

/// A placed image as `art.image.get` reports it: its record (with the page
/// bounds) and its [`ImageDetails`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ImageRecord {
    #[serde(flatten)]
    pub record: ArtRecord,
    pub image: ImageDetails,
}

fn problem(path: &str, code: &str, message: impl Into<String>) -> SessionError {
    SessionError::Validation(vec![ValidationProblem {
        path: path.into(),
        code: code.into(),
        message: message.into(),
    }])
}

/// The lowercase hex sha256 of `bytes`.
pub(super) fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// The asset name an image placed from `source_name` asks for: the file
/// name when it is a plain name whose extension is the format's, else its
/// stem with the format's usual extension (`photo.png` for a PNG named
/// `photo.jpg`, `image.jpg` for a JPEG without a usable name).
pub(super) fn asset_name(source_name: &str, format: &str) -> String {
    let plain = carto_core::assets::is_plain_name(source_name);
    if plain && Asset::kind(source_name) == format {
        return source_name.to_string();
    }
    let stem = source_name
        .rsplit_once('.')
        .map_or(source_name, |(stem, _)| stem);
    let stem = if plain && !stem.is_empty() {
        stem
    } else {
        "image"
    };
    format!("{stem}.{}", extension(format))
}

impl Session {
    /// Put the image at `spec.path` on a page as one undo step and return
    /// its record. The file's bytes become a package asset, or reuse one
    /// with identical bytes; that is not undone (see the module
    /// documentation). A file that is not a placeable PNG, JPEG or TIFF is
    /// refused at `/path` with nothing added.
    pub fn add_image(&mut self, page_id: &str, spec: ImageSpec) -> Result<ArtRecord, SessionError> {
        let path = Path::new(&spec.path);
        if !path.is_absolute() {
            return Err(invalid("/path", "an image's path must be absolute"));
        }
        let size = std::fs::metadata(path)
            .map_err(|e| problem("/path", "io", format!("reading {}: {e}", path.display())))?
            .len();
        if size > MAX_IMAGE_FILE_BYTES {
            return Err(invalid(
                "/path",
                format!(
                    "{} is {size} bytes; a placed image's file is at most {MAX_IMAGE_FILE_BYTES}",
                    path.display()
                ),
            ));
        }
        let bytes = std::fs::read(path)
            .map_err(|e| problem("/path", "io", format!("reading {}: {e}", path.display())))?;
        let source_name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("image")
            .to_string();
        self.add_image_bytes(page_id, &source_name, bytes, spec)
    }

    /// [`add_image`](Self::add_image) of `bytes` read from a file named
    /// `source_name`; `spec.path` is not read.
    pub fn add_image_bytes(
        &mut self,
        page_id: &str,
        source_name: &str,
        bytes: Vec<u8>,
        spec: ImageSpec,
    ) -> Result<ArtRecord, SessionError> {
        let info = probe_placed_image(&bytes)
            .map_err(|e| problem("/path", e.code(), format!("{source_name}: {e}")))?;
        // An identical asset is reused when its name is an image's (the
        // same bytes imported as a symbol under another name are not).
        let existing = self
            .assets
            .find_identical_where(&bytes, |name| {
                core_image::IMAGE_ASSET_KINDS.contains(&Asset::kind(name))
            })
            .map(str::to_string);
        let asset = existing
            .clone()
            .unwrap_or_else(|| self.assets.free_name(&asset_name(source_name, info.format)));
        let sha256 = sha256_hex(&bytes);
        let mut command =
            self.prepare_add_image(page_id, &spec, &info, source_name, asset, sha256)?;
        // Everything is checked: add the asset, then the node, which names
        // what the asset set actually returned.
        if existing.is_none() {
            let name = self.add_asset(&asset_name(source_name, info.format), bytes)?;
            if let ArtKind::Image { asset, .. } = &mut command.node.kind {
                *asset = name;
            }
        }
        let id = command.node.id;
        self.execute_art_command(Box::new(command))?;
        self.art_record(id)
    }

    /// [`add_image_bytes`](Self::add_image_bytes)'s checks and command.
    pub(super) fn prepare_add_image(
        &self,
        page_id: &str,
        spec: &ImageSpec,
        info: &PlacedImageInfo,
        source_name: &str,
        asset: String,
        sha256: String,
    ) -> Result<AddArt, SessionError> {
        let page = self.existing_page(page_id)?;
        let p = self
            .project
            .page(page)
            .ok_or_else(|| SessionError::PageNotFound(page_id.to_string()))?;
        // `AddArt` refuses a full page; refuse it here, before the asset
        // is added (and, in a package, written), so nothing is.
        if p.items.len() >= MAX_ITEMS_PER_PAGE {
            return Err(problem(
                "/page_id",
                "range",
                format!("page “{}” already has {MAX_ITEMS_PER_PAGE} items", p.name),
            ));
        }
        let (margin_at, margin_size) = {
            let [top, right, bottom, left] = p.margins_pt;
            let [pw, ph] = p.size_pt;
            let (w, h) = (pw - left - right, ph - top - bottom);
            if w > 0.0 && h > 0.0 {
                ([left, top], [w, h])
            } else {
                ([0.0, 0.0], [pw, ph])
            }
        };
        let px = [info.width, info.height];
        let crop_px = spec
            .crop_px
            .unwrap_or([0.0, 0.0, f64::from(px[0]), f64::from(px[1])]);
        let [_, _, cw, ch] = crop_px;
        let finite_positive = |v: f64| v.is_finite() && v > 0.0;
        if !(finite_positive(cw) && finite_positive(ch)) {
            return Err(invalid(
                "/crop_px",
                "an image's crop must be at least one pixel a side",
            ));
        }
        for (value, at) in [(spec.width_pt, "/width_pt"), (spec.height_pt, "/height_pt")] {
            if value.is_some_and(|v| !(v.is_finite() && v > 0.0 && v <= MAX_ART_EXTENT_PT)) {
                return Err(invalid(
                    at,
                    format!(
                        "an image's width and height are more than 0 and at most {MAX_ART_EXTENT_PT} pt"
                    ),
                ));
            }
        }
        let (w, h) = match (spec.width_pt, spec.height_pt) {
            (Some(w), Some(h)) => (w, h),
            (Some(w), None) => (w, w * ch / cw),
            (None, Some(h)) => (h * cw / ch, h),
            (None, None) => {
                let [ppi_x, ppi_y] = info
                    .ppi
                    .filter(|p| p.iter().all(|v| v.is_finite() && *v > 0.0))
                    .unwrap_or([DEFAULT_IMAGE_PPI; 2]);
                let (w, h) = (cw * 72.0 / ppi_x, ch * 72.0 / ppi_y);
                let shrink = (margin_size[0] / w).min(margin_size[1] / h).min(1.0);
                (w * shrink, h * shrink)
            }
        };
        let name = match spec.name.as_deref().map(str::trim) {
            Some(name) => name.to_string(),
            None => {
                let stem = source_name
                    .rsplit_once('.')
                    .map_or(source_name, |(stem, _)| stem)
                    .trim();
                if stem.is_empty() {
                    let images = self
                        .project
                        .pages
                        .iter()
                        .flat_map(|p| &p.items)
                        .filter(|n| matches!(n.kind, ArtKind::Image { .. }))
                        .count();
                    format!("Image {}", images + 1)
                } else {
                    stem.to_string()
                }
            }
        };
        if spec.stroke.is_none() && spec.stroke_width_pt.is_some() {
            return Err(invalid(
                "/stroke_width_pt",
                "a stroke width needs a stroke colour",
            ));
        }
        let mut node = ArtNode::new(
            name,
            ArtKind::Image {
                asset,
                sha256,
                px,
                crop_px,
                w,
                h,
                profile: info.profile.clone(),
                link: None,
                source_name: source_name.to_string(),
            },
        );
        let [x, y] = spec.at_pt.unwrap_or(margin_at);
        let mut transform = IDENTITY;
        (transform[4], transform[5]) = (x, y);
        node.transform = transform;
        node.appearance = Appearance::none()
            .with_fill(self.resolve_paint(spec.fill.as_ref(), carto_core::art::ArtField::Fill)?)
            .with_stroke(
                self.resolve_paint(spec.stroke.as_ref(), carto_core::art::ArtField::Stroke)?
                    .map(|paint| {
                        Stroke::new(
                            paint,
                            spec.stroke_width_pt.unwrap_or(DEFAULT_STROKE_WIDTH_PT),
                        )
                    }),
            );
        node.validate().map_err(|e| refused("/image", e))?;
        Ok(AddArt {
            page,
            node,
            index: spec.index,
        })
    }

    /// One placed image with its effective resolution on the page. A node
    /// of another kind is refused at `/art_id`.
    pub fn image_get(&self, art_id: &str) -> Result<ImageRecord, SessionError> {
        let record = self.art_get(art_id)?;
        let ArtKind::Image {
            asset,
            sha256,
            px,
            crop_px,
            w,
            h,
            profile,
            link,
            source_name,
        } = &record.node.kind
        else {
            return Err(problem(
                "/art_id",
                "type",
                format!(
                    "artwork “{}” is a {}, not an image",
                    record.node.name,
                    record.node.kind.noun()
                ),
            ));
        };
        // On the page: through the groups the node is in, as `bounds_pt`.
        let t = self
            .project
            .world_transform(record.node.id)
            .unwrap_or(record.node.transform);
        let image = ImageDetails {
            asset: asset.clone(),
            asset_present: link.is_none() && self.assets.contains(asset),
            sha256: sha256.clone(),
            px: *px,
            crop_px: *crop_px,
            size_pt: core_image::page_size(&t, *w, *h),
            effective_ppi: core_image::effective_ppi(&t, *crop_px, *w, *h),
            page_transform: t,
            profile: profile.clone(),
            source_name: source_name.clone(),
        };
        Ok(ImageRecord { record, image })
    }

    /// Crop a placed image as one undo step ([`ImagePatch`]); `false`, and
    /// no step, when nothing changes. Refused for a locked node, for a
    /// node that is not an image, and for a crop outside the pixels or one
    /// whose box would leave the size bounds, with nothing changed.
    pub fn set_image_crop(
        &mut self,
        art_id: &str,
        patch: ImagePatch,
    ) -> Result<bool, SessionError> {
        let record = self.image_get(art_id)?;
        let node = &record.record.node;
        let id = node.id;
        self.check_art_unlocked(id)?;
        let ArtKind::Image { crop_px, w, h, .. } = &node.kind else {
            unreachable!("image_get returned an image");
        };
        let next_crop = patch.crop_px;
        let mut art_patch = ArtPatch {
            crop_px: Some(next_crop),
            ..ArtPatch::default()
        };
        if patch.keep_scale {
            // Points per source pixel in the node's own space, kept; the
            // new box's origin is where the new crop's corner was drawn.
            let (sx, sy) = (w / crop_px[2], h / crop_px[3]);
            let [nx, ny, nw, nh] = next_crop;
            let (dx, dy) = ((nx - crop_px[0]) * sx, (ny - crop_px[1]) * sy);
            let [a, b, c, d, e, f] = node.transform;
            art_patch.size_pt = Some([nw * sx, nh * sy]);
            art_patch.transform = Some([a, b, c, d, e + a * dx + c * dy, f + b * dx + d * dy]);
        }
        let next = art_patch
            .apply_to(node, &self.project.swatches)
            .map_err(|e| refused("", e))?;
        if next == *node {
            return Ok(false);
        }
        self.execute_art_command(Box::new(SetArt::new(id, art_patch)))?;
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use carto_core::art::{PT_PER_MM, PageSize};
    use carto_data::placed_image::test_images::{
        encode, png_with_ppi, quadrants, sixteen_bit_tiff,
    };

    use crate::PageSpec;

    fn session() -> (Session, String) {
        let mut s = Session::new("Images");
        let page = s
            .add_page(PageSpec {
                name: None,
                size_pt: PageSize::A4.size_pt(false),
                margins_pt: None,
                bleed_pt: None,
                index: None,
            })
            .unwrap()
            .id
            .to_string();
        (s, page)
    }

    fn spec(path: &Path) -> ImageSpec {
        ImageSpec {
            path: path.to_string_lossy().into_owned(),
            name: None,
            at_pt: Some([20.0 * PT_PER_MM, 20.0 * PT_PER_MM]),
            width_pt: None,
            height_pt: None,
            crop_px: None,
            fill: None,
            stroke: None,
            stroke_width_pt: None,
            index: None,
        }
    }

    fn write(dir: &Path, name: &str, bytes: &[u8]) -> std::path::PathBuf {
        let path = dir.join(name);
        std::fs::write(&path, bytes).unwrap();
        path
    }

    fn refusal(result: Result<impl std::fmt::Debug, SessionError>) -> ValidationProblem {
        match result {
            Err(SessionError::Validation(mut p)) => p.remove(0),
            other => panic!("{other:?}"),
        }
    }

    fn content(s: &Session) -> serde_json::Value {
        crate::revision::content_json(&s.project_json().unwrap())
    }

    /// A 1890 × 1260 px JPEG at 80 mm wide is 600 ppi; cropped to its
    /// left half keeping the scale it is 40 mm wide, still 600 ppi; the
    /// same crop stretched to 80 mm is 300.
    #[test]
    fn a_jpeg_is_placed_cropped_and_undone_in_single_steps() {
        let dir = tempfile::tempdir().unwrap();
        let jpeg = quadrants("JPEG", 1890, 1260, &["QUALITY=90"]);
        let path = write(dir.path(), "photo.jpg", &jpeg);
        let (mut s, page) = session();
        let before = content(&s);
        let added = s
            .add_image(
                &page,
                ImageSpec {
                    width_pt: Some(80.0 * PT_PER_MM),
                    ..spec(&path)
                },
            )
            .unwrap();
        assert_eq!(s.undo_label(), Some("Add image “photo”"));
        let id = added.node.id.to_string();
        let r = s.image_get(&id).unwrap();
        assert_eq!(r.image.asset, "photo.jpg");
        assert!(r.image.asset_present);
        assert_eq!(r.image.sha256, sha256_hex(&jpeg));
        assert_eq!(r.image.px, [1890, 1260]);
        assert_eq!(r.image.crop_px, [0.0, 0.0, 1890.0, 1260.0]);
        let [w, h] = r.image.size_pt;
        assert!((w / PT_PER_MM - 80.0).abs() < 1e-9 && (h / PT_PER_MM - 53.333).abs() < 1e-3);
        assert!((r.image.effective_ppi[0] - 600.0).abs() < 0.1, "{r:?}");

        // Keep-scale crop of the right half: the box halves and moves
        // right by what was cut, so the right half stays where it was.
        let at = |s: &Session| s.art_get(&id).unwrap().node.transform;
        let x0 = at(&s)[4];
        assert!(
            s.set_image_crop(
                &id,
                ImagePatch {
                    crop_px: [945.0, 0.0, 945.0, 1260.0],
                    keep_scale: true,
                },
            )
            .unwrap()
        );
        let r = s.image_get(&id).unwrap();
        assert!((r.image.size_pt[0] / PT_PER_MM - 40.0).abs() < 1e-9);
        assert!((r.image.effective_ppi[0] - 600.0).abs() < 0.1);
        assert!((at(&s)[4] - (x0 + 40.0 * PT_PER_MM)).abs() < 1e-9);
        assert_eq!(s.undo_label(), Some("Edit “photo”"));
        // The same crop again changes nothing and records nothing.
        let revision = s.revision();
        assert!(
            !s.set_image_crop(
                &id,
                ImagePatch {
                    crop_px: [945.0, 0.0, 945.0, 1260.0],
                    keep_scale: true,
                },
            )
            .unwrap()
        );
        assert_eq!(s.revision(), revision);
        // Stretch: the 40 mm box shows 945 px → 600 ppi; 80 mm wide → 300.
        s.set_art(
            &id,
            ArtPatch {
                size_pt: Some([80.0 * PT_PER_MM, 80.0 * PT_PER_MM * 1260.0 / 945.0]),
                ..ArtPatch::default()
            },
        )
        .unwrap();
        let r = s.image_get(&id).unwrap();
        assert!((r.image.effective_ppi[0] - 300.0).abs() < 0.1, "{r:?}");
        // Each edit is one step back to nothing on the page.
        s.undo().unwrap();
        s.undo().unwrap();
        s.undo().unwrap();
        assert_eq!(content(&s), before);
        // The asset stays: it is not part of the history.
        assert_eq!(s.list_assets().len(), 1);
    }

    #[test]
    fn identical_bytes_share_one_asset_and_different_bytes_get_a_free_name() {
        let dir = tempfile::tempdir().unwrap();
        let a = quadrants("PNG", 8, 4, &[]);
        let b = quadrants("PNG", 8, 6, &[]);
        let first = write(dir.path(), "q.png", &a);
        let copy = write(dir.path(), "copy.png", &a);
        let other_dir = dir.path().join("other");
        std::fs::create_dir(&other_dir).unwrap();
        let other = write(&other_dir, "q.png", &b);
        let (mut s, page) = session();
        let r1 = s.add_image(&page, spec(&first)).unwrap();
        let r2 = s.add_image(&page, spec(&copy)).unwrap();
        let r3 = s.add_image(&page, spec(&other)).unwrap();
        let get = |r: &ArtRecord| s.image_get(&r.node.id.to_string()).unwrap().image;
        assert_eq!(get(&r1).asset, "q.png");
        assert_eq!(get(&r2).asset, "q.png", "identical bytes, one asset");
        assert_eq!(get(&r2).source_name, "copy.png");
        assert_eq!(get(&r1).sha256, get(&r2).sha256);
        assert_eq!(get(&r3).asset, "q-2.png");
        assert_ne!(get(&r3).sha256, get(&r1).sha256);
        let names: Vec<String> = s.list_assets().into_iter().map(|a| a.name).collect();
        assert_eq!(names, ["q-2.png", "q.png"]);
        // The same bytes kept under a name that is no image's (a symbol
        // imported as `tile`) are not reused: the image gets its own.
        let (mut s, page) = session();
        s.add_asset("tile", a.clone()).unwrap();
        let r = s.add_image(&page, spec(&first)).unwrap();
        let image = s.image_get(&r.node.id.to_string()).unwrap().image;
        assert_eq!(image.asset, "q.png");
        assert_eq!(s.list_assets().len(), 2);
        // A symbol-named copy that sorts first does not hide the
        // image-named one: `a-tile` comes before `photo.png`, and the
        // placement reuses `photo.png` rather than adding a third copy.
        let (mut s, page) = session();
        s.add_asset("a-tile", a.clone()).unwrap();
        s.add_asset("photo.png", a.clone()).unwrap();
        let r = s.add_image(&page, spec(&first)).unwrap();
        let image = s.image_get(&r.node.id.to_string()).unwrap().image;
        assert_eq!(image.asset, "photo.png");
        assert_eq!(s.list_assets().len(), 2);
    }

    /// An image in a group is measured on the page: scaling the group by
    /// two doubles the box's page size and halves its resolution, and
    /// `page_transform` is the group's composed with the image's.
    #[test]
    fn an_image_in_a_scaled_group_reports_its_size_and_resolution_on_the_page() {
        let dir = tempfile::tempdir().unwrap();
        let jpeg = quadrants("JPEG", 945, 630, &["QUALITY=90"]);
        let path = write(dir.path(), "photo.jpg", &jpeg);
        let (mut s, page) = session();
        let id = s
            .add_image(
                &page,
                ImageSpec {
                    width_pt: Some(80.0 * PT_PER_MM),
                    ..spec(&path)
                },
            )
            .unwrap()
            .node
            .id
            .to_string();
        let before = s.image_get(&id).unwrap().image;
        assert!((before.effective_ppi[0] - 300.0).abs() < 0.1, "{before:?}");
        let group = s
            .art_group(std::slice::from_ref(&id), None)
            .unwrap()
            .node
            .id
            .to_string();
        let scaled = [2.0, 0.0, 0.0, 2.0, 10.0, 20.0];
        s.set_art(
            &group,
            ArtPatch {
                transform: Some(scaled),
                ..ArtPatch::default()
            },
        )
        .unwrap();
        let r = s.image_get(&id).unwrap();
        assert_eq!(r.record.parent_id.map(|g| g.to_string()), Some(group));
        let [x, y] = r.image.effective_ppi;
        assert!((x - 150.0).abs() < 0.1 && (y - 150.0).abs() < 0.1, "{r:?}");
        assert!((r.image.size_pt[0] / PT_PER_MM - 160.0).abs() < 1e-9);
        let local = r.record.node.transform;
        assert_eq!(
            r.image.page_transform,
            carto_core::art::transform::compose(&scaled, &local)
        );
        // The page bounds agree with the page transform.
        let t = r.image.page_transform;
        assert!((r.record.bounds_pt[0] - t[4]).abs() < 1e-9);
        assert!((r.record.bounds_pt[1] - t[5]).abs() < 1e-9);
    }

    /// A full page is refused before the asset is added: nothing reaches
    /// the package's assets.
    #[test]
    fn a_full_page_is_refused_before_the_asset_is_added() {
        let dir = tempfile::tempdir().unwrap();
        let path = write(dir.path(), "q.png", &quadrants("PNG", 8, 4, &[]));
        let (mut s, page) = session();
        let items = &mut s.project.pages[0].items;
        items.extend((0..MAX_ITEMS_PER_PAGE).map(|_| {
            ArtNode::new(
                "r",
                ArtKind::Rect {
                    w: 1.0,
                    h: 1.0,
                    corner: 0.0,
                },
            )
        }));
        let p = refusal(s.add_image(&page, spec(&path)));
        assert_eq!((p.path.as_str(), p.code.as_str()), ("/page_id", "range"));
        assert!(s.list_assets().is_empty(), "no orphan asset");
    }

    /// A file that is not a placeable image is refused at `/path` with its
    /// code, and nothing is added: no node, no asset, no step.
    #[test]
    fn oversize_sixteen_bit_and_non_image_files_are_refused_with_a_code() {
        let dir = tempfile::tempdir().unwrap();
        let text = write(dir.path(), "notes.png", b"not an image at all");
        let sixteen = write(dir.path(), "deep.tif", &sixteen_bit_tiff());
        // 16385 × 1 grey: one pixel too wide. Deflate keeps the file small.
        let wide = write(
            dir.path(),
            "wide.tif",
            &encode("GTiff", 16_385, 1, 1, &["COMPRESS=DEFLATE"], &[], |_, _| {
                vec![0]
            }),
        );
        let (mut s, page) = session();
        let before = content(&s);
        let revision = s.revision();
        let p = refusal(s.add_image(&page, spec(&text)));
        assert_eq!((p.path.as_str(), p.code.as_str()), ("/path", "unsupported"));
        let p = refusal(s.add_image(&page, spec(&sixteen)));
        assert_eq!((p.path.as_str(), p.code.as_str()), ("/path", "unsupported"));
        assert!(p.message.contains("8-bit"), "{p:?}");
        let p = refusal(s.add_image(&page, spec(&wide)));
        assert_eq!((p.path.as_str(), p.code.as_str()), ("/path", "range"));
        let p = refusal(s.add_image(&page, spec(Path::new("relative.png"))));
        assert_eq!(p.path, "/path");
        let p = refusal(s.add_image(&page, spec(&dir.path().join("missing.png"))));
        assert_eq!((p.path.as_str(), p.code.as_str()), ("/path", "io"));
        assert_eq!(content(&s), before);
        assert_eq!(s.revision(), revision);
        assert!(s.list_assets().is_empty(), "nothing was added");
    }

    #[test]
    fn crops_outside_the_pixels_and_other_kinds_are_refused_without_a_change() {
        let dir = tempfile::tempdir().unwrap();
        let path = write(dir.path(), "q.png", &quadrants("PNG", 8, 4, &[]));
        let (mut s, page) = session();
        let id = s.add_image(&page, spec(&path)).unwrap().node.id.to_string();
        let rect = s
            .add_rect(
                &page,
                crate::RectSpec {
                    name: None,
                    at_pt: [0.0, 0.0],
                    size_pt: [10.0, 10.0],
                    corner_pt: None,
                    fill: None,
                    stroke: None,
                    stroke_width_pt: None,
                    index: None,
                },
            )
            .unwrap()
            .node
            .id
            .to_string();
        let before = content(&s);
        let crop = |c: [f64; 4]| ImagePatch {
            crop_px: c,
            keep_scale: true,
        };
        let p = refusal(s.set_image_crop(&id, crop([4.0, 0.0, 5.0, 4.0])));
        assert_eq!((p.path.as_str(), p.code.as_str()), ("/crop_px", "range"));
        let p = refusal(s.set_image_crop(&id, crop([0.0, 0.0, 0.0, 4.0])));
        assert_eq!(p.path, "/crop_px");
        let p = refusal(s.image_get(&rect));
        assert_eq!((p.path.as_str(), p.code.as_str()), ("/art_id", "type"));
        let p = refusal(s.set_image_crop(&rect, crop([0.0, 0.0, 1.0, 1.0])));
        assert_eq!(p.path, "/art_id");
        s.set_art_locked(&id, true).unwrap();
        let locked = content(&s);
        assert!(matches!(
            s.set_image_crop(&id, crop([0.0, 0.0, 4.0, 4.0])),
            Err(SessionError::Locked(_))
        ));
        assert_eq!(content(&s), locked);
        s.undo().unwrap();
        assert_eq!(content(&s), before);
    }

    /// The default size is the crop at the file's declared resolution,
    /// shrunk to fit the margin box; a file without one is placed at 72
    /// ppi.
    #[test]
    fn the_default_size_follows_the_declared_resolution_and_the_margin_box() {
        let dir = tempfile::tempdir().unwrap();
        let at300 = write(
            dir.path(),
            "a.png",
            &png_with_ppi(600, 300, 300.0, |_, _| [9, 9, 9]),
        );
        let huge = write(
            dir.path(),
            "b.png",
            &png_with_ppi(6000, 3000, 72.0, |_, _| [9, 9, 9]),
        );
        let (mut s, page) = session();
        let r = s.add_image(&page, spec(&at300)).unwrap();
        let r = s.image_get(&r.node.id.to_string()).unwrap();
        // 600 px at 300 ppi is two inches, 144 pt.
        assert!((r.image.size_pt[0] - 144.0).abs() < 0.1, "{r:?}");
        assert!((r.image.effective_ppi[0] - 300.0).abs() < 0.1);
        let r = s
            .add_image(
                &page,
                ImageSpec {
                    at_pt: None,
                    ..spec(&huge)
                },
            )
            .unwrap();
        let r = s.image_get(&r.node.id.to_string()).unwrap();
        let p = &s.page_list()[0];
        let [top, right, _, left] = p.margins_pt;
        let margin_w = p.size_pt[0] - left - right;
        assert!((r.image.size_pt[0] - margin_w).abs() < 1e-6, "{r:?}");
        assert_eq!(r.record.node.transform[4..], [left, top]);
        let ratio = r.image.size_pt[0] / r.image.size_pt[1];
        assert!((ratio - 2.0).abs() < 1e-9);
    }

    /// The page's PNG shows the cropped quadrant where the crop left it:
    /// the green top-right quadrant of a red, green, blue and white image,
    /// and nothing of the red one it cut away.
    #[test]
    fn a_page_export_draws_the_cropped_quadrant_in_place() {
        let dir = tempfile::tempdir().unwrap();
        let path = write(dir.path(), "q.png", &quadrants("PNG", 8, 4, &[]));
        let mut s = Session::new("Pixels");
        let page = s
            .add_page(PageSpec {
                name: None,
                size_pt: [100.0, 50.0],
                margins_pt: Some([0.0; 4]),
                bleed_pt: None,
                index: None,
            })
            .unwrap()
            .id
            .to_string();
        let id = s
            .add_image(
                &page,
                ImageSpec {
                    at_pt: Some([10.0, 10.0]),
                    width_pt: Some(40.0),
                    ..spec(&path)
                },
            )
            .unwrap()
            .node
            .id
            .to_string();
        s.set_image_crop(
            &id,
            ImagePatch {
                crop_px: [4.0, 0.0, 4.0, 2.0],
                keep_scale: true,
            },
        )
        .unwrap();
        // 20 × 10 pt at (30, 10): where the green quadrant was drawn.
        assert_eq!(s.art_get(&id).unwrap().bounds_pt, [30.0, 10.0, 50.0, 20.0]);
        let out = dir.path().join("page.png");
        let options = crate::PageExportOptions {
            dpi: 144.0,
            ..crate::PageExportOptions::default()
        };
        s.export_page(
            &page,
            &out,
            &options,
            crate::JobRequest::default(),
            &mut |_| true,
        )
        .unwrap();
        let decoder =
            png::Decoder::new(std::io::BufReader::new(std::fs::File::open(&out).unwrap()));
        let mut reader = decoder.read_info().unwrap();
        let mut buf = vec![0; reader.output_buffer_size().unwrap()];
        let info = reader.next_frame(&mut buf).unwrap();
        assert_eq!((info.width, info.height), (200, 100));
        let channels = info.color_type.samples();
        let at = |x: u32, y: u32| {
            let i = (y * info.width + x) as usize * channels;
            [buf[i], buf[i + 1], buf[i + 2]]
        };
        // Points × 2 at 144 dpi: the box's centre (40, 15) is green.
        assert_eq!(at(80, 30), [0, 255, 0]);
        // The red quadrant at (20, 15) was cut away: no red there.
        assert_ne!(at(40, 30), [255, 0, 0]);
        let shown: Vec<[u8; 3]> = (0..100)
            .flat_map(|y| (0..200).map(move |x| (x, y)))
            .map(|(x, y)| at(x, y))
            .collect();
        assert!(!shown.contains(&[255, 0, 0]), "no red pixel anywhere");
        assert!(!shown.contains(&[0, 0, 255]), "no blue pixel anywhere");
    }

    #[test]
    fn asset_names_keep_a_matching_extension_and_fix_a_wrong_one() {
        assert_eq!(asset_name("photo.jpg", "jpeg"), "photo.jpg");
        assert_eq!(asset_name("photo.JPEG", "jpeg"), "photo.JPEG");
        assert_eq!(asset_name("photo.jpg", "png"), "photo.png");
        assert_eq!(asset_name("scan.tif", "tiff"), "scan.tif");
        assert_eq!(asset_name("scan", "tiff"), "scan.tif");
        assert_eq!(asset_name(".hidden.png", "png"), "image.png");
    }

    /// Save and reopen: the asset is written under `assets/` and read back,
    /// the node still names it, and the page draws its pixels.
    #[test]
    fn a_placed_image_survives_saving_and_reopening_the_package() {
        let dir = tempfile::tempdir().unwrap();
        let path = write(dir.path(), "q.png", &quadrants("PNG", 8, 4, &[]));
        let (mut s, page) = session();
        let id = s.add_image(&page, spec(&path)).unwrap().node.id.to_string();
        let package = dir.path().join("map.bcarto");
        s.save_package(&package).unwrap();
        assert!(package.join("assets/q.png").is_file());
        let reopened = Session::open_package(&package).unwrap();
        let r = reopened.image_get(&id).unwrap();
        assert!(r.image.asset_present);
        assert_eq!(
            r.image,
            s.image_get(&id).unwrap().image,
            "the same record after reopening"
        );
    }
}
