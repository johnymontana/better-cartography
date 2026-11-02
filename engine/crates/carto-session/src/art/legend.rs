//! Dynamic legends on pages (#856): add a legend that lists the style rules
//! of a map frame's layers with real symbol samples, read it back with its
//! entries, and change it. Each edit is one undo step through `AddArt` or
//! `SetArt`; the CLI (`carto art add legend`, `carto art get`, `carto art
//! set`), the FFI (`Engine.page_legend_add`, `_get`, `_set`) and the
//! `page.legend.*` rows call these.
//!
//! A legend stores the frame it reads, its entries policy, columns, maximum
//! column height, heading and typography; its entries are derived from the
//! frame's layers and styles when it is drawn or read
//! (`carto_render::page::legend`), never stored, so a rule added to a
//! layer's style is listed by the next read or export.
//!
//! The link is checked here, where the page is known: the frame must be a
//! map frame on the legend's page, or the value is refused at `/frame` with
//! `range`. Removing a frame a legend is linked to is `art.tree.remove`'s
//! `linked` choice, as for a scale bar. `art.node.set` refuses a legend's
//! own fields, which are `page.legend.set`'s.

use carto_core::Appearance;
use carto_core::art::legend::{
    DEFAULT_LEGEND_COLUMNS, DEFAULT_LEGEND_FONT, DEFAULT_LEGEND_FONT_SIZE_PT,
};
use carto_core::art::{
    ArtField, ArtId, ArtKind, ArtNode, AttributionTextStyle, FontSpec, IDENTITY, LegendChange,
    LegendPolicy, PageId, Paint, TextAlign, group,
};
use carto_core::color::PaintRef;
use carto_core::command::{AddArt, ArtPatch, FontPatch, SetArt};
use carto_render::page::legend::LegendLayout;
use serde::{Deserialize, Deserializer, Serialize};

use super::{ArtRecord, DEFAULT_TEXT_FILL, parse_art_id, refused};
use crate::{Session, SessionError, ValidationProblem};

/// A new legend: the map frame it lists and where its top-left corner goes
/// on the page, and optionally its name, entries policy, columns, maximum
/// column height, heading, font, alignment, tracking, ink and position
/// among the page's items.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LegendSpec {
    /// "Legend <n>" when absent.
    #[serde(default)]
    pub name: Option<String>,
    /// The id of the map frame it lists, on the same page.
    pub frame: String,
    /// `[x, y]` of the legend's top-left corner from the trim box's
    /// top-left, y down, in points.
    pub at_pt: [f64; 2],
    /// `all_rules` (when absent) or `visible_in_frame`.
    #[serde(default)]
    pub entries_policy: Option<LegendPolicy>,
    /// 1 to 6; 1 when absent.
    #[serde(default)]
    pub columns: Option<u8>,
    /// The tallest a column may be, heading included, in points; no limit
    /// when absent.
    #[serde(default)]
    pub max_height_pt: Option<f64>,
    /// The heading, lines separated by `\n`; none when absent or blank.
    #[serde(default)]
    pub heading: Option<String>,
    /// The labels' font; Helvetica 8 pt when absent. The heading is set
    /// in it at 1.2 × and bold.
    #[serde(default)]
    pub font: Option<FontSpec>,
    /// Where the heading sits over the entries; `left` when absent.
    #[serde(default)]
    pub align: Option<TextAlign>,
    /// Extra advance after each character, in points; 0 when absent.
    #[serde(default)]
    pub tracking_pt: Option<f64>,
    /// The ink of the labels and heading; black when absent.
    #[serde(default)]
    pub fill: Option<PaintRef>,
    /// Zero-based position among the page's items (bottom first); on top
    /// when absent.
    #[serde(default)]
    pub index: Option<usize>,
}

/// `Some(None)` for an explicit JSON `null`, `None` for an absent field.
fn double_option<'de, D, T>(d: D) -> Result<Option<Option<T>>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(d).map(Some)
}

/// A change to a legend; absent fields are unchanged. Its position, name
/// and ink are `art.node.set`'s.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LegendPatch {
    /// Another map frame on the legend's page to list.
    #[serde(default)]
    pub frame: Option<String>,
    #[serde(default)]
    pub entries_policy: Option<LegendPolicy>,
    #[serde(default)]
    pub columns: Option<u8>,
    /// The tallest a column may be, in points, or `null` for no limit.
    #[serde(default, deserialize_with = "double_option")]
    pub max_height_pt: Option<Option<f64>>,
    /// The heading, or `null` (or a blank string) for none.
    #[serde(default, deserialize_with = "double_option")]
    pub heading: Option<Option<String>>,
    /// The fields given replace the font's own.
    #[serde(default)]
    pub font: Option<FontPatch>,
    #[serde(default)]
    pub align: Option<TextAlign>,
    #[serde(default)]
    pub tracking_pt: Option<f64>,
}

/// A legend as `page.legend.get` reports it: its record and its entries as
/// laid out from its frame now. Without its frame the layout's fields are
/// absent and `warning` says why.
#[derive(Debug, Clone, PartialEq, Serialize, schemars::JsonSchema)]
pub struct LegendRecord {
    #[serde(flatten)]
    pub record: ArtRecord,
    /// The map frame it lists.
    pub frame_id: ArtId,
    /// `entries` (each with its `id`: `layer_id`, `rule_index` and
    /// `rule_name`, its `label`, `sample_kind` and box), `entry_count`,
    /// `overflow`, `columns_used`, `rows_per_column`, `local_bounds_pt` and
    /// `diagnostics`.
    #[serde(flatten)]
    pub layout: Option<LegendLayout>,
    /// Why there is no layout; the legend is not drawn.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub warning: Option<String>,
}

/// A length in points, or `null` for none: `page.legend.set`'s
/// `max_height_pt`.
pub(super) struct LengthOrNone;

impl schemars::JsonSchema for LengthOrNone {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "LengthOrNone".into()
    }

    fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({
            "description": "A length in points, or null for none.",
            "type": ["number", "null"],
        })
    }
}

/// A heading, or `null` for none: `page.legend.set`'s `heading`.
pub(super) struct HeadingOrNone;

impl schemars::JsonSchema for HeadingOrNone {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "HeadingOrNone".into()
    }

    fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({
            "description": "A heading, lines separated by \\n, or null (or a blank string) for none.",
            "type": ["string", "null"],
        })
    }
}

fn problem(path: &str, code: &str, message: impl Into<String>) -> SessionError {
    SessionError::Validation(vec![ValidationProblem {
        path: path.into(),
        code: code.into(),
        message: message.into(),
    }])
}

/// A blank heading is none.
fn heading_of(text: Option<String>) -> Option<String> {
    text.filter(|h| !h.trim().is_empty())
}

/// The laid-out box of legend `node` in its own space among its page's
/// `items`; `None` for another kind or a legend without its frame. What
/// records, hit tests and selection use.
pub(crate) fn local_box(
    project: &carto_core::Project,
    node: &ArtNode,
    items: &[ArtNode],
) -> Option<[f64; 4]> {
    match carto_render::page::legend::layout(project, node, items)? {
        Ok(laid) => Some(laid.local_bounds_pt),
        Err(_) => None,
    }
}

/// Refuse an `art.node.set` patch (`Session::set_art`) that gives a
/// legend's own fields: they are `page.legend.set`'s.
pub(super) fn refuse_legend_fields(patch: &ArtPatch) -> Result<(), SessionError> {
    match &patch.legend {
        None => Ok(()),
        Some(_) => Err(problem(
            "/legend",
            "range",
            "a legend's entries policy, columns, maximum height, heading and typography are \
             changed by page.legend.set",
        )),
    }
}

impl Session {
    /// The map frame `id` names, when it is one on page `page`; otherwise a
    /// `range` refusal at `at`.
    fn legend_frame_on(&self, page: PageId, id: &str, at: &str) -> Result<ArtId, SessionError> {
        let not_frame = |why: String| {
            problem(
                at,
                "range",
                format!("a legend lists a map frame on its page; {why}"),
            )
        };
        let frame = parse_art_id(id).map_err(|_| not_frame(format!("{id:?} is not an id")))?;
        match self.project.page(page).and_then(|p| p.art(frame)) {
            Some(n) if matches!(n.kind, ArtKind::Frame { .. }) => Ok(frame),
            Some(n) => Err(not_frame(format!(
                "“{}” ({frame}) is a {}",
                n.name,
                n.kind.noun()
            ))),
            None => Err(not_frame(format!("{frame} is not on its page"))),
        }
    }

    /// Refuse a legend `node` on page `page` whose frame is not a map frame
    /// there, at `/frame`; nothing for another kind.
    pub(crate) fn check_legend_link(
        &self,
        page: PageId,
        node: &ArtNode,
    ) -> Result<(), SessionError> {
        match node.kind {
            ArtKind::Legend { frame, .. } => self
                .legend_frame_on(page, &frame.to_string(), "/frame")
                .map(|_| ()),
            _ => Ok(()),
        }
    }

    /// Put a legend on a page, linked to a map frame there, as one undo
    /// step, and return it with its entries.
    pub fn add_legend(
        &mut self,
        page_id: &str,
        spec: LegendSpec,
    ) -> Result<LegendRecord, SessionError> {
        let page = self.existing_page(page_id)?;
        let frame = self.legend_frame_on(page, &spec.frame, "/frame")?;
        let name = match spec.name.as_deref().map(str::trim) {
            Some(name) => name.to_string(),
            None => {
                let legends = self
                    .project
                    .pages
                    .iter()
                    .flat_map(|p| group::all_nodes(&p.items))
                    .filter(|n| matches!(n.kind, ArtKind::Legend { .. }))
                    .count();
                format!("Legend {}", legends + 1)
            }
        };
        let mut node = ArtNode::new(
            name,
            ArtKind::Legend {
                overrides: Default::default(),
                frame,
                entries_policy: spec.entries_policy.unwrap_or_default(),
                columns: spec.columns.unwrap_or(DEFAULT_LEGEND_COLUMNS),
                max_height_pt: spec.max_height_pt,
                heading: heading_of(spec.heading),
                text_style: AttributionTextStyle {
                    font: spec.font.unwrap_or_else(|| {
                        FontSpec::new(DEFAULT_LEGEND_FONT, DEFAULT_LEGEND_FONT_SIZE_PT)
                    }),
                    align: spec.align.unwrap_or_default(),
                    tracking_pt: spec.tracking_pt.unwrap_or(0.0),
                },
            },
        );
        let [x, y] = spec.at_pt;
        let mut transform = IDENTITY;
        (transform[4], transform[5]) = (x, y);
        node.transform = transform;
        node.appearance = Appearance::fill(
            self.resolve_paint(spec.fill.as_ref(), ArtField::Fill)?
                .unwrap_or_else(|| Paint::solid(DEFAULT_TEXT_FILL)),
        );
        node.validate().map_err(|e| refused("/legend", e))?;
        let id = node.id;
        self.execute_art_command(Box::new(AddArt {
            page,
            node,
            index: spec.index,
        }))?;
        self.legend_get(&id.to_string())
    }

    /// One legend with its entries as laid out from its frame now. A node
    /// of another kind is refused at `/art_id`.
    pub fn legend_get(&self, art_id: &str) -> Result<LegendRecord, SessionError> {
        let record = self.art_get(art_id)?;
        let ArtKind::Legend { frame, .. } = record.node.kind else {
            return Err(problem(
                "/art_id",
                "type",
                format!(
                    "artwork “{}” is a {}, not a legend",
                    record.node.name,
                    record.node.kind.noun()
                ),
            ));
        };
        let items = self.page_items_of(record.node.id);
        let (layout, warning) =
            match carto_render::page::legend::layout(&self.project, &record.node, items) {
                Some(Ok(laid)) => (Some(laid), None),
                Some(Err(e)) => (None, Some(e.0)),
                None => (None, None),
            };
        Ok(LegendRecord {
            record,
            frame_id: frame,
            layout,
            warning,
        })
    }

    /// Change a legend's frame, entries policy, columns, maximum height,
    /// heading or typography as one undo step ([`LegendPatch`]); `false`,
    /// and no step, when nothing changes. Refused for a locked node, a node
    /// that is not a legend, a frame that is not a map frame on its page and
    /// a value out of range, with nothing changed.
    pub fn set_legend(&mut self, art_id: &str, patch: LegendPatch) -> Result<bool, SessionError> {
        let record = self.legend_get(art_id)?;
        let id = record.record.node.id;
        self.check_art_unlocked(id)?;
        let page = record.record.page_id;
        let linked_frame = patch
            .frame
            .as_deref()
            .map(|f| self.legend_frame_on(page, f, "/frame"))
            .transpose()?;
        let change = LegendChange {
            overrides: None,
            entries_policy: patch.entries_policy,
            columns: patch.columns,
            max_height_pt: patch.max_height_pt,
            heading: patch.heading.map(heading_of),
            font: patch.font.filter(|f| !f.is_empty()),
            align: patch.align,
            tracking_pt: patch.tracking_pt,
        };
        let patch = ArtPatch {
            linked_frame,
            legend: (!change.is_empty()).then_some(change),
            ..ArtPatch::default()
        };
        let node = &record.record.node;
        let next = patch
            .apply_to(node, &self.project.swatches)
            .map_err(|e| refused("", e))?;
        if next == *node {
            return Ok(false);
        }
        self.execute_art_command(Box::new(SetArt::new(id, patch)))?;
        Ok(true)
    }
}

mod overrides;
pub use overrides::{LegendOverrideAction, LegendOverridesRecord};

#[cfg(test)]
mod tests;
