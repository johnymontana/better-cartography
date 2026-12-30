//! Bind review to ordered drawing instructions, paint and the resolved resource
//! identities. Shared tiles are hashed once per read, then referred to by digest
//! at each actual position. No page-sized serialization buffer is constructed.
use super::{PrintResource, SessionError};
use carto_core::display_list::*;
use carto_render::font_report::PrintFontPrograms;
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::collections::{BTreeSet, HashMap};

#[derive(Default)]
struct Resources {
    fonts: PrintFontPrograms,
    hashes: BTreeSet<PrintResource>,
    tiles: HashMap<(usize, usize, u32, u32), String>,
    scene: Sha256,
}
impl Resources {
    fn field(&mut self, value: impl Serialize) -> Result<(), SessionError> {
        serde_json::to_writer(&mut self.scene, &value)?;
        // Raw NUL cannot occur in JSON, including in an escaped string.
        self.scene.update([0]);
        Ok(())
    }
    fn pixels(&mut self, w: u32, h: u32, bytes: &[u8]) -> Result<(), SessionError> {
        let key = (bytes.as_ptr() as usize, bytes.len(), w, h);
        let digest = self
            .tiles
            .entry(key)
            .or_insert_with(|| format!("{:x}", Sha256::digest(bytes)))
            .clone();
        self.hashes.insert(PrintResource {
            role: "rendered_rgba8".into(),
            name: format!("{w}×{h}"),
            sha256: digest.clone(),
        });
        self.field(("pixels", w, h, digest))
    }
    fn paint(&mut self, p: &Paint) -> Result<(), SessionError> {
        let Paint {
            color,
            gradient,
            pattern,
            tagged,
            overprint,
        } = p;
        self.field((
            "paint",
            color,
            gradient,
            tagged,
            overprint,
            pattern.is_some(),
        ))?;
        if let Some(Pattern {
            image,
            scale,
            origin,
        }) = pattern
        {
            self.field((scale, origin))?;
            self.pixels(image.width, image.height, image.rgba.as_slice())?;
        }
        Ok(())
    }
    fn group(&mut self, g: &Group) -> Result<(), SessionError> {
        let Group {
            label_diagnostics: _,
            id,
            name,
            knockout,
            opacity,
            blend,
            clip,
            transform,
            effects,
            items,
            mask,
        } = g;
        self.field((
            "group",
            id,
            name,
            knockout,
            opacity,
            blend,
            clip,
            transform,
            effects,
            items.len(),
            mask.is_some(),
        ))?;
        self.items(items)?;
        if let Some(Mask {
            kind,
            invert,
            clip,
            items,
        }) = mask
        {
            self.field(("mask", kind, invert, clip, items.len()))?;
            self.items(items)?;
        }
        Ok(())
    }
    fn items(&mut self, items: &[Item]) -> Result<(), SessionError> {
        for item in items {
            match item {
                Item::Group(g) => self.group(g)?,
                Item::Path(PathItem {
                    path,
                    fill,
                    stroke,
                    feature,
                }) => {
                    self.field(("path", path, feature, fill.is_some(), stroke.is_some()))?;
                    if let Some(p) = fill {
                        self.paint(p)?;
                    }
                    if let Some(Stroke {
                        paint,
                        width,
                        cap,
                        join,
                        dash,
                    }) = stroke
                    {
                        self.field(("stroke", width, cap, join, dash))?;
                        self.paint(paint)?;
                    }
                }
                Item::Text(t) => {
                    let TextItem {
                        text,
                        origin,
                        size,
                        paint,
                        font,
                        tracking,
                        halo,
                        align,
                        path,
                        feature,
                        // Canvas picking metadata has no ink or print resource.
                        label_origin: _,
                    } = t;
                    self.field((
                        "text", text, origin, size, font, tracking, halo, align, path, feature,
                    ))?;
                    self.fonts.inspect(t).map_err(SessionError::Other)?;
                    self.paint(paint)?;
                }
                Item::Image(ImageItem {
                    width,
                    height,
                    rgba,
                    dest,
                }) => {
                    self.field(("image", dest))?;
                    self.pixels(*width, *height, rgba.as_ref())?;
                }
            }
        }
        Ok(())
    }
}
pub(super) fn compiled_resources<'a>(
    pages: impl Iterator<Item = (&'a DisplayList, serde_json::Value)>,
) -> Result<Vec<PrintResource>, SessionError> {
    let mut resources = Resources::default();
    for (index, (page, media)) in pages.enumerate() {
        resources.field(("carto_print_scene_v1", media, &page.warnings))?;
        resources.group(&page.root)?;
        let sha256 = format!("{:x}", std::mem::take(&mut resources.scene).finalize());
        resources.hashes.insert(PrintResource {
            role: "compiled_page_scene".into(),
            name: format!("Page {}", index + 1),
            sha256,
        });
    }
    let mut list: Vec<_> = resources.hashes.into_iter().collect();
    list.extend(
        resources
            .fonts
            .programs
            .into_iter()
            .map(|(name, sha256)| PrintResource {
                role: "font_sfnt_tables".into(),
                name,
                sha256,
            }),
    );
    Ok(list)
}
