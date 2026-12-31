//! Pages and their artwork (#837): list, add, set up and remove pages, and
//! add, edit, lock and remove artwork on them. Each edit is one undo step
//! through a `carto_core::command::art` command; the CLI (`carto page`,
//! `carto art`), the FFI (`Engine.page_*`, `Engine.art_*`) and the `page.*`
//! and `art.*` capability rows all call these methods.

use carto_core::Appearance;
use carto_core::art::{
    ArtError, ArtField, ArtId, ArtKind, ArtNode, Guide, IDENTITY, Page, PageId, Paint, Stroke,
};
use carto_core::color::PaintRef;
use carto_core::command::{
    AddArt, AddPage, ArtPatch, Command, DEFAULT_STROKE_WIDTH_PT, PagePatch, RemovePage, SetArt,
    SetArtLock, SetPage,
};
use serde::{Deserialize, Serialize};

pub use carto_core::art::PageSize;

use crate::{Session, SessionError};

mod shape;
pub use shape::{ShapeSpec, ShapeType};
mod osborne;
pub use osborne::FireFinderPlacement;

mod snap;
pub use snap::{GuideEdit, SnapRequest, SnapResult, SnapSettings, SnapSource, SnapTarget};

// Bézier paths (#842).
mod path;
pub use path::{PageNode, PathNodes, PathRecord, PathSpec};
// Point text (#845).
mod text;
pub use text::{
    DEFAULT_TEXT_FILL, LayoutFrame, TextAlign, TextLayout, TextLine, TextPatch, TextRecord,
    TextSpec, VAlign,
};

// Map frames (#844).
pub(crate) mod frame;
mod page_lifecycle;
pub use frame::{FramePatch, FrameRecord, FrameScalePolicy, FrameSpec};
pub use page_lifecycle::{PageDependencies, PageDisposition};
// Frame overrides and the locator frame (#859).
mod frame_overrides;
pub use frame_overrides::{ADD_LOCATOR_FRAME, FrameOverrideRow, FrameOverrides};
// Editable artwork clipboard (#908).
mod clipboard;
pub use clipboard::ArtworkCopy;
// Graticules and projected grids of a map frame (#872).
mod frame_grid;
/// The grid tests' sessions, for the `page.frame_grid.*` conformance tests.
#[cfg(test)]
pub(crate) use frame_grid::tests as frame_grid_tests;
pub use frame_grid::{FrameGridRow, FrameGrids};

// Appearance stacks of fill and stroke slots (#866).
mod appearance;
pub use appearance::{
    AppearanceEdit, AppearanceRecord, SlotKindName, SlotPatch, SlotSpec, StrokeAlignRequest,
};
// Drop shadows and blurs (#885).
mod effects;
pub use effects::{
    EffectEdit, EffectKindName, EffectPatch, EffectRecord, EffectSpec, LayerEffectRecord,
};

// Attribution blocks (#884).
pub(crate) mod attribution;
/// The attribution tests' synthetic sessions and source records (D-3), for
/// the `page.attribution.*` conformance tests.
#[cfg(test)]
pub(crate) use attribution::tests as attribution_tests;
pub use attribution::{
    AttributionCode, AttributionDiagnostic, AttributionPatch, AttributionRecord,
    AttributionRegeneration, AttributionSource, AttributionSpec, CreditOrigin,
};
// Placed images (#874).
pub(crate) mod image_links;
pub use image_links::{
    ImageLinkInventory, ImageLinkRow, ImageUser, LinkObservation, LinkStatus, LinkedFile,
};
mod image;
pub use image::{
    DEFAULT_IMAGE_PPI, ImageDetails, ImagePatch, ImageRecord, ImageSpec, MAX_IMAGE_FILE_BYTES,
};
// Frame-linked scale bars (#853).
mod scale_bar;
pub use scale_bar::{LinkedArt, ScaleBarPatch, ScaleBarRecord, ScaleBarSpec};
// Paragraph and character styles (#867).
mod typography;
pub use typography::{TypographyEdit, TypographySelection};
mod text_style;
pub use text_style::{
    ResolvedStyle, TextRunRecord, TextStyleLink, TextStyleProps, TextStyleRecord, TextStyleSpec,
    TextStyleUpdate,
};

// Frame-linked north arrows (#865).
mod north_arrow;
pub use north_arrow::{NorthArrowPatch, NorthArrowRecord, NorthArrowSpec, NorthReferenceSpec};

// Dynamic legends (#856).
mod legend;
pub(crate) use legend::local_box as legend_local_box;
pub use legend::{
    LegendOverrideAction, LegendOverridesRecord, LegendPatch, LegendRecord, LegendSpec,
};

/// A new page: its trim size and, optionally, its name, margins, bleed and
/// position among the pages.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PageSpec {
    /// "Page <n>" when absent.
    #[serde(default)]
    pub name: Option<String>,
    /// `[width, height]`, in points.
    pub size_pt: [f64; 2],
    /// `[top, right, bottom, left]`, in points; none when absent.
    #[serde(default)]
    pub margins_pt: Option<[f64; 4]>,
    #[serde(default)]
    pub bleed_pt: Option<f64>,
    /// Zero-based position among the pages; the end when absent.
    #[serde(default)]
    pub index: Option<usize>,
}

/// One page as `page.tree.list` reports it: its setup and how many items
/// it holds, without the artwork itself (`art.tree.list` has that).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct PageSummary {
    pub id: PageId,
    /// Zero-based position among the pages.
    pub index: usize,
    pub name: String,
    pub size_pt: [f64; 2],
    pub margins_pt: [f64; 4],
    pub bleed_pt: f64,
    pub guides: Vec<Guide>,
    pub item_count: usize,
}

/// A new rectangle: its top-left corner on the page and its size, in
/// points, and optionally its name, corner radius, fill, stroke and
/// position among the page's items.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RectSpec {
    /// "Rectangle <n>" when absent.
    #[serde(default)]
    pub name: Option<String>,
    /// `[x, y]` of the top-left corner from the trim box's top-left, y down.
    pub at_pt: [f64; 2],
    /// `[w, h]`.
    pub size_pt: [f64; 2],
    #[serde(default)]
    pub corner_pt: Option<f64>,
    /// A colour (a hex, or a CMYK or spot object) or a document swatch
    /// (#854); none when absent.
    #[serde(default)]
    pub fill: Option<PaintRef>,
    /// Given like `fill`; none when absent.
    #[serde(default)]
    pub stroke: Option<PaintRef>,
    /// The stroke's width; 1 pt when a stroke colour is given without it.
    #[serde(default)]
    pub stroke_width_pt: Option<f64>,
    /// Zero-based position among the page's items (bottom first); on top
    /// when absent.
    #[serde(default)]
    pub index: Option<usize>,
}

/// One artwork node and where it is, as `art.tree.list` and `art.node.get`
/// report it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ArtRecord {
    pub page_id: PageId,
    /// Zero-based position of its page among the pages.
    pub page_index: usize,
    /// Zero-based position among its siblings, bottom first: the page's
    /// items, or the children of the group it is in (`parent_id`, #855).
    pub index: usize,
    pub node: ArtNode,
    /// `[min_x, min_y, max_x, max_y]` of the node's geometry on the page,
    /// through its transform, in points: exact (a path's curve extremes,
    /// not its control points), without the stroke's width (#842). A
    /// text's is the box the label shaper sets its glyphs in (its layout's
    /// `page_bounds_pt`, #845), its anchor when nothing is drawn. A group's
    /// is the union of its children's (#855); a node inside a group is
    /// measured through the group's transform, on the page.
    pub bounds_pt: [f64; 4],
    /// The group the node is in; `null` at the page's top level (#855).
    /// `art.tree.list` lists a group's children after it, depth first.
    #[serde(default)]
    pub parent_id: Option<ArtId>,
}

impl ArtRecord {
    /// The record of a node of `page` inside group `parent_id`, whose
    /// transform to the page is `parent` (the identity at the top level).
    fn nested(
        project: &carto_core::Project,
        page: &Page,
        page_index: usize,
        index: usize,
        node: &ArtNode,
        parent_id: Option<ArtId>,
        parent: &[f64; 6],
    ) -> ArtRecord {
        ArtRecord {
            page_id: page.id,
            page_index,
            index,
            bounds_pt: shaped_bounds_in(project, node, parent, &page.items),
            node: node.clone(),
            parent_id,
        }
    }
}

/// `[min_x, min_y, max_x, max_y]` on the page of a node inside a group
/// whose transform to the page is `parent` (the identity at the top level),
/// as its record's `bounds_pt` reports it: its exact geometry through
/// `parent · node` ([`ArtNode::bounds_through`]), or for a text the box the
/// label shaper sets its glyphs in (its anchor when nothing is drawn; an
/// area text's box is its box); a group's is the union of its children's
/// (#855), a clipping group's its clip's (#879), a legend's its laid-out
/// box (#856, its origin without its frame). Records, alignment and the
/// default transform origin (#846) all use this one box. `items` are the
/// page's, in `project`.
pub(crate) fn shaped_bounds_in(
    project: &carto_core::Project,
    node: &ArtNode,
    parent: &[f64; 6],
    items: &[ArtNode],
) -> [f64; 4] {
    let t = carto_core::art::transform::compose(parent, &node.transform);
    match &node.kind {
        ArtKind::Legend { .. } => match legend::local_box(project, node, items) {
            Some(b) => carto_core::art::transformed_box(&t, b),
            None => node.bounds_through(&t),
        },
        // An attribution block is set as point text (#884).
        ArtKind::Text { .. } | ArtKind::Attribution { .. } => {
            carto_render::art_text::layout(&with_transform(node, t), items)
                .and_then(|l| l.page_bounds_pt)
                .unwrap_or_else(|| node.bounds_through(&t))
        }
        // A clipping group's bounds are its clip's (#879).
        ArtKind::Group { children, clip, .. } if clip.is_some() => {
            match carto_core::art::mask::clip_child(children, *clip) {
                Some(by) => shaped_bounds_in(project, by, &t, items),
                None => node.bounds_through(&t),
            }
        }
        ArtKind::Group { children, .. } if !children.is_empty() => children
            .iter()
            .map(|c| shaped_bounds_in(project, c, &t, items))
            .reduce(|a, b| {
                [
                    a[0].min(b[0]),
                    a[1].min(b[1]),
                    a[2].max(b[2]),
                    a[3].max(b[3]),
                ]
            })
            .unwrap_or_else(|| node.bounds_through(&t)),
        _ => node.bounds_through(&t),
    }
}

/// `node` with transform `t`: a node inside a group at its page transform,
/// as the text layout takes it (`carto_render::art_text`, #855).
pub(crate) fn with_transform(node: &ArtNode, t: [f64; 6]) -> ArtNode {
    let mut placed = node.clone();
    placed.transform = t;
    placed
}

/// A text node's glyph box (an area text's box) in its own space, by the
/// label shaper, among its page's `items`; `None` for another kind or a
/// text that draws nothing. What a hit test of text tests through the
/// inverse transform (#846).
pub(crate) fn shaped_local_bounds(node: &ArtNode, items: &[ArtNode]) -> Option<[f64; 4]> {
    carto_render::art_text::layout(node, items).and_then(|l| l.local_bounds_pt)
}

/// Refuse a text whose shaped glyphs would reach past the extent bound
/// once `node` is committed among its page's `items`
/// (`text::check_shaped_reach`), reported at `at`; nothing for another
/// kind.
pub(crate) fn check_shaped_reach(
    node: &ArtNode,
    items: &[ArtNode],
    at: &str,
) -> Result<(), SessionError> {
    text::check_shaped_reach(node, items, at)
}

pub(crate) use text::{path_text_motion_only, path_text_motion_refusal};

/// A paint ([`PaintRef`]: a hex, a CMYK or spot object, or a swatch), or
/// `null` for none: `art.node.set`'s `fill` and `stroke` (#854).
struct ColorOrNone;

impl schemars::JsonSchema for ColorOrNone {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "ColorOrNone".into()
    }

    fn json_schema(generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
        let paint = generator.subschema_for::<PaintRef>();
        schemars::json_schema!({
            "description": "A paint (a #rrggbb(aa) hex, a CMYK or spot colour object, or {\"swatch\": id}), or null for none.",
            "anyOf": [paint, {"type": "null"}],
        })
    }
}

/// A CRS definition, or `null` for the project CRS: `art.frame.set`'s `crs`
/// (#850).
struct CrsOrNone;

impl schemars::JsonSchema for CrsOrNone {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "CrsOrNone".into()
    }

    fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({
            "description": "A CRS definition (EPSG:3035, ESRI:54030, a PROJ string or WKT), or null for the project CRS.",
            "type": ["string", "null"],
        })
    }
}

/// `[min_x, min_y, max_x, max_y]`, or `null` for none: `art.frame.set`'s
/// `fit_extent` (#850).
struct ExtentOrNone;

impl schemars::JsonSchema for ExtentOrNone {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "ExtentOrNone".into()
    }

    fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({
            "description": "[min_x, min_y, max_x, max_y], or null for none.",
            "type": ["array", "null"],
            "items": {"type": "number"},
            "minItems": 4,
            "maxItems": 4,
        })
    }
}

/// Dash and gap lengths, or `null` for a solid line:
/// `art.appearance.set`'s `dash` (#866).
struct DashOrNone;

impl schemars::JsonSchema for DashOrNone {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "DashOrNone".into()
    }

    fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({
            "description": "Dash and gap lengths in points, an even number of them, or null for a solid line.",
            "type": ["array", "null"],
            "items": {"type": "number"},
        })
    }
}

/// The `$defs` of `schemas/art.schema.json`.
#[derive(schemars::JsonSchema)]
#[allow(dead_code)]
struct ArtSchemas {
    preflight_request: crate::PreflightRequest,
    preflight_report: crate::PreflightReport,
    print_review: crate::PrintReview,
    reviewed_print_result: crate::ReviewedPrintResult,
    print_preset_list: Vec<crate::NamedExportPreset>,
    page_spec: PageSpec,
    page_summary: PageSummary,
    page_dependencies: PageDependencies,
    page_disposition: PageDisposition,
    page_patch: PagePatch,
    fire_finder_placement: FireFinderPlacement,
    rect_spec: RectSpec,
    art_patch: ArtPatch,
    art_record: ArtRecord,
    color_or_none: ColorOrNone,
    path_spec: PathSpec,
    path_nodes: PathNodes,
    path_record: PathRecord,
    page_export: crate::PageExport,
    frame_raster_options: crate::FrameRasterOptions,
    frame_raster_export: crate::FrameRasterExport,
    page_scene: crate::PageScene,
    text_spec: TextSpec,
    text_patch: TextPatch,
    text_record: TextRecord,
    typography_edit: TypographyEdit,
    frame_spec: FrameSpec,
    frame_patch: FramePatch,
    frame_record: FrameRecord,
    crs_or_none: CrsOrNone,
    extent_or_none: ExtentOrNone,
    paint_ref: PaintRef,
    color_value: carto_core::color::ColorValue,
    swatch: carto_core::color::Swatch,
    swatch_spec: crate::SwatchSpec,
    swatch_patch: crate::SwatchPatch,
    text_frame: carto_core::art::TextFrame,
    text_layout: TextLayout,
    appearance_record: AppearanceRecord,
    appearance_edit: AppearanceEdit,
    appearance_slot: carto_core::art::AppearanceSlot,
    slot_spec: SlotSpec,
    slot_patch: SlotPatch,
    dash_or_none: DashOrNone,
    frame_overrides: FrameOverrides,
    frame_layer_override: carto_core::art::FrameLayerOverride,
    pages_export: crate::PagesExport,
    font_report: crate::FontReport,
    font_replace_spec: crate::FontReplaceSpec,
    font_replacement: crate::FontReplacement,
    text_outlines: crate::TextOutlines,
    document_color: carto_core::color_profile::DocumentColor,
    color_profile_info: crate::ColorProfileInfo,
    profile_request: crate::ProfileRequest,
    profile_report: crate::ProfileReport,
    attribution_spec: AttributionSpec,
    attribution_patch: AttributionPatch,
    attribution_record: AttributionRecord,
    attribution_regeneration: AttributionRegeneration,
    image_spec: ImageSpec,
    image_links: ImageLinkInventory,
    image_patch: ImagePatch,
    image_record: ImageRecord,
    scale_bar_spec: ScaleBarSpec,
    scale_bar_patch: ScaleBarPatch,
    scale_bar_record: ScaleBarRecord,
    linked_art: LinkedArt,
    effect: carto_core::art::Effect,
    effect_record: EffectRecord,
    effect_spec: EffectSpec,
    effect_patch: EffectPatch,
    effect_edit: EffectEdit,
    layer_effect_record: LayerEffectRecord,
    // A map frame's grids (#872).
    frame_grid: carto_core::art::FrameGrid,
    frame_grids: FrameGrids,
    text_style: carto_core::art::TextStyle,
    text_style_spec: TextStyleSpec,
    text_style_update: TextStyleUpdate,
    text_style_props: TextStyleProps,
    text_style_record: TextStyleRecord,
    text_run: carto_core::art::TextRun,
    text_prop: carto_core::art::TextProp,
    north_arrow_spec: NorthArrowSpec,
    north_arrow_patch: NorthArrowPatch,
    north_arrow_record: NorthArrowRecord,
    legend_spec: LegendSpec,
    legend_patch: LegendPatch,
    legend_record: LegendRecord,
    legend_override_action: LegendOverrideAction,
    legend_overrides_record: LegendOverridesRecord,
    length_or_none: legend::LengthOrNone,
    heading_or_none: legend::HeadingOrNone,
    art_path_preview: crate::ArtPathPreview,
    artwork_clipboard: carto_core::art::clipboard::ArtworkClipboard,
}

/// `schemas/art.schema.json`: the draft 2020-12 JSON Schema whose `$defs`
/// hold the page and artwork shapes the `page.*` and `art.*` rows, the CLI's
/// `--json` and the FFI's JSON strings use: `PageSpec`, `PageSummary`,
/// `PagePatch`, `RectSpec`, `ArtPatch`, `ArtRecord`, `ColorOrNone`,
/// `PathSpec`, `PathNodes`, `PathRecord`, `export.page.run`'s
/// `PageExport` (#840), the Layout canvas's `PageScene` (#843), and
/// `TextSpec`, `TextPatch` and `TextRecord` (#845), `FrameSpec`,
/// `FramePatch` and `FrameRecord` (#844), `art.frame.set`'s `CrsOrNone`
/// and `ExtentOrNone` (#850), the tagged colour shapes `PaintRef`,
/// `ColorValue`, `Swatch`, `SwatchSpec` and `SwatchPatch` (#854),
/// `TextFrame` and `TextLayout` (#851), `AppearanceRecord`,
/// `AppearanceSlot`, `SlotSpec`, `SlotPatch` and `DashOrNone` (#866),
/// `export.pages.run`'s `PagesExport` (#863), the colour profile shapes
/// `DocumentColor`, `ColorProfileInfo`, `ProfileRequest` and `ProfileReport`
/// (#860), `FontReport`, `FontReplaceSpec`, `FontReplacement` and
/// `TextOutlines` (#862), `AttributionSpec`, `AttributionPatch`,
/// `AttributionRecord` and `AttributionRegeneration` (#884), `ImageSpec`,
/// `ImagePatch` and `ImageRecord` (#874), `ScaleBarSpec`, `ScaleBarPatch`,
/// `ScaleBarRecord` and `art.tree.remove`'s `LinkedArt` (#853), `Effect`,
/// `EffectRecord`, `EffectSpec` and `EffectPatch` (#885),
/// `NorthArrowSpec`, `NorthArrowPatch` (with `NorthReferenceSpec`) and
/// `NorthArrowRecord` (#865), `TextStyle`, `TextStyleSpec`,
/// `TextStyleUpdate`, `TextStyleProps`, `TextStyleRecord`, `TextRun` and
/// `TextProp` (#867), and `LegendSpec`, `LegendPatch`, `LegendRecord` and
/// `page.legend.set`'s `LengthOrNone` and `HeadingOrNone` (#856).
pub(crate) fn schema_file_contents() -> String {
    let schema = schemars::generate::SchemaSettings::draft2020_12()
        .into_generator()
        .into_root_schema_for::<ArtSchemas>();
    let mut s = serde_json::to_string_pretty(&schema).expect("a schema serializes");
    s.push('\n');
    s
}

fn parse_page_id(id: &str) -> Result<PageId, SessionError> {
    id.trim()
        .parse()
        .map_err(|_| SessionError::PageNotFound(id.to_string()))
}

fn parse_art_id(id: &str) -> Result<ArtId, SessionError> {
    id.trim()
        .parse()
        .map_err(|_| SessionError::ArtNotFound(id.to_string()))
}

/// A refused page or artwork value at the argument that holds it: `/<field>`
/// under `prefix` (`""` for top-level arguments, `"/patch"` for
/// `page.setup.set`'s), except that a new rectangle's, path's, text's,
/// map frame's or attribution block's translation is its `/at_pt` (prefix
/// `"/rect"`, `"/path"`, `"/text"`, `"/frame"` or `"/attribution"`). A recognized operation awaiting implementation
/// is `unavailable` and names the owning issue. A field of an appearance slot is at
/// `/slots/<i>/<field>` (#866), one of an effect at `/effects/<i>/<field>`
/// (#885).
fn refused(prefix: &str, error: ArtError) -> SessionError {
    let new_node = matches!(
        prefix,
        "/rect"
            | "/shape"
            | "/path"
            | "/text"
            | "/frame"
            | "/image"
            | "/scale_bar"
            | "/north_arrow"
            | "/attribution"
            | "/legend"
    );
    let field = match error.field {
        ArtField::Transform if new_node => "at_pt",
        field => field.name(),
    };
    let prefix = if new_node { "" } else { prefix };
    let code = match error.unavailable_until {
        Some(_) => "unavailable",
        None => "range",
    };
    // A field of an appearance slot is under the slot (#866), an effect's
    // under the effect (#885).
    let slot = error.slot.map_or(String::new(), |i| format!("/slots/{i}"));
    let effect = error
        .effect
        .map_or(String::new(), |i| format!("/effects/{i}"));
    SessionError::Validation(vec![crate::ValidationProblem {
        path: format!("{prefix}{slot}{effect}/{field}"),
        code: code.into(),
        message: error.message,
    }])
}

fn invalid(path: &str, message: impl Into<String>) -> SessionError {
    SessionError::Validation(vec![crate::ValidationProblem {
        path: path.into(),
        code: "range".into(),
        message: message.into(),
    }])
}

impl Session {
    /// The pages, in page order.
    pub fn page_list(&self) -> Vec<PageSummary> {
        self.project
            .pages
            .iter()
            .enumerate()
            .map(|(index, page)| PageSummary {
                id: page.id,
                index,
                name: page.name.clone(),
                size_pt: page.size_pt,
                margins_pt: page.margins_pt,
                bleed_pt: page.bleed_pt,
                guides: page.guides.clone(),
                item_count: page.items.len(),
            })
            .collect()
    }

    pub(crate) fn existing_page(&self, id: &str) -> Result<PageId, SessionError> {
        let page = parse_page_id(id)?;
        match self.project.page(page) {
            Some(_) => Ok(page),
            None => Err(SessionError::PageNotFound(id.to_string())),
        }
    }

    pub(crate) fn existing_art(&self, id: &str) -> Result<ArtId, SessionError> {
        let art = parse_art_id(id)?;
        match self.project.art(art) {
            Some(_) => Ok(art),
            None => Err(SessionError::ArtNotFound(id.to_string())),
        }
    }

    fn page_summary(&self, id: PageId) -> Result<PageSummary, SessionError> {
        self.page_list()
            .into_iter()
            .find(|p| p.id == id)
            .ok_or_else(|| SessionError::PageNotFound(id.to_string()))
    }

    pub(crate) fn art_record(&self, id: ArtId) -> Result<ArtRecord, SessionError> {
        let missing = || SessionError::ArtNotFound(id.to_string());
        let at = self.project.art_location(id).ok_or_else(missing)?;
        let page_index = self
            .project
            .page_index(at.page)
            .ok_or_else(|| SessionError::PageNotFound(at.page.to_string()))?;
        let node = self.project.art(id).ok_or_else(missing)?;
        let parent = self.project.parent_transform(id).ok_or_else(missing)?;
        Ok(ArtRecord::nested(
            &self.project,
            &self.project.pages[page_index],
            page_index,
            at.index,
            node,
            at.parent(),
            &parent,
        ))
    }

    /// The items of the page `id` is on (empty when it is on none): where a
    /// path text finds its path (#851), anywhere in their tree (#855).
    pub(crate) fn page_items_of(&self, id: ArtId) -> &[ArtNode] {
        self.project
            .locate_art(id)
            .and_then(|(page, _)| self.project.page(page))
            .map_or(&[], |p| p.items.as_slice())
    }

    /// `node`, the next state of artwork `id`, at its page transform: its
    /// transform after its groups' (#855), as the text layout takes it.
    /// A top-level node's is its own.
    pub(crate) fn at_page(&self, id: ArtId, node: &ArtNode) -> ArtNode {
        match self.project.parent_transform(id) {
            Some(parent) if parent != IDENTITY => with_transform(
                node,
                carto_core::art::transform::compose(&parent, &node.transform),
            ),
            _ => node.clone(),
        }
    }

    /// Refuse to change a locked node or one in a locked group, naming the
    /// node that is locked (the group, #855).
    pub(crate) fn check_art_unlocked(&self, id: ArtId) -> Result<(), SessionError> {
        match self.project.effective_lock(id) {
            Some(node) => Err(SessionError::Locked(format!(
                "artwork “{}” is locked",
                node.name
            ))),
            None => Ok(()),
        }
    }

    /// The paint `r` gives against the document's swatches
    /// ([`Paint::resolve`]); an unknown swatch, an invalid colour or a
    /// second definition of a spot ink is refused at `/fill` or `/stroke`
    /// (`field`).
    pub(crate) fn resolve_paint(
        &self,
        r: Option<&PaintRef>,
        field: ArtField,
    ) -> Result<Option<Paint>, SessionError> {
        r.map(|r| {
            Paint::resolve(r, &self.project.swatches)
                .map_err(|e| refused("", ArtError::new(field, format!("{}: {e}", field.name()))))
        })
        .transpose()
    }

    pub(crate) fn execute_art_command(
        &mut self,
        command: Box<dyn Command>,
    ) -> Result<(), SessionError> {
        self.history.execute(&mut self.project, command)?;
        Ok(())
    }

    /// Add a page as one undo step and return its row of
    /// [`page_list`](Self::page_list).
    pub fn add_page(&mut self, spec: PageSpec) -> Result<PageSummary, SessionError> {
        let command = self.prepare_add_page(spec)?;
        let id = command.page.id;
        self.execute_art_command(Box::new(command))?;
        self.page_summary(id)
    }

    /// [`add_page`](Self::add_page)'s checks and command.
    pub(crate) fn prepare_add_page(&self, spec: PageSpec) -> Result<AddPage, SessionError> {
        let name = match spec.name.as_deref().map(str::trim) {
            Some(name) => name.to_string(),
            None => format!("Page {}", self.project.pages.len() + 1),
        };
        let mut page = Page::new(name, spec.size_pt);
        if let Some(margins) = spec.margins_pt {
            page.margins_pt = margins;
        }
        if let Some(bleed) = spec.bleed_pt {
            page.bleed_pt = bleed;
        }
        page.validate().map_err(|e| refused("", e))?;
        Ok(AddPage {
            page,
            index: spec.index,
        })
    }

    /// Change a page's setup as one undo step; `false`, and no step, when
    /// the patch changes nothing. Names are trimmed.
    pub fn set_page(&mut self, page_id: &str, patch: PagePatch) -> Result<bool, SessionError> {
        let Some(command) = self.prepare_set_page(page_id, patch)? else {
            return Ok(false);
        };
        self.execute_art_command(Box::new(command))?;
        Ok(true)
    }

    pub(crate) fn prepare_set_page(
        &self,
        page_id: &str,
        patch: PagePatch,
    ) -> Result<Option<SetPage>, SessionError> {
        let id = self.existing_page(page_id)?;
        let patch = PagePatch {
            name: patch.name.map(|n| n.trim().to_string()),
            ..patch
        };
        let page = self.project.page(id).expect("checked above");
        let next = patch.apply_to(page).map_err(|e| refused("/patch", e))?;
        if next == *page {
            return Ok(None);
        }
        Ok(Some(SetPage::new(id, patch)))
    }

    /// Remove a page and its artwork as one undo step. Refused while a node
    /// on it is locked.
    pub fn remove_page(&mut self, page_id: &str) -> Result<(), SessionError> {
        self.remove_page_with(page_id, None)
    }

    /// The artwork of one page, bottom first, or of every page in page
    /// order when `page_id` is `None`; a group's children follow it, depth
    /// first, each with its `parent_id` (#855).
    pub fn art_list(&self, page_id: Option<&str>) -> Result<Vec<ArtRecord>, SessionError> {
        let only = page_id.map(|id| self.existing_page(id)).transpose()?;
        let mut records = Vec::new();
        for (page_index, page) in self.project.pages.iter().enumerate() {
            if only.is_none_or(|id| page.id == id) {
                list_tree(
                    &self.project,
                    page,
                    page_index,
                    &page.items,
                    None,
                    &IDENTITY,
                    &mut records,
                );
            }
        }
        Ok(records)
    }

    /// One artwork node and where it is.
    pub fn art_get(&self, art_id: &str) -> Result<ArtRecord, SessionError> {
        let id = self.existing_art(art_id)?;
        self.art_record(id)
    }

    /// Put a rectangle on a page as one undo step and return its record.
    pub fn add_rect(&mut self, page_id: &str, spec: RectSpec) -> Result<ArtRecord, SessionError> {
        let command = self.prepare_add_rect(page_id, spec)?;
        let id = command.node.id;
        self.execute_art_command(Box::new(command))?;
        self.art_record(id)
    }

    /// [`add_rect`](Self::add_rect)'s checks and command.
    pub(crate) fn prepare_add_rect(
        &self,
        page_id: &str,
        spec: RectSpec,
    ) -> Result<AddArt, SessionError> {
        let page = self.existing_page(page_id)?;
        let name = match spec.name.as_deref().map(str::trim) {
            Some(name) => name.to_string(),
            None => {
                let rects = self
                    .project
                    .pages
                    .iter()
                    .flat_map(|p| carto_core::art::group::all_nodes(&p.items))
                    .filter(|n| matches!(n.kind, ArtKind::Rect { .. }))
                    .count();
                format!("Rectangle {}", rects + 1)
            }
        };
        if spec.stroke.is_none() && spec.stroke_width_pt.is_some() {
            return Err(invalid(
                "/stroke_width_pt",
                "a stroke width needs a stroke colour",
            ));
        }
        let [w, h] = spec.size_pt;
        let mut node = ArtNode::new(
            name,
            ArtKind::Rect {
                w,
                h,
                corner: spec.corner_pt.unwrap_or(0.0),
            },
        );
        let [x, y] = spec.at_pt;
        let mut transform = IDENTITY;
        (transform[4], transform[5]) = (x, y);
        node.transform = transform;
        node.appearance = Appearance::none()
            .with_fill(self.resolve_paint(spec.fill.as_ref(), ArtField::Fill)?)
            .with_stroke(
                self.resolve_paint(spec.stroke.as_ref(), ArtField::Stroke)?
                    .map(|paint| {
                        Stroke::new(
                            paint,
                            spec.stroke_width_pt.unwrap_or(DEFAULT_STROKE_WIDTH_PT),
                        )
                    }),
            );
        node.validate().map_err(|e| refused("/rect", e))?;
        Ok(AddArt {
            page,
            node,
            index: spec.index,
        })
    }

    /// Edit one artwork node as one undo step; `false`, and no step, when
    /// the patch changes nothing. Refused for a locked node. Names are
    /// trimmed.
    pub fn set_art(&mut self, art_id: &str, patch: ArtPatch) -> Result<bool, SessionError> {
        let Some(command) = self.prepare_set_art(art_id, patch)? else {
            return Ok(false);
        };
        self.execute_art_command(Box::new(command))?;
        Ok(true)
    }

    pub(crate) fn prepare_set_art(
        &self,
        art_id: &str,
        patch: ArtPatch,
    ) -> Result<Option<SetArt>, SessionError> {
        let id = self.existing_art(art_id)?;
        self.check_art_unlocked(id)?;
        let patch = ArtPatch {
            name: patch.name.map(|n| n.trim().to_string()),
            ..patch
        };
        attribution::refuse_block_fields(&patch)?;
        text_style::refuse_style_fields(&patch)?;
        // A legend's own fields are page.legend.set's (#856).
        legend::refuse_legend_fields(&patch)?;
        let node = self.project.art(id).expect("checked above");
        let next = patch
            .apply_to(node, &self.project.swatches)
            .map_err(|e| refused("", e))?;
        if next == *node {
            return Ok(None);
        }
        // A path text's path is on its page (#851), a move of a path text
        // shows (it follows its path), and a text's glyphs, through a new
        // transform or font, stay in bounds.
        text::check_patch_frame(&patch, self.page_items_of(id))?;
        if text::path_text_motion_only(node, &next) {
            return Err(text::path_text_motion_refusal(node, "/transform"));
        }
        text::check_shaped_reach(
            &self.at_page(id, &next),
            self.page_items_of(id),
            "/transform",
        )?;
        // A map frame's own CRS is one PROJ and DuckDB can use, and a
        // fitted frame's scale stays in range at its new size (#850).
        if let Some(Some(crs)) = &patch.crs {
            self.check_frame_crs(crs)?;
        }
        self.check_frame_scale(&next).map_err(|e| refused("", e))?;
        // A scale bar measures a map frame on its page (#853), a legend
        // lists one (#856), a north arrow (#865) points to its north.
        if let Some((page, _)) = self.project.locate_art(id) {
            self.check_legend_link(page, &next)?;
            self.check_scale_bar_link(page, &next)?;
        }
        Ok(Some(SetArt::new(id, patch)))
    }

    /// Lock or unlock an artwork node as one undo step; this works on a
    /// locked node. `false` when unchanged.
    pub fn set_art_locked(&mut self, art_id: &str, locked: bool) -> Result<bool, SessionError> {
        let id = self.existing_art(art_id)?;
        if self.project.art(id).is_some_and(|n| n.locked == locked) {
            return Ok(false);
        }
        self.execute_art_command(Box::new(SetArtLock::new(id, locked)))?;
        Ok(true)
    }

    /// Remove artwork nodes as one undo step ("Remove artwork") and return
    /// how many were removed; a repeated id counts once, and a group goes
    /// with what is in it (#855). Nothing is removed when any of them is
    /// missing or locked (or holds a locked node), or is a map frame that a
    /// scale bar not removed with it is linked to (#853, refused with the
    /// problem code `linked`; [`remove_art_with`](Self::remove_art_with)
    /// says what to do with them), and an empty list records no step.
    pub fn remove_art(&mut self, art_ids: &[&str]) -> Result<usize, SessionError> {
        self.remove_art_with(art_ids, None)
    }
}

/// The records of `nodes` (siblings in group `parent_id`, placed on the page
/// by `parent`) and of what is in them, depth first.
fn list_tree(
    project: &carto_core::Project,
    page: &Page,
    page_index: usize,
    nodes: &[ArtNode],
    parent_id: Option<ArtId>,
    parent: &[f64; 6],
    out: &mut Vec<ArtRecord>,
) {
    for (index, node) in nodes.iter().enumerate() {
        out.push(ArtRecord::nested(
            project, page, page_index, index, node, parent_id, parent,
        ));
        if let ArtKind::Group { children, .. } = &node.kind {
            let t = carto_core::art::transform::compose(parent, &node.transform);
            list_tree(project, page, page_index, children, Some(node.id), &t, out);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use carto_core::Color;
    use carto_core::art::PT_PER_MM;
    use carto_core::command::ChangeFacet;

    fn a4() -> PageSpec {
        PageSpec {
            name: None,
            size_pt: PageSize::A4.size_pt(false),
            margins_pt: None,
            bleed_pt: None,
            index: None,
        }
    }

    fn rect_at(x_mm: f64, y_mm: f64) -> RectSpec {
        RectSpec {
            name: None,
            at_pt: [x_mm * PT_PER_MM, y_mm * PT_PER_MM],
            size_pt: [50.0 * PT_PER_MM, 30.0 * PT_PER_MM],
            corner_pt: None,
            fill: Some(Color::rgb(0xcc, 0x33, 0x33).into()),
            stroke: None,
            stroke_width_pt: None,
            index: None,
        }
    }

    /// `project.json` without the revision, to compare content.
    fn content(s: &Session) -> serde_json::Value {
        crate::revision::content_json(&s.project_json().unwrap())
    }

    #[test]
    fn pages_and_rects_are_listed_and_each_edit_is_one_undo_step() {
        let mut s = Session::new("Art");
        let empty = content(&s);
        assert!(s.page_list().is_empty());
        let page = s.add_page(a4()).unwrap();
        assert_eq!((page.index, page.name.as_str()), (0, "Page 1"));
        assert_eq!(s.undo_label(), Some("Add page “Page 1”"));
        let events = s.take_change_events();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].document, [ChangeFacet::Page]);
        assert!(events[0].layers.is_empty());
        let rect = s
            .add_rect(&page.id.to_string(), rect_at(20.0, 20.0))
            .unwrap();
        assert_eq!(s.undo_label(), Some("Add rectangle “Rectangle 1”"));
        let [_, _, _, _, e, f] = rect.node.transform;
        assert!((e - 56.692_913_385_826_77).abs() < 1e-9, "{e}");
        assert!((f - 56.692_913_385_826_77).abs() < 1e-9, "{f}");
        assert_eq!(
            rect.node.appearance.fill_paint().map(Paint::color),
            Some(Color::rgb(0xcc, 0x33, 0x33))
        );
        assert_eq!((rect.page_index, rect.index), (0, 0));
        assert_eq!(s.art_list(None).unwrap(), std::slice::from_ref(&rect));
        assert_eq!(
            s.art_list(Some(&page.id.to_string())).unwrap(),
            std::slice::from_ref(&rect)
        );
        assert_eq!(s.art_get(&rect.node.id.to_string()).unwrap(), rect);
        assert_eq!(s.page_list()[0].item_count, 1);
        let full = content(&s);
        s.undo().unwrap();
        s.undo().unwrap();
        assert_eq!(content(&s), empty);
        s.redo().unwrap();
        s.redo().unwrap();
        assert_eq!(content(&s), full);
    }

    #[test]
    fn edits_that_change_nothing_record_nothing() {
        let mut s = Session::new("Art");
        let page = s.add_page(a4()).unwrap().id.to_string();
        let rect = s
            .add_rect(&page, rect_at(0.0, 0.0))
            .unwrap()
            .node
            .id
            .to_string();
        let revision = s.revision();
        assert!(!s.set_page(&page, PagePatch::default()).unwrap());
        assert!(
            !s.set_page(
                &page,
                PagePatch {
                    name: Some(" Page 1 ".into()),
                    ..PagePatch::default()
                }
            )
            .unwrap()
        );
        assert!(!s.set_art(&rect, ArtPatch::default()).unwrap());
        assert!(!s.set_art_locked(&rect, false).unwrap());
        assert_eq!(s.remove_art(&[]).unwrap(), 0);
        assert_eq!(s.revision(), revision);
        assert!(
            s.set_page(
                &page,
                PagePatch {
                    bleed_pt: Some(9.0),
                    ..PagePatch::default()
                }
            )
            .unwrap()
        );
        assert_eq!(s.undo_label(), Some("Set up page “Page 1”"));
        assert!(
            s.set_art(
                &rect,
                ArtPatch {
                    visible: Some(false),
                    ..ArtPatch::default()
                }
            )
            .unwrap()
        );
        assert_eq!(s.undo_label(), Some("Edit “Rectangle 1”"));
        assert_eq!(s.revision(), revision + 2);
    }

    #[test]
    fn locked_art_refuses_edits_and_removal_until_unlocked() {
        let mut s = Session::new("Art");
        let page = s.add_page(a4()).unwrap().id.to_string();
        let a = s
            .add_rect(&page, rect_at(0.0, 0.0))
            .unwrap()
            .node
            .id
            .to_string();
        let b = s
            .add_rect(&page, rect_at(10.0, 0.0))
            .unwrap()
            .node
            .id
            .to_string();
        assert!(s.set_art_locked(&a, true).unwrap());
        assert_eq!(s.undo_label(), Some("Lock “Rectangle 1”"));
        let revision = s.revision();
        let hide = ArtPatch {
            visible: Some(false),
            ..ArtPatch::default()
        };
        assert!(matches!(
            s.set_art(&a, hide.clone()),
            Err(SessionError::Locked(_))
        ));
        assert!(matches!(
            s.remove_art(&[&b, &a]),
            Err(SessionError::Locked(_))
        ));
        assert!(matches!(s.remove_page(&page), Err(SessionError::Locked(_))));
        assert_eq!(s.revision(), revision, "nothing, not even b, was removed");
        assert_eq!(s.art_list(None).unwrap().len(), 2);
        assert!(s.set_art_locked(&a, false).unwrap());
        assert_eq!(s.undo_label(), Some("Unlock “Rectangle 1”"));
        assert!(s.set_art(&a, hide).unwrap());
    }

    #[test]
    fn removing_art_is_one_step_and_restores_pages_and_order() {
        let mut s = Session::new("Art");
        let one = s.add_page(a4()).unwrap().id.to_string();
        let two = s.add_page(a4()).unwrap().id.to_string();
        let a = s
            .add_rect(&one, rect_at(0.0, 0.0))
            .unwrap()
            .node
            .id
            .to_string();
        let b = s
            .add_rect(&one, rect_at(1.0, 0.0))
            .unwrap()
            .node
            .id
            .to_string();
        let c = s
            .add_rect(&two, rect_at(2.0, 0.0))
            .unwrap()
            .node
            .id
            .to_string();
        let before = content(&s);
        s.take_change_events();
        assert_eq!(s.remove_art(&[&c, &a, &a]).unwrap(), 2);
        assert_eq!(s.undo_label(), Some("Remove artwork"));
        let events = s.take_change_events();
        assert_eq!(events.len(), 1, "one commit");
        let left: Vec<String> = s
            .art_list(None)
            .unwrap()
            .iter()
            .map(|r| r.node.id.to_string())
            .collect();
        assert_eq!(left, std::slice::from_ref(&b));
        let after = content(&s);
        s.undo().unwrap();
        assert_eq!(content(&s), before);
        s.redo().unwrap();
        assert_eq!(content(&s), after);
        // A missing id removes nothing.
        let missing = ArtId::new().to_string();
        assert!(matches!(
            s.remove_art(&[&b, &missing]),
            Err(SessionError::ArtNotFound(id)) if id == missing
        ));
        assert_eq!(content(&s), after);
        // A page goes with its artwork, and comes back with it.
        s.remove_page(&one).unwrap();
        assert_eq!(s.undo_label(), Some("Remove page “Page 1”"));
        assert_eq!(s.page_list().len(), 1);
        s.undo().unwrap();
        assert_eq!(content(&s), after);
    }

    #[test]
    fn bad_input_is_refused_before_anything_changes() {
        let mut s = Session::new("Art");
        let revision = s.revision();
        let mut tiny = a4();
        tiny.size_pt = [0.5, 10.0];
        assert!(matches!(s.add_page(tiny), Err(SessionError::Validation(_))));
        let mut margins = a4();
        margins.margins_pt = Some([500.0, 0.0, 500.0, 0.0]);
        assert!(matches!(
            s.add_page(margins),
            Err(SessionError::Validation(_))
        ));
        assert!(matches!(
            s.add_rect("not-a-uuid", rect_at(0.0, 0.0)),
            Err(SessionError::PageNotFound(id)) if id == "not-a-uuid"
        ));
        let page = s.add_page(a4()).unwrap().id.to_string();
        let revision_with_page = s.revision();
        assert_eq!(revision_with_page, revision + 1);
        let mut negative = rect_at(0.0, 0.0);
        negative.size_pt = [-1.0, 1.0];
        assert!(matches!(
            s.add_rect(&page, negative),
            Err(SessionError::Validation(_))
        ));
        let mut width = rect_at(0.0, 0.0);
        width.stroke_width_pt = Some(2.0);
        assert!(matches!(
            s.add_rect(&page, width),
            Err(SessionError::Validation(_))
        ));
        let mut nan = rect_at(0.0, 0.0);
        nan.at_pt = [f64::NAN, 0.0];
        assert!(matches!(
            s.add_rect(&page, nan),
            Err(SessionError::Validation(_))
        ));
        assert!(matches!(
            s.art_get(&ArtId::new().to_string()),
            Err(SessionError::ArtNotFound(_))
        ));
        assert!(matches!(
            s.art_list(Some(&PageId::new().to_string())),
            Err(SessionError::PageNotFound(_))
        ));
        assert_eq!(s.revision(), revision_with_page);
        // Inserted where asked, among pages and items.
        let first = s
            .add_page(PageSpec {
                name: Some(" Cover ".into()),
                index: Some(0),
                ..a4()
            })
            .unwrap();
        assert_eq!((first.index, first.name.as_str()), (0, "Cover"));
        let top = s.add_rect(&page, rect_at(0.0, 0.0)).unwrap();
        let bottom = s
            .add_rect(
                &page,
                RectSpec {
                    index: Some(0),
                    stroke: Some(Color::BLACK.into()),
                    ..rect_at(0.0, 0.0)
                },
            )
            .unwrap();
        assert_eq!((bottom.index, bottom.page_index), (0, 1));
        assert_eq!(
            bottom.node.appearance.stroke().map(|s| s.width_pt()),
            Some(DEFAULT_STROKE_WIDTH_PT)
        );
        assert_eq!(s.art_get(&top.node.id.to_string()).unwrap().index, 1);
    }

    /// The path of the one problem a refused call reports.
    fn refused_path<T: std::fmt::Debug>(result: Result<T, SessionError>) -> String {
        match result {
            Err(SessionError::Validation(problems)) => {
                assert_eq!(problems.len(), 1, "{problems:?}");
                problems[0].path.clone()
            }
            other => panic!("expected a validation error, not {other:?}"),
        }
    }

    #[test]
    fn refusals_name_the_argument_that_holds_the_bad_value() {
        let mut s = Session::new("Art");
        // page.tree.add: one path per field.
        let page_add = |s: &mut Session, edit: &dyn Fn(&mut PageSpec)| {
            let mut spec = a4();
            edit(&mut spec);
            refused_path(s.add_page(spec))
        };
        assert_eq!(
            page_add(&mut s, &|p| p.size_pt = [1e300, 1e300]),
            "/size_pt"
        );
        assert_eq!(
            page_add(&mut s, &|p| p.margins_pt = Some([-1.0, 0.0, 0.0, 0.0])),
            "/margins_pt"
        );
        assert_eq!(
            page_add(&mut s, &|p| p.margins_pt = Some([500.0, 0.0, 500.0, 0.0])),
            "/margins_pt"
        );
        assert_eq!(page_add(&mut s, &|p| p.bleed_pt = Some(1e300)), "/bleed_pt");
        assert_eq!(page_add(&mut s, &|p| p.name = Some("a\nb".into())), "/name");
        let page = s.add_page(a4()).unwrap().id.to_string();
        // page.setup.set: the same fields under /patch.
        for (patch, path) in [
            (
                PagePatch {
                    bleed_pt: Some(-1.0),
                    ..PagePatch::default()
                },
                "/patch/bleed_pt",
            ),
            (
                PagePatch {
                    margins_pt: Some([0.0, 600.0, 0.0, 0.0]),
                    ..PagePatch::default()
                },
                "/patch/margins_pt",
            ),
            (
                PagePatch {
                    size_pt: Some([0.0, 1.0]),
                    ..PagePatch::default()
                },
                "/patch/size_pt",
            ),
            (
                PagePatch {
                    name: Some(" ".into()),
                    ..PagePatch::default()
                },
                "/patch/name",
            ),
        ] {
            assert_eq!(refused_path(s.set_page(&page, patch)), path);
        }
        // art.rect.add: the spec's fields, the translation as /at_pt.
        let rect_add = |s: &mut Session, edit: &dyn Fn(&mut RectSpec)| {
            let mut spec = rect_at(0.0, 0.0);
            edit(&mut spec);
            refused_path(s.add_rect(&page, spec))
        };
        assert_eq!(
            rect_add(&mut s, &|r| r.size_pt = [1e300, 1e300]),
            "/size_pt"
        );
        assert_eq!(
            rect_add(&mut s, &|r| r.corner_pt = Some(-1.0)),
            "/corner_pt"
        );
        assert_eq!(rect_add(&mut s, &|r| r.at_pt = [f64::NAN, 0.0]), "/at_pt");
        assert_eq!(rect_add(&mut s, &|r| r.at_pt = [0.0, 1e300]), "/at_pt");
        assert_eq!(
            rect_add(&mut s, &|r| {
                r.stroke = Some(Color::BLACK.into());
                r.stroke_width_pt = Some(1e300);
            }),
            "/stroke_width_pt"
        );
        assert_eq!(rect_add(&mut s, &|r| r.name = Some("".into())), "/name");
        // art.node.set: its top-level arguments.
        let art = s
            .add_rect(&page, rect_at(0.0, 0.0))
            .unwrap()
            .node
            .id
            .to_string();
        for (patch, path) in [
            (
                ArtPatch {
                    transform: Some([1e200, 1e200, 1e200, 1e200, 0.0, 0.0]),
                    ..ArtPatch::default()
                },
                "/transform",
            ),
            (
                ArtPatch {
                    size_pt: Some([-1.0, 1.0]),
                    ..ArtPatch::default()
                },
                "/size_pt",
            ),
            (
                ArtPatch {
                    corner_pt: Some(1e300),
                    ..ArtPatch::default()
                },
                "/corner_pt",
            ),
            (
                ArtPatch {
                    stroke_width_pt: Some(2.0),
                    ..ArtPatch::default()
                },
                "/stroke_width_pt",
            ),
            (
                ArtPatch {
                    name: Some("x".repeat(300)),
                    ..ArtPatch::default()
                },
                "/name",
            ),
        ] {
            assert_eq!(refused_path(s.set_art(&art, patch)), path);
        }
    }

    #[test]
    fn m5_page_fixtures_load_or_refuse_as_the_manifest_says() {
        use carto_core::art::Page;
        use carto_testkit::m5;
        use carto_testkit::tolerance::{Geometry, points};

        let (_, bytes) = m5::read("page.blank-a4");
        let page: Page = serde_json::from_slice(&bytes).unwrap();
        page.validate().unwrap();
        assert!(page.items.is_empty() && page.guides.is_empty());
        assert_eq!((page.margins_pt, page.bleed_pt), ([0.0; 4], 0.0));
        points(
            &[PageSize::A4.size_pt(false)],
            &[page.size_pt],
            Geometry::Analytic,
        )
        .assert("page.blank-a4 size_pt");

        for (id, message) in [
            ("page.malformed-negative-size", "each side"),
            ("page.malformed-duplicate-art-id", "twice"),
        ] {
            let (_, bytes) = m5::read(id);
            let page: Page = serde_json::from_slice(&bytes)
                .unwrap_or_else(|e| panic!("{id} should deserialize: {e}"));
            let err = page.validate().unwrap_err().message;
            assert!(err.contains(message), "{id}: {err}");
        }

        let (_, bytes) = m5::read("page.malformed-unknown-kind");
        let err = serde_json::from_slice::<Page>(&bytes).unwrap_err();
        assert!(err.to_string().contains("hexagon"), "{err}");

        let (_, bytes) = m5::read("page.malformed-truncated");
        assert!(serde_json::from_slice::<serde_json::Value>(&bytes).is_err());
        assert!(serde_json::from_slice::<Page>(&bytes).is_err());
    }
}
