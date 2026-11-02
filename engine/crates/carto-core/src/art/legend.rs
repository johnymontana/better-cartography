//! The dynamic legend (#856, parent #60): a page item linked to one map
//! frame that lists the style rules of the layers that frame shows, each
//! with a sample drawn by the map's own symbol drawer.
//!
//! # Model
//!
//! A legend stores only what the cartographer chose: the frame it reads
//! (`frame`, an [`ArtId`] on the same page), which entries it lists
//! (`entries_policy`), how many columns it flows into (`columns`), the
//! tallest a column may be (`max_height_pt`), an optional `heading` (lines
//! separated by `\n`), typography (`text_style`) and manual entry edits
//! (`overrides`, keyed by the immutable ID of each edit). Its source entries are
//! never stored: they are derived from the linked frame's layers and their
//! styles each time the legend is drawn or read
//! (`carto_render::page::legend`), so a rule added with `carto style set`
//! is listed by the next export and a rule removed is gone.
//!
//! Each entry is identified by [`LegendEntryId`]: the layer's id, the rule's
//! index in its style and the rule's name. An override retains this source
//! locator as it follows a rule, or detaches for explicit reconciliation.
//!
//! [`LegendPolicy::AllRules`] lists every rule of every vector layer the
//! frame shows (groups flattened, in drawing order) whatever its visibility
//! and scale range; [`LegendPolicy::VisibleInFrame`] only the layers drawn
//! at the frame's scale and visibility and the rules whose scale range holds
//! the frame's scale. A single-band raster layer's colour ramp is one entry
//! drawn as a bar.
//!
//! # Geometry
//!
//! In the node's own space (page points, y down, ADR 0015) the legend's
//! top-left corner is `(0, 0)`. With `f` the font size, the heading, when
//! there is one, is set at `1.2 f` and bold above the entries; each entry is
//! a sample box `2 f` × `1.25 f` ([`geometry`]), a gap of `0.5 f` and its
//! label, rows `1.65 f` apart; entries flow column-major, `ceil(n /
//! columns)` to a column, columns `1.5 f` apart. A column is at most
//! `max_height_pt` tall (heading included): entries that do not fit are
//! reported, never dropped silently. The labels' widths take the shaper,
//! so the node's box here is its origin, as a point text's is its anchor
//! ([`bounds`]); `carto_render::page::legend` has the laid-out box, which
//! records, hit tests and selection use.
//!
//! The labels and heading are drawn in the node's fill (none, nothing
//! drawn, as a scale bar); the samples in their symbols' own paints. A
//! legend takes no stroke. Its transform is rigid: it may be moved and
//! turned, not scaled or reflected, since a scaled legend would no longer
//! show its symbols at their size. It is resized by its font size and
//! columns.
//!
//! # JSON
//!
//! ```json
//! {"type": "legend", "frame": "6f1c…", "entries_policy": "all_rules", "columns": 1,
//!  "heading": "Legend",
//!  "text_style": {"font": {"family": "Helvetica", "size_pt": 8.0}, "align": "left",
//!                 "tracking_pt": 0.0}}
//! ```
//!
//! `entries_policy` and `columns` are `all_rules` and 1 when absent;
//! `max_height_pt` and `heading` none.

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Deserializer, Serialize};

use super::attribution::{AttributionTextStyle, disallowed_char};
use super::{Appearance, ArtError, ArtField, ArtKind, MAX_ART_EXTENT_PT, TextAlign};
use crate::command::FontPatch;
use crate::display_list::BlendMode;
use crate::project::LayerId;

/// The most columns a legend flows into.
pub const MAX_LEGEND_COLUMNS: u8 = 6;
/// A new legend's columns when none are given.
pub const DEFAULT_LEGEND_COLUMNS: u8 = 1;
/// The longest heading, in bytes.
pub const MAX_HEADING_BYTES: usize = 1024;
/// The most entries a legend lists; the rest are reported as not fitting.
pub const MAX_LEGEND_ENTRIES: usize = 256;
/// A new legend's font family when none is given.
pub const DEFAULT_LEGEND_FONT: &str = "Helvetica";
/// A new legend's font size when none is given, in points.
pub const DEFAULT_LEGEND_FONT_SIZE_PT: f64 = 8.0;

pub(super) const fn default_columns() -> u8 {
    DEFAULT_LEGEND_COLUMNS
}

/// Which entries a legend lists.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum LegendPolicy {
    /// Every rule of every vector layer of the frame, and every single-band
    /// raster ramp, whatever its visibility and scale range.
    #[default]
    AllRules,
    /// The layers drawn at the frame's scale and visibility, and the rules
    /// whose scale range holds the frame's scale.
    VisibleInFrame,
}

impl LegendPolicy {
    pub const ALL: [LegendPolicy; 2] = [LegendPolicy::AllRules, LegendPolicy::VisibleInFrame];

    pub const fn name(self) -> &'static str {
        match self {
            LegendPolicy::AllRules => "all_rules",
            LegendPolicy::VisibleInFrame => "visible_in_frame",
        }
    }
}

impl fmt::Display for LegendPolicy {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

impl FromStr for LegendPolicy {
    type Err = String;
    /// `all_rules` (or `all`) and `visible_in_frame` (or `visible`).
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().replace('-', "_").as_str() {
            "all_rules" | "all" => Ok(LegendPolicy::AllRules),
            "visible_in_frame" | "visible" => Ok(LegendPolicy::VisibleInFrame),
            other => Err(format!(
                "unknown entries policy {other:?}; one of all_rules (all), visible_in_frame \
                 (visible)"
            )),
        }
    }
}

/// One legend entry's stable identity: the layer, the rule's index in the
/// layer's style and the rule's name (a raster ramp's is index 0 and the
/// layer's name). What manual overrides (#886) key on.
#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(deny_unknown_fields)]
pub struct LegendEntryId {
    pub layer_id: LayerId,
    pub rule_index: usize,
    pub rule_name: String,
}

/// Stable identities of manual edits, including retained edits whose rule was removed.
/// The source locator follows a provable style rename or move independently of this key.
pub type LegendOverrideId = uuid::Uuid;
pub type LegendOverrides = std::collections::BTreeMap<LegendOverrideId, LegendEntryOverride>;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LegendEntryOverride {
    pub entry: LegendEntryId,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub detached: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub order: Option<u32>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub hidden: bool,
}

pub(super) fn validate_overrides(overrides: &LegendOverrides) -> Result<(), ArtError> {
    let fail = |reason| ArtError::new(ArtField::LegendOverrides, reason);
    let mut active = std::collections::BTreeSet::new();
    for edit in overrides.values() {
        if !edit.detached && !active.insert(&edit.entry) {
            return Err(fail("two edits target the same legend entry"));
        }
        if let Some(label) = &edit.label
            && (label.trim().is_empty()
                || label.len() > MAX_HEADING_BYTES
                || label.chars().any(char::is_control))
        {
            return Err(fail(
                "a legend label must be one nonblank line of at most 1024 bytes",
            ));
        }
    }
    Ok(())
}

impl LegendEntryOverride {
    /// Preserve a same-name rule across moves, or a rename in place when
    /// both complete lists establish that no rule shifted into its slot.
    /// Ambiguous replacements require an explicit reconciliation.
    pub(crate) fn follow_style(
        &mut self,
        before: &[crate::style::Rule],
        after: &[crate::style::Rule],
    ) {
        if self.detached {
            return;
        }
        let index = self.entry.rule_index;
        let name = self.entry.rule_name.as_str();
        let Some(old) = before.get(index).filter(|r| r.name == name) else {
            self.detached = true;
            return;
        };
        let mut same = after.iter().enumerate().filter(|(_, r)| r.name == name);
        let first = same.next();
        let next = if let Some((position, _)) = first {
            if same.next().is_none() && before.iter().filter(|r| r.name == name).count() == 1 {
                Some(position)
            } else {
                // Duplicate names have no identity of their own. An unchanged
                // unique rule still identifies its row when another duplicate
                // is removed or the rules move.
                let mut exact = after.iter().enumerate().filter(|(_, rule)| *rule == old);
                let position = exact.next().map(|(i, _)| i);
                if before.iter().filter(|rule| *rule == old).count() == 1 && exact.next().is_none()
                {
                    position
                } else if before == after {
                    Some(index)
                } else {
                    None
                }
            }
        } else if before.len() == after.len() {
            let candidate = &after[index];
            (candidate.filter == old.filter
                && candidate.symbol == old.symbol
                && candidate.min_scale == old.min_scale
                && candidate.max_scale == old.max_scale
                && !before.iter().any(|r| r.name == candidate.name)
                && after.iter().filter(|r| r.name == candidate.name).count() == 1)
                .then_some(index)
        } else {
            None
        };
        match next {
            Some(position) => {
                self.entry.rule_index = position;
                self.entry.rule_name.clone_from(&after[position].name);
            }
            None => self.detached = true,
        }
    }
}

/// Where a legend's parts are in its own space, from its font size `f`
/// (see the module documentation), in points.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LegendGeometry {
    /// A sample box's width: `2 f`.
    pub sample_w: f64,
    /// A sample box's height: `1.25 f`.
    pub sample_h: f64,
    /// Between a sample and its label: `0.5 f`.
    pub label_gap: f64,
    /// From one row's top to the next's: `1.65 f`.
    pub row_pitch: f64,
    /// Between columns: `1.5 f`.
    pub column_gap: f64,
    /// The heading's size: `1.2 f`.
    pub heading_size: f64,
    /// Below the heading's last line: `0.5 f`.
    pub heading_gap: f64,
    /// A label's baseline below its row's top: the sample's middle plus
    /// `0.35 f`, which centres a cap height on the sample.
    pub label_baseline: f64,
}

/// [`LegendGeometry`] of a legend whose labels are `size_pt`.
pub fn geometry(size_pt: f64) -> LegendGeometry {
    let f = size_pt;
    let sample_h = 1.25 * f;
    LegendGeometry {
        sample_w: 2.0 * f,
        sample_h,
        label_gap: 0.5 * f,
        row_pitch: 1.65 * f,
        column_gap: 1.5 * f,
        heading_size: 1.2 * f,
        heading_gap: 0.5 * f,
        label_baseline: sample_h / 2.0 + 0.35 * f,
    }
}

/// Columns 1 to [`MAX_LEGEND_COLUMNS`]; a maximum height more than 0 and at
/// most [`MAX_ART_EXTENT_PT`]; a heading 1 to [`MAX_HEADING_BYTES`] bytes
/// without control characters but tab, line feed and carriage return; a
/// valid font and tracking (as a text's, `ArtField::Font*`). The link
/// itself (a map frame on the same page) is checked by `carto_session`,
/// which sees the page.
pub(super) fn validate(
    columns: u8,
    max_height_pt: Option<f64>,
    heading: Option<&str>,
    text_style: &AttributionTextStyle,
) -> Result<(), ArtError> {
    if !(1..=MAX_LEGEND_COLUMNS).contains(&columns) {
        return Err(ArtError::new(
            ArtField::Columns,
            format!("a legend has 1 to {MAX_LEGEND_COLUMNS} columns, not {columns}"),
        ));
    }
    if let Some(h) = max_height_pt
        && !(h.is_finite() && h > 0.0 && h <= MAX_ART_EXTENT_PT)
    {
        return Err(ArtError::new(
            ArtField::MaxHeightPt,
            format!(
                "a legend's maximum height must be more than 0 and at most {MAX_ART_EXTENT_PT} \
                 pt, not {h}"
            ),
        ));
    }
    if let Some(heading) = heading {
        if heading.trim().is_empty() || heading.len() > MAX_HEADING_BYTES {
            return Err(ArtError::new(
                ArtField::Heading,
                format!(
                    "a legend's heading is 1 to {MAX_HEADING_BYTES} bytes of text (null for \
                     none), not {} bytes",
                    heading.len()
                ),
            ));
        }
        if let Some(c) = disallowed_char(heading) {
            return Err(ArtError::new(
                ArtField::Heading,
                format!(
                    "the heading must not contain the control character U+{:04X}",
                    u32::from(c)
                ),
            ));
        }
    }
    // The font and tracking are a text's: one check, `text::validate`'s,
    // with a content and an anchor that always pass.
    super::text::validate(
        heading.unwrap_or("Legend"),
        &text_style.font,
        text_style.tracking_pt,
        [0.0, 0.0],
    )
}

/// A legend is drawn in its fill (labels and heading; nothing without one,
/// as a scale bar): at most one fill slot, opaque, normal and enabled, and
/// no stroke. The error is at the slot that asks for more.
pub(super) fn check_appearance(appearance: &Appearance) -> Result<(), ArtError> {
    for (i, slot) in appearance.slots().iter().enumerate() {
        let refused = |field, what: &str| {
            Err(ArtError::in_slot(
                i,
                field,
                format!("a legend takes one fill colour, its ink, {what}"),
            ))
        };
        if !slot.kind.is_fill() {
            return refused(ArtField::SlotKind, "and no stroke");
        }
        if i > 0 {
            return refused(ArtField::SlotKind, "not several");
        }
        if slot.opacity != 1.0 {
            return refused(ArtField::SlotOpacity, "fully opaque");
        }
        if slot.blend != BlendMode::Normal {
            return refused(ArtField::SlotBlend, "with the normal blend");
        }
        if !slot.enabled {
            return refused(ArtField::SlotEnabled, "enabled");
        }
    }
    Ok(())
}

/// A legend's transform is a rotation and a translation: a scale or a
/// reflection would show its symbols at another size than the map's.
pub(super) fn validate_transform(t: &[f64; 6]) -> Result<(), ArtError> {
    let [a, b, c, d, _, _] = *t;
    let rigid =
        (a - d).abs() <= 1e-9 && (b + c).abs() <= 1e-9 && (a * a + b * b - 1.0).abs() <= 1e-9;
    if rigid {
        return Ok(());
    }
    Err(ArtError::new(
        ArtField::Transform,
        format!(
            "a legend may be moved and turned but not scaled or reflected (its transform's \
             linear part is {a}, {b}, {c}, {d}); change its font size or columns to resize it"
        ),
    ))
}

/// The origin: its entries' size takes the project and the shaper
/// (`carto_render::page::legend` lays it out).
pub(super) fn bounds() -> [f64; 4] {
    [0.0, 0.0, 0.0, 0.0]
}

/// `Some(None)` for an explicit JSON `null`, `None` for an absent field.
fn double_option<'de, D, T>(d: D) -> Result<Option<Option<T>>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(d).map(Some)
}

/// A change to a legend's own fields; absent fields are left as they are.
/// Its link is [`ArtPatch::linked_frame`](crate::command::ArtPatch), as a
/// scale bar's.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct LegendChange {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub overrides: Option<LegendOverrides>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub entries_policy: Option<LegendPolicy>,
    /// 1 to 6.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub columns: Option<u8>,
    /// The tallest a column may be, in points, or `null` for no limit.
    #[serde(
        deserialize_with = "double_option",
        skip_serializing_if = "Option::is_none"
    )]
    pub max_height_pt: Option<Option<f64>>,
    /// The heading, lines separated by `\n`, or `null` for none.
    #[serde(
        deserialize_with = "double_option",
        skip_serializing_if = "Option::is_none"
    )]
    pub heading: Option<Option<String>>,
    /// The fields given replace the font's own.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub font: Option<FontPatch>,
    /// Where the heading sits over the entries.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub align: Option<TextAlign>,
    /// Extra advance after each character of the labels and heading.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tracking_pt: Option<f64>,
}

impl LegendChange {
    pub fn is_empty(&self) -> bool {
        *self == LegendChange::default()
    }

    /// Apply the change to legend `kind`; nothing for another kind.
    pub(crate) fn apply(&self, kind: &mut ArtKind) {
        let ArtKind::Legend {
            overrides,
            entries_policy,
            columns,
            max_height_pt,
            heading,
            text_style,
            ..
        } = kind
        else {
            return;
        };
        if let Some(new) = &self.overrides {
            overrides.clone_from(new);
        }
        if let Some(new) = self.entries_policy {
            *entries_policy = new;
        }
        if let Some(new) = self.columns {
            *columns = new;
        }
        if let Some(new) = self.max_height_pt {
            *max_height_pt = new;
        }
        if let Some(new) = &self.heading {
            heading.clone_from(new);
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
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::art::{ArtId, ArtNode, FontSpec, Paint};
    use crate::style::Color;

    fn style() -> AttributionTextStyle {
        AttributionTextStyle {
            font: FontSpec::new("Helvetica", 8.0),
            align: TextAlign::Left,
            tracking_pt: 0.0,
        }
    }

    fn legend(frame: ArtId) -> ArtKind {
        ArtKind::Legend {
            overrides: Default::default(),
            frame,
            entries_policy: LegendPolicy::AllRules,
            columns: 1,
            max_height_pt: None,
            heading: Some("Legend".into()),
            text_style: style(),
        }
    }

    #[test]
    fn a_legend_round_trips_as_documented_json_and_defaults_its_options() {
        let frame = ArtId::new();
        let json = serde_json::to_value(legend(frame)).unwrap();
        assert_eq!(
            json,
            serde_json::json!({"type": "legend", "frame": frame.to_string(),
                "entries_policy": "all_rules", "columns": 1, "heading": "Legend",
                "text_style": {"font": {"family": "Helvetica", "size_pt": 8.0, "weight": 400,
                    "italic": false}, "align": "left", "tracking_pt": 0.0}})
        );
        let back: ArtKind = serde_json::from_value(json).unwrap();
        assert_eq!(back, legend(frame));
        let short: ArtKind = serde_json::from_value(serde_json::json!({"type": "legend",
            "frame": frame.to_string(), "heading": "Legend",
            "text_style": {"font": {"family": "Helvetica", "size_pt": 8}}}))
        .unwrap();
        assert_eq!(short, legend(frame));
        assert_eq!(short.linked_frame(), Some(frame));
        assert_eq!(short.kind_name(), "legend");
        assert_eq!(short.noun(), "legend");
        // Entries are never stored: a field the model does not have is
        // refused, not dropped.
        let stored: Result<ArtKind, _> = serde_json::from_value(serde_json::json!({
            "type": "legend", "frame": frame.to_string(),
            "text_style": {"font": {"family": "H", "size_pt": 8}}, "entries": []}));
        assert!(stored.is_err());
        assert_eq!(
            "visible".parse::<LegendPolicy>(),
            Ok(LegendPolicy::VisibleInFrame)
        );
        assert_eq!(
            " All-Rules".parse::<LegendPolicy>(),
            Ok(LegendPolicy::AllRules)
        );
        assert!(
            "some"
                .parse::<LegendPolicy>()
                .unwrap_err()
                .contains("all_rules")
        );
        assert_eq!(
            serde_json::to_value(LegendPolicy::VisibleInFrame).unwrap(),
            "visible_in_frame"
        );
    }

    #[test]
    fn values_are_bounded_the_transform_is_rigid_and_the_legend_takes_one_fill() {
        let mut node = ArtNode::new("Legend", legend(ArtId::new()));
        node.appearance = Appearance::fill(Paint::solid(Color::BLACK));
        node.transform = [1.0, 0.0, 0.0, 1.0, 100.0, 200.0];
        node.validate().unwrap();
        assert_eq!(node.local_bounds(), [0.0; 4]);
        assert_eq!(node.page_bounds(), [100.0, 200.0, 100.0, 200.0]);
        let (c, s) = (30f64.to_radians().cos(), 30f64.to_radians().sin());
        node.transform = [c, s, -s, c, 100.0, 200.0];
        node.validate().unwrap();
        for t in [
            [2.0, 0.0, 0.0, 2.0, 0.0, 0.0],
            [-1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
            [1.0, 0.0, 0.5, 1.0, 0.0, 0.0],
        ] {
            node.transform = t;
            assert_eq!(node.validate().unwrap_err().field, ArtField::Transform);
        }
        node.transform = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];
        let error = |change: LegendChange| {
            let mut n = node.clone();
            change.apply(&mut n.kind);
            n.validate().unwrap_err().field
        };
        let columns = |c| LegendChange {
            columns: Some(c),
            ..LegendChange::default()
        };
        assert_eq!(error(columns(0)), ArtField::Columns);
        assert_eq!(error(columns(7)), ArtField::Columns);
        for h in [0.0, -1.0, f64::NAN, MAX_ART_EXTENT_PT * 2.0] {
            assert_eq!(
                error(LegendChange {
                    max_height_pt: Some(Some(h)),
                    ..LegendChange::default()
                }),
                ArtField::MaxHeightPt
            );
        }
        for heading in [" ", "a\u{7}b", &"x".repeat(MAX_HEADING_BYTES + 1)] {
            assert_eq!(
                error(LegendChange {
                    heading: Some(Some(heading.to_string())),
                    ..LegendChange::default()
                }),
                ArtField::Heading
            );
        }
        assert_eq!(
            error(LegendChange {
                font: Some(FontPatch {
                    size_pt: Some(0.0),
                    ..FontPatch::default()
                }),
                ..LegendChange::default()
            }),
            ArtField::FontSizePt
        );
        // A heading of two lines, no limit and no heading are fine.
        for change in [
            LegendChange {
                heading: Some(Some("Trails\n2026".into())),
                ..LegendChange::default()
            },
            LegendChange {
                heading: Some(None),
                max_height_pt: Some(Some(100.0)),
                columns: Some(6),
                entries_policy: Some(LegendPolicy::VisibleInFrame),
                align: Some(TextAlign::Center),
                tracking_pt: Some(0.5),
                ..LegendChange::default()
            },
        ] {
            let mut n = node.clone();
            change.apply(&mut n.kind);
            n.validate().unwrap();
        }
        let mut stroked = node.clone();
        stroked.appearance = node
            .appearance
            .clone()
            .with_stroke(Some(crate::art::Stroke::solid(Color::BLACK, 1.0)));
        assert_eq!(stroked.validate().unwrap_err().field, ArtField::SlotKind);
        // Its items take the project, which the page compiler draws.
        assert!(node.kind.to_items(&node.appearance).is_empty());
    }

    #[test]
    fn a_change_reads_null_as_clearing_and_absent_as_unchanged() {
        let change: LegendChange =
            serde_json::from_value(serde_json::json!({"heading": null, "max_height_pt": 40}))
                .unwrap();
        assert_eq!(change.heading, Some(None));
        assert_eq!(change.max_height_pt, Some(Some(40.0)));
        assert_eq!(change.columns, None);
        assert!(LegendChange::default().is_empty());
        assert!(
            serde_json::from_value::<LegendChange>(serde_json::json!({"entries": []})).is_err()
        );
    }

    #[test]
    fn the_geometry_follows_the_font_size() {
        let g = geometry(10.0);
        assert_eq!((g.sample_w, g.sample_h), (20.0, 12.5));
        assert!((g.row_pitch - 16.5).abs() < 1e-12);
        assert!(g.row_pitch > g.sample_h);
        assert!((g.label_baseline - 9.75).abs() < 1e-12);
    }
}
