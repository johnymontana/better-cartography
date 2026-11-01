//! CMYK and spot inks in PDF (#868): the colour spaces a tagged paint
//! ([`Paint::tagged`]) is printed in, and its overprint.
//!
//! - CMYK read in an ICC profile the caller supplies ([`IccProfiles`],
//!   keyed by the reference page compilation recorded in the tag,
//!   `asset:<name>.icc`) is `[/ICCBased <stream>]` with `/N 4` and
//!   `/Alternate /DeviceCMYK`, one stream and one colour space per profile
//!   for the whole document, set with `cs`/`scn`. CMYK without a profile is
//!   DeviceCMYK (`k`, `K`).
//! - A spot ink is `[/Separation /<ink> <alternate> <tint transform>]`,
//!   one per ink name for the whole document: the alternate is the ink's
//!   CMYK (in its ICC space when it has one, else DeviceCMYK) or sRGB
//!   (DeviceRGB) at 100 %, and the tint transform a Type 2 function from
//!   no ink (`C0` zeros in CMYK, ones in RGB, which is white) to the
//!   alternate (`C1`), with `N 1`: the alternate mixed toward white as the
//!   screen shows it. It is set with `cs`/`scn` at tint ÷ 100.
//! - An overprinting tagged paint gets an ExtGState with `/op` (fill) and
//!   `/OP` (stroke) and `/OPM 1`, so zero CMYK components leave the inks
//!   under it alone. Nonzero overprint mode is defined for DeviceCMYK (PDF
//!   1.7 §8.6.7), and Poppler applies it to nothing else, so overprinting
//!   CMYK is written as DeviceCMYK even when it reads a profile: it prints
//!   in the output profile, which for a press is the document's. An
//!   overprinting sRGB paint is knocked out, and [`overprint_warnings`]
//!   says so.
//! - A page that holds any tagged paint blends in DeviceCMYK: its page and
//!   form transparency groups have `/CS /DeviceCMYK`, so blending does not
//!   go through RGB and the plates come out as painted.
//!
//! A spot ink under a gradient or a pattern, or inside a group with a blend
//! mode other than normal, is refused ([`spot_refusal`]), never converted to
//! process colour.
//!
//! None of this allocates an object, or changes a byte, for a page without
//! tagged paint.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use carto_core::Assets;
use carto_core::color::ColorValue;
use carto_core::display_list::{BlendMode, DisplayList, Group, Item, Paint};
use carto_core::style::Color;
use pdf_writer::writers::ExponentialFunction;
use pdf_writer::{Content, Filter, Finish, Name, Ref};

use super::{GsKey, Res, Writer, drawn, set_rgb};

/// ICC profiles by the reference a tagged CMYK value names
/// (`asset:<name>.icc`): what [`write_pdf_document_with`](super::write_pdf_document_with)
/// embeds for CMYK read in them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct IccProfiles(BTreeMap<String, Arc<[u8]>>);

impl IccProfiles {
    pub fn insert(&mut self, reference: impl Into<String>, bytes: Arc<[u8]>) {
        self.0.insert(reference.into(), bytes);
    }

    pub fn get(&self, reference: &str) -> Option<&Arc<[u8]>> {
        self.0.get(reference)
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The profiles the tagged CMYK in `lists` was read in, from the
    /// package's `assets`: page compilation only records a profile that
    /// resolved there as a CMYK ICC (`crate::color_profile::ColorManager`).
    pub fn of_lists<'a>(
        lists: impl IntoIterator<Item = &'a DisplayList>,
        assets: &Assets,
    ) -> IccProfiles {
        let mut refs = BTreeSet::new();
        for dl in lists {
            each_paint(&dl.root, &mut |paint| {
                if let Some(p) = paint.tagged.as_deref().and_then(cmyk_profile) {
                    refs.insert(p.to_string());
                }
            });
        }
        let mut out = IccProfiles::default();
        for r in refs {
            let asset = r.strip_prefix("asset:").and_then(|name| assets.get(name));
            if let Some(asset) = asset {
                out.insert(r, asset.bytes.clone());
            }
        }
        out
    }
}

/// The profile the CMYK part of `value` was read in, if any.
fn cmyk_profile(value: &ColorValue) -> Option<&str> {
    match value {
        ColorValue::Cmyk { profile, .. } => profile.as_deref(),
        ColorValue::Spot { alternate, .. } => cmyk_profile(alternate),
        ColorValue::Rgb { .. } => None,
    }
}

/// Every paint under `g`: fills, strokes and text.
fn each_paint(g: &Group, f: &mut impl FnMut(&Paint)) {
    for item in &g.items {
        match item {
            Item::Group(child) => each_paint(child, f),
            Item::Path(p) => {
                if let Some(fill) = &p.fill {
                    f(fill);
                }
                if let Some(stroke) = &p.stroke {
                    f(&stroke.paint);
                }
            }
            Item::Text(t) => f(&t.paint),
            Item::Image(_) => {}
        }
    }
}

/// Whether anything under `g` is painted in CMYK or a spot ink.
pub fn has_tagged(g: &Group) -> bool {
    let mut any = false;
    each_paint(g, &mut |p| any |= p.tagged.is_some());
    any
}

/// Why a spot ink cannot be written as a Separation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpotReason {
    Gradient,
    Pattern,
    /// Inside a group with this blend mode.
    Blend(BlendMode),
}

/// A spot ink [`write_pdf_document`](super::write_pdf_document) refuses to
/// write, and the artwork that paints it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpotRefusal {
    /// The artwork's name: the innermost named group around the paint.
    pub artwork: Option<String>,
    pub ink: String,
    pub reason: SpotReason,
}

impl SpotRefusal {
    /// What a person reads; the reason is permanent, no slice changes it.
    pub fn message(&self) -> String {
        let who = match &self.artwork {
            Some(name) => format!("artwork “{name}”"),
            None => "the page".to_string(),
        };
        let ink = &self.ink;
        match self.reason {
            SpotReason::Gradient => format!(
                "{who} paints the spot ink “{ink}” with a gradient: a gradient is mixed in \
                 process colour, so the ink would not print on its own plate; Better \
                 Cartography never converts a spot ink to process silently. Paint it with a \
                 solid spot colour or a process colour"
            ),
            SpotReason::Pattern => format!(
                "{who} paints the spot ink “{ink}” with a pattern: a pattern's pixels are \
                 process colour, so the ink would not print on its own plate; Better \
                 Cartography never converts a spot ink to process silently. Paint it with a \
                 solid spot colour or a process colour"
            ),
            SpotReason::Blend(mode) => format!(
                "{who} paints the spot ink “{ink}” inside the {mode} blend mode: how a spot \
                 plate blends with the inks under it differs from one RIP to another, so \
                 Better Cartography does not write spot inks under a blend mode other than \
                 normal. Use the normal blend mode, or a process colour"
            ),
        }
    }
}

/// The first spot ink in `dl`, depth first, that cannot be a Separation: a
/// spot paint with a gradient or a pattern, or one inside a group whose
/// blend mode is not normal.
pub fn spot_refusal(dl: &DisplayList) -> Option<SpotRefusal> {
    dl.root
        .items
        .iter()
        .find_map(|item| item_refusal(item, None, None))
}

fn item_refusal(item: &Item, name: Option<&str>, blend: Option<BlendMode>) -> Option<SpotRefusal> {
    let paint = |p: &Paint| {
        let ink = p.tagged.as_deref()?.spot_name()?.to_string();
        let reason = if p.pattern.is_some() {
            SpotReason::Pattern
        } else if p.gradient.is_some() {
            SpotReason::Gradient
        } else {
            SpotReason::Blend(blend?)
        };
        Some(SpotRefusal {
            artwork: name.map(str::to_string),
            ink,
            reason,
        })
    };
    match item {
        Item::Group(g) => {
            let name = g.name.as_deref().or(name);
            let blend = blend.or((!g.blend.is_normal()).then_some(g.blend));
            g.items
                .iter()
                .find_map(|item| item_refusal(item, name, blend))
        }
        Item::Path(p) => (p.fill.iter())
            .chain(drawn(p).map(|s| &s.paint))
            .find_map(paint),
        Item::Text(t) => paint(&t.paint),
        Item::Image(_) => None,
    }
}

/// One warning per artwork that overprints an sRGB colour: overprint is a
/// matter of inks, so the PDF knocks such a paint out.
pub fn overprint_warnings(dl: &DisplayList) -> Vec<String> {
    let mut names = Vec::new();
    for item in &dl.root.items {
        srgb_overprints(item, None, &mut names);
    }
    names
        .into_iter()
        .map(|name| match name {
            Some(name) => format!(
                "artwork “{name}” overprints an sRGB colour: only CMYK and spot inks \
                 overprint, so the PDF knocks it out"
            ),
            None => "the page overprints an sRGB colour: only CMYK and spot inks overprint, \
                     so the PDF knocks it out"
                .to_string(),
        })
        .collect()
}

fn srgb_overprints(item: &Item, name: Option<&str>, out: &mut Vec<Option<String>>) {
    let mut note = |p: &Paint| {
        let name = name.map(str::to_string);
        if p.overprint && p.tagged.is_none() && !out.contains(&name) {
            out.push(name);
        }
    };
    match item {
        Item::Group(g) => {
            let name = g.name.as_deref().or(name);
            for item in &g.items {
                srgb_overprints(item, name, out);
            }
        }
        Item::Path(p) => {
            for paint in p.fill.iter().chain(drawn(p).map(|s| &s.paint)) {
                note(paint);
            }
        }
        Item::Text(t) => note(&t.paint),
        Item::Image(_) => {}
    }
}

/// The colour spaces written so far, shared by every page.
#[derive(Default)]
pub(super) struct Spaces {
    pub(super) profiles: IccProfiles,
    /// The `[/ICCBased …]` colour space of each profile reference.
    icc: BTreeMap<String, Ref>,
    /// The Separation colour space of each ink name.
    separations: BTreeMap<String, Ref>,
    /// Whether the page being written holds tagged paint, so its
    /// transparency groups blend in DeviceCMYK.
    pub(super) cmyk_groups: bool,
}

impl Spaces {
    pub(super) fn new(profiles: IccProfiles) -> Self {
        Spaces {
            profiles,
            ..Spaces::default()
        }
    }
}

/// Whether `p` overprints in PDF: an overprinting tagged paint.
fn prints_over(p: &Paint) -> bool {
    p.overprint && p.tagged.is_some()
}

impl Writer {
    /// Set the fill (`fill`) or stroke colour of `p`: its tagged value's
    /// colour space and components, or its sRGB.
    pub(super) fn set_color(
        &mut self,
        p: &Paint,
        fill: bool,
        content: &mut Content,
        res: &mut Res,
    ) {
        match p.tagged.as_deref() {
            None | Some(ColorValue::Rgb { .. }) => set_rgb(content, p.color, fill),
            Some(ColorValue::Cmyk {
                c,
                m,
                y,
                k,
                profile,
            }) => {
                let inks = [c, m, y, k].map(|v| (*v / 100.0).clamp(0.0, 1.0) as f32);
                // Nonzero overprint mode applies to DeviceCMYK (PDF 1.7
                // §8.6.7; Poppler ignores it for ICCBased): overprinting
                // CMYK is DeviceCMYK, read in the output profile.
                let space = if prints_over(p) {
                    None
                } else {
                    self.icc_space(profile.as_deref())
                };
                match space {
                    Some(space) => set_in(content, res, space, fill, &inks),
                    None if fill => {
                        content.set_fill_cmyk(inks[0], inks[1], inks[2], inks[3]);
                    }
                    None => {
                        content.set_stroke_cmyk(inks[0], inks[1], inks[2], inks[3]);
                    }
                }
            }
            Some(ColorValue::Spot {
                name,
                tint,
                alternate,
            }) => {
                let space = self.separation(name, alternate);
                let tint = (*tint / 100.0).clamp(0.0, 1.0) as f32;
                set_in(content, res, space, fill, &[tint]);
            }
        }
    }

    /// The ExtGState that overprints `fill` (`/op`) and `stroke` (`/OP`)
    /// with `/OPM 1`, when either is an overprinting tagged paint. Both
    /// flags are written, because an `/OP` alone sets the fill's too.
    pub(super) fn overprint(
        &mut self,
        fill: Option<&Paint>,
        stroke: Option<&Paint>,
        content: &mut Content,
        res: &mut Res,
    ) {
        let flags = (
            fill.is_some_and(prints_over),
            stroke.is_some_and(prints_over),
        );
        if flags == (false, false) {
            return;
        }
        let gs = self.gstate(GsKey {
            fill_alpha: None,
            stroke_alpha: None,
            blend: None,
            overprint: Some(flags),
        });
        let name = res.gstate(gs);
        content.set_parameters(Name(name.as_bytes()));
    }

    /// The `[/ICCBased …]` colour space of `profile`, written the first time
    /// it is used; `None` without a profile or without its bytes, which is
    /// DeviceCMYK.
    fn icc_space(&mut self, profile: Option<&str>) -> Option<Ref> {
        let profile = profile?;
        if let Some(r) = self.colors.icc.get(profile) {
            return Some(*r);
        }
        let bytes = self.colors.profiles.get(profile)?.clone();
        let (stream, space) = (self.alloc(), self.alloc());
        let data = self.encode(&bytes);
        let mut icc = self.pdf.icc_profile(stream, &data);
        icc.n(4);
        icc.alternate().device_cmyk();
        if self.compress {
            icc.filter(Filter::FlateDecode);
        }
        icc.finish();
        self.pdf.color_space(space).icc_based(stream);
        self.colors.icc.insert(profile.to_string(), space);
        Some(space)
    }

    /// The Separation colour space of ink `name` shown as `alternate` at
    /// 100 %, written the first time the ink is used.
    fn separation(&mut self, name: &str, alternate: &ColorValue) -> Ref {
        if let Some(r) = self.colors.separations.get(name) {
            return *r;
        }
        // The alternate's colour space first: an ICC space is its own
        // object.
        let (icc, c1): (Option<Ref>, Vec<f32>) = match alternate {
            ColorValue::Cmyk {
                c,
                m,
                y,
                k,
                profile,
            } => (
                self.icc_space(profile.as_deref()),
                [c, m, y, k]
                    .map(|v| (*v / 100.0).clamp(0.0, 1.0) as f32)
                    .to_vec(),
            ),
            other => {
                let rgb = Color::from(other);
                (
                    None,
                    [rgb.r, rgb.g, rgb.b].map(|v| f32::from(v) / 255.0).to_vec(),
                )
            }
        };
        let cmyk = matches!(alternate, ColorValue::Cmyk { .. });
        let r = self.alloc();
        let mut sep = self.pdf.color_space(r).separation(Name(name.as_bytes()));
        match (icc, cmyk) {
            (Some(icc), _) => {
                sep.alternate_color_space_ref(icc);
            }
            (None, true) => sep.alternate_color_space().device_cmyk(),
            (None, false) => sep.alternate_color_space().device_rgb(),
        }
        let c0 = if cmyk { 0.0 } else { 1.0 };
        tint(&mut sep.tint_exponential(), c0, &c1);
        self.colors.separations.insert(name.to_string(), r);
        r
    }
}

/// Select `space` (a resource of the stream) and set `components` in it.
fn set_in(content: &mut Content, res: &mut Res, space: Ref, fill: bool, components: &[f32]) {
    let name = res.color_space(space);
    if fill {
        content.set_fill_color_space(Name(name.as_bytes()));
        content.set_fill_color(components.iter().copied());
    } else {
        content.set_stroke_color_space(Name(name.as_bytes()));
        content.set_stroke_color(components.iter().copied());
    }
}

/// A tint transform from `c0` in every component (no ink) to `c1` (the
/// ink at 100 %), linear in the tint.
fn tint(f: &mut ExponentialFunction<'_>, c0: f32, c1: &[f32]) {
    f.domain([0.0, 1.0]);
    f.range(c1.iter().flat_map(|_| [0.0, 1.0]));
    f.c0(c1.iter().map(|_| c0));
    f.c1(c1.iter().copied());
    f.n(1.0);
}

#[cfg(test)]
#[path = "color_tests.rs"]
mod tests;
