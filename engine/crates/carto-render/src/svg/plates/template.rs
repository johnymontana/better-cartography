//! Prepare only display-list data. Replace an exact immutable image slot
//! with an empty named group. The existing SVG stream callback will place a
//! single image inside it, under the original clip and transforms.
use super::*;
use carto_core::{
    display_list::{ImageItem, Mask, Paint, Path, TextItem},
    terrain::TerrainQuality,
};
use std::collections::BTreeSet;

struct Page<'a> {
    films: &'a BTreeMap<u64, [u32; 2]>,
    seen: BTreeSet<u64>,
    slots: BTreeMap<String, Slot>,
    admission: &'a ExportSceneAdmission,
    outline: bool,
    artwork: usize,
}

pub(super) fn prepare(
    dl: &DisplayList,
    source: &SvgPlateSource<'_>,
    admission: &ExportSceneAdmission,
    outline: bool,
) -> Result<(DisplayList, BTreeMap<String, Slot>), RenderError> {
    let mut page = Page {
        films: source.films,
        seen: BTreeSet::new(),
        slots: BTreeMap::new(),
        admission,
        outline,
        artwork: 0,
    };
    let root = page.group(&dl.root, "Page", 0, false)?;
    if page.slots.is_empty() || page.slots.len() != source.films.len() {
        return Err(fail(
            "The page and terrain plates do not match. Prepare a fresh proof of the visible frames.",
        ));
    }
    Ok((
        DisplayList {
            root,
            warnings: Vec::new(),
        },
        page.slots,
    ))
}

fn issue(object: &str, reason: &str) -> RenderError {
    fail(format!("SVG artwork “{object}”. {reason}"))
}

fn valid_raster(w: u32, h: u32, bytes: usize) -> bool {
    w > 0
        && h > 0
        && (w as usize)
            .checked_mul(h as usize)
            .and_then(|n| n.checked_mul(4))
            == Some(bytes)
}

impl Page<'_> {
    fn path(&self, path: &Path) -> Result<(), RenderError> {
        self.admission
            .charge(path.commands.len() as u64 * 64, "SVG page geometry")
    }

    fn paint(&self, paint: &Paint, object: &str) -> Result<(), RenderError> {
        if paint.overprint || paint.tagged.is_some() {
            return Err(issue(
                object,
                "SVG cannot preserve overprint, CMYK or spot inks. Use an RGB copy with overprint off.",
            ));
        }
        if let Some(g) = &paint.gradient {
            self.admission
                .charge(g.stops.len() as u64 * 32, "SVG gradient")?;
        }
        if let Some(p) = &paint.pattern
            && (!valid_raster(p.image.width, p.image.height, p.image.rgba.len())
                || !p.scale.is_finite()
                || p.scale <= 0.)
        {
            return Err(issue(
                object,
                "The pattern image cannot be embedded. Repair the swatch or use a solid fill.",
            ));
        }
        Ok(())
    }

    fn text(&self, t: &TextItem, object: &str) -> Result<(), RenderError> {
        self.paint(&t.paint, object)?;
        if t.paint.gradient.is_some() || t.paint.pattern.is_some() {
            return Err(issue(
                object,
                "Use a solid text fill or convert the lettering to paths.",
            ));
        }
        let mut bytes = t.text.len() * 512 + t.font.family.as_ref().map_or(0, String::len);
        bytes += t
            .font
            .variations
            .iter()
            .map(|(k, _)| k.len() + 64)
            .sum::<usize>();
        bytes += t
            .font
            .features
            .iter()
            .map(|(k, _)| k.len() + 64)
            .sum::<usize>();
        self.admission.charge(bytes as u64, "SVG lettering")?;
        if let Some(path) = &t.path {
            self.path(path)?;
        }
        if self.outline {
            for run in crate::text::pdf_runs(t) {
                for (&glyph, range) in run.glyphs.iter().zip(&run.clusters) {
                    self.admission.check()?;
                    if !t
                        .text
                        .get(range.clone())
                        .unwrap_or_default()
                        .trim()
                        .is_empty()
                        && (glyph == 0 || run.font.get_path(glyph).is_none())
                    {
                        return Err(issue(
                            object,
                            "A glyph has no usable outline. Use editable text or choose a font with vector outlines.",
                        ));
                    }
                }
            }
        }
        Ok(())
    }

    fn image(&mut self, i: &ImageItem, object: &str) -> Result<(), RenderError> {
        if !valid_raster(i.width, i.height, i.rgba.len())
            || !i.dest.iter().all(|v| v.is_finite())
            || i.dest[2] <= 0.
            || i.dest[3] <= 0.
        {
            return Err(issue(
                object,
                "The image is incomplete. Restore it and prepare a new proof.",
            ));
        }
        let key = i.rgba.cache_identity();
        if let Some(film) = self.films.get(&key) {
            if !self.seen.insert(key)
                || !film.iter().all(|n| (1..=32768).contains(n))
                || [i.width, i.height] != [1, 1]
                || i.rgba.as_ref() != [0; 4]
            {
                return Err(issue(
                    object,
                    "The terrain plate is stale or duplicated. Prepare a new proof.",
                ));
            }
        } else if i.rgba.terrain_quality() == Some(TerrainQuality::Preview) {
            return Err(issue(
                object,
                "A preview cannot replace a terrain plate. Prepare the page again at output size.",
            ));
        }
        Ok(())
    }

    fn items(
        &mut self,
        items: &[Item],
        object: &str,
        depth: usize,
        blocked: bool,
    ) -> Result<Vec<Item>, RenderError> {
        // Includes the short-lived color/geometry copies, wrappers and
        // vector capacity. The normal SVG writer separately admits XML.
        self.admission
            .charge(items.len() as u64 * 2048, "SVG page items")?;
        let mut out = Vec::with_capacity(items.len());
        for item in items {
            self.admission.check()?;
            out.push(match item {
                Item::Group(g) => Item::Group(self.group(g, object, depth + 1, blocked)?),
                Item::Image(i) => {
                    self.image(i, object)?;
                    Item::Image(i.clone())
                }
                Item::Path(p) => {
                    self.path(&p.path)?;
                    if let Some(fill) = &p.fill {
                        self.paint(fill, object)?;
                    }
                    if let Some(stroke) = &p.stroke {
                        self.paint(&stroke.paint, object)?;
                        if let Some(dash) = &stroke.dash {
                            self.admission
                                .charge(dash.len() as u64 * 8, "SVG page dashes")?;
                        }
                    }
                    let mut p = p.clone();
                    p.feature = None;
                    Item::Path(p)
                }
                Item::Text(t) => {
                    self.text(t, object)?;
                    let mut t = t.clone();
                    t.feature = None;
                    t.label_origin = None;
                    Item::Text(t)
                }
            });
        }
        Ok(out)
    }

    fn group(
        &mut self,
        g: &Group,
        parent: &str,
        depth: usize,
        blocked: bool,
    ) -> Result<Group, RenderError> {
        let object = g.name.as_deref().unwrap_or(parent);
        if depth > 128 || !g.transform.iter().all(|v| v.is_finite()) {
            return Err(issue(
                object,
                "Simplify the group nesting or repair the transform.",
            ));
        }
        let terrain =
            g.id.as_deref()
                .is_some_and(|id| id.starts_with("terrain-frame-"));
        let blocked = blocked || g.knockout || !g.effects.is_empty();
        if terrain && blocked {
            return Err(issue(
                object,
                "Remove effects and knockouts from the frame and its enclosing groups, then proof again.",
            ));
        }
        self.admission
            .charge(4096 + g.effects.len() as u64 * 256, "SVG page group")?;
        if let Some(path) = &g.clip {
            self.path(path)?;
        }
        let mask = if let Some(mask) = &g.mask {
            Some(Mask {
                kind: mask.kind,
                clip: mask.clip,
                invert: mask.invert,
                items: self.items(&mask.items, object, depth, true)?,
            })
        } else {
            None
        };
        let mut group = Group {
            opacity: g.opacity,
            blend: g.blend,
            transform: g.transform,
            knockout: g.knockout,
            clip: g.clip.clone(),
            effects: g.effects.clone(),
            mask,
            items: self.items(&g.items, object, depth, blocked)?,
            ..Group::default()
        };
        // Document IDs, private layer names and feature keys are not an
        // authorization to publish those fields. Preserve painted text.
        if terrain {
            self.frame(&mut group, object)?;
        } else if g.id.is_some() || g.name.is_some() {
            self.artwork += 1;
            group.id = Some(format!("artwork-{}", self.artwork));
            group.name = Some(format!("Artwork {}", self.artwork));
        }
        Ok(group)
    }

    fn frame(&mut self, frame: &mut Group, object: &str) -> Result<(), RenderError> {
        let mismatch = || {
            issue(
                object,
                "The clipped frame no longer matches its terrain plate. Prepare the page again.",
            )
        };
        let ordinal = self.slots.len() + 1;
        let id = format!("terrain-frame-{ordinal}");
        frame.id = Some(id.clone());
        frame.name = Some(format!("Terrain Frame {ordinal}"));
        let mut clips = frame.items.iter_mut().filter_map(|item| match item {
            Item::Group(g) if g.clip.as_ref().is_some_and(|c| !c.is_empty()) => Some(g),
            _ => None,
        });
        let clip = clips.next().ok_or_else(mismatch)?;
        if clips.next().is_some() || clip.knockout || !clip.effects.is_empty() {
            return Err(mismatch());
        }
        let mut items = std::mem::take(&mut clip.items).into_iter();
        let Some(Item::Image(image)) = items.next() else {
            return Err(mismatch());
        };
        let key = image.rgba.cache_identity();
        let film = *self.films.get(&key).ok_or_else(mismatch)?;
        let relief = format!("{id}-relief");
        self.slots.insert(
            relief.clone(),
            Slot {
                ordinal,
                key,
                film,
                dest: image.dest,
            },
        );
        let named = |id, name: &str, items| {
            Item::Group(Group {
                id: Some(id),
                name: Some(name.into()),
                items,
                ..Group::default()
            })
        };
        clip.items.push(named(relief, "Terrain plate", Vec::new()));
        // P03/P04 already emit the clipped paths, then upright lettering.
        // Keep every path in its original paint order, including halos.
        let mut paths = Vec::new();
        let mut text = Vec::new();
        for item in items {
            match item {
                Item::Path(_) if text.is_empty() => paths.push(item),
                Item::Text(_) | Item::Group(_) => text.push(item),
                _ => return Err(mismatch()),
            }
        }
        if !paths.is_empty() {
            clip.items
                .push(named(format!("{id}-paths"), "Routes and leaders", paths));
        }
        if !text.is_empty() {
            clip.items
                .push(named(format!("{id}-type"), "Lettering", text));
        }
        Ok(())
    }
}
