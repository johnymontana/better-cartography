//! Validate the proof's exact placeholder topology and precharge the output
//! container, biggest concurrently encoded image and ordinary page artwork.
//! References are assigned by display-list order, never by allocation ID.
use super::*;
use carto_core::{
    display_list::{Effect, Paint, Path},
    terrain::TerrainQuality,
};
use std::collections::BTreeSet;

pub(super) fn prepare<'a>(
    pages: &[(&DisplayList, PdfPage, PdfPageLayers)],
    opts: &PdfOptions,
    profiles: &IccProfiles,
    source: PdfPlateSource<'a>,
) -> Result<Job<'a>, PdfError> {
    if pages.is_empty() {
        return Err(PdfError::NoPages);
    }
    let control = &source.control;
    let art =
        ExportSceneAdmission::with_retained_memory(control.clone(), ART_LIMIT).map_err(fail)?;
    let mut scan = Scan {
        source: source.films,
        art: &art,
        seen: BTreeSet::new(),
        films: vec![],
    };
    scan.charge(
        (4 << 20) + opts.title.as_ref().map_or(0, |v| v.len() as u64 * 8) + profiles.bytes() * 2,
    )?;
    let mut effects = false;
    for (dl, page, layers) in pages {
        if page.size_pt.iter().any(|n| !n.is_finite() || *n <= 0.) {
            return Err(PdfError::Page(page.size_pt));
        }
        if let Some(reason) = pdfx::box_problem(page) {
            return Err(fail(format!(
                "Invalid page boxes. {reason}. Check the bleed and trim."
            )));
        }
        scan.charge(
            8192 + layers
                .frames
                .iter()
                .map(|f| 4096 + f.name.len() as u64 * 8)
                .sum::<u64>(),
        )?;
        scan.group(&dl.root, 0, false)?;
        for region in effect_regions(dl, page.size_pt, opts.effect_dpi)? {
            effects = true;
            let [w, h] = region.pixels.map(u64::from);
            scan.charge(8 * w * h + 65536)?;
        }
    }
    if scan.films.is_empty()
        || scan.films.len() != source.films.len()
        || scan.seen.len() != source.films.len()
    {
        return Err(fail(
            "The page and terrain images disagree. Prepare a fresh proof of all visible frames.",
        ));
    }
    let mut total = 0;
    let mut largest = 0;
    for film in &scan.films {
        let bytes = film.allowance();
        total += bytes + 4096;
        largest = largest.max(bytes);
        if total + art.used() > PDF_LIMIT {
            return Err(limit());
        }
    }
    // The artwork ledger backs both the document's ordinary content and
    // temporary copies. Keep that allocation live until the PDF is flushed.
    // Existing local effects run before any plate is deflated. Budget for
    // their independent tile renderer (128 MiB) in the same peak, not twice.
    let capacity = (total + art.used()) as usize;
    let transient = (largest + (8 << 20)).max(if effects { 128 << 20 } else { 0 });
    let workspace = control.reserve_bytes(total + transient).map_err(|e| {
        fail(format!(
            "{e}. Reduce the frame or effect size and proof again."
        ))
    })?;
    Ok(Job {
        films: scan.films,
        capacity,
        source,
        _art: art,
        _workspace: workspace,
    })
}

struct Scan<'a> {
    source: &'a BTreeMap<u64, [u32; 2]>,
    art: &'a ExportSceneAdmission,
    seen: BTreeSet<u64>,
    films: Vec<Film>,
}

impl Scan<'_> {
    fn charge(&self, bytes: u64) -> Result<(), PdfError> {
        self.art.charge(bytes, "PDF artwork").map_err(fail)
    }

    fn path(&self, p: &Path) -> Result<(), PdfError> {
        self.charge(256 + p.commands.len() as u64 * 128)
    }

    fn paint(&self, p: &Paint) -> Result<(), PdfError> {
        if let Some(g) = &p.gradient {
            self.charge(4096 + g.stops.len() as u64 * 1024)?;
        }
        if let Some(tile) = &p.pattern {
            self.charge(65536 + tile.image.rgba.len() as u64 * 3)?;
        }
        Ok(())
    }

    fn group(&mut self, g: &Group, depth: usize, blocked: bool) -> Result<(), PdfError> {
        let name = g.name.as_deref().unwrap_or("page artwork");
        if depth > 128 || !g.transform.iter().all(|v| v.is_finite()) {
            return Err(fail(format!(
                "Simplify the group nesting or repair the transform on “{name}”."
            )));
        }
        if !g.effects.iter().all(valid_effect) {
            return Err(fail(format!(
                "Repair or remove the invalid effect on “{name}”."
            )));
        }
        self.charge(4096 + name.len() as u64 * 8 + g.effects.len() as u64 * 256)?;
        if let Some(path) = &g.clip {
            self.path(path)?;
        }
        let blocked = blocked
            || g.knockout
            || !g.effects.is_empty()
            || g.opacity <= 0.
            || g.clip.as_ref().is_some_and(Path::is_empty);
        if g.id
            .as_deref()
            .is_some_and(|id| id.starts_with("terrain-frame-"))
        {
            self.frame(g, name, blocked)?;
        }
        self.items(&g.items, depth, blocked)?;
        if let Some(mask) = &g.mask {
            self.items(&mask.items, depth, true)?;
        }
        Ok(())
    }

    fn items(&mut self, items: &[Item], depth: usize, blocked: bool) -> Result<(), PdfError> {
        self.charge(items.len() as u64 * 1024)?;
        for item in items {
            self.art.check().map_err(fail)?;
            match item {
                Item::Group(g) => self.group(g, depth + 1, blocked)?,
                Item::Path(p) => {
                    self.path(&p.path)?;
                    if let Some(fill) = &p.fill {
                        self.paint(fill)?;
                    }
                    if let Some(stroke) = &p.stroke {
                        self.paint(&stroke.paint)?;
                        if let Some(dash) = &stroke.dash {
                            self.charge(dash.len() as u64 * 32)?;
                        }
                    }
                }
                Item::Text(t) => {
                    if t.paint.gradient.is_some() || t.paint.pattern.is_some() {
                        return Err(fail(format!(
                            "Text “{}” needs a solid fill. Convert it to paths or change its fill.",
                            t.text.chars().take(40).collect::<String>()
                        )));
                    }
                    self.charge(4096 + t.text.len() as u64 * 1024)?;
                    self.paint(&t.paint)?;
                    if let Some(path) = &t.path {
                        self.path(path)?;
                    }
                }
                Item::Image(i) => {
                    let id = i.rgba.cache_identity();
                    if self.source.contains_key(&id) {
                        if !self.seen.insert(id) {
                            return Err(fail(
                                "Repeated terrain placeholder. Prepare the page again.",
                            ));
                        }
                    } else if i.rgba.terrain_quality() == Some(TerrainQuality::Preview) {
                        return Err(fail(
                            "A preview is not a final plate. Prepare all visible frames again.",
                        ));
                    } else {
                        self.charge(65536 + i.rgba.len() as u64 * 3)?;
                    }
                }
            }
        }
        Ok(())
    }

    fn frame(&mut self, g: &Group, name: &str, blocked: bool) -> Result<(), PdfError> {
        if blocked {
            return Err(fail(format!(
                "Terrain frame “{name}” needs a visible unfiltered placement. Remove enclosing effects, knockouts or empty clips and proof again."
            )));
        }
        let stale = || {
            fail(format!(
                "Terrain frame “{name}” has a missing or stale plate. Prepare the page again."
            ))
        };
        let mut clips = g.items.iter().filter_map(|item| match item {
            Item::Group(clip) if clip.clip.as_ref().is_some_and(|p| !p.is_empty()) => Some(clip),
            _ => None,
        });
        let clip = clips.next().ok_or_else(stale)?;
        if clips.next().is_some() || clip.knockout || !clip.effects.is_empty() || clip.opacity <= 0.
        {
            return Err(stale());
        }
        let Some(Item::Image(i)) = clip.items.first() else {
            return Err(stale());
        };
        let id = i.rgba.cache_identity();
        let size = *self.source.get(&id).ok_or_else(stale)?;
        if !size.iter().all(|n| (1..=32768).contains(n))
            || [i.width, i.height] != [1, 1]
            || i.rgba.as_ref() != [0; 4]
            || !i.dest.iter().all(|x| x.is_finite())
            || i.dest[2] <= 0.
            || i.dest[3] <= 0.
        {
            return Err(stale());
        }
        self.films.push(Film { id, size });
        Ok(())
    }
}

fn valid_effect(effect: &Effect) -> bool {
    let (sigma, offset, spread) = match *effect {
        Effect::Blur { sigma } => (sigma, [0.; 2], 0.),
        Effect::DropShadow { sigma, offset, .. } => (sigma, offset, 0.),
        Effect::EdgeLight {
            sigma,
            offset,
            spread,
            ..
        } => (sigma, offset, spread),
    };
    sigma.is_finite() && sigma >= 0. && spread.is_finite() && offset.iter().all(|v| v.is_finite())
}
