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
//!   one per ink name and alternate for the whole document (an ink painted
//!   with two alternates is warned about, [`spot_alternate_warnings`]): the
//!   alternate is the ink's CMYK (in its ICC space when it has one, else
//!   DeviceCMYK) or sRGB (DeviceRGB) at 100 %, and the tint transform a
//!   Type 2 function from no ink (`C0` zeros in CMYK, ones in RGB, which is
//!   white) to the alternate (`C1`), with `N 1`: the alternate mixed toward
//!   white as the screen shows it. It is set with `cs`/`scn` at tint ÷ 100.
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
//!   go through RGB and the plates come out as painted. A form there whose
//!   groups all blend normally is non-isolated, so an overprint inside a
//!   clip or under opacity keeps the inks under the form; one with another
//!   blend mode is isolated, and [`overprint_warnings`] says it knocks out.
//!
//! A spot ink under a gradient or a pattern, inside a group with a blend
//! mode other than normal, or named as a colorant PDF reserves (All, None,
//! Cyan, Magenta, Yellow, Black), is refused ([`spot_refusal`]), never
//! converted to process colour.
//!
//! None of this allocates an object, or changes a byte, for a page without
//! tagged paint.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use carto_core::Assets;
use carto_core::color::ColorValue;
use carto_core::display_list::{BlendMode, DisplayList, Group, Item, Paint, Path};
use carto_core::style::Color;
use pdf_writer::writers::ExponentialFunction;
use pdf_writer::{Content, Filter, Finish, Name, Ref};

use super::{GsKey, Res, Writer, drawn};

/// ICC profiles by the reference a tagged CMYK value names
/// (`asset:<name>.icc`): what [`write_pdf_document_with`](super::write_pdf_document_with)
/// embeds for CMYK read in them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct IccProfiles(BTreeMap<String, Arc<[u8]>>);

impl IccProfiles {
    pub(super) fn bytes(&self) -> u64 {
        self.0.values().map(|p| p.len() as u64).sum()
    }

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
    /// Named as a colorant PDF reserves ([`RESERVED_INKS`]): a Separation
    /// named All prints on every plate, None on none, and a process ink's
    /// name on that process plate.
    ReservedName,
}

/// Colorant names a PDF Separation cannot be given for a spot ink (PDF 1.7
/// §8.6.6.4), compared without regard to ASCII case.
pub const RESERVED_INKS: [&str; 6] = ["All", "None", "Cyan", "Magenta", "Yellow", "Black"];

/// Whether `ink` is one of the [`RESERVED_INKS`].
fn reserved_ink(ink: &str) -> bool {
    RESERVED_INKS.iter().any(|r| r.eq_ignore_ascii_case(ink))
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
        let who = who(self.artwork.as_deref());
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
            SpotReason::ReservedName => format!(
                "{who} paints the spot ink “{ink}”: PDF reserves that colorant name (All \
                 prints on every plate, None on no plate, and Cyan, Magenta, Yellow and \
                 Black on the process plates), so the ink would not print on its own plate; \
                 Better Cartography never converts a spot ink to process silently. Rename \
                 the ink"
            ),
        }
    }
}

/// “artwork “<name>””, or “the page” for paint outside named artwork.
fn who(artwork: Option<&str>) -> String {
    match artwork {
        Some(name) => format!("artwork “{name}”"),
        None => "the page".to_string(),
    }
}

/// The first blend mode other than normal of `g` or a group under it: a
/// form XObject holding one is an isolated transparency group.
pub(super) fn first_blend(g: &Group) -> Option<BlendMode> {
    if !g.blend.is_normal() {
        return Some(g.blend);
    }
    g.items.iter().find_map(|item| match item {
        Item::Group(child) => first_blend(child),
        _ => None,
    })
}

/// What is around a drawn paint.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct Around<'a> {
    /// The innermost named group: the artwork.
    pub(super) artwork: Option<&'a str>,
    /// The outermost blend mode other than normal.
    blend: Option<BlendMode>,
    /// A blend mode other than normal in a form XObject around the paint,
    /// which makes that form an isolated group: what is under the form is
    /// knocked out, overprint or not.
    isolated: Option<BlendMode>,
}

/// Every paint drawn in `g` (fills, drawn strokes and text) with what is
/// around it, as the writer draws them: nothing in an empty clip.
pub(super) fn each_drawn_paint<'a>(
    g: &'a Group,
    around: Around<'a>,
    f: &mut impl FnMut(Around<'a>, &'a Paint),
) {
    if g.clip.as_ref().is_some_and(Path::is_empty) {
        return;
    }
    let around = Around {
        artwork: g.name.as_deref().or(around.artwork),
        blend: around.blend.or((!g.blend.is_normal()).then_some(g.blend)),
        isolated: around
            .isolated
            .or_else(|| super::is_form(g).then(|| first_blend(g)).flatten()),
    };
    for item in &g.items {
        match item {
            Item::Group(child) => each_drawn_paint(child, around, f),
            Item::Path(p) => {
                for paint in p.fill.iter().chain(drawn(p).map(|s| &s.paint)) {
                    f(around, paint);
                }
            }
            Item::Text(t) => f(around, &t.paint),
            Item::Image(_) => {}
        }
    }
}

/// All distinct spot-ink values drawn in a compiled artwork group. Preflight
/// uses the same traversal as the PDF/X writer, including drawn strokes,
/// text runs and the contents of generated furniture groups.
pub(crate) fn drawn_spot_inks(group: &Group) -> Vec<ColorValue> {
    let mut inks = Vec::new();
    each_drawn_paint(group, Around::default(), &mut |_, paint| {
        if let Some(ink @ ColorValue::Spot { .. }) = paint.tagged.as_deref()
            && !inks.contains(ink)
        {
            inks.push(ink.clone());
        }
    });
    inks
}

/// The first spot ink in `dl`, depth first, that cannot be a Separation: a
/// spot ink named as a reserved PDF colorant ([`RESERVED_INKS`]), a spot
/// paint with a gradient or a pattern, or one inside a group whose blend
/// mode is not normal.
pub fn spot_refusal(dl: &DisplayList) -> Option<SpotRefusal> {
    let mut found = None;
    each_drawn_paint(&dl.root, Around::default(), &mut |around, p| {
        if found.is_none() {
            found = paint_refusal(around, p);
        }
    });
    found
}

fn paint_refusal(around: Around<'_>, p: &Paint) -> Option<SpotRefusal> {
    let ink = p.tagged.as_deref()?.spot_name()?;
    let reason = if reserved_ink(ink) {
        SpotReason::ReservedName
    } else if p.pattern.is_some() {
        SpotReason::Pattern
    } else if p.gradient.is_some() {
        SpotReason::Gradient
    } else {
        SpotReason::Blend(around.blend?)
    };
    Some(SpotRefusal {
        artwork: around.artwork.map(str::to_string),
        ink: ink.to_string(),
        reason,
    })
}

/// One warning per artwork whose overprint the PDF knocks out: an
/// overprinting sRGB colour (overprint is a matter of inks), and an
/// overprinting CMYK or spot ink in a group that a blend mode other than
/// normal makes an isolated transparency group, which knocks out the inks
/// under it.
pub fn overprint_warnings(dl: &DisplayList) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    each_drawn_paint(&dl.root, Around::default(), &mut |around, p| {
        if !p.overprint {
            return;
        }
        let who = who(around.artwork);
        let warning = match (p.tagged.is_some(), around.isolated) {
            (false, _) => format!(
                "{who} overprints an sRGB colour: only CMYK and spot inks overprint, so the \
                 PDF knocks it out"
            ),
            (true, Some(mode)) => format!(
                "{who} overprints inside a group drawn with the {mode} blend mode: such a \
                 group is composited on its own, so the PDF knocks out the inks under it. Use \
                 the normal blend mode to overprint"
            ),
            (true, None) => return,
        };
        if !out.contains(&warning) {
            out.push(warning);
        }
    });
    out
}

/// One warning per spot ink that `lists` paint with more than one
/// alternate: each is written as its own Separation and shown as its own
/// alternate, but a press prints them all on the ink's one plate.
pub fn spot_alternate_warnings<'a>(
    lists: impl IntoIterator<Item = &'a DisplayList>,
) -> Vec<String> {
    let mut first: Vec<(&str, &ColorValue, Option<&str>)> = Vec::new();
    let mut out: Vec<String> = Vec::new();
    for dl in lists {
        each_drawn_paint(&dl.root, Around::default(), &mut |around, p| {
            let Some(ColorValue::Spot {
                name, alternate, ..
            }) = p.tagged.as_deref()
            else {
                return;
            };
            let Some((_, shown, by)) = first.iter().find(|(n, ..)| *n == name.as_str()) else {
                first.push((name, alternate, around.artwork));
                return;
            };
            if **shown == **alternate {
                return;
            }
            let warning = format!(
                "the spot ink “{name}” has two alternates: {} shows it as {shown}, {} as \
                 {alternate}; both print on the one “{name}” plate, so check which is meant",
                who(*by),
                who(around.artwork),
            );
            if !out.contains(&warning) {
                out.push(warning);
            }
        });
    }
    out
}

/// The colour spaces written so far, shared by every page.
#[derive(Default)]
pub(super) struct Spaces {
    pub(super) profiles: IccProfiles,
    /// The `[/ICCBased …]` colour space of each profile reference.
    icc: BTreeMap<String, Ref>,
    /// The Separation colour space of each ink name and alternate: an ink
    /// painted with two alternates is two spaces of one colorant
    /// ([`spot_alternate_warnings`]).
    separations: Vec<(String, ColorValue, Ref)>,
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

impl Writer<'_> {
    /// Set the fill (`fill`) or stroke colour of `p`: its tagged value's
    /// colour space and components, or its sRGB.
    pub(super) fn set_color(
        &mut self,
        p: &Paint,
        fill: bool,
        content: &mut Content,
        res: &mut Res,
    ) {
        if self.mask_colors != super::composite::MaskColor::Rgb {
            self.set_srgb(p.color, fill, content, res);
            return;
        }
        match p.tagged.as_deref() {
            None | Some(ColorValue::Rgb { .. }) => self.set_srgb(p.color, fill, content, res),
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
        if self.mask_colors != super::composite::MaskColor::Rgb {
            return;
        }
        let flags = (
            fill.is_some_and(prints_over),
            stroke.is_some_and(prints_over),
        );
        if flags == (false, false) {
            return;
        }
        let gs = self.gstate(GsKey {
            overprint: Some(flags),
            ..GsKey::default()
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
    /// 100 %, written the first time the ink is used with that alternate.
    fn separation(&mut self, name: &str, alternate: &ColorValue) -> Ref {
        let known = (self.colors.separations.iter()).find(|(n, a, _)| n == name && a == alternate);
        if let Some((.., r)) = known {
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
        // An RGB alternate is sRGB: ICCBased in a PDF/X file (#899).
        let srgb = if cmyk { None } else { self.srgb_stream() };
        let r = self.alloc();
        let mut sep = self.pdf.color_space(r).separation(Name(name.as_bytes()));
        match (icc, cmyk) {
            (Some(icc), _) => {
                sep.alternate_color_space_ref(icc);
            }
            (None, true) => sep.alternate_color_space().device_cmyk(),
            (None, false) => match srgb {
                Some(stream) => sep.alternate_color_space().icc_based(stream),
                None => sep.alternate_color_space().device_rgb(),
            },
        }
        let c0 = if cmyk { 0.0 } else { 1.0 };
        tint(&mut sep.tint_exponential(), c0, &c1);
        (self.colors.separations).push((name.to_string(), alternate.clone(), r));
        r
    }
}

/// Select `space` (a resource of the stream) and set `components` in it.
pub(super) fn set_in(
    content: &mut Content,
    res: &mut Res,
    space: Ref,
    fill: bool,
    components: &[f32],
) {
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
