//! Locate each raster fallback in physical page coordinates first. Only that
//! group's filtered composite is sampled. Its clip, mask, layer opacity and
//! blend still belong to the surrounding vector form.
use carto_core::{
    art::{
        IDENTITY,
        transform::{Affine, compose, invert},
    },
    display_list::{BlendMode, DisplayList, Group, ImageItem, Item},
};
use pdf_writer::Content;
use serde::Serialize;
use std::collections::{HashMap, HashSet};

use super::{PdfError, Res, Writer, drawn_spot_inks};
use crate::raster::{SampleDepth, render_export_tile};

pub use carto_core::print_preset::DEFAULT_EFFECT_DPI;
use carto_core::print_preset::MAX_PAGE_EXPORT_DPI;
type Bounds = [f64; 4];

#[derive(Debug, Clone, PartialEq, Serialize, schemars::JsonSchema)]
pub struct PdfEffectRegion {
    /// Stable within this display list, even for unnamed or repeated groups.
    pub path: String,
    pub group_id: Option<String>,
    pub name: Option<String>,
    /// Bounds of the sampled rectangle in top-left exported page points.
    pub bounds_pt: Bounds,
    pub dpi: f64,
    pub pixels: [u32; 2],
}

#[derive(Clone)]
pub(super) struct Placement {
    pub region: PdfEffectRegion,
    world: Affine,
    // Origin measured in physical output pixels.
    origin: [u32; 2],
}

fn mapped(b: Bounds, m: &Affine) -> Bounds {
    let [a, b1, c, d, e, f] = *m;
    let x = [a * b[0], a * b[2]];
    let xx = [c * b[1], c * b[3]];
    let y = [b1 * b[0], b1 * b[2]];
    let yy = [d * b[1], d * b[3]];
    [
        x[0].min(x[1]) + xx[0].min(xx[1]) + e,
        y[0].min(y[1]) + yy[0].min(yy[1]) + f,
        x[0].max(x[1]) + xx[0].max(xx[1]) + e,
        y[0].max(y[1]) + yy[0].max(yy[1]) + f,
    ]
}

fn intersection(a: Bounds, b: Bounds) -> Option<Bounds> {
    let r = [
        a[0].max(b[0]),
        a[1].max(b[1]),
        a[2].min(b[2]),
        a[3].min(b[3]),
    ];
    (r[2] > r[0] && r[3] > r[1]).then_some(r)
}

fn effect_branches(g: &Group, found: &mut HashSet<*const Group>) -> bool {
    let mut has = !g.effects.is_empty();
    for item in g.items.iter().chain(g.mask.iter().flat_map(|m| &m.items)) {
        if let Item::Group(child) = item {
            has |= effect_branches(child, found);
        }
    }
    if has {
        found.insert(g as *const Group);
    }
    has
}

fn visit(
    branches: &HashSet<*const Group>,
    g: &Group,
    parent: &Affine,
    clip: Bounds,
    path: &str,
    dpi: f64,
    emit: &mut impl FnMut(&Group, Placement),
) -> Result<(), PdfError> {
    let world = compose(parent, &g.transform.map(f64::from));
    let clip = if let Some(p) = &g.clip {
        let Some(b) = p
            .bounds()
            .and_then(|b| intersection(clip, mapped(b.map(f64::from), &world)))
        else {
            return Ok(());
        };
        b
    } else {
        clip
    };
    if g.opacity <= 0. || invert(&world).is_none() {
        return Ok(());
    }
    if !g.effects.is_empty() {
        if let Some(b) = crate::effects::svg_filter_region(g)
            .and_then(|b| intersection(mapped(b.map(f64::from), &world), clip))
        {
            if let Some(ink) = drawn_spot_inks(g).first() {
                return Err(PdfError::EffectSpot {
                    group: g.name.clone().unwrap_or_else(|| path.to_owned()),
                    ink: ink.spot_name().unwrap_or("unnamed spot").to_owned(),
                });
            }
            if !(dpi.is_finite() && dpi > 0. && dpi <= MAX_PAGE_EXPORT_DPI) {
                return Err(PdfError::Effect(
                    "Choose an effects resolution above 0 and at most 2400 dpi".into(),
                ));
            }
            let s = dpi / 72.;
            let px = [
                (b[0] * s).floor(),
                (b[1] * s).floor(),
                (b[2] * s).ceil(),
                (b[3] * s).ceil(),
            ];
            if px
                .iter()
                .any(|p| !p.is_finite() || *p < 0. || *p > u32::MAX as f64)
                || (px[2] - px[0]) * (px[3] - px[1]) > 256_000_000.
            {
                return Err(PdfError::Effect(format!(
                    "The fallback for {path} exceeds 256 million pixels at {dpi} dpi"
                )));
            }
            emit(
                g,
                Placement {
                    region: PdfEffectRegion {
                        path: path.to_owned(),
                        group_id: g.id.clone(),
                        name: g.name.clone(),
                        bounds_pt: px.map(|v| v / s),
                        dpi,
                        pixels: [(px[2] - px[0]) as u32, (px[3] - px[1]) as u32],
                    },
                    origin: [px[0] as u32, px[1] as u32],
                    world,
                },
            );
        }
    } else {
        for (i, item) in g.items.iter().enumerate() {
            if let Item::Group(child) = item
                && branches.contains(&(child as *const Group))
            {
                visit(
                    branches,
                    child,
                    &world,
                    clip,
                    &format!("{path}/{i}"),
                    dpi,
                    emit,
                )?;
            }
        }
    }
    if let Some(mask) = &g.mask {
        for (i, item) in mask.items.iter().enumerate() {
            if let Item::Group(child) = item
                && branches.contains(&(child as *const Group))
            {
                visit(
                    branches,
                    child,
                    &world,
                    clip,
                    &format!("{path}/mask/{i}"),
                    dpi,
                    emit,
                )?;
            }
        }
    }
    Ok(())
}

/// The same physical regions and spot check the writer uses, without rendering
/// any pixels or allocating a page-sized raster. Ordered by drawing sequence.
pub fn effect_regions(
    dl: &DisplayList,
    page: [f64; 2],
    dpi: f64,
) -> Result<Vec<PdfEffectRegion>, PdfError> {
    let mut regions = Vec::new();
    let mut branches = HashSet::new();
    effect_branches(&dl.root, &mut branches);
    visit(
        &branches,
        &dl.root,
        &IDENTITY,
        [0., 0., page[0], page[1]],
        "page",
        dpi,
        &mut |_, p| regions.push(p.region),
    )?;
    Ok(regions)
}

pub(super) fn placements(
    dl: &DisplayList,
    page: [f64; 2],
    dpi: f64,
) -> Result<HashMap<*const Group, Placement>, PdfError> {
    let mut entries = HashMap::new();
    let mut branches = HashSet::new();
    effect_branches(&dl.root, &mut branches);
    visit(
        &branches,
        &dl.root,
        &IDENTITY,
        [0., 0., page[0], page[1]],
        "page",
        dpi,
        &mut |g, p| {
            entries.insert(g as *const Group, p);
        },
    )?;
    Ok(entries)
}

impl Writer<'_> {
    pub(super) fn write_filtered_items(
        &mut self,
        g: &Group,
        content: &mut Content,
        res: &mut Res,
    ) -> Result<(), PdfError> {
        let Some(p) = self.effect_placements.get(&(g as *const Group)).cloned() else {
            return Ok(());
        };
        let Some(inverse) = invert(&p.world) else {
            return Ok(());
        };
        let mut source = g.clone();
        source.transform = p.world.map(|n| n as f32);
        source.clip = None;
        source.mask = None;
        source.opacity = 1.;
        source.blend = BlendMode::Normal;
        source.knockout = false;
        let scene = DisplayList {
            root: source,
            warnings: vec![],
        };
        let scale = p.region.dpi / 72.;
        let [w, h] = p.region.pixels;
        let ctl = carto_terrain::TerrainReadControl::new(128 << 20)
            .map_err(|e| PdfError::Effect(e.to_string()))?;
        content.save_state();
        content.transform(inverse.map(|n| n as f32));
        for y in (0..h).step_by(1024) {
            for x in (0..w).step_by(1024) {
                if !(self.keep_going)() {
                    return Err(PdfError::Cancelled);
                }
                let (tw, th) = (1024.min(w - x), 1024.min(h - y));
                let (tx, ty) = (p.origin[0] + x, p.origin[1] + y);
                let tile = render_export_tile(
                    &scene,
                    [tx, ty, tw, th],
                    [scale, scale],
                    None,
                    SampleDepth::Eight,
                    &ctl,
                )
                .map_err(|e| PdfError::Effect(e.to_string()))?;
                let dest = [tx, ty, tw, th].map(|v| (v as f64 / scale) as f32);
                self.write_image(
                    &ImageItem {
                        width: tw,
                        height: th,
                        rgba: tile.rgba.into(),
                        dest,
                    },
                    content,
                    res,
                );
            }
        }
        content.restore_state();
        Ok(())
    }
}
