//! Page and artwork commands (#837). Each is one undo step that stores what
//! `apply` displaced, so `revert` puts back exactly what was there: the page
//! or node itself, at the index it had. All report the document facet
//! [`ChangeFacet::Page`] and write under `/pages`.
//!
//! A locked node refuses every command but [`SetArtLock`]; a page with a
//! locked node on it cannot be removed, nor can a group holding one (#855).
//! Nodes inside groups are found wherever they are (`Project::art`).

use serde::{Deserialize, Serialize};

use super::{ChangeFacet, ChangeSet, Command, CommandError};
use crate::art::{
    ArtError, ArtField, ArtId, ArtKind, ArtNode, AttributionScope, FillRule, Guide, LegendChange,
    MAX_ITEMS_PER_PAGE, NorthArrowStyle, NorthMode, NorthReference, Page, PageId, Paint,
    ScaleBarStyle, ScaleUnits, Stroke, Subpath, TextAlign, TextFrame, TextProp, TextRun,
    TextStyleId, text_style, validate_pages,
};
use crate::color::{PaintRef, Swatch};
use crate::geo::Crs;
use crate::project::Project;

/// The width a stroke gets when a colour is given without one.
pub const DEFAULT_STROKE_WIDTH_PT: f64 = 1.0;

/// `Some(None)` for an explicit JSON `null`, `None` for an absent field.
pub(super) mod double_option {
    use serde::{Deserialize, Deserializer};

    pub fn deserialize<'de, D, T>(d: D) -> Result<Option<Option<T>>, D::Error>
    where
        D: Deserializer<'de>,
        T: Deserialize<'de>,
    {
        Option::<T>::deserialize(d).map(Some)
    }
}

/// A change to a page's setup; absent fields are left as they are. The
/// artwork on the page is not touched.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct PagePatch {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// `[width, height]`, in points.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size_pt: Option<[f64; 2]>,
    /// `[top, right, bottom, left]`, in points.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub margins_pt: Option<[f64; 4]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bleed_pt: Option<f64>,
    /// Replaces every guide.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub guides: Option<Vec<Guide>>,
}

impl PagePatch {
    /// `page` with the patch applied, checked ([`Page::validate`]).
    pub fn apply_to(&self, page: &Page) -> Result<Page, ArtError> {
        let mut next = page.clone();
        if let Some(name) = &self.name {
            next.name = name.clone();
        }
        if let Some(size) = self.size_pt {
            next.size_pt = size;
        }
        if let Some(margins) = self.margins_pt {
            next.margins_pt = margins;
        }
        if let Some(bleed) = self.bleed_pt {
            next.bleed_pt = bleed;
        }
        if let Some(guides) = &self.guides {
            next.guides = guides.clone();
        }
        next.validate()?;
        Ok(next)
    }
}

/// A change to one artwork node; absent fields are left as they are.
/// `"fill": null` and `"stroke": null` remove the fill or stroke.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct ArtPatch {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub visible: Option<bool>,
    /// The raw `[a, b, c, d, e, f]` transform, child to parent.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub transform: Option<[f64; 6]>,
    /// A solid fill: a colour (a hex, or a CMYK or spot object) or a
    /// document swatch (#854); `null` for no fill.
    #[serde(
        deserialize_with = "double_option::deserialize",
        skip_serializing_if = "Option::is_none"
    )]
    pub fill: Option<Option<PaintRef>>,
    /// A solid stroke, given like `fill`, or `null` for no stroke. A new
    /// stroke is [`DEFAULT_STROKE_WIDTH_PT`] wide unless `stroke_width_pt`
    /// says.
    #[serde(
        deserialize_with = "double_option::deserialize",
        skip_serializing_if = "Option::is_none"
    )]
    pub stroke: Option<Option<PaintRef>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stroke_width_pt: Option<f64>,
    /// Size in points, or signed endpoint offsets for a line.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size_pt: Option<[f64; 2]>,
    /// A rectangle's corner radius, in points.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub corner_pt: Option<f64>,
    /// Sides of a polygon, 3 to 256.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sides: Option<u16>,
    /// Outer points of a star, 3 to 256.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub points: Option<u16>,
    /// Star inner radius as a fraction of the outer radius in (0,1).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub inner: Option<f64>,
    /// A path's subpaths, replacing every node (#842).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub subpaths: Option<Vec<Subpath>>,
    /// A path's fill rule (#842).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fill_rule: Option<FillRule>,
    /// A text's content, replacing all of it, byte for byte (#845).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub content: Option<String>,
    /// A text's font: the fields given replace the font's own (#845).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub font: Option<FontPatch>,
    /// A text's alignment (#845).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub align: Option<TextAlign>,
    /// A text's tracking, in points (#845).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tracking_pt: Option<f64>,
    /// A map frame's view centre, `[x, y]` in the map CRS (#844).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub center: Option<[f64; 2]>,
    /// A map frame's scale denominator, the N of 1 : N (#844).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scale_denominator: Option<f64>,
    /// A map frame's view rotation, degrees clockwise (#895): kept as
    /// given, used modulo 360.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rotation_deg: Option<f64>,
    /// Replace the locator footprints of a frame, in drawing order.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub extent_indicators: Option<Vec<crate::art::frame::ExtentIndicator>>,
    /// Whether a map frame clips its map to its box (#844).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub clip: Option<bool>,
    /// A map frame's own CRS, or `null` for the project CRS (#850). The
    /// view's centre and fit extent are not reprojected here: a caller that
    /// keeps the same place in view gives them in the new CRS alongside.
    #[serde(
        deserialize_with = "double_option::deserialize",
        skip_serializing_if = "Option::is_none"
    )]
    pub crs: Option<Option<Crs>>,
    /// `[min_x, min_y, max_x, max_y]` in the frame CRS for a map frame to
    /// fit, which sets its `center` to the extent's centre too, or `null`
    /// to go back to its stored fixed scale at that centre (#850). Not
    /// given with `center` or `scale_denominator`. A `scale_denominator`
    /// ends a fit too, at the fit's centre unless `center` is given; a
    /// `center` alone is refused while the frame fits.
    #[serde(
        deserialize_with = "double_option::deserialize",
        skip_serializing_if = "Option::is_none"
    )]
    pub fit_extent: Option<Option<[f64; 4]>>,
    /// A text's frame, replacing it: point, area or on a path (#851).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub frame: Option<TextFrame>,
    /// An attribution block's scope: the page, or one map frame (#884).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scope: Option<AttributionScope>,
    /// An attribution block's separator between credits (#884).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub separator: Option<String>,
    /// An attribution block's text before the credits (#884).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prefix: Option<String>,
    /// An attribution block's text after the credits (#884).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub suffix: Option<String>,
    /// An attribution block's credit lines, replacing all of them: what
    /// regeneration writes (#884).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub credits: Option<Vec<String>>,
    /// A placed image's crop `[x, y, w, h]` in source pixels (#874).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub crop_px: Option<[f64; 4]>,
    /// The map frame a scale bar (#853) or a north arrow (#865) is linked
    /// to, on the same page.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub linked_frame: Option<ArtId>,
    /// A scale bar's units (#853).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub units: Option<ScaleUnits>,
    /// A scale bar's segments, 1 to 10 (#853).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub segments: Option<u8>,
    /// The longest a scale bar may be, in points (#853).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub length_hint_pt: Option<f64>,
    /// A scale bar's style (#853).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bar_style: Option<ScaleBarStyle>,
    /// A scale bar's (#853) or a north arrow's (#865) label font: the
    /// fields given replace its own.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub label_font: Option<FontPatch>,
    /// Whether a scale bar draws the note saying where it measures (#853).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub show_note: Option<bool>,
    /// A text's paragraph style (#867), or `null` to unlink it, the text
    /// keeping its values. Its values are not applied here: the session
    /// applies them with the link (`Session::text_apply_style`).
    #[serde(
        deserialize_with = "double_option::deserialize",
        skip_serializing_if = "Option::is_none"
    )]
    pub paragraph_style: Option<Option<TextStyleId>>,
    /// The text's local overrides, replacing them (#867). When absent, an
    /// edit of a styled text's font, alignment, tracking, fill, leading,
    /// spacing or indent adds that property to them, so the style no longer
    /// changes it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub overrides: Option<Vec<TextProp>>,
    /// A text's style runs, replacing them (#867): normalized (merged,
    /// runs that change nothing dropped) against the edited text.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub runs: Option<Vec<TextRun>>,
    /// A text's leading in points, or `null` for the font's own (#867).
    #[serde(
        deserialize_with = "double_option::deserialize",
        skip_serializing_if = "Option::is_none"
    )]
    pub leading_pt: Option<Option<f64>>,
    /// A text's space above and below paragraphs and its indent (#867).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub space_before_pt: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub space_after_pt: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub indent_pt: Option<f64>,
    /// Which north a north arrow shows (#865).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub north_mode: Option<NorthMode>,
    /// Where a north arrow takes north (#865).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub north_reference: Option<NorthReference>,
    /// A north arrow's style (#865).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub arrow_style: Option<NorthArrowStyle>,
    /// A north arrow's size, in points (#865).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub arrow_size_pt: Option<f64>,
    /// A legend's own fields (#856): its entries policy, columns, maximum
    /// height, heading and typography. Its link is `linked_frame`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub legend: Option<LegendChange>,
}

/// A change to a text's font; absent fields are left as they are.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct FontPatch {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub family: Option<String>,
    /// The em, in points.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size_pt: Option<f64>,
    /// CSS weight, 1–1000.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub weight: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub italic: Option<bool>,
}

impl FontPatch {
    pub fn is_empty(&self) -> bool {
        *self == FontPatch::default()
    }

    /// `font` with the fields given replaced.
    pub fn apply(&self, font: &mut crate::art::FontSpec) {
        if let Some(family) = &self.family {
            font.family.clone_from(family);
        }
        if let Some(size) = self.size_pt {
            font.size_pt = size;
        }
        if let Some(weight) = self.weight {
            font.weight = weight;
        }
        if let Some(italic) = self.italic {
            font.italic = italic;
        }
    }
}

impl ArtPatch {
    /// `node` with the patch applied, checked ([`ArtNode::validate`]). A
    /// stroke width without a stroke, and a field of another kind (a size
    /// or corner for a path, subpaths or a fill rule for a rectangle, text
    /// fields for any kind but text, geometry for a text, a frame's view or
    /// clip for any kind but a frame, a corner, subpaths or a fill rule for
    /// a frame or an image, a crop for any kind but an image, an attribution
    /// block's fields for any other kind, content or geometry for a block),
    /// are refused with that field. A block takes `font`, `align` and
    /// `tracking_pt` as text does. A fill or stroke given by
    /// swatch takes the swatch's value from `swatches` ([`Paint::resolve`]),
    /// linked when the swatch is global; an unknown swatch or an invalid
    /// colour is refused at the fill or stroke.
    pub fn apply_to(&self, node: &ArtNode, swatches: &[Swatch]) -> Result<ArtNode, ArtError> {
        let mut next = node.clone();
        if let Some(name) = &self.name {
            next.name = name.clone();
        }
        if let Some(visible) = self.visible {
            next.visible = visible;
        }
        if let Some(transform) = self.transform {
            next.transform = transform;
        }
        let mut appearance = next.appearance.clone();
        if let Some(fill) = &self.fill {
            let paint = fill
                .as_ref()
                .map(|r| Paint::resolve(r, swatches))
                .transpose()
                .map_err(|e| ArtError::new(ArtField::Fill, format!("fill: {e}")))?;
            appearance = appearance.with_fill(paint);
        }
        let mut stroke = appearance.stroke();
        if let Some(given) = &self.stroke {
            let paint = given
                .as_ref()
                .map(|r| Paint::resolve(r, swatches))
                .transpose()
                .map_err(|e| ArtError::new(ArtField::Stroke, format!("stroke: {e}")))?;
            stroke = paint.map(|paint| {
                let width = stroke
                    .as_ref()
                    .map_or(DEFAULT_STROKE_WIDTH_PT, Stroke::width_pt);
                Stroke::new(paint, width)
            });
        }
        if let Some(width) = self.stroke_width_pt {
            let Some(current) = &stroke else {
                return Err(ArtError::new(
                    ArtField::StrokeWidthPt,
                    format!(
                        "artwork “{}” has no stroke to set the width of; give a stroke colour",
                        node.name
                    ),
                ));
            };
            // The paint stays as it is, tagged colour and swatch link too.
            stroke = Some(Stroke::new(current.paint().clone(), width));
        }
        next.appearance = appearance.with_stroke(stroke);
        if node.graphic_style.is_some() && next.appearance != node.appearance {
            return Err(ArtError::new(
                ArtField::Fill,
                "Detach the graphic style before changing this appearance.",
            ));
        }
        let not_for = |field: ArtField| {
            Err(ArtError::new(
                field,
                format!(
                    "artwork “{}” is a {}, which has no {}",
                    node.name,
                    node.kind.noun(),
                    field.name()
                ),
            ))
        };
        let is_text = matches!(next.kind, ArtKind::Text { .. });
        let is_attribution = matches!(next.kind, ArtKind::Attribution { .. });
        if !is_text && !is_attribution {
            for (given, field) in [
                (self.content.is_some(), ArtField::Content),
                (self.font.is_some(), ArtField::Font),
                (self.align.is_some(), ArtField::Align),
                (self.tracking_pt.is_some(), ArtField::TrackingPt),
                (self.frame.is_some(), ArtField::TextFrame),
            ] {
                if given {
                    return not_for(field);
                }
            }
        }
        // Styles and paragraph values are text's alone (#867).
        if !is_text && let Some(field) = self.styling_field() {
            return not_for(field);
        }
        if !is_attribution {
            for (given, field) in [
                (self.scope.is_some(), ArtField::Scope),
                (self.separator.is_some(), ArtField::Separator),
                (self.prefix.is_some(), ArtField::Prefix),
                (self.suffix.is_some(), ArtField::Suffix),
                (self.credits.is_some(), ArtField::Credits),
            ] {
                if given {
                    return not_for(field);
                }
            }
        }
        let frame_field = [
            (self.center.is_some(), ArtField::Center),
            (self.scale_denominator.is_some(), ArtField::ScaleDenominator),
            (self.rotation_deg.is_some(), ArtField::RotationDeg),
            (self.extent_indicators.is_some(), ArtField::LinkedFrame),
            (self.clip.is_some(), ArtField::Clip),
            (self.crs.is_some(), ArtField::Crs),
            (self.fit_extent.is_some(), ArtField::FitExtent),
        ]
        .into_iter()
        .find_map(|(given, field)| given.then_some(field));
        if self.crop_px.is_some() && !matches!(next.kind, ArtKind::Image { .. }) {
            return not_for(ArtField::CropPx);
        }
        // Frame-linked furniture's link and label font (#853, #865),
        // refused by every kind without a link.
        let linked_field = [
            (self.linked_frame.is_some(), ArtField::LinkedFrame),
            (self.label_font.is_some(), ArtField::Font),
        ]
        .into_iter()
        .find_map(|(given, field)| given.then_some(field));
        if next.kind.linked_frame().is_none()
            && let Some(field) = linked_field
        {
            return not_for(field);
        }
        // A legend's fields (#856), refused by every other kind.
        if self.legend.is_some() && !matches!(next.kind, ArtKind::Legend { .. }) {
            return not_for(ArtField::EntriesPolicy);
        }
        // A scale bar's fields (#853), refused by every other kind.
        let bar_field = [
            (self.units.is_some(), ArtField::Units),
            (self.segments.is_some(), ArtField::Segments),
            (self.length_hint_pt.is_some(), ArtField::LengthHintPt),
            (self.bar_style.is_some(), ArtField::BarStyle),
            (self.show_note.is_some(), ArtField::ShowNote),
        ]
        .into_iter()
        .find_map(|(given, field)| given.then_some(field));
        if !matches!(next.kind, ArtKind::ScaleBar { .. })
            && let Some(field) = bar_field
        {
            return not_for(field);
        }
        // A north arrow's fields (#865), refused by every other kind.
        let arrow_field = [
            (self.north_mode.is_some(), ArtField::NorthMode),
            (self.north_reference.is_some(), ArtField::NorthReference),
            (self.arrow_style.is_some(), ArtField::ArrowStyle),
            (self.arrow_size_pt.is_some(), ArtField::ArrowSizePt),
        ]
        .into_iter()
        .find_map(|(given, field)| given.then_some(field));
        if !matches!(next.kind, ArtKind::NorthArrow { .. })
            && let Some(field) = arrow_field
        {
            return not_for(field);
        }
        if let Some(count) = self.sides {
            let ArtKind::Polygon { sides, .. } = &mut next.kind else {
                return not_for(ArtField::Sides);
            };
            *sides = count;
        }
        if let Some(count) = self.points {
            let ArtKind::Star { points, .. } = &mut next.kind else {
                return not_for(ArtField::Points);
            };
            *points = count;
        }
        if let Some(radius) = self.inner {
            let ArtKind::Star { inner, .. } = &mut next.kind else {
                return not_for(ArtField::Inner);
            };
            *inner = radius;
        }
        match &mut next.kind {
            ArtKind::Ellipse { w, h }
            | ArtKind::TerrainFrame { w, h, .. }
            | ArtKind::Polygon { w, h, .. }
            | ArtKind::Star { w, h, .. }
            | ArtKind::Line { w, h } => {
                if self.subpaths.is_some() {
                    return not_for(ArtField::Subpaths);
                }
                if self.fill_rule.is_some() {
                    return not_for(ArtField::FillRule);
                }
                if self.corner_pt.is_some() {
                    return not_for(ArtField::CornerPt);
                }
                if let Some(field) = frame_field {
                    return not_for(field);
                }
                if let Some([new_w, new_h]) = self.size_pt {
                    (*w, *h) = (new_w, new_h);
                }
            }
            ArtKind::Rect { w, h, corner } => {
                if self.subpaths.is_some() {
                    return not_for(ArtField::Subpaths);
                }
                if self.fill_rule.is_some() {
                    return not_for(ArtField::FillRule);
                }
                if let Some(field) = frame_field {
                    return not_for(field);
                }
                if let Some([new_w, new_h]) = self.size_pt {
                    (*w, *h) = (new_w, new_h);
                }
                if let Some(c) = self.corner_pt {
                    *corner = c;
                }
            }
            ArtKind::Path {
                subpaths,
                fill_rule,
            } => {
                if self.size_pt.is_some() {
                    return not_for(ArtField::SizePt);
                }
                if self.corner_pt.is_some() {
                    return not_for(ArtField::CornerPt);
                }
                if let Some(field) = frame_field {
                    return not_for(field);
                }
                if let Some(new) = &self.subpaths {
                    subpaths.clone_from(new);
                }
                if let Some(rule) = self.fill_rule {
                    *fill_rule = rule;
                }
            }
            ArtKind::Text {
                content,
                font,
                align,
                tracking_pt,
                frame,
                paragraph_style,
                overrides,
                runs,
                leading_pt,
                space_before_pt,
                space_after_pt,
                indent_pt,
                ..
            } => {
                for (given, field) in [
                    (self.size_pt.is_some(), ArtField::SizePt),
                    (self.corner_pt.is_some(), ArtField::CornerPt),
                    (self.subpaths.is_some(), ArtField::Subpaths),
                    (self.fill_rule.is_some(), ArtField::FillRule),
                ] {
                    if given {
                        return not_for(field);
                    }
                }
                if let Some(field) = frame_field {
                    return not_for(field);
                }
                if let Some(new) = &self.content {
                    content.clone_from(new);
                }
                if let Some(patch) = &self.font {
                    patch.apply(font);
                }
                if let Some(new) = self.align {
                    *align = new;
                }
                if let Some(new) = self.tracking_pt {
                    *tracking_pt = new;
                }
                if let Some(new) = &self.frame {
                    frame.clone_from(new);
                }
                // #867: a range edit gives the runs; a content edit must not
                // cut the runs it keeps.
                match &self.runs {
                    Some(new) => runs.clone_from(new),
                    None if self.content.is_some() => {
                        let ArtKind::Text {
                            content: before, ..
                        } = &node.kind
                        else {
                            unreachable!("text")
                        };
                        text_style::runs_survive(before, content, runs)?;
                    }
                    None => {}
                }
                if let Some(new) = self.leading_pt {
                    *leading_pt = new;
                }
                if let Some(new) = self.space_before_pt {
                    *space_before_pt = new;
                }
                if let Some(new) = self.space_after_pt {
                    *space_after_pt = new;
                }
                if let Some(new) = self.indent_pt {
                    *indent_pt = new;
                }
                if let Some(new) = self.paragraph_style {
                    *paragraph_style = new;
                    if new.is_none() {
                        overrides.clear();
                    }
                }
                match &self.overrides {
                    Some(new) => overrides.clone_from(new),
                    // What is set on a styled text by hand stays set.
                    None if paragraph_style.is_some() => {
                        for prop in self.local_props() {
                            if !overrides.contains(&prop) {
                                overrides.push(prop);
                            }
                        }
                    }
                    None => {}
                }
            }
            // A group has no geometry of its own (#855); its fill and stroke
            // are refused by its validation: its items carry their own.
            ArtKind::Group { .. } | ArtKind::SymbolInstance { .. } => {
                for (given, field) in [
                    (self.size_pt.is_some(), ArtField::SizePt),
                    (self.corner_pt.is_some(), ArtField::CornerPt),
                    (self.subpaths.is_some(), ArtField::Subpaths),
                    (self.fill_rule.is_some(), ArtField::FillRule),
                ] {
                    if given {
                        return not_for(field);
                    }
                }
                if let Some(field) = frame_field {
                    return not_for(field);
                }
            }
            ArtKind::Frame { w, h, view, clip } => {
                if self.corner_pt.is_some() {
                    return not_for(ArtField::CornerPt);
                }
                if self.subpaths.is_some() {
                    return not_for(ArtField::Subpaths);
                }
                if self.fill_rule.is_some() {
                    return not_for(ArtField::FillRule);
                }
                // #850: a fit replaces the fixed centre and scale, so it is
                // not given with them.
                if matches!(self.fit_extent, Some(Some(_)))
                    && (self.center.is_some() || self.scale_denominator.is_some())
                {
                    return Err(ArtError::new(
                        ArtField::FitExtent,
                        format!(
                            "map frame “{}”: give a fit extent or a centre and scale, not both",
                            node.name
                        ),
                    ));
                }
                if let Some([new_w, new_h]) = self.size_pt {
                    (*w, *h) = (new_w, new_h);
                }
                if let Some(crs) = &self.crs {
                    view.crs.clone_from(crs);
                }
                // A scale is a fixed scale: it ends a fit, as `null` does,
                // centred where the fit was unless a centre is given.
                if (self.scale_denominator.is_some() || self.fit_extent == Some(None))
                    && let Some([x0, y0, x1, y1]) = view.fit_extent.take()
                {
                    view.center = [(x0 + x1) / 2.0, (y0 + y1) / 2.0];
                }
                if let Some(scale) = self.scale_denominator {
                    view.scale_denominator = scale;
                }
                // A fit sets the centre too, so `center` is always the
                // centre the frame shows.
                if let Some(Some(fit @ [x0, y0, x1, y1])) = self.fit_extent {
                    view.fit_extent = Some(fit);
                    view.center = [(x0 + x1) / 2.0, (y0 + y1) / 2.0];
                }
                if let Some(center) = self.center {
                    view.center = center;
                }
                if self.center.is_some() && view.fit_extent.is_some() {
                    return Err(ArtError::new(
                        ArtField::Center,
                        format!(
                            "map frame “{}” fits an extent, which sets its centre; give a \
                             scale_denominator with the centre to go back to a fixed scale",
                            node.name
                        ),
                    ));
                }
                if let Some(rotation) = self.rotation_deg {
                    view.rotation_deg = rotation;
                }
                if let Some(indicators) = &self.extent_indicators {
                    view.extent_indicators.clone_from(indicators);
                }
                if let Some(c) = self.clip {
                    *clip = c;
                }
            }
            ArtKind::Attribution {
                scope,
                text_style,
                separator,
                prefix,
                suffix,
                credits,
                ..
            } => {
                // A block is point text whose content is its credits.
                for (given, field) in [
                    (self.content.is_some(), ArtField::Content),
                    (self.frame.is_some(), ArtField::TextFrame),
                    (self.size_pt.is_some(), ArtField::SizePt),
                    (self.corner_pt.is_some(), ArtField::CornerPt),
                    (self.subpaths.is_some(), ArtField::Subpaths),
                    (self.fill_rule.is_some(), ArtField::FillRule),
                ] {
                    if given {
                        return not_for(field);
                    }
                }
                if let Some(field) = frame_field {
                    return not_for(field);
                }
                if let Some(patch) = &self.font {
                    patch.apply(&mut text_style.font);
                }
                if let Some(new) = self.align {
                    text_style.align = new;
                }
                if let Some(new) = self.tracking_pt {
                    text_style.tracking_pt = new;
                }
                if let Some(new) = self.scope {
                    *scope = new;
                }
                if let Some(new) = &self.separator {
                    separator.clone_from(new);
                }
                if let Some(new) = &self.prefix {
                    prefix.clone_from(new);
                }
                if let Some(new) = &self.suffix {
                    suffix.clone_from(new);
                }
                if let Some(new) = &self.credits {
                    credits.clone_from(new);
                }
            }
            ArtKind::Image { w, h, crop_px, .. } => {
                for (given, field) in [
                    (self.corner_pt.is_some(), ArtField::CornerPt),
                    (self.subpaths.is_some(), ArtField::Subpaths),
                    (self.fill_rule.is_some(), ArtField::FillRule),
                ] {
                    if given {
                        return not_for(field);
                    }
                }
                if let Some(field) = frame_field {
                    return not_for(field);
                }
                if let Some([new_w, new_h]) = self.size_pt {
                    (*w, *h) = (new_w, new_h);
                }
                if let Some(crop) = self.crop_px {
                    *crop_px = crop;
                }
            }
            ArtKind::ScaleBar {
                frame,
                units,
                segments,
                length_hint_pt,
                style,
                label_format,
            } => {
                for (given, field) in [
                    (self.size_pt.is_some(), ArtField::SizePt),
                    (self.corner_pt.is_some(), ArtField::CornerPt),
                    (self.subpaths.is_some(), ArtField::Subpaths),
                    (self.fill_rule.is_some(), ArtField::FillRule),
                ] {
                    if given {
                        return not_for(field);
                    }
                }
                if let Some(field) = frame_field {
                    return not_for(field);
                }
                if let Some(new) = self.linked_frame {
                    *frame = new;
                }
                if let Some(new) = self.units {
                    *units = new;
                }
                if let Some(new) = self.segments {
                    *segments = new;
                }
                if let Some(new) = self.length_hint_pt {
                    *length_hint_pt = new;
                }
                if let Some(new) = self.bar_style {
                    *style = new;
                }
                if let Some(patch) = &self.label_font {
                    patch.apply(&mut label_format.font);
                }
                if let Some(new) = self.show_note {
                    label_format.show_note = new;
                }
            }
            ArtKind::Legend { frame, .. } => {
                for (given, field) in [
                    (self.size_pt.is_some(), ArtField::SizePt),
                    (self.corner_pt.is_some(), ArtField::CornerPt),
                    (self.subpaths.is_some(), ArtField::Subpaths),
                    (self.fill_rule.is_some(), ArtField::FillRule),
                    // A legend's font is its LegendChange's (#856).
                    (self.label_font.is_some(), ArtField::Font),
                ] {
                    if given {
                        return not_for(field);
                    }
                }
                if let Some(field) = frame_field {
                    return not_for(field);
                }
                if let Some(new) = self.linked_frame {
                    *frame = new;
                }
                if let Some(change) = &self.legend {
                    change.apply(&mut next.kind);
                }
            }
            ArtKind::NorthArrow {
                frame,
                mode,
                reference,
                style,
                size_pt,
                font,
            } => {
                for (given, field) in [
                    (self.size_pt.is_some(), ArtField::SizePt),
                    (self.corner_pt.is_some(), ArtField::CornerPt),
                    (self.subpaths.is_some(), ArtField::Subpaths),
                    (self.fill_rule.is_some(), ArtField::FillRule),
                ] {
                    if given {
                        return not_for(field);
                    }
                }
                if let Some(field) = frame_field {
                    return not_for(field);
                }
                if let Some(new) = self.linked_frame {
                    *frame = new;
                }
                if let Some(new) = self.north_mode {
                    *mode = new;
                }
                if let Some(new) = &self.north_reference {
                    reference.clone_from(new);
                }
                if let Some(new) = self.arrow_style {
                    *style = new;
                }
                if let Some(new) = self.arrow_size_pt {
                    *size_pt = new;
                }
                if let Some(patch) = &self.label_font {
                    patch.apply(font);
                }
            }
        }
        if self.runs.is_some()
            && let Some(base) = text_style::CharBase::of(&next)
            && let ArtKind::Text { content, runs, .. } = &mut next.kind
        {
            *runs = text_style::normalize_runs(content, std::mem::take(runs), &base)?;
        }
        next.validate()?;
        Ok(next)
    }

    /// The first styling field given (#867), which only text takes.
    fn styling_field(&self) -> Option<ArtField> {
        [
            (self.paragraph_style.is_some(), ArtField::ParagraphStyle),
            (self.overrides.is_some(), ArtField::Overrides),
            (self.runs.is_some(), ArtField::Runs),
            (self.leading_pt.is_some(), ArtField::LeadingPt),
            (self.space_before_pt.is_some(), ArtField::SpaceBeforePt),
            (self.space_after_pt.is_some(), ArtField::SpaceAfterPt),
            (self.indent_pt.is_some(), ArtField::IndentPt),
        ]
        .into_iter()
        .find_map(|(given, field)| given.then_some(field))
    }

    /// The text properties the patch sets by hand (#867): what becomes an
    /// override of a styled text.
    pub fn local_props(&self) -> Vec<TextProp> {
        let font = self.font.as_ref();
        [
            (font.is_some_and(|f| f.family.is_some()), TextProp::Font),
            (font.is_some_and(|f| f.size_pt.is_some()), TextProp::SizePt),
            (font.is_some_and(|f| f.weight.is_some()), TextProp::Weight),
            (font.is_some_and(|f| f.italic.is_some()), TextProp::Italic),
            (self.tracking_pt.is_some(), TextProp::TrackingPt),
            (self.fill.is_some(), TextProp::Fill),
            (self.leading_pt.is_some(), TextProp::LeadingPt),
            (self.align.is_some(), TextProp::Align),
            (self.space_before_pt.is_some(), TextProp::SpaceBeforePt),
            (self.space_after_pt.is_some(), TextProp::SpaceAfterPt),
            (self.indent_pt.is_some(), TextProp::IndentPt),
        ]
        .into_iter()
        .filter_map(|(given, prop)| given.then_some(prop))
        .collect()
    }
}

fn other(error: ArtError) -> CommandError {
    CommandError::Other(error.message)
}

fn page_not_found(id: PageId) -> CommandError {
    CommandError::Other(format!("page not found: {id}"))
}

pub(super) fn art_not_found(id: ArtId) -> CommandError {
    CommandError::Other(format!("artwork not found: {id}"))
}

pub(super) fn locked(node: &ArtNode) -> CommandError {
    CommandError::Other(format!("artwork “{}” is locked", node.name))
}

fn page_changes() -> ChangeSet {
    ChangeSet::document(ChangeFacet::Page)
}

/// Insert a page at `index` (clamped to the end; `None` appends).
#[derive(Debug)]
pub struct AddPage {
    pub page: Page,
    pub index: Option<usize>,
}

impl Command for AddPage {
    fn changes(&self) -> ChangeSet {
        page_changes()
    }

    fn label(&self) -> String {
        format!("Add page “{}”", self.page.name)
    }

    fn apply(&mut self, project: &mut Project) -> Result<(), CommandError> {
        crate::art::terrain_frame::check_insert(project, &self.page.items)?;
        if let Some(issue) =
            crate::art::page_links::validate_references(std::slice::from_ref(&self.page))
                .map_err(CommandError::Other)?
                .first()
        {
            return Err(CommandError::Other(format!(
                "“{}” needs target {} on its page",
                issue.name, issue.target
            )));
        }
        let index = self
            .index
            .unwrap_or(project.pages.len())
            .min(project.pages.len());
        let mut pages = project.pages.clone();
        pages.insert(index, self.page.clone());
        validate_pages(&pages).map_err(CommandError::Other)?;
        project.pages = pages;
        if self.page.items.iter().any(ArtNode::has_versioned_content) {
            project.refresh_schema_version();
        }
        self.index = Some(index);
        Ok(())
    }

    fn revert(&mut self, project: &mut Project) -> Result<(), CommandError> {
        let index = project
            .page_index(self.page.id)
            .ok_or_else(|| page_not_found(self.page.id))?;
        project.pages.remove(index);
        if self.page.items.iter().any(ArtNode::has_versioned_content) {
            project.refresh_schema_version();
        }
        Ok(())
    }
}

/// Change a page's setup ([`PagePatch`]); its artwork stays.
#[derive(Debug)]
pub struct SetPage {
    pub id: PageId,
    pub patch: PagePatch,
    /// The page as it was before.
    previous: Option<Page>,
}

impl SetPage {
    pub fn new(id: PageId, patch: PagePatch) -> Self {
        SetPage {
            id,
            patch,
            previous: None,
        }
    }
}

impl Command for SetPage {
    fn write_targets(&self) -> Vec<super::WriteTarget> {
        [
            ("name", self.patch.name.is_some()),
            ("size_pt", self.patch.size_pt.is_some()),
            ("margins_pt", self.patch.margins_pt.is_some()),
            ("bleed_pt", self.patch.bleed_pt.is_some()),
            ("guides", self.patch.guides.is_some()),
        ]
        .into_iter()
        .filter(|(_, changed)| *changed)
        .map(|(field, _)| super::WriteTarget {
            layer_id: None,
            path: format!("/pages/setup/{}/{field}", self.id),
        })
        .collect()
    }

    fn changes(&self) -> ChangeSet {
        page_changes()
    }

    fn label(&self) -> String {
        let name = match (&self.patch.name, &self.previous) {
            (Some(name), _) => name.as_str(),
            (None, Some(page)) => page.name.as_str(),
            (None, None) => "",
        };
        format!("Set up page “{name}”")
    }

    fn apply(&mut self, project: &mut Project) -> Result<(), CommandError> {
        let page = project
            .page_mut(self.id)
            .ok_or_else(|| page_not_found(self.id))?;
        let next = self.patch.apply_to(page).map_err(other)?;
        self.previous = Some(std::mem::replace(page, next));
        Ok(())
    }

    fn revert(&mut self, project: &mut Project) -> Result<(), CommandError> {
        let previous = self
            .previous
            .take()
            .ok_or_else(|| CommandError::Other("nothing to restore".into()))?;
        let page = project
            .page_mut(self.id)
            .ok_or_else(|| page_not_found(self.id))?;
        // Setup only: what is on the page is whatever the history left.
        let items = std::mem::take(&mut page.items);
        *page = Page { items, ..previous };
        Ok(())
    }
}

/// Remove a page with its artwork; revert puts it back where it was.
#[derive(Debug)]
pub struct RemovePage {
    pub id: PageId,
    removed: Option<(usize, Page)>,
}

impl RemovePage {
    pub fn new(id: PageId) -> Self {
        RemovePage { id, removed: None }
    }
}

impl Command for RemovePage {
    fn changes(&self) -> ChangeSet {
        page_changes()
    }

    fn label(&self) -> String {
        match &self.removed {
            Some((_, page)) => format!("Remove page “{}”", page.name),
            None => "Remove page".into(),
        }
    }

    fn apply(&mut self, project: &mut Project) -> Result<(), CommandError> {
        let index = project
            .page_index(self.id)
            .ok_or_else(|| page_not_found(self.id))?;
        if let Some(node) = super::art_group::locked_in(&project.pages[index].items) {
            return Err(locked(node));
        }
        if let Some(dep) = project.page_dependants(&project.pages[index]).first() {
            return Err(CommandError::Other(format!(
                "“{}” still uses “{}” on this page. Resolve its dependency before removal.",
                dep.name, dep.target_name
            )));
        }
        let versioned = project.pages[index]
            .items
            .iter()
            .any(ArtNode::has_versioned_content);
        self.removed = Some((index, project.pages.remove(index)));
        if versioned {
            project.refresh_schema_version();
        }
        Ok(())
    }

    fn revert(&mut self, project: &mut Project) -> Result<(), CommandError> {
        let (index, page) = self
            .removed
            .take()
            .ok_or_else(|| CommandError::Other("nothing to restore".into()))?;
        let versioned = page.items.iter().any(ArtNode::has_versioned_content);
        project.pages.insert(index.min(project.pages.len()), page);
        if versioned {
            project.refresh_schema_version();
        }
        Ok(())
    }
}

/// Put an artwork node on a page at `index` among its items (clamped to the
/// end; `None` puts it on top).
#[derive(Debug)]
pub struct AddArt {
    pub page: PageId,
    pub node: ArtNode,
    pub index: Option<usize>,
}

impl Command for AddArt {
    fn changes(&self) -> ChangeSet {
        page_changes()
    }

    fn label(&self) -> String {
        format!("Add {} “{}”", self.node.kind.noun(), self.node.name)
    }

    fn apply(&mut self, project: &mut Project) -> Result<(), CommandError> {
        self.node.validate().map_err(other)?;
        crate::art::terrain_frame::check_insert(project, std::slice::from_ref(&self.node))?;
        text_style::check_tree_links(&self.node, &project.text_styles).map_err(other)?;
        if project.art(self.node.id).is_some() {
            return Err(CommandError::Other(format!(
                "artwork id {} is already used",
                self.node.id
            )));
        }
        let page = project
            .page_mut(self.page)
            .ok_or_else(|| page_not_found(self.page))?;
        page.check_new_links(&self.node)
            .map_err(CommandError::Other)?;
        let existing = crate::art::group::count(&page.items);
        let incoming = crate::art::group::count(std::slice::from_ref(&self.node));
        if existing.saturating_add(incoming) > MAX_ITEMS_PER_PAGE {
            return Err(CommandError::Other(format!(
                "adding {incoming} artwork items would exceed the {MAX_ITEMS_PER_PAGE}-item limit on page “{}”",
                page.name
            )));
        }
        let index = self.index.unwrap_or(page.items.len()).min(page.items.len());
        page.items.insert(index, self.node.clone());
        if self.node.has_versioned_content() {
            project.refresh_schema_version();
        }
        self.index = Some(index);
        Ok(())
    }

    fn revert(&mut self, project: &mut Project) -> Result<(), CommandError> {
        let page = project
            .page_mut(self.page)
            .ok_or_else(|| page_not_found(self.page))?;
        let index = page
            .item_index(self.node.id)
            .ok_or_else(|| art_not_found(self.node.id))?;
        page.items.remove(index);
        if self.node.has_versioned_content() {
            project.refresh_schema_version();
        }
        Ok(())
    }
}

/// Change one artwork node ([`ArtPatch`]). Refused for a locked node.
#[derive(Debug)]
pub struct SetArt {
    pub id: ArtId,
    pub patch: ArtPatch,
    expand_shape: bool,
    previous: Option<ArtNode>,
    // Keep exact matrices for undo, avoiding a second inverse/rounding.
    bound: Vec<(ArtId, [f64; 6])>,
}

impl SetArt {
    pub fn new(id: ArtId, patch: ArtPatch) -> Self {
        SetArt {
            expand_shape: false,
            id,
            patch,
            previous: None,
            bound: Vec::new(),
        }
    }

    /// Keep expansion separate from general patch JSON. The validated
    /// replacement retains all node metadata and shares SetArt's lock,
    /// nested-group validation and exact undo path.
    pub fn expand_shape(id: ArtId) -> Self {
        Self {
            expand_shape: true,
            ..Self::new(id, ArtPatch::default())
        }
    }

    /// A snapshot moves with the frame box, never with its live view.
    /// Ancestor transforms already affect both siblings equally.
    fn follow_frame(
        &mut self,
        project: &mut Project,
        old: [f64; 6],
        new: [f64; 6],
    ) -> Result<(), CommandError> {
        use crate::art::transform::{compose, invert};
        let place = project
            .art_location(self.id)
            .ok_or_else(|| art_not_found(self.id))?;
        let siblings = project
            .page_mut(place.page)
            .expect("located page")
            .siblings_mut(place.parent())
            .expect("located siblings");
        let delta = compose(&new, &invert(&old).expect("validated rigid frame"));
        let mut changes = Vec::new();
        for (index, sibling) in siblings.iter().enumerate() {
            if sibling
                .provenance
                .as_ref()
                .is_some_and(|p| p.bound && p.frame == self.id)
            {
                if let Some(locked_node) = crate::art::group::find_locked(sibling) {
                    return Err(locked(locked_node));
                }
                let mut moved = sibling.clone();
                moved.transform = compose(&delta, &sibling.transform);
                moved.validate().map_err(other)?;
                changes.push((index, moved.transform));
            }
        }
        for (i, transform) in changes {
            self.bound.push((siblings[i].id, siblings[i].transform));
            siblings[i].transform = transform;
        }
        Ok(())
    }

    fn restore_bound(&mut self, project: &mut Project) {
        for (id, before) in self.bound.drain(..) {
            project.art_mut(id).expect("bound sibling").transform = before;
        }
    }
}

impl Command for SetArt {
    // Independent values on a leaf can be compensated separately (#912).
    // Keep a conservative subtree write for everything else, including
    // any operation with implicit effects on descendants or frame links.
    fn write_targets(&self) -> Vec<super::WriteTarget> {
        let path =
            if self.previous.as_ref().is_none_or(|node| {
                matches!(node.kind, ArtKind::Group { .. } | ArtKind::Frame { .. })
            }) {
                "/pages".to_string()
            } else {
                let root = format!("/pages/art/{}", self.id);
                let patch = &self.patch;
                let precise = ArtPatch {
                    name: patch.name.clone(),
                    visible: patch.visible,
                    transform: patch.transform,
                    fill: patch.fill.clone(),
                    font: patch.font.clone(),
                    align: patch.align,
                    tracking_pt: patch.tracking_pt,
                    ..Default::default()
                };
                if &precise == patch {
                    return [
                        ("name", patch.name.is_some()),
                        ("visible", patch.visible.is_some()),
                        ("transform", patch.transform.is_some()),
                        ("fill", patch.fill.is_some()),
                        ("font", patch.font.is_some()),
                        ("align", patch.align.is_some()),
                        ("tracking_pt", patch.tracking_pt.is_some()),
                    ]
                    .into_iter()
                    .filter(|(_, changed)| *changed)
                    .map(|(field, _)| super::WriteTarget {
                        layer_id: None,
                        path: format!("{root}/{field}"),
                    })
                    .collect();
                }
                root
            };
        vec![super::WriteTarget {
            layer_id: None,
            path,
        }]
    }

    fn changes(&self) -> ChangeSet {
        page_changes()
    }

    fn label(&self) -> String {
        if self.expand_shape {
            return "Expand to Path".into();
        }
        let name = match (&self.previous, &self.patch.name) {
            (Some(node), _) => node.name.as_str(),
            (None, Some(name)) => name.as_str(),
            (None, None) => "",
        };
        format!("Edit “{name}”")
    }

    fn apply(&mut self, project: &mut Project) -> Result<(), CommandError> {
        // Locked itself or in a locked group (#855).
        if let Some(node) = project.effective_lock(self.id) {
            return Err(locked(node));
        }
        let node = project.art(self.id).ok_or_else(|| art_not_found(self.id))?;
        let mut next = self
            .patch
            .apply_to(node, &project.swatches)
            .map_err(other)?;
        if self.expand_shape {
            next.kind = next.kind.expanded_shape().map_err(other)?;
            next.validate().map_err(other)?;
        }
        text_style::check_tree_links(&next, &project.text_styles).map_err(other)?;
        if next.kind.page_link() != node.kind.page_link() || self.patch.extent_indicators.is_some()
        {
            let (page_id, _) = project
                .locate_art(self.id)
                .ok_or_else(|| art_not_found(self.id))?;
            project
                .page(page_id)
                .ok_or_else(|| page_not_found(page_id))?
                .check_new_links(&next)
                .map_err(CommandError::Other)?;
        }
        if let ArtKind::Frame { .. } = &node.kind
            && node.transform != next.transform
        {
            self.follow_frame(project, node.transform, next.transform)?;
        }
        let node = project
            .art_mut(self.id)
            .ok_or_else(|| art_not_found(self.id))?;
        let reader_changed = self.patch.extent_indicators.is_some()
            || node.appearance.contains_surface_paint() != next.appearance.contains_surface_paint();
        let previous = std::mem::replace(node, next);
        // In a group, or a group: what is in the outermost group stays
        // within the bounds on the page (`art::group::check_nested`).
        let outermost = project.art_chain(self.id).and_then(|chain| {
            let nested = chain.len() > 1 || matches!(chain[0].kind, ArtKind::Group { .. });
            nested.then(|| chain[0].validate())
        });
        if let Some(Err(error)) = outermost {
            self.restore_bound(project);
            if let Some(node) = project.art_mut(self.id) {
                *node = previous;
            }
            return Err(other(error));
        }
        if reader_changed || self.expand_shape {
            project.refresh_schema_version();
        }
        self.previous = Some(previous);
        Ok(())
    }

    fn revert(&mut self, project: &mut Project) -> Result<(), CommandError> {
        let previous = self
            .previous
            .take()
            .ok_or_else(|| CommandError::Other("nothing to restore".into()))?;
        let node = project
            .art_mut(self.id)
            .ok_or_else(|| art_not_found(self.id))?;
        let reader_changed = self.patch.extent_indicators.is_some()
            || node.appearance.contains_surface_paint()
                != previous.appearance.contains_surface_paint();
        *node = previous;
        self.restore_bound(project);
        if reader_changed || self.expand_shape {
            project.refresh_schema_version();
        }
        Ok(())
    }
}

/// Lock or unlock an artwork node: the one edit a locked node takes.
#[derive(Debug)]
pub struct SetArtLock {
    pub id: ArtId,
    pub locked: bool,
    previous: Option<bool>,
    name: String,
}

impl SetArtLock {
    pub fn new(id: ArtId, locked: bool) -> Self {
        SetArtLock {
            id,
            locked,
            previous: None,
            name: String::new(),
        }
    }
}

impl Command for SetArtLock {
    fn changes(&self) -> ChangeSet {
        page_changes()
    }

    fn label(&self) -> String {
        let verb = if self.locked { "Lock" } else { "Unlock" };
        format!("{verb} “{}”", self.name)
    }

    fn apply(&mut self, project: &mut Project) -> Result<(), CommandError> {
        let node = project
            .art_mut(self.id)
            .ok_or_else(|| art_not_found(self.id))?;
        self.name = node.name.clone();
        self.previous = Some(std::mem::replace(&mut node.locked, self.locked));
        Ok(())
    }

    fn revert(&mut self, project: &mut Project) -> Result<(), CommandError> {
        let previous = self
            .previous
            .take()
            .ok_or_else(|| CommandError::Other("nothing to restore".into()))?;
        let node = project
            .art_mut(self.id)
            .ok_or_else(|| art_not_found(self.id))?;
        node.locked = previous;
        Ok(())
    }
}

/// Remove an artwork node, at the top level or inside a group, with what is
/// in it; revert puts it back where it was. Refused for a locked node, a
/// node in a locked group and a group holding a locked node (#855).
#[derive(Debug)]
pub struct RemoveArt {
    pub id: ArtId,
    /// Its page, the group it was in and its index among its siblings.
    removed: Option<(PageId, Option<ArtId>, usize, ArtNode)>,
}

impl RemoveArt {
    pub fn new(id: ArtId) -> Self {
        RemoveArt { id, removed: None }
    }
}

impl Command for RemoveArt {
    fn changes(&self) -> ChangeSet {
        page_changes()
    }

    fn label(&self) -> String {
        match &self.removed {
            Some((_, _, _, node)) => format!("Remove “{}”", node.name),
            None => "Remove artwork".into(),
        }
    }

    fn apply(&mut self, project: &mut Project) -> Result<(), CommandError> {
        let at = project
            .art_location(self.id)
            .ok_or_else(|| art_not_found(self.id))?;
        if let Some(node) = project.effective_lock(self.id) {
            return Err(locked(node));
        }
        let node = project.art(self.id).ok_or_else(|| art_not_found(self.id))?;
        if let Some(node) = super::art_group::locked_in(std::slice::from_ref(node)) {
            return Err(locked(node));
        }
        // A group's clip child goes only with the group, or after a release (#879).
        project
            .check_not_clipping(self.id)
            .map_err(CommandError::Other)?;
        let siblings = project
            .page_mut(at.page)
            .and_then(|p| p.siblings_mut(at.parent()))
            .ok_or_else(|| page_not_found(at.page))?;
        let node = siblings.remove(at.index);
        let versioned = node.has_versioned_content();
        self.removed = Some((at.page, at.parent(), at.index, node));
        if versioned {
            project.refresh_schema_version();
        }
        Ok(())
    }

    fn revert(&mut self, project: &mut Project) -> Result<(), CommandError> {
        let (page_id, parent, index, node) = self
            .removed
            .take()
            .ok_or_else(|| CommandError::Other("nothing to restore".into()))?;
        let siblings = project
            .page_mut(page_id)
            .and_then(|p| p.siblings_mut(parent))
            .ok_or_else(|| page_not_found(page_id))?;
        let versioned = node.has_versioned_content();
        siblings.insert(index.min(siblings.len()), node);
        if versioned {
            project.refresh_schema_version();
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::art::{Appearance, GuideAxis};
    use crate::command::History;
    use crate::style::Color;

    /// `p` with its revision zeroed, to compare content across commits.
    fn content(p: &Project) -> Project {
        Project {
            revision: 0,
            ..p.clone()
        }
    }

    fn rect(name: &str) -> ArtNode {
        let mut node = ArtNode::new(
            name,
            ArtKind::Rect {
                w: 50.0,
                h: 30.0,
                corner: 0.0,
            },
        );
        node.transform[4] = 20.0;
        node.transform[5] = 10.0;
        node.appearance = Appearance::fill(Paint::solid(Color::rgb(0xcc, 0x33, 0x33)));
        node
    }

    /// A project with two pages, the first holding two rectangles.
    fn sample() -> (Project, PageId, PageId, ArtId, ArtId) {
        let mut p = Project::new("Art");
        let mut first = Page::new("One", [595.0, 842.0]);
        let (a, b) = (rect("A"), rect("B"));
        let (a_id, b_id) = (a.id, b.id);
        first.items = vec![a, b];
        let second = Page::new("Two", [612.0, 792.0]);
        let (one, two) = (first.id, second.id);
        p.pages = vec![first, second];
        (p, one, two, a_id, b_id)
    }

    /// Both links used by a furniture retarget must refer to map frames.
    fn linked_frames(project: &mut Project, page: PageId) -> [ArtId; 2] {
        let items = &mut project.page_mut(page).unwrap().items;
        ["Overview", "Detail"].map(|name| {
            let frame = ArtNode::new(
                name,
                ArtKind::Frame {
                    w: 288.0,
                    h: 216.0,
                    view: crate::art::FrameView::fixed([10.0, 20.0], 25_000.0),
                    clip: true,
                },
            );
            let id = frame.id;
            items.push(frame);
            id
        })
    }

    /// Execute `cmd`, then check that undo restores `before` exactly, that
    /// redo restores the edited project exactly, and that the commit
    /// reports the page facet only; the edited project.
    fn round_trip(p: &mut Project, cmd: Box<dyn Command>) -> Project {
        let before = content(p);
        let mut h = History::new();
        h.execute(p, cmd).unwrap();
        let after = content(p);
        assert_ne!(after, before, "the command changed nothing");
        let committed = h.take_committed();
        assert_eq!(committed.len(), 1);
        assert_eq!(committed[0].changes, ChangeSet::document(ChangeFacet::Page));
        h.undo(p).unwrap();
        assert_eq!(content(p), before, "undo");
        h.redo(p).unwrap();
        assert_eq!(content(p), after, "redo");
        h.undo(p).unwrap();
        assert_eq!(content(p), before, "undo again");
        h.redo(p).unwrap();
        after
    }

    #[test]
    fn page_commands_apply_and_revert_exactly() {
        let (mut p, one, two, _, _) = sample();
        // Added in the middle, removed from there on undo.
        let page = Page::new("Middle", [100.0, 200.0]);
        let middle = page.id;
        let mut add = AddPage {
            page,
            index: Some(1),
        };
        assert_eq!(add.label(), "Add page “Middle”");
        add.apply(&mut p.clone()).unwrap();
        let after = round_trip(
            &mut p,
            Box::new(AddPage {
                page: add.page.clone(),
                index: Some(1),
            }),
        );
        assert_eq!(
            after.pages.iter().map(|p| p.id).collect::<Vec<_>>(),
            [one, middle, two]
        );
        // Setup changes; the artwork stays where it is.
        let patch = PagePatch {
            name: Some("Front".into()),
            size_pt: Some([842.0, 595.0]),
            margins_pt: Some([10.0, 20.0, 30.0, 40.0]),
            bleed_pt: Some(9.0),
            guides: Some(vec![Guide {
                axis: GuideAxis::Horizontal,
                position_pt: 100.0,
            }]),
        };
        let after = round_trip(&mut p, Box::new(SetPage::new(one, patch.clone())));
        let page = after.page(one).unwrap();
        assert_eq!(
            (page.name.as_str(), page.size_pt, page.bleed_pt),
            ("Front", [842.0, 595.0], 9.0)
        );
        assert_eq!(page.items.len(), 2);
        let mut set = SetPage::new(one, patch);
        assert_eq!(set.label(), "Set up page “Front”");
        // A patch that makes the page invalid changes nothing.
        let mut bad = SetPage::new(
            one,
            PagePatch {
                size_pt: Some([0.0, 1.0]),
                ..PagePatch::default()
            },
        );
        let before = p.clone();
        assert!(bad.apply(&mut p).is_err());
        assert_eq!(p, before);
        assert!(set.apply(&mut p).is_ok());
        set.revert(&mut p).unwrap();
        assert_eq!(p, before);
        // Removed with its artwork, put back at its index.
        let art = p.page(one).unwrap().items[0].id;
        let after = round_trip(&mut p, Box::new(RemovePage::new(one)));
        assert_eq!(after.pages.len(), 2);
        assert_eq!(after.locate_art(art), None, "its artwork went with it");
        assert_eq!(content(&p), after, "left redone");
        let mut missing = RemovePage::new(PageId::new());
        assert!(missing.apply(&mut p).is_err());
    }

    #[test]
    fn art_commands_apply_and_revert_exactly() {
        let (mut p, one, two, a, b) = sample();
        // On top by default, at an index when given.
        let c = rect("C");
        let c_id = c.id;
        let add = AddArt {
            page: one,
            node: c.clone(),
            index: Some(0),
        };
        assert_eq!(add.label(), "Add rectangle “C”");
        let after = round_trip(&mut p, Box::new(add));
        assert_eq!(
            after
                .page(one)
                .unwrap()
                .items
                .iter()
                .map(|n| n.id)
                .collect::<Vec<_>>(),
            [c_id, a, b]
        );
        // The same id twice, an invalid node and a missing page are refused.
        let before = p.clone();
        for mut cmd in [
            AddArt {
                page: two,
                node: c.clone(),
                index: None,
            },
            AddArt {
                page: PageId::new(),
                node: rect("D"),
                index: None,
            },
            AddArt {
                page: two,
                node: ArtNode::new(
                    "E",
                    ArtKind::Rect {
                        w: f64::NAN,
                        h: 1.0,
                        corner: 0.0,
                    },
                ),
                index: None,
            },
        ] {
            assert!(cmd.apply(&mut p).is_err());
            assert_eq!(p, before);
        }
        // Every field of a patch, one step.
        let patch = ArtPatch {
            name: Some("Renamed".into()),
            visible: Some(false),
            transform: Some([1.0, 0.0, 0.0, 1.0, 5.0, 6.0]),
            fill: Some(None),
            stroke: Some(Some(Color::BLACK.into())),
            stroke_width_pt: Some(2.0),
            size_pt: Some([7.0, 8.0]),
            corner_pt: Some(1.5),
            sides: None,
            points: None,
            inner: None,
            subpaths: None,
            fill_rule: None,
            content: None,
            font: None,
            align: None,
            tracking_pt: None,
            center: None,
            scale_denominator: None,
            rotation_deg: None,
            extent_indicators: None,
            clip: None,
            crs: None,
            fit_extent: None,
            frame: None,
            scope: None,
            separator: None,
            prefix: None,
            suffix: None,
            credits: None,
            crop_px: None,
            linked_frame: None,
            units: None,
            segments: None,
            length_hint_pt: None,
            bar_style: None,
            label_font: None,
            show_note: None,
            paragraph_style: None,
            overrides: None,
            runs: None,
            leading_pt: None,
            space_before_pt: None,
            space_after_pt: None,
            indent_pt: None,
            north_mode: None,
            north_reference: None,
            arrow_style: None,
            arrow_size_pt: None,
            legend: None,
        };
        let mut edit = SetArt::new(a, patch.clone());
        edit.apply(&mut p.clone()).unwrap();
        assert_eq!(edit.label(), "Edit “A”");
        let after = round_trip(&mut p, Box::new(SetArt::new(a, patch)));
        let node = after.art(a).unwrap();
        assert_eq!(node.name, "Renamed");
        assert!(!node.visible);
        assert_eq!(node.appearance.fill_paint(), None);
        let stroke = node.appearance.stroke().unwrap();
        assert_eq!(
            (stroke.paint().color(), stroke.width_pt()),
            (Color::BLACK, 2.0)
        );
        assert_eq!(
            node.kind,
            ArtKind::Rect {
                w: 7.0,
                h: 8.0,
                corner: 1.5
            }
        );
        // Removed, and back at its page and index.
        let after = round_trip(&mut p, Box::new(RemoveArt::new(b)));
        assert_eq!(after.locate_art(b), None);
        assert_eq!(p.locate_art(b), None);
        assert!(RemoveArt::new(ArtId::new()).apply(&mut p).is_err());
    }

    #[test]
    fn a_locked_node_refuses_every_edit_but_unlocking() {
        let (mut p, one, _, a, _) = sample();
        let mut lock = SetArtLock::new(a, true);
        lock.apply(&mut p.clone()).unwrap();
        assert_eq!(lock.label(), "Lock “A”");
        round_trip(&mut p, Box::new(SetArtLock::new(a, true)));
        assert!(p.art(a).unwrap().locked);
        let before = p.clone();
        let refused = |e: CommandError| assert!(e.to_string().contains("“A” is locked"), "{e}");
        refused(
            SetArt::new(
                a,
                ArtPatch {
                    visible: Some(false),
                    ..ArtPatch::default()
                },
            )
            .apply(&mut p)
            .unwrap_err(),
        );
        refused(RemoveArt::new(a).apply(&mut p).unwrap_err());
        refused(RemovePage::new(one).apply(&mut p).unwrap_err());
        assert_eq!(p, before, "nothing changed");
        let mut unlock = SetArtLock::new(a, false);
        unlock.apply(&mut p).unwrap();
        assert_eq!(unlock.label(), "Unlock “A”");
        assert!(!p.art(a).unwrap().locked);
        unlock.revert(&mut p).unwrap();
        assert_eq!(p, before);
    }

    #[test]
    fn patches_read_null_as_clear_and_refuse_unknown_fields() {
        let patch: ArtPatch =
            serde_json::from_str(r##"{"fill": null, "stroke": "#c33"}"##).unwrap();
        assert_eq!(patch.fill, Some(None));
        assert_eq!(
            patch.stroke,
            Some(Some(Color::rgb(0xcc, 0x33, 0x33).into()))
        );
        assert_eq!(patch.name, None);
        let empty: ArtPatch = serde_json::from_str("{}").unwrap();
        assert_eq!(empty, ArtPatch::default());
        assert!(serde_json::from_str::<ArtPatch>(r#"{"colour": "red"}"#).is_err());
        assert!(serde_json::from_str::<PagePatch>(r#"{"items": []}"#).is_err());
        assert_eq!(
            serde_json::to_value(&patch).unwrap(),
            serde_json::json!({"fill": null, "stroke": "#cc3333"})
        );
        // A width needs a stroke.
        let (p, _, _, a, _) = sample();
        let width = ArtPatch {
            stroke_width_pt: Some(3.0),
            ..ArtPatch::default()
        };
        assert!(
            width
                .apply_to(p.art(a).unwrap(), &[])
                .unwrap_err()
                .message
                .contains("no stroke")
        );
        // A new stroke is 1 pt unless the patch says.
        let stroke = ArtPatch {
            stroke: Some(Some(Color::WHITE.into())),
            ..ArtPatch::default()
        };
        let node = stroke.apply_to(p.art(a).unwrap(), &[]).unwrap();
        assert_eq!(
            node.appearance.stroke().unwrap().width_pt(),
            DEFAULT_STROKE_WIDTH_PT
        );
    }

    /// A path is added, its nodes replaced and its fill rule changed as one
    /// exact step each (#842); undo restores the previous nodes exactly,
    /// and a refused patch changes nothing.
    #[test]
    fn path_commands_replace_nodes_and_revert_exactly() {
        use crate::art::path::parse_svg_d;
        let (mut p, one, _, _, rect_id) = sample();
        let mut node = ArtNode::new(
            "Curve",
            ArtKind::Path {
                subpaths: parse_svg_d("M10 10 C40 0 60 40 90 10").unwrap(),
                fill_rule: FillRule::Nonzero,
            },
        );
        node.appearance = Appearance::none().with_stroke(Some(Stroke::solid(Color::BLACK, 1.0)));
        let id = node.id;
        let add = AddArt {
            page: one,
            node: node.clone(),
            index: None,
        };
        assert_eq!(add.label(), "Add path “Curve”");
        let after = round_trip(&mut p, Box::new(add));
        assert_eq!(after.art(id), Some(&node));
        let ring = parse_svg_d("M0 0 C0 -10 10 -10 10 0 C10 10 0 10 0 0 Z").unwrap();
        let patch = ArtPatch {
            subpaths: Some(ring.clone()),
            fill_rule: Some(FillRule::Evenodd),
            ..ArtPatch::default()
        };
        let before = p.clone();
        let after = round_trip(&mut p, Box::new(SetArt::new(id, patch)));
        assert_eq!(
            after.art(id).unwrap().kind,
            ArtKind::Path {
                subpaths: ring,
                fill_rule: FillRule::Evenodd
            }
        );
        // round_trip leaves the edit applied; undo puts the old nodes back.
        let mut h = History::new();
        h.execute(
            &mut p,
            Box::new(SetArt::new(
                id,
                ArtPatch {
                    name: Some("Again".into()),
                    ..ArtPatch::default()
                },
            )),
        )
        .unwrap();
        h.undo(&mut p).unwrap();
        assert_eq!(p.art(id), after.art(id));
        // Refused: an invalid node list, and fields of the other kind.
        let refused = |p: &mut Project, target: ArtId, patch: ArtPatch, field: ArtField| {
            let snapshot = p.clone();
            let node = p.art(target).unwrap().clone();
            assert_eq!(patch.apply_to(&node, &[]).unwrap_err().field, field);
            assert!(SetArt::new(target, patch).apply(p).is_err());
            assert_eq!(*p, snapshot, "nothing changed");
        };
        let one_node = vec![Subpath {
            closed: false,
            nodes: vec![crate::art::PathNode::corner(1, [0.0, 0.0])],
        }];
        refused(
            &mut p,
            id,
            ArtPatch {
                subpaths: Some(one_node),
                ..ArtPatch::default()
            },
            ArtField::Subpaths,
        );
        refused(
            &mut p,
            id,
            ArtPatch {
                size_pt: Some([1.0, 1.0]),
                ..ArtPatch::default()
            },
            ArtField::SizePt,
        );
        refused(
            &mut p,
            id,
            ArtPatch {
                corner_pt: Some(1.0),
                ..ArtPatch::default()
            },
            ArtField::CornerPt,
        );
        refused(
            &mut p,
            rect_id,
            ArtPatch {
                subpaths: Some(parse_svg_d("M0 0 L1 1").unwrap()),
                ..ArtPatch::default()
            },
            ArtField::Subpaths,
        );
        refused(
            &mut p,
            rect_id,
            ArtPatch {
                fill_rule: Some(FillRule::Evenodd),
                ..ArtPatch::default()
            },
            ArtField::FillRule,
        );
        assert_ne!(before, p);
    }

    /// #844: a frame's view, size and clip edit in one step and undo
    /// exactly; a frame field on a rectangle and a rectangle's corner on a
    /// frame are refused with their field; a turned view (#895) is one step
    /// that keeps its angle as given and undoes to 0 exactly, and a
    /// non-finite one changes nothing.
    #[test]
    fn frame_patches_apply_revert_and_refuse_other_kinds_fields() {
        use crate::art::FrameView;
        let (mut p, one, _, rect_id, _) = sample();
        let mut frame = ArtNode::new(
            "Map",
            ArtKind::Frame {
                w: 288.0,
                h: 216.0,
                view: FrameView::fixed([10.0, 20.0], 25_000.0),
                clip: true,
            },
        );
        frame.transform[4] = 56.0;
        let id = frame.id;
        let add = AddArt {
            page: one,
            node: frame,
            index: None,
        };
        assert_eq!(add.label(), "Add map frame “Map”");
        round_trip(&mut p, Box::new(add));
        let patch = ArtPatch {
            size_pt: Some([300.0, 200.0]),
            center: Some([11.0, 21.0]),
            scale_denominator: Some(50_000.0),
            rotation_deg: Some(0.0),
            clip: Some(false),
            ..ArtPatch::default()
        };
        let after = round_trip(&mut p, Box::new(SetArt::new(id, patch)));
        assert_eq!(
            after.art(id).unwrap().kind,
            ArtKind::Frame {
                w: 300.0,
                h: 200.0,
                view: FrameView::fixed([11.0, 21.0], 50_000.0),
                clip: false,
            }
        );
        let before = p.clone();
        let refused = |p: &mut Project, target: ArtId, patch: ArtPatch| {
            let mut cmd = SetArt::new(target, patch);
            let error = cmd.apply(p).unwrap_err().to_string();
            assert_eq!(*p, before);
            error
        };
        for patch in [
            ArtPatch {
                scale_denominator: Some(1.0e4),
                ..ArtPatch::default()
            },
            ArtPatch {
                clip: Some(true),
                ..ArtPatch::default()
            },
        ] {
            assert!(refused(&mut p, rect_id, patch).contains("rectangle"));
        }
        assert!(
            refused(
                &mut p,
                id,
                ArtPatch {
                    corner_pt: Some(1.0),
                    ..ArtPatch::default()
                }
            )
            .contains("corner_pt")
        );
        assert!(
            refused(
                &mut p,
                id,
                ArtPatch {
                    rotation_deg: Some(f64::NAN),
                    ..ArtPatch::default()
                }
            )
            .contains("finite")
        );
        let turned = round_trip(
            &mut p,
            Box::new(SetArt::new(
                id,
                ArtPatch {
                    rotation_deg: Some(390.0),
                    ..ArtPatch::default()
                },
            )),
        );
        let ArtKind::Frame { view, .. } = &turned.art(id).unwrap().kind else {
            unreachable!()
        };
        assert_eq!(view.rotation_deg, 390.0, "kept as given");
        let field = ArtPatch {
            scale_denominator: Some(0.0),
            ..ArtPatch::default()
        }
        .apply_to(before.art(id).unwrap(), &[])
        .unwrap_err()
        .field;
        assert_eq!(field, ArtField::ScaleDenominator);
    }

    /// #850: a frame CRS and a fit extent set, clear and undo exactly; a
    /// scale ends a fit at its centre; a fit with a centre or scale, and a
    /// centre alone while fitting, are refused; other kinds refuse both.
    #[test]
    fn frame_crs_and_fit_patches_apply_revert_and_refuse_mixed_policies() {
        use crate::art::{FrameScale, FrameView};
        let (mut p, one, _, rect_id, _) = sample();
        let frame = ArtNode::new(
            "Map",
            ArtKind::Frame {
                w: 200.0,
                h: 100.0,
                view: FrameView::fixed([10.0, 20.0], 25_000.0),
                clip: true,
            },
        );
        let id = frame.id;
        round_trip(
            &mut p,
            Box::new(AddArt {
                page: one,
                node: frame,
                index: None,
            }),
        );
        let view = |p: &Project| match &p.art(id).unwrap().kind {
            ArtKind::Frame { view, .. } => view.clone(),
            other => panic!("{other:?}"),
        };
        let fit = ArtPatch {
            crs: Some(Some(Crs::Epsg { code: 3035 })),
            fit_extent: Some(Some([0.0, 0.0, 4000.0, 1000.0])),
            ..ArtPatch::default()
        };
        let after = round_trip(&mut p, Box::new(SetArt::new(id, fit)));
        let v = view(&after);
        assert_eq!(v.crs, Some(Crs::Epsg { code: 3035 }));
        assert_eq!(
            v.scale_policy(),
            FrameScale::FitExtent(crate::geo::Bbox::new(0.0, 0.0, 4000.0, 1000.0))
        );
        // The fit sets the centre; the stored scale stays for later.
        assert_eq!((v.center, v.scale_denominator), ([2000.0, 500.0], 25_000.0));
        let fitted = after.clone();
        p = after;
        // A scale goes back to Fixed, centred where the fit was; null
        // clears the CRS.
        let back = ArtPatch {
            scale_denominator: Some(50_000.0),
            crs: Some(None),
            ..ArtPatch::default()
        };
        let fixed = round_trip(&mut p, Box::new(SetArt::new(id, back)));
        let v = view(&fixed);
        assert_eq!(v.scale_policy(), FrameScale::Fixed(50_000.0));
        assert_eq!((v.center, v.crs), ([2000.0, 500.0], None));
        // `fit_extent: null` goes back to the stored scale at the fit's
        // centre.
        let cleared = ArtPatch {
            fit_extent: Some(None),
            ..ArtPatch::default()
        }
        .apply_to(fitted.art(id).unwrap(), &[])
        .unwrap();
        let ArtKind::Frame { view: v, .. } = cleared.kind else {
            panic!()
        };
        assert_eq!(
            v,
            FrameView {
                crs: Some(Crs::Epsg { code: 3035 }),
                ..FrameView::fixed([2000.0, 500.0], 25_000.0)
            }
        );
        let refused = |patch: ArtPatch| {
            patch
                .apply_to(fitted.art(id).unwrap(), &[])
                .unwrap_err()
                .field
        };
        for patch in [
            ArtPatch {
                fit_extent: Some(Some([0.0, 0.0, 1.0, 1.0])),
                center: Some([0.0, 0.0]),
                ..ArtPatch::default()
            },
            ArtPatch {
                fit_extent: Some(Some([0.0, 0.0, 1.0, 1.0])),
                scale_denominator: Some(1e4),
                ..ArtPatch::default()
            },
            ArtPatch {
                fit_extent: Some(Some([1.0, 0.0, 1.0, 1.0])),
                ..ArtPatch::default()
            },
        ] {
            assert_eq!(refused(patch), ArtField::FitExtent);
        }
        assert_eq!(
            refused(ArtPatch {
                center: Some([0.0, 0.0]),
                ..ArtPatch::default()
            }),
            ArtField::Center,
            "a centre alone while the frame fits"
        );
        for (patch, field) in [
            (
                ArtPatch {
                    crs: Some(None),
                    ..ArtPatch::default()
                },
                ArtField::Crs,
            ),
            (
                ArtPatch {
                    fit_extent: Some(None),
                    ..ArtPatch::default()
                },
                ArtField::FitExtent,
            ),
        ] {
            let error = patch.apply_to(p.art(rect_id).unwrap(), &[]).unwrap_err();
            assert_eq!(error.field, field);
            assert!(error.message.contains("rectangle"), "{error}");
        }
        // The JSON: null is an explicit clear, absence no change.
        let json: ArtPatch =
            serde_json::from_str(r#"{"crs": null, "fit_extent": [0, 0, 1, 2]}"#).unwrap();
        assert_eq!(json.crs, Some(None));
        assert_eq!(json.fit_extent, Some(Some([0.0, 0.0, 1.0, 2.0])));
        let none: ArtPatch = serde_json::from_str("{}").unwrap();
        assert_eq!((none.crs, none.fit_extent), (None, None));
    }

    /// #874: an image's crop and size edit in one step and undo exactly; a
    /// crop on a rectangle and a corner on an image are refused with their
    /// field; a crop outside the pixels changes nothing.
    #[test]
    fn image_patches_apply_revert_and_refuse_other_kinds_fields() {
        let (mut p, one, _, rect_id, _) = sample();
        let image = ArtNode::new(
            "Photo",
            ArtKind::Image {
                asset: "photo.png".into(),
                sha256: "0".repeat(64),
                px: [100, 50],
                crop_px: [0.0, 0.0, 100.0, 50.0],
                w: 200.0,
                h: 100.0,
                profile: Some("sRGB IEC61966-2.1".into()),
                link: None,
                source_name: "photo.png".into(),
            },
        );
        let id = image.id;
        let add = AddArt {
            page: one,
            node: image,
            index: None,
        };
        assert_eq!(add.label(), "Add image “Photo”");
        round_trip(&mut p, Box::new(add));
        let patch = ArtPatch {
            crop_px: Some([10.0, 5.0, 50.0, 25.0]),
            size_pt: Some([100.0, 50.0]),
            ..ArtPatch::default()
        };
        let after = round_trip(&mut p, Box::new(SetArt::new(id, patch)));
        let ArtKind::Image { crop_px, w, h, .. } = &after.art(id).unwrap().kind else {
            panic!()
        };
        assert_eq!((*crop_px, *w, *h), ([10.0, 5.0, 50.0, 25.0], 100.0, 50.0));
        let before = p.clone();
        let refused = |p: &mut Project, target: ArtId, patch: ArtPatch| {
            let mut cmd = SetArt::new(target, patch);
            let error = cmd.apply(p).unwrap_err().to_string();
            assert_eq!(*p, before);
            error
        };
        let crop = |c: [f64; 4]| ArtPatch {
            crop_px: Some(c),
            ..ArtPatch::default()
        };
        assert!(refused(&mut p, rect_id, crop([0.0, 0.0, 1.0, 1.0])).contains("crop_px"));
        assert!(refused(&mut p, id, crop([60.0, 0.0, 50.0, 50.0])).contains("crop"));
        let corner = ArtPatch {
            corner_pt: Some(1.0),
            ..ArtPatch::default()
        };
        assert!(refused(&mut p, id, corner).contains("corner_pt"));
        let clip = ArtPatch {
            clip: Some(false),
            ..ArtPatch::default()
        };
        assert!(refused(&mut p, id, clip).contains("clip"));
    }

    /// #853: a scale bar's own fields set and revert exactly; every other
    /// kind refuses them, and a scale bar refuses other kinds' geometry.
    #[test]
    fn scale_bar_patches_apply_revert_and_refuse_other_kinds_fields() {
        use crate::art::{FontSpec, ScaleLabelFormat};
        let (mut p, one, _, rect_id, _) = sample();
        let [original, replacement] = linked_frames(&mut p, one);
        let mut bar = ArtNode::new(
            "Scale",
            ArtKind::ScaleBar {
                frame: original,
                units: ScaleUnits::Metric,
                segments: 4,
                length_hint_pt: 113.0,
                style: ScaleBarStyle::Alternating,
                label_format: ScaleLabelFormat {
                    font: FontSpec::new("Helvetica", 8.0),
                    show_note: true,
                },
            },
        );
        bar.appearance = crate::art::Appearance::fill(Paint::solid(Color::BLACK));
        let id = bar.id;
        let add = AddArt {
            page: one,
            node: bar,
            index: None,
        };
        assert_eq!(add.label(), "Add scale bar “Scale”");
        round_trip(&mut p, Box::new(add));
        let patch = ArtPatch {
            linked_frame: Some(replacement),
            units: Some(ScaleUnits::Imperial),
            segments: Some(2),
            length_hint_pt: Some(200.0),
            bar_style: Some(ScaleBarStyle::Ticks),
            label_font: Some(FontPatch {
                size_pt: Some(10.0),
                ..FontPatch::default()
            }),
            show_note: Some(false),
            ..ArtPatch::default()
        };
        let after = round_trip(&mut p, Box::new(SetArt::new(id, patch)));
        assert_eq!(
            after.art(id).unwrap().kind,
            ArtKind::ScaleBar {
                frame: replacement,
                units: ScaleUnits::Imperial,
                segments: 2,
                length_hint_pt: 200.0,
                style: ScaleBarStyle::Ticks,
                label_format: ScaleLabelFormat {
                    font: FontSpec::new("Helvetica", 10.0),
                    show_note: false,
                },
            }
        );
        let error = |target: ArtId, patch: ArtPatch| {
            patch
                .apply_to(after.art(target).unwrap(), &[])
                .unwrap_err()
                .field
        };
        for (patch, field) in [
            (
                ArtPatch {
                    segments: Some(3),
                    ..ArtPatch::default()
                },
                ArtField::Segments,
            ),
            (
                ArtPatch {
                    linked_frame: Some(id),
                    ..ArtPatch::default()
                },
                ArtField::LinkedFrame,
            ),
            (
                ArtPatch {
                    label_font: Some(FontPatch::default()),
                    ..ArtPatch::default()
                },
                ArtField::Font,
            ),
        ] {
            assert_eq!(error(rect_id, patch), field);
        }
        for (patch, field) in [
            (
                ArtPatch {
                    size_pt: Some([1.0, 1.0]),
                    ..ArtPatch::default()
                },
                ArtField::SizePt,
            ),
            (
                ArtPatch {
                    clip: Some(true),
                    ..ArtPatch::default()
                },
                ArtField::Clip,
            ),
            (
                ArtPatch {
                    content: Some("x".into()),
                    ..ArtPatch::default()
                },
                ArtField::Content,
            ),
            (
                ArtPatch {
                    segments: Some(0),
                    ..ArtPatch::default()
                },
                ArtField::Segments,
            ),
            (
                ArtPatch {
                    transform: Some([2.0, 0.0, 0.0, 2.0, 0.0, 0.0]),
                    ..ArtPatch::default()
                },
                ArtField::Transform,
            ),
        ] {
            assert_eq!(error(id, patch), field);
        }
    }

    /// #865: a north arrow's own fields, its link and its label font set
    /// and revert exactly; every other kind refuses the arrow's fields, a
    /// rectangle refuses the link, and an arrow refuses a scale bar's.
    #[test]
    fn north_arrow_patches_apply_revert_and_refuse_other_kinds_fields() {
        use crate::art::{FontSpec, GeoPoint};
        let (mut p, one, _, rect_id, _) = sample();
        let [original, replacement] = linked_frames(&mut p, one);
        let mut arrow = ArtNode::new(
            "North",
            ArtKind::NorthArrow {
                frame: original,
                mode: NorthMode::True,
                reference: NorthReference::FrameCentre,
                style: NorthArrowStyle::Arrow,
                size_pt: 40.0,
                font: FontSpec::new("Helvetica", 10.0),
            },
        );
        arrow.appearance = crate::art::Appearance::fill(Paint::solid(Color::BLACK));
        let id = arrow.id;
        let add = AddArt {
            page: one,
            node: arrow,
            index: None,
        };
        assert_eq!(add.label(), "Add north arrow “North”");
        round_trip(&mut p, Box::new(add));
        let point = NorthReference::Point(GeoPoint {
            crs: Crs::WGS84,
            x: 11.0,
            y: 47.0,
        });
        let patch = ArtPatch {
            linked_frame: Some(replacement),
            north_mode: Some(NorthMode::Grid),
            north_reference: Some(point.clone()),
            arrow_style: Some(NorthArrowStyle::Split),
            arrow_size_pt: Some(60.0),
            label_font: Some(FontPatch {
                size_pt: Some(12.0),
                ..FontPatch::default()
            }),
            ..ArtPatch::default()
        };
        let after = round_trip(&mut p, Box::new(SetArt::new(id, patch)));
        assert_eq!(
            after.art(id).unwrap().kind,
            ArtKind::NorthArrow {
                frame: replacement,
                mode: NorthMode::Grid,
                reference: point,
                style: NorthArrowStyle::Split,
                size_pt: 60.0,
                font: FontSpec::new("Helvetica", 12.0),
            }
        );
        // Only the mode changes: one step, the rest of the node as it was.
        let mut q = after.clone();
        let grid = round_trip(
            &mut q,
            Box::new(SetArt::new(
                id,
                ArtPatch {
                    north_mode: Some(NorthMode::True),
                    ..ArtPatch::default()
                },
            )),
        );
        let (mut was, now) = (after.art(id).unwrap().clone(), grid.art(id).unwrap());
        if let ArtKind::NorthArrow { mode, .. } = &mut was.kind {
            *mode = NorthMode::True;
        }
        assert_eq!(&was, now);
        let error = |target: ArtId, patch: ArtPatch| {
            patch
                .apply_to(after.art(target).unwrap(), &[])
                .unwrap_err()
                .field
        };
        for (patch, field) in [
            (
                ArtPatch {
                    north_mode: Some(NorthMode::Grid),
                    ..ArtPatch::default()
                },
                ArtField::NorthMode,
            ),
            (
                ArtPatch {
                    arrow_size_pt: Some(3.0),
                    ..ArtPatch::default()
                },
                ArtField::ArrowSizePt,
            ),
            (
                ArtPatch {
                    linked_frame: Some(id),
                    ..ArtPatch::default()
                },
                ArtField::LinkedFrame,
            ),
        ] {
            assert_eq!(error(rect_id, patch), field);
        }
        for (patch, field) in [
            (
                ArtPatch {
                    segments: Some(3),
                    ..ArtPatch::default()
                },
                ArtField::Segments,
            ),
            (
                ArtPatch {
                    size_pt: Some([1.0, 1.0]),
                    ..ArtPatch::default()
                },
                ArtField::SizePt,
            ),
            (
                ArtPatch {
                    center: Some([0.0, 0.0]),
                    ..ArtPatch::default()
                },
                ArtField::Center,
            ),
            (
                ArtPatch {
                    arrow_size_pt: Some(0.0),
                    ..ArtPatch::default()
                },
                ArtField::ArrowSizePt,
            ),
            (
                ArtPatch {
                    transform: Some([2.0, 0.0, 0.0, 2.0, 0.0, 0.0]),
                    ..ArtPatch::default()
                },
                ArtField::Transform,
            ),
        ] {
            assert_eq!(error(id, patch), field);
        }
    }
}
