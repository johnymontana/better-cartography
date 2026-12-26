//! The document's colour settings (#860): its working RGB and CMYK
//! profiles and the rendering intent, and where its colour values are.
//!
//! This module is plain data: it reads no ICC file. Little CMS lives in
//! `carto-render` (`carto_render::color_profile`), which resolves a
//! [`ProfileRef`] against the package's assets, draws CMYK through it and
//! computes the values `command::ConvertProfile` writes.
//!
//! # Profiles
//!
//! A [`ProfileRef`] names a profile without a path, so a package stays
//! portable: `builtin:srgb` (sRGB IEC 61966-2.1, built into the engine) or
//! `asset:<name>.icc` (an ICC file in the package's `assets/`, added with
//! `carto asset add` or `asset.file.import`). No CMYK profile is built in:
//! which third-party CMYK profiles may be redistributed is the owner's
//! decision (D-1 on #68), so a document's CMYK profile is a user ICC asset.
//!
//! # Working profiles
//!
//! A CMYK value whose `profile` is `None` ([`ColorValue::Cmyk`]) is read in
//! the document's working CMYK profile ([`DocumentColor::working_cmyk`]);
//! one with a profile of its own keeps it. Without a working CMYK profile,
//! CMYK is shown by #854's naive placeholder. The working RGB space is sRGB
//! (`builtin:srgb`), the only one supported: every sRGB value means what it
//! always did.
//!
//! *Assigning* a profile changes the settings and keeps every value, so the
//! same numbers print (and display) differently. *Converting* rewrites
//! every value that reads the working profile so its colour stays the
//! same in the new one; one undo puts back the exact prior values.
//!
//! # JSON
//!
//! [`Project::color`](crate::Project::color) is written only when it is not
//! the default (sRGB, no working CMYK profile, relative colorimetric), so a
//! document that never set it is byte-identical to one from before #860.

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::art::{
    Appearance, ArtId, ArtKind, ArtNode, EffectId, FrameGrid, Page, Paint, SlotId, TextStyleId,
};
use crate::assets::{Asset, is_plain_name};
use crate::color::{ColorValue, SwatchId};
use crate::project::Project;

/// A colour profile, by reference: built into the engine or an ICC asset of
/// the package. Written as `builtin:srgb` or `asset:<name>.icc`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ProfileRef {
    /// sRGB IEC 61966-2.1, built into the engine.
    Srgb,
    /// The ICC profile in the package's assets of this name (`.icc` or
    /// `.icm`).
    Asset(String),
}

/// Why a profile reference was refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProfileRefError(pub String);

impl fmt::Display for ProfileRefError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for ProfileRefError {}

/// `builtin:srgb` or `asset:<name>.icc|.icm`.
pub const PROFILE_REF_PATTERN: &str = r"^(builtin:srgb|asset:[^/\\.][^/\\]*\.([iI][cC][cCmM]))$";

impl ProfileRef {
    /// The asset's name, for an asset profile.
    pub fn asset(&self) -> Option<&str> {
        match self {
            ProfileRef::Srgb => None,
            ProfileRef::Asset(name) => Some(name),
        }
    }

    /// The profile a value's own `profile` names, if it is a profile
    /// reference at all: #854 kept it as opaque text, so a name such as
    /// `Coated FOGRA39` is no reference.
    pub fn of_value(profile: &str) -> Option<ProfileRef> {
        profile.parse().ok()
    }
}

impl fmt::Display for ProfileRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ProfileRef::Srgb => f.write_str("builtin:srgb"),
            ProfileRef::Asset(name) => write!(f, "asset:{name}"),
        }
    }
}

impl FromStr for ProfileRef {
    type Err = ProfileRefError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let text = text.trim();
        if text == "builtin:srgb" {
            return Ok(ProfileRef::Srgb);
        }
        if let Some(name) = text.strip_prefix("asset:") {
            if is_plain_name(name) && Asset::kind(name) == "icc" {
                return Ok(ProfileRef::Asset(name.to_string()));
            }
            return Err(ProfileRefError(format!(
                "“{name}” is not an ICC asset name: a plain file name ending in .icc or .icm"
            )));
        }
        if let Some(name) = text.strip_prefix("builtin:") {
            return Err(ProfileRefError(format!(
                "there is no built-in profile “{name}”: the engine builds in builtin:srgb only; \
                 add a CMYK ICC profile to the package's assets and use asset:<name>.icc"
            )));
        }
        Err(ProfileRefError(format!(
            "“{text}” is not a profile reference: builtin:srgb or asset:<name>.icc"
        )))
    }
}

impl Serialize for ProfileRef {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for ProfileRef {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        text.parse().map_err(serde::de::Error::custom)
    }
}

impl schemars::JsonSchema for ProfileRef {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "ProfileRef".into()
    }

    fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::Schema::try_from(json!({
            "description": "A colour profile: builtin:srgb, or asset:<name>.icc for an ICC profile in the package's assets.",
            "type": "string",
            "pattern": PROFILE_REF_PATTERN,
        }))
        .expect("an object schema")
    }
}

/// How colours are mapped from one profile to another (the ICC rendering
/// intents): `relative_colorimetric`, the default, keeps in-gamut colours
/// exactly and maps paper white to white.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum RenderingIntent {
    Perceptual,
    #[default]
    RelativeColorimetric,
    Saturation,
    AbsoluteColorimetric,
}

impl RenderingIntent {
    pub const ALL: [RenderingIntent; 4] = [
        RenderingIntent::Perceptual,
        RenderingIntent::RelativeColorimetric,
        RenderingIntent::Saturation,
        RenderingIntent::AbsoluteColorimetric,
    ];

    /// The JSON name: `relative_colorimetric`.
    pub fn name(self) -> &'static str {
        match self {
            RenderingIntent::Perceptual => "perceptual",
            RenderingIntent::RelativeColorimetric => "relative_colorimetric",
            RenderingIntent::Saturation => "saturation",
            RenderingIntent::AbsoluteColorimetric => "absolute_colorimetric",
        }
    }
}

impl FromStr for RenderingIntent {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        RenderingIntent::ALL
            .into_iter()
            .find(|i| i.name() == text.trim())
            .ok_or_else(|| {
                format!(
                    "“{text}” is not a rendering intent: perceptual, relative_colorimetric, \
                     saturation or absolute_colorimetric"
                )
            })
    }
}

/// The document's colour settings (#860): the RGB working space, the
/// working CMYK profile and the rendering intent.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct DocumentColor {
    /// The RGB working space: `builtin:srgb`, the only one supported.
    pub working_rgb: ProfileRef,
    /// The CMYK profile a CMYK value without a profile of its own is read
    /// in; none shows CMYK by the naive placeholder (#854).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub working_cmyk: Option<ProfileRef>,
    /// How CMYK is mapped to the display and from one profile to another.
    pub intent: RenderingIntent,
}

impl Default for DocumentColor {
    fn default() -> Self {
        DocumentColor {
            working_rgb: ProfileRef::Srgb,
            working_cmyk: None,
            intent: RenderingIntent::default(),
        }
    }
}

impl DocumentColor {
    /// Whether these are the settings of a document that never set them,
    /// which `project.json` leaves out.
    pub fn is_default(&self) -> bool {
        *self == DocumentColor::default()
    }

    /// Check the references: the RGB working space is sRGB, and the working
    /// CMYK profile is an ICC asset (sRGB is no CMYK profile). Whether the
    /// asset exists and is a CMYK ICC is the renderer's to say.
    pub fn validate(&self) -> Result<(), String> {
        if self.working_rgb != ProfileRef::Srgb {
            return Err(format!(
                "the RGB working space must be builtin:srgb, not {}: other RGB working spaces \
                 are not supported",
                self.working_rgb
            ));
        }
        if self.working_cmyk == Some(ProfileRef::Srgb) {
            return Err("builtin:srgb is an RGB profile, not a working CMYK profile".into());
        }
        Ok(())
    }
}

/// Where a document colour lives in a swatch, artwork, frame grid, effect,
/// text style or text run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ColorLocation {
    Swatch {
        swatch: SwatchId,
    },
    Paint {
        art: ArtId,
        slot: SlotId,
    },
    /// A stroke of grid `grid` (zero-based, bottom first) on frame `art`.
    /// Slot IDs are local to each grid's style.
    GridPaint {
        art: ArtId,
        grid: usize,
        slot: SlotId,
    },
    Effect {
        art: ArtId,
        effect: EffectId,
    },
    /// A text style's fill (#867).
    TextStyle {
        style: TextStyleId,
    },
    /// The fill of style run `run` (its index) of a text (#867).
    TextRun {
        art: ArtId,
        run: usize,
    },
}

fn grids_of(node: &ArtNode) -> &[FrameGrid] {
    match &node.kind {
        ArtKind::Frame { view, .. } => &view.grids,
        _ => &[],
    }
}

/// The style runs of `node` when it is text (#867).
fn runs_of(node: &ArtNode) -> &[crate::art::TextRun] {
    match &node.kind {
        ArtKind::Text { runs, .. } => runs,
        _ => &[],
    }
}

/// The CMYK part of a value: the value itself, or a spot ink's CMYK
/// alternate. `None` for sRGB and a spot shown as sRGB.
pub fn cmyk_part(value: &ColorValue) -> Option<&ColorValue> {
    match value {
        ColorValue::Cmyk { .. } => Some(value),
        ColorValue::Spot { alternate, .. } => cmyk_part(alternate),
        ColorValue::Rgb { .. } => None,
    }
}

/// The profile the CMYK part of `value` names itself, if it has a CMYK part
/// with one: such a value is not read in the working profile.
pub fn own_cmyk_profile(value: &ColorValue) -> Option<&str> {
    match cmyk_part(value)? {
        ColorValue::Cmyk {
            profile: Some(p), ..
        } => Some(p),
        _ => None,
    }
}

/// Whether `value` has a CMYK part read in the working CMYK profile (no
/// profile of its own).
pub fn reads_working_cmyk(value: &ColorValue) -> bool {
    cmyk_part(value).is_some() && own_cmyk_profile(value).is_none()
}

/// `value` with its CMYK part replaced by `f` of it: the value itself, or a
/// spot ink's alternate (the ink keeps its name and tint). `None` when it
/// has no CMYK part or `f` gives `None`.
pub fn map_cmyk(
    value: &ColorValue,
    f: &mut impl FnMut(&ColorValue) -> Option<ColorValue>,
) -> Option<ColorValue> {
    match value {
        ColorValue::Cmyk { .. } => f(value),
        ColorValue::Spot {
            name,
            tint,
            alternate,
        } => map_cmyk(alternate, f).map(|a| ColorValue::Spot {
            name: name.clone(),
            tint: *tint,
            alternate: Box::new(a),
        }),
        ColorValue::Rgb { .. } => None,
    }
}

/// The paint `paint` becomes with `value`: linked to the same swatch, if
/// it was.
pub fn repaint(paint: &Paint, value: ColorValue) -> Paint {
    match paint.swatch() {
        Some(id) => Paint::linked(value, id),
        None => Paint::from_value(value),
    }
}

/// Every colour value of the document with a CMYK part, where it is: the
/// swatches and text styles in order, then each page's artwork (group
/// children included, parents first). Each node contributes its own slots,
/// grid slots, text runs and effects, including disabled slots and effects.
pub fn cmyk_values(project: &Project) -> Vec<(ColorLocation, &ColorValue)> {
    let mut out = Vec::new();
    for swatch in &project.swatches {
        if cmyk_part(&swatch.value).is_some() {
            out.push((ColorLocation::Swatch { swatch: swatch.id }, &swatch.value));
        }
    }
    for style in &project.text_styles {
        if let Some(fill) = style.fill.as_ref().filter(|v| cmyk_part(v).is_some()) {
            out.push((ColorLocation::TextStyle { style: style.id }, fill));
        }
    }
    for (art, appearance, runs, grids) in project
        .resource_nodes()
        .map(|n| (n.id, &n.appearance, runs_of(n), grids_of(n)))
        .chain(
            project
                .graphic_styles
                .iter()
                .map(|style| (ArtId(style.id.0), &style.appearance, &[][..], &[][..])),
        )
    {
        for slot in appearance.slots() {
            if cmyk_part(slot.paint.value()).is_some() {
                let location = ColorLocation::Paint { art, slot: slot.id };
                out.push((location, slot.paint.value()));
            }
        }
        for (grid, g) in grids.iter().enumerate() {
            for slot in g.style.slots() {
                if cmyk_part(slot.paint.value()).is_some() {
                    let location = ColorLocation::GridPaint {
                        art,
                        grid,
                        slot: slot.id,
                    };
                    out.push((location, slot.paint.value()));
                }
            }
        }
        for (run, r) in runs.iter().enumerate() {
            if let Some(fill) = r.props.fill.as_ref().filter(|v| cmyk_part(v).is_some()) {
                out.push((ColorLocation::TextRun { art, run }, fill));
            }
        }
        for effect in appearance.effects() {
            if let Some(value) = effect.color().filter(|v| cmyk_part(v).is_some()) {
                let location = ColorLocation::Effect {
                    art,
                    effect: effect.id(),
                };
                out.push((location, value));
            }
        }
    }
    out
}

/// The value at `location`, if the document has it.
pub fn value_at(project: &Project, location: ColorLocation) -> Option<&ColorValue> {
    match location {
        ColorLocation::Swatch { swatch } => project.swatch(swatch).map(|s| &s.value),
        ColorLocation::Paint { art, slot } => project
            .resource_appearance(art)?
            .slot(slot)
            .map(|s| s.paint.value()),
        ColorLocation::GridPaint { art, grid, slot } => grids_of(project.resource_node(art)?)
            .get(grid)?
            .style
            .slot(slot)
            .map(|s| s.paint.value()),
        ColorLocation::Effect { art, effect } => {
            project.resource_appearance(art)?.effect(effect)?.color()
        }
        ColorLocation::TextStyle { style } => (project.text_styles.iter())
            .find(|s| s.id == style)?
            .fill
            .as_ref(),
        ColorLocation::TextRun { art, run } => runs_of(project.resource_node(art)?)
            .get(run)?
            .props
            .fill
            .as_ref(),
    }
}

/// The name a person knows `location` by: the swatch's or the artwork's.
pub fn location_name(project: &Project, location: ColorLocation) -> Option<String> {
    match location {
        ColorLocation::Swatch { swatch } => project.swatch(swatch).map(|s| s.name.clone()),
        ColorLocation::Paint { art, .. }
        | ColorLocation::GridPaint { art, .. }
        | ColorLocation::Effect { art, .. }
        | ColorLocation::TextRun { art, .. } => project
            .resource_node(art)
            .map(|n| n.name.clone())
            .or_else(|| {
                project
                    .graphic_style(crate::art::DefinitionId(art.0))
                    .map(|s| s.name.clone())
            }),
        ColorLocation::TextStyle { style } => (project.text_styles.iter())
            .find(|s| s.id == style)
            .map(|s| s.name.clone()),
    }
}

fn set_paint(style: &mut Appearance, slot: SlotId, value: ColorValue) -> bool {
    let Some(paint) = style.slot(slot).map(|s| repaint(&s.paint, value)) else {
        return false;
    };
    style.set_slot_paint(slot, paint)
}

/// Put `value` at `location` (a linked paint stays linked); `false` when
/// the document has no such place.
pub fn set_value_at(project: &mut Project, location: ColorLocation, value: ColorValue) -> bool {
    match location {
        ColorLocation::Swatch { swatch } => {
            match project.swatches.iter_mut().find(|s| s.id == swatch) {
                Some(s) => {
                    s.value = value;
                    true
                }
                None => false,
            }
        }
        ColorLocation::Paint { art, slot } => project
            .resource_appearance_mut(art)
            .is_some_and(|a| set_paint(a, slot, value)),
        ColorLocation::GridPaint { art, grid, slot } => {
            let Some(ArtNode {
                kind: ArtKind::Frame { view, .. },
                ..
            }) = project.resource_node_mut(art)
            else {
                return false;
            };
            view.grids
                .get_mut(grid)
                .is_some_and(|g| set_paint(&mut g.style, slot, value))
        }
        ColorLocation::Effect { art, effect } => project
            .resource_appearance_mut(art)
            .is_some_and(|a| a.set_effect_color(effect, value)),
        ColorLocation::TextStyle { style } => {
            match project.text_styles.iter_mut().find(|s| s.id == style) {
                Some(s) if s.fill.is_some() => {
                    s.fill = Some(value);
                    true
                }
                _ => false,
            }
        }
        ColorLocation::TextRun { art, run } => {
            let Some(ArtNode {
                kind: ArtKind::Text { runs, .. },
                ..
            }) = project.resource_node_mut(art)
            else {
                return false;
            };
            match runs.get_mut(run) {
                Some(r) if r.props.fill.is_some() => {
                    r.props.fill = Some(value);
                    true
                }
                _ => false,
            }
        }
    }
}

/// Map the CMYK parts of a node's paints, grid strokes, text runs and effects,
/// including group children. Return `None` when `f` changes nothing.
pub fn map_node_cmyk(
    node: &ArtNode,
    f: &mut dyn FnMut(&ArtNode, &ColorValue) -> Option<ColorValue>,
) -> Option<ArtNode> {
    let mut out: Option<ArtNode> = None;
    for slot in node.appearance.slots() {
        if let Some(value) = map_cmyk(slot.paint.value(), &mut |v| f(node, v)) {
            let paint = repaint(&slot.paint, value);
            out.get_or_insert_with(|| node.clone())
                .appearance
                .set_slot_paint(slot.id, paint);
        }
    }
    for (i, grid) in grids_of(node).iter().enumerate() {
        for slot in grid.style.slots() {
            if let Some(value) = map_cmyk(slot.paint.value(), &mut |v| f(node, v))
                && let ArtKind::Frame { view, .. } =
                    &mut out.get_or_insert_with(|| node.clone()).kind
            {
                view.grids[i]
                    .style
                    .set_slot_paint(slot.id, repaint(&slot.paint, value));
            }
        }
    }
    // A style run's fill (#867).
    for (i, run) in runs_of(node).iter().enumerate() {
        if let Some(value) =
            (run.props.fill.as_ref()).and_then(|v| map_cmyk(v, &mut |v| f(node, v)))
            && let ArtKind::Text { runs, .. } = &mut out.get_or_insert_with(|| node.clone()).kind
        {
            runs[i].props.fill = Some(value);
        }
    }
    for effect in node.appearance.effects() {
        if let Some(value) = effect
            .color()
            .and_then(|c| map_cmyk(c, &mut |v| f(node, v)))
        {
            out.get_or_insert_with(|| node.clone())
                .appearance
                .set_effect_color(effect.id(), value);
        }
    }
    if let ArtKind::Group { children, .. } = &node.kind {
        for (i, child) in children.iter().enumerate() {
            if let Some(mapped) = map_node_cmyk(child, f)
                && let ArtKind::Group { children, .. } =
                    &mut out.get_or_insert_with(|| node.clone()).kind
            {
                children[i] = mapped;
            }
        }
    }
    out
}

/// `page` with every node's CMYK parts `f` maps replaced ([`map_node_cmyk`]);
/// `None` when `f` changes none.
pub fn map_page_cmyk(
    page: &Page,
    mut f: impl FnMut(&ArtNode, &ColorValue) -> Option<ColorValue>,
) -> Option<Page> {
    let mut out: Option<Page> = None;
    for (i, node) in page.items.iter().enumerate() {
        if let Some(mapped) = map_node_cmyk(node, &mut f) {
            out.get_or_insert_with(|| page.clone()).items[i] = mapped;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::art::{Appearance, ArtKind, Stroke};
    use crate::color::Swatch;
    use crate::style::Color;

    #[test]
    fn profile_refs_parse_and_print_canonically() {
        assert_eq!("builtin:srgb".parse(), Ok(ProfileRef::Srgb));
        assert_eq!(
            " asset:Press.ICC ".parse(),
            Ok(ProfileRef::Asset("Press.ICC".into()))
        );
        assert_eq!(ProfileRef::Asset("x.icm".into()).to_string(), "asset:x.icm");
        for bad in [
            "asset:../x.icc",
            "asset:x.svg",
            "asset:.x.icc",
            "builtin:fogra39",
            "/Library/ColorSync/Profiles/x.icc",
            "Coated FOGRA39",
            "",
        ] {
            assert!(bad.parse::<ProfileRef>().is_err(), "{bad}");
        }
        let json = serde_json::to_string(&ProfileRef::Asset("a.icc".into())).unwrap();
        assert_eq!(json, r#""asset:a.icc""#);
        assert!(serde_json::from_str::<ProfileRef>(r#""asset:a/b.icc""#).is_err());
        assert_eq!(ProfileRef::of_value("Coated FOGRA39"), None);
    }

    #[test]
    fn the_default_settings_are_left_out_and_others_round_trip() {
        let d = DocumentColor::default();
        assert!(d.is_default());
        assert_eq!(
            serde_json::to_string(&d).unwrap(),
            r#"{"working_rgb":"builtin:srgb","intent":"relative_colorimetric"}"#
        );
        let set = DocumentColor {
            working_cmyk: Some(ProfileRef::Asset("press.icc".into())),
            intent: RenderingIntent::Perceptual,
            ..DocumentColor::default()
        };
        let json = serde_json::to_string(&set).unwrap();
        assert_eq!(
            serde_json::from_str::<DocumentColor>(&json).unwrap(),
            set,
            "{json}"
        );
        // Every field defaults.
        assert_eq!(
            serde_json::from_str::<DocumentColor>(r#"{"working_cmyk":"asset:press.icc"}"#)
                .unwrap()
                .intent,
            RenderingIntent::RelativeColorimetric
        );
        assert!(serde_json::from_str::<DocumentColor>(r#"{"proof":true}"#).is_err());
        assert!(set.validate().is_ok());
        let rgb_as_cmyk = DocumentColor {
            working_cmyk: Some(ProfileRef::Srgb),
            ..DocumentColor::default()
        };
        assert!(rgb_as_cmyk.validate().is_err());
        let p3 = DocumentColor {
            working_rgb: ProfileRef::Asset("p3.icc".into()),
            ..DocumentColor::default()
        };
        assert!(p3.validate().unwrap_err().contains("builtin:srgb"));
        for intent in RenderingIntent::ALL {
            assert_eq!(intent.name().parse(), Ok(intent));
            assert_eq!(
                serde_json::to_string(&intent).unwrap(),
                format!("\"{}\"", intent.name())
            );
        }
    }

    fn rect(name: &str, appearance: Appearance) -> ArtNode {
        let mut node = ArtNode::new(
            name,
            ArtKind::Rect {
                w: 10.0,
                h: 10.0,
                corner: 0.0,
            },
        );
        node.appearance = appearance;
        node
    }

    /// Every slot of an appearance stack (#866) is a place, a disabled
    /// one too, and each is mapped and written on its own.
    #[test]
    fn every_appearance_slot_is_a_place() {
        use crate::art::{AppearanceSlot, SlotKind};
        let (low, high) = (SlotId::new(), SlotId::new());
        let mut top = AppearanceSlot::new(
            high,
            SlotKind::stroke(1.0),
            Paint::from_value(ColorValue::cmyk(0.0, 0.0, 0.0, 100.0)),
        );
        top.enabled = false;
        let node = rect(
            "Stack",
            Appearance::from_slots(vec![
                AppearanceSlot::new(
                    low,
                    SlotKind::Fill,
                    Paint::from_value(ColorValue::cmyk(10.0, 20.0, 30.0, 40.0)),
                ),
                top,
            ]),
        );
        let art = node.id;
        let mut p = Project::new("Stack");
        let mut page = Page::new("One", [100.0, 100.0]);
        page.items = vec![node];
        p.pages = vec![page];
        let places: Vec<_> = cmyk_values(&p).into_iter().map(|(l, _)| l).collect();
        assert_eq!(
            places,
            [
                ColorLocation::Paint { art, slot: low },
                ColorLocation::Paint { art, slot: high }
            ]
        );
        let grey = ColorValue::rgb(Color::rgb(9, 9, 9));
        assert!(set_value_at(&mut p, places[1], grey.clone()));
        let slots = p.art(art).unwrap().appearance.slots().to_vec();
        assert_eq!(slots[1].paint.value(), &grey);
        assert!(!slots[1].enabled, "the slot keeps everything else");
        assert_eq!(
            slots[0].paint.value(),
            &ColorValue::cmyk(10.0, 20.0, 30.0, 40.0)
        );
    }

    /// A drop shadow's CMYK or spot colour (#885) is a place like a slot:
    /// found (a disabled effect's too, a blur has none), mapped for the
    /// display with the spot keeping its ink, and rewritten in place.
    #[test]
    fn effect_colours_are_places_mapped_and_rewritten() {
        use crate::art::{Effect, EffectKind};
        let navy = ColorValue::cmyk(100.0, 72.0, 0.0, 6.0);
        let ink = ColorValue::spot("Black", 50.0, ColorValue::cmyk(0.0, 0.0, 0.0, 100.0));
        let shadow = Effect::new(EffectKind::drop_shadow(2.0, 3.0, 4.0, navy.clone(), 0.5));
        let off = Effect::new(EffectKind::drop_shadow(1.0, 1.0, 0.0, ink.clone(), 1.0))
            .with_enabled(false);
        let rgb = Effect::new(EffectKind::drop_shadow(
            1.0,
            1.0,
            0.0,
            ColorValue::rgb(Color::BLACK),
            1.0,
        ));
        let blur = Effect::new(EffectKind::blur(2.0));
        let (sid, oid) = (shadow.id(), off.id());
        let node = rect(
            "Shadowed",
            Appearance::fill(Paint::solid(Color::WHITE)).with_effects(vec![
                shadow,
                blur.clone(),
                off,
                rgb.clone(),
            ]),
        );
        let art = node.id;
        // Inside a group, so the walk reaches it too (#855).
        let g = ArtNode::new(
            "G",
            ArtKind::Group {
                children: vec![node],
                clip: None,
                mask: None,
            },
        );
        let mut p = Project::new("Effects");
        let mut page = Page::new("One", [100.0, 100.0]);
        page.items = vec![g];
        p.pages = vec![page];
        let at = |effect| ColorLocation::Effect { art, effect };
        let found: Vec<_> = cmyk_values(&p)
            .into_iter()
            .map(|(l, v)| (l, v.clone()))
            .collect();
        assert_eq!(found, vec![(at(sid), navy.clone()), (at(oid), ink.clone())]);
        assert_eq!(value_at(&p, at(blur.id())), None);
        assert_eq!(location_name(&p, at(sid)).as_deref(), Some("Shadowed"));

        // The display mapping reaches the shadow colours.
        let grey = ColorValue::rgb(Color::rgb(9, 9, 9));
        let mapped = map_page_cmyk(&p.pages[0], |_, _| Some(grey.clone())).unwrap();
        let ArtKind::Group { children, .. } = &mapped.items[0].kind else {
            panic!("not a group")
        };
        let effects = children[0].appearance.effects();
        assert_eq!(effects[0].color(), Some(&grey));
        assert_eq!(
            effects[0].kind(),
            &EffectKind::drop_shadow(2.0, 3.0, 4.0, grey.clone(), 0.5),
            "the shadow keeps its offset, blur and opacity"
        );
        assert_eq!(effects[1], blur);
        assert_eq!(
            effects[2].color(),
            Some(&ColorValue::spot("Black", 50.0, grey.clone()))
        );
        assert!(!effects[2].enabled());
        assert_eq!(effects[3], rgb, "sRGB is untouched");

        // A conversion writes it in place; a blur has no colour to write.
        assert!(set_value_at(&mut p, at(sid), grey.clone()));
        assert_eq!(value_at(&p, at(sid)), Some(&grey));
        assert!(!set_value_at(&mut p, at(blur.id()), grey.clone()));
        assert!(!set_value_at(
            &mut p,
            ColorLocation::Effect {
                art: ArtId::new(),
                effect: sid
            },
            grey
        ));
    }

    fn fill_at(art: ArtId) -> ColorLocation {
        ColorLocation::Paint {
            art,
            slot: SlotId::LEGACY_FILL,
        }
    }

    fn stroke_at(art: ArtId) -> ColorLocation {
        ColorLocation::Paint {
            art,
            slot: SlotId::LEGACY_STROKE,
        }
    }

    #[test]
    fn grid_strokes_are_addressed_by_frame_grid_and_slot() {
        use crate::art::{AppearanceSlot, FrameView, GridInterval, SlotKind};
        use crate::command::{AssignProfile, ChangeFacet, ColorRewrite, Command, ConvertProfile};

        let blue = ColorValue::cmyk(100.0, 72.0, 0.0, 6.0);
        let ink = ColorValue::spot("Ink", 40.0, blue.clone());
        let rgb = ColorValue::rgb(Color::WHITE);
        let slot = SlotId::LEGACY_STROKE;
        let mut graticule = FrameGrid::graticule(GridInterval::Auto);
        let mut projected = FrameGrid::projected(None, GridInterval::Auto);
        let stroke =
            |id, value| AppearanceSlot::new(id, SlotKind::stroke(0.5), Paint::from_value(value));
        graticule.style = Appearance::from_slots(vec![stroke(slot, blue.clone())]);
        let mut disabled = stroke(slot, ink.clone());
        disabled.enabled = false;
        projected.style =
            Appearance::from_slots(vec![stroke(SlotId::new(), rgb.clone()), disabled]);
        let mut view = FrameView::fixed([0.0, 0.0], 5000.0);
        view.grids = vec![graticule, projected];
        let frame = ArtNode::new(
            "Map",
            ArtKind::Frame {
                w: 40.0,
                h: 30.0,
                view,
                clip: true,
            },
        );
        let art = frame.id;
        let at = |grid| ColorLocation::GridPaint { art, grid, slot };
        let mut page = Page::new("Page", [100.0, 100.0]);
        page.items.push(ArtNode::new(
            "Group",
            ArtKind::Group {
                children: vec![frame],
                clip: None,
                mask: None,
            },
        ));
        let mut p = Project::new("Grid colours");
        p.pages.push(page);
        assert_eq!(cmyk_values(&p), [(at(0), &blue), (at(1), &ink)]);
        assert_eq!(location_name(&p, at(1)).as_deref(), Some("Map"));

        // Only the grids use CMYK, so they alone must trigger a page repaint.
        let before = p.clone();
        let press = |name: &str| DocumentColor {
            working_cmyk: Some(ProfileRef::Asset(name.into())),
            ..DocumentColor::default()
        };
        let mut assign = AssignProfile::new(press("a.icc"));
        assign.apply(&mut p).unwrap();
        assert!(assign.changes().document.contains(&ChangeFacet::Page));
        assert_eq!(p.pages, before.pages);

        let grey = ColorValue::rgb(Color::rgb(9, 9, 9));
        let mut mapped = p.clone();
        mapped.pages[0] = map_page_cmyk(&p.pages[0], |node, value| {
            assert_eq!(node.id, art);
            assert_eq!(value, &blue);
            Some(grey.clone())
        })
        .unwrap();
        assert_eq!(value_at(&mapped, at(0)), Some(&grey));
        assert_eq!(
            value_at(&mapped, at(1)),
            Some(&ColorValue::spot("Ink", 40.0, grey.clone()))
        );
        let slots = grids_of(mapped.art(art).unwrap())[1].style.slots();
        assert_eq!(slots[0].paint.value(), &rgb);
        assert!(!slots[1].enabled);
        assert!(!set_value_at(&mut p, at(2), grey));
        assert_eq!(value_at(&p, at(2)), None);

        let converted = ColorValue::cmyk(96.03, 69.73, 4.1, 7.89);
        let rewrites = cmyk_values(&p)
            .into_iter()
            .map(|(location, value)| ColorRewrite {
                location,
                before: value.clone(),
                after: map_cmyk(value, &mut |_| Some(converted.clone())).unwrap(),
            })
            .collect();
        let mut convert = ConvertProfile::new(press("b.icc"), rewrites);
        convert.apply(&mut p).unwrap();
        assert!(convert.changes().document.contains(&ChangeFacet::Page));
        assert_eq!(value_at(&p, at(0)), Some(&converted));
        assert_eq!(
            value_at(&p, at(1)),
            Some(&ColorValue::spot("Ink", 40.0, converted))
        );
        assert_eq!(Project::from_json(&p.to_json().unwrap()).unwrap(), p);
        convert.revert(&mut p).unwrap();
        assert_eq!(p.color, press("a.icc"));
        assert_eq!(p.pages, before.pages);
        assign.revert(&mut p).unwrap();
        assert_eq!(p, before);
    }

    #[test]
    fn cmyk_values_are_found_and_mapped_where_they_are() {
        let navy = ColorValue::cmyk(100.0, 72.0, 0.0, 6.0);
        let own = ColorValue::Cmyk {
            c: 1.0,
            m: 2.0,
            y: 3.0,
            k: 4.0,
            profile: Some("asset:other.icc".into()),
        };
        let ink = ColorValue::spot("Black", 50.0, ColorValue::cmyk(0.0, 0.0, 0.0, 100.0));
        let swatch = Swatch {
            id: SwatchId::new(),
            name: "Ink".into(),
            value: ink.clone(),
            global: true,
        };
        let mut p = Project::new("Colour");
        p.swatches = vec![
            swatch.clone(),
            Swatch {
                id: SwatchId::new(),
                name: "Red".into(),
                value: ColorValue::rgb(Color::rgb(255, 0, 0)),
                global: false,
            },
        ];
        let a = rect(
            "A",
            Appearance::fill(Paint::from_value(navy.clone())).with_stroke(Some(Stroke::new(
                Paint::linked(ink.clone(), swatch.id),
                2.0,
            ))),
        );
        let b = rect("B", Appearance::fill(Paint::from_value(own.clone())));
        let c = rect("C", Appearance::fill(Paint::solid(Color::BLACK)));
        let d = rect("D", Appearance::fill(Paint::from_value(navy.clone())));
        let (ia, ib, id) = (a.id, b.id, d.id);
        // D is inside a group (#855).
        let g = ArtNode::new(
            "G",
            ArtKind::Group {
                children: vec![d],
                clip: None,
                mask: None,
            },
        );
        let mut page = Page::new("One", [100.0, 100.0]);
        page.items = vec![a, b, c, g];
        p.pages = vec![page];
        let found: Vec<_> = cmyk_values(&p)
            .into_iter()
            .map(|(l, v)| (l, v.clone()))
            .collect();
        assert_eq!(
            found,
            vec![
                (ColorLocation::Swatch { swatch: swatch.id }, ink.clone()),
                (fill_at(ia), navy.clone()),
                (stroke_at(ia), ink.clone()),
                (fill_at(ib), own.clone()),
                (fill_at(id), navy.clone()),
            ]
        );
        assert!(reads_working_cmyk(&ink) && reads_working_cmyk(&navy));
        assert!(!reads_working_cmyk(&own));
        assert_eq!(own_cmyk_profile(&own), Some("asset:other.icc"));
        // Map every CMYK part to grey: the spot keeps its ink and tint, a
        // linked stroke stays linked and its width, sRGB is untouched.
        let grey = ColorValue::rgb(Color::rgb(9, 9, 9));
        let mapped = map_page_cmyk(&p.pages[0], |_, _| Some(grey.clone())).unwrap();
        let fill = mapped.items[0].appearance.fill_paint().unwrap();
        assert_eq!(fill.value(), &grey);
        let stroke = mapped.items[0].appearance.stroke().unwrap();
        assert_eq!(stroke.width_pt(), 2.0);
        assert_eq!(stroke.paint().swatch(), Some(swatch.id));
        assert_eq!(
            stroke.paint().value(),
            &ColorValue::spot("Black", 50.0, grey.clone())
        );
        assert_eq!(mapped.items[2], p.pages[0].items[2]);
        let ArtKind::Group { children, .. } = &mapped.items[3].kind else {
            panic!("not a group")
        };
        assert_eq!(children[0].appearance.fill_paint().unwrap().value(), &grey);
        assert!(map_page_cmyk(&p.pages[0], |_, _| None).is_none());
        // Values are read and written in place.
        let location = stroke_at(ia);
        assert_eq!(value_at(&p, location), Some(&ink));
        assert_eq!(location_name(&p, location).as_deref(), Some("A"));
        assert!(set_value_at(&mut p, location, grey.clone()));
        let stroke = p.art(ia).unwrap().appearance.stroke().unwrap();
        assert_eq!(
            (stroke.paint().value(), stroke.paint().swatch()),
            (&grey, Some(swatch.id))
        );
        assert!(set_value_at(
            &mut p,
            ColorLocation::Swatch { swatch: swatch.id },
            grey.clone()
        ));
        assert_eq!(p.swatches[0].value, grey);
        assert!(set_value_at(&mut p, fill_at(id), grey.clone()));
        assert_eq!(value_at(&p, fill_at(id)), Some(&grey));
        assert!(!set_value_at(&mut p, fill_at(ArtId::new()), grey.clone()));
        assert!(!set_value_at(
            &mut p,
            ColorLocation::Paint {
                art: ia,
                slot: SlotId::new()
            },
            grey
        ));
    }

    /// A clipping group's clip child (#879) is not drawn while it clips,
    /// but its paint is still the document's: it is found and mapped like
    /// any other child, and the group keeps its clip.
    #[test]
    fn a_clip_child_is_found_and_mapped_and_the_clip_kept() {
        let navy = ColorValue::cmyk(100.0, 72.0, 0.0, 6.0);
        let grey = ColorValue::rgb(Color::rgb(9, 9, 9));
        let shape = rect("Shape", Appearance::fill(Paint::from_value(navy.clone())));
        let inner = rect("Inner", Appearance::fill(Paint::solid(Color::BLACK)));
        let clip = shape.id;
        let g = ArtNode::new(
            "G",
            ArtKind::Group {
                children: vec![inner, shape],
                clip: Some(clip),
                mask: None,
            },
        );
        let mut p = Project::new("Clip");
        let mut page = Page::new("One", [100.0, 100.0]);
        page.items = vec![g];
        p.pages = vec![page];
        let found: Vec<_> = cmyk_values(&p).into_iter().map(|(l, _)| l).collect();
        let at = fill_at(clip);
        assert_eq!(found, vec![at]);
        let mapped = map_page_cmyk(&p.pages[0], |_, _| Some(grey.clone())).unwrap();
        let ArtKind::Group {
            children,
            clip: kept,
            ..
        } = &mapped.items[0].kind
        else {
            panic!("not a group")
        };
        let ArtKind::Group {
            children: before, ..
        } = &p.pages[0].items[0].kind
        else {
            panic!("not a group")
        };
        assert_eq!(*kept, Some(clip));
        assert_eq!(children[1].appearance.fill_paint().unwrap().value(), &grey);
        assert_eq!(children[0], before[0]);
        assert!(set_value_at(&mut p, at, grey.clone()));
        assert_eq!(value_at(&p, at), Some(&grey));
    }
}
