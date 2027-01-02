//! Pages and their artwork (M5, #837; requirements in #366 and #59).
//!
//! A project holds zero or more [`Page`]s (`Project::pages`, schema 6). A
//! page is a sheet of a given size with margins, bleed and guides, and an
//! ordered list of [`ArtNode`]s drawn on it, bottom first. A map without
//! pages is exactly what it was before schema 6: pages never change the map
//! scene.
//!
//! # Coordinates
//!
//! This module implements the accepted page and artwork coordinate contract,
//! ADR 0015 (`docs/adr/0015-page-and-artwork-coordinates.md`, #838). A change
//! of unit, sign or order is made in that ADR first, never silently here.
//!
//! - Page space is in typographic points (1/72 inch), `f64` in the model
//!   (`f32` only in the display-list IR). Its origin is the top-left corner
//!   of the trim box (the page's [`size_pt`](Page::size_pt) without bleed),
//!   x to the right, **y down**. Device pixels exist only at output, with a
//!   DPI.
//! - [`ArtNode::transform`] is a 2×3 affine `[a, b, c, d, e, f]` mapping the
//!   node's own space to its parent's (the page for a top-level node):
//!   `x' = a·x + c·y + e`, `y' = b·x + d·y + f`. Composed as T·R·S about the
//!   node's origin; rotation is in degrees, positive clockwise on the page
//!   (clockwise because y points down).
//! - A kind's geometry is in the node's own space. A rectangle spans
//!   `(0, 0)–(w, h)` there, so with a translation-only transform `e, f` is
//!   the page position of its top-left corner.
//! - A path ([`path`]) is Bézier nodes in the node's own space, its handles
//!   absolute there, too; with a translation-only transform the nodes'
//!   coordinates plus `e, f` are page points.
//!
//! # Kinds
//!
//! [`ArtKind`] holds geometry only; name, visibility, lock, transform and
//! [`Appearance`] are common to every kind. Its variants are dispatched in
//! this file only, one `match` arm per variant in [`ArtKind::kind_name`],
//! [`ArtKind::validate`], [`ArtKind::local_bounds`], [`ArtKind::to_items`]
//! [`ArtKind::check_appearance`] and [`ArtNode::page_bounds`], so a slice
//! adding a kind (`Group`) adds one arm to each. `Rect` (#837), `Path`
//! (#842), point `Text` (#845, [`text`]) and the map frame `Frame`
//! ([`frame`], #844), the scene-linked `TerrainFrame` ([`terrain_frame`],
//! #1311), the placed image `Image` ([`image`], #874), the
//! frame-linked scale bar `ScaleBar` ([`furniture`], #853), the north arrow
//! `NorthArrow` ([`north_arrow`], #865), the attribution block
//! `Attribution` ([`attribution`], #884) and the frame-linked legend
//! `Legend` ([`legend`], #856) are the kinds so far, and `Group`
//! (#855, [`group`]): child nodes placed in the group's own space. The enum is
//! internally tagged by `"type"` with no catch-all variant: a build that
//! meets a kind it does not know fails to read the file and never rewrites
//! it. Every artwork object also refuses fields it does not know, for the
//! same reason.
//!
//! # Bounds
//!
//! Every value is finite. A page side is 1 to [`MAX_PAGE_SIDE_PT`] and its
//! bleed 0 to [`MAX_PAGE_SIDE_PT`]. A rectangle's width, height and corner
//! radius, a stroke width and a transform's translation (`e`, `f`) are at
//! most [`MAX_ART_EXTENT_PT`] (four page sides) in magnitude, so they stay
//! finite as the display list's `f32`. A transform's determinant is finite
//! and not zero, its linear part `a..d` is at most [`MAX_ART_EXTENT_PT`] in
//! magnitude, and the node's geometry, transformed, stays within
//! ±[`MAX_ART_EXTENT_PT`] of the trim box's origin on both axes
//! ([`ArtNode::page_bounds`]), so every transform entry and every page
//! coordinate is finite as `f32` (#840; the translation bound alone did not
//! bound `a..d`). A path's coordinates are bounded as a translation is
//! ([`path`]). Text's anchor, size and tracking are bounded the same way
//! and its content to [`MAX_TEXT_BYTES`] ([`text`]); its glyphs need the
//! shaper, so its geometry here is its anchor (`carto_render::art_text`
//! has the shaped box). A refused value is reported with the [`ArtField`]
//! it is in.

mod appearance;
pub mod attribution;
pub mod marker;
pub mod route_profile;
pub mod stroke_detail;
pub mod surface_paint;
// Compound paths and the four path booleans (#873).
pub mod boolean;
pub mod clipboard;
pub mod effects;
pub mod frame;
pub mod symbols;
// Graticules and projected grids of a map frame (#872).
pub mod frame_grid;
pub mod frame_overrides;
pub mod furniture;
pub mod group;
pub mod hit;
pub mod image;
pub mod legend;
pub mod mask;
pub mod north_arrow;
// Offset path and outline stroke (#889).
pub mod offset;
pub mod page_links;
pub mod path;
// Node editing of paths: move, modes, insert, delete, split, join (#861).
pub mod path_edit;
mod rect;
pub mod shape;
pub mod terrain_frame;
pub mod text;
// Paragraph and character styles and style runs (#867).
pub mod text_style;
pub mod transform;

use std::collections::HashSet;
use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub use appearance::{
    Appearance, AppearanceSlot, MAX_APPEARANCE_SLOTS, MAX_DASH_LENGTHS, Paint, SlotKind, Stroke,
    StrokeAlign,
};
pub use attribution::{AttributionScope, AttributionTextStyle};
pub use effects::{Effect, EffectKind, MAX_EFFECT_EXTENT_PT, MAX_EFFECTS};
pub use frame::{FrameScale, FrameView};
pub use frame_grid::{FrameGrid, GridInterval, GridKind};
pub use frame_overrides::FrameLayerOverride;
pub use furniture::{ScaleBarStyle, ScaleLabelFormat, ScaleUnits};
pub use group::{ArtLocation, MAX_GROUP_DEPTH};
pub use image::{MAX_IMAGE_PIXELS, MAX_IMAGE_SIDE_PX};
pub use legend::{LegendChange, LegendEntryId, LegendEntryOverride, LegendOverrides, LegendPolicy};
pub use mask::{GroupMask, MAX_CLIP_DEPTH, MaskKind};
pub use north_arrow::{GeoPoint, NorthArrowStyle, NorthMode, NorthReference};
pub use path::{FillRule, MAX_PATH_NODES, NodeMode, PathNode, Subpath};
pub use text::{FontSpec, MAX_TEXT_BYTES, TextAlign, TextFrame, VAlign};
pub use text_style::{
    CharProps, MAX_TEXT_RUNS, TextProp, TextRun, TextStyle, TextStyleId, TextStyleKind,
};

use crate::project::Project;

/// Points per millimetre.
pub const PT_PER_MM: f64 = 72.0 / 25.4;
/// Points per inch.
pub const PT_PER_IN: f64 = 72.0;
/// The largest page side, in points: 200 inches (5.08 m), PDF's user-space
/// limit at the default unit.
pub const MAX_PAGE_SIDE_PT: f64 = 14_400.0;
/// The largest rectangle side, corner radius, stroke width or translation
/// magnitude, in points: four of the largest page side.
pub const MAX_ART_EXTENT_PT: f64 = 4.0 * MAX_PAGE_SIDE_PT;
/// The most artwork items one page holds.
pub const MAX_ITEMS_PER_PAGE: usize = 100_000;
/// The most guides one page holds.
pub const MAX_GUIDES_PER_PAGE: usize = 1_000;
/// The longest page or artwork name, in bytes.
pub const MAX_NAME_BYTES: usize = 256;

macro_rules! uuid_id {
    ($(#[$doc:meta])* $name:ident) => {
        $(#[$doc])*
        #[derive(
            Debug,
            Clone,
            Copy,
            PartialEq,
            Eq,
            PartialOrd,
            Ord,
            Hash,
            Serialize,
            Deserialize,
            schemars::JsonSchema,
        )]
        #[serde(transparent)]
        pub struct $name(pub Uuid);

        impl $name {
            pub fn new() -> Self {
                $name(Uuid::new_v4())
            }
        }

        impl Default for $name {
            fn default() -> Self {
                Self::new()
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                self.0.fmt(f)
            }
        }

        impl FromStr for $name {
            type Err = uuid::Error;
            fn from_str(s: &str) -> Result<Self, Self::Err> {
                Uuid::parse_str(s).map($name)
            }
        }
    };
}

uuid_id!(
    /// Stable identity of a symbol or graphic style in the document library.
    DefinitionId
);
uuid_id!(
    /// A page's stable identity.
    PageId
);
uuid_id!(
    /// An artwork node's stable identity, unique across every page.
    ArtId
);
uuid_id!(
    /// An appearance slot's stable identity, unique within its appearance
    /// (#866).
    SlotId
);
uuid_id!(
    /// An effect's stable identity, unique within its appearance (#885).
    EffectId
);

/// A named paper size. ISO sizes are defined in millimetres, US sizes in
/// inches; [`size_pt`](Self::size_pt) converts exactly.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PageSize {
    A0,
    A1,
    A2,
    A3,
    A4,
    A5,
    Letter,
    Tabloid,
    Legal,
}

impl PageSize {
    pub const ALL: [PageSize; 9] = [
        PageSize::A0,
        PageSize::A1,
        PageSize::A2,
        PageSize::A3,
        PageSize::A4,
        PageSize::A5,
        PageSize::Letter,
        PageSize::Tabloid,
        PageSize::Legal,
    ];

    /// The preset's name, as `--size` and `page.tree.add`'s `size` take it.
    pub const fn name(self) -> &'static str {
        match self {
            PageSize::A0 => "A0",
            PageSize::A1 => "A1",
            PageSize::A2 => "A2",
            PageSize::A3 => "A3",
            PageSize::A4 => "A4",
            PageSize::A5 => "A5",
            PageSize::Letter => "Letter",
            PageSize::Tabloid => "Tabloid",
            PageSize::Legal => "Legal",
        }
    }

    /// The preset of `name`, case-insensitively.
    pub fn from_name(name: &str) -> Option<PageSize> {
        Self::ALL
            .into_iter()
            .find(|size| size.name().eq_ignore_ascii_case(name.trim()))
    }

    /// `[width, height]` in points: portrait (the shorter side first)
    /// unless `landscape`.
    pub fn size_pt(self, landscape: bool) -> [f64; 2] {
        let [w, h] = match self {
            PageSize::A0 => [841.0 * PT_PER_MM, 1189.0 * PT_PER_MM],
            PageSize::A1 => [594.0 * PT_PER_MM, 841.0 * PT_PER_MM],
            PageSize::A2 => [420.0 * PT_PER_MM, 594.0 * PT_PER_MM],
            PageSize::A3 => [297.0 * PT_PER_MM, 420.0 * PT_PER_MM],
            PageSize::A4 => [210.0 * PT_PER_MM, 297.0 * PT_PER_MM],
            PageSize::A5 => [148.0 * PT_PER_MM, 210.0 * PT_PER_MM],
            PageSize::Letter => [8.5 * PT_PER_IN, 11.0 * PT_PER_IN],
            PageSize::Tabloid => [11.0 * PT_PER_IN, 17.0 * PT_PER_IN],
            PageSize::Legal => [8.5 * PT_PER_IN, 14.0 * PT_PER_IN],
        };
        if landscape { [h, w] } else { [w, h] }
    }
}

impl FromStr for PageSize {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        PageSize::from_name(s).ok_or_else(|| {
            format!(
                "unknown page size {s:?}; one of {}",
                PageSize::ALL.map(PageSize::name).join(", ")
            )
        })
    }
}

/// Which way a guide runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum GuideAxis {
    /// A horizontal line at `y = position_pt`.
    Horizontal,
    /// A vertical line at `x = position_pt`.
    Vertical,
}

/// A ruler guide of a page: a line in page points that artwork can snap to.
/// It is not drawn in output.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Guide {
    pub axis: GuideAxis,
    /// Distance from the trim box's left edge (vertical) or top edge
    /// (horizontal), in points.
    pub position_pt: f64,
}

/// One page of a project: its trim size, margins, bleed and guides, and the
/// artwork on it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Page {
    pub id: PageId,
    pub name: String,
    /// `[width, height]` of the trim box, in points; each side is 1 to
    /// [`MAX_PAGE_SIDE_PT`].
    pub size_pt: [f64; 2],
    /// `[top, right, bottom, left]` margins inside the trim box, in points.
    pub margins_pt: [f64; 4],
    /// How far artwork may extend past the trim box on every side, in
    /// points.
    pub bleed_pt: f64,
    #[serde(default)]
    pub guides: Vec<Guide>,
    /// The artwork, bottom first: the last item draws on top.
    #[serde(default)]
    pub items: Vec<ArtNode>,
}

/// A historical source, never a live link. The snapshot identifies the
/// reviewed rendering. A feature's key is its table feature id, shared by
/// its marks and labels. The outer group's frame binding applies only while
/// it and the frame are siblings, so either can be detached by regrouping.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FrozenSource {
    pub layer: crate::LayerId,
    pub snapshot: String,
    pub key: String,
    pub frame: ArtId,
    #[serde(default)]
    pub bound: bool,
    /// Captured once on each layer group, independent of a later refresh.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub credits: Vec<String>,
}

/// One artwork object on a page.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ArtNode {
    pub id: ArtId,
    pub name: String,
    /// A hidden node is not drawn and not exported.
    pub visible: bool,
    /// A locked node refuses every edit except unlocking.
    pub locked: bool,
    /// `[a, b, c, d, e, f]`, child to parent: `x' = a·x + c·y + e`,
    /// `y' = b·x + d·y + f`, in page points, y down (see the module
    /// documentation).
    pub transform: [f64; 6],
    pub appearance: Appearance,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provenance: Option<Box<FrozenSource>>,
    /// A profile remains ordinary editable group artwork.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub route_profile: Option<Box<route_profile::RouteProfile>>,
    /// Materialised appearance follows this shared style until detached.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub graphic_style: Option<DefinitionId>,
    pub kind: ArtKind,
}

/// What an artwork node is: its geometry in its own space.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum ArtKind {
    /// A reference in the document library. The checked local bounds let
    /// hit testing and transforms work without duplicating the definition.
    SymbolInstance {
        symbol: DefinitionId,
        #[serde(default)]
        overrides: symbols::InstanceOverrides,
        bounds_pt: [f64; 4],
    },
    /// A rectangle spanning `(0, 0)–(w, h)` in the node's space, its corners
    /// rounded by `corner` points.
    Rect {
        w: f64,
        h: f64,
        #[serde(default)]
        corner: f64,
    },
    /// Ellipse inscribed in a box of w × h points.
    Ellipse { w: f64, h: f64 },
    /// Polygon fitted to the box, with one vertex at the top.
    Polygon { w: f64, h: f64, sides: u16 },
    /// Star fitted to the box. Inner is a fraction of the outer radius.
    Star {
        w: f64,
        h: f64,
        points: u16,
        inner: f64,
    },
    /// Line from (0, 0) to the signed endpoint (w, h) in points.
    Line { w: f64, h: f64 },
    /// Open and closed subpaths of Bézier nodes and the rule that decides
    /// what their fill covers ([`path`]).
    Path {
        subpaths: Vec<Subpath>,
        #[serde(default)]
        fill_rule: FillRule,
    },
    /// Text: `content` set in `font` at `anchor` on its first baseline,
    /// `align` saying which end of each line is there ([`text`]); or, by its
    /// `frame` (#851), wrapped in a box whose corner is the anchor or set
    /// along a path. Filled with the node's fill; no stroke.
    Text {
        content: String,
        font: FontSpec,
        #[serde(default)]
        align: TextAlign,
        /// Extra advance after each character, in points.
        #[serde(default)]
        tracking_pt: f64,
        /// `[x, y]` in the node's own space.
        #[serde(default)]
        anchor: [f64; 2],
        /// Point, area or path text (#851); point when absent.
        #[serde(default, skip_serializing_if = "TextFrame::is_point")]
        frame: TextFrame,
        /// The paragraph style the text is set in (#867, [`text_style`]):
        /// its values are in the text's own fields, but for `overrides`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        paragraph_style: Option<TextStyleId>,
        /// The properties set on the text itself on purpose, kept when its
        /// paragraph style changes (#867).
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        overrides: Vec<TextProp>,
        /// Style runs over byte ranges of `content` (#867): character
        /// styles and values for part of the text.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        runs: Vec<TextRun>,
        /// Baseline to baseline, in points; the font's own line spacing when
        /// absent (#867).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        leading_pt: Option<f64>,
        /// Extra space above and below each paragraph after the first and
        /// before the last, in points (#867).
        #[serde(default, skip_serializing_if = "text::is_zero")]
        space_before_pt: f64,
        #[serde(default, skip_serializing_if = "text::is_zero")]
        space_after_pt: f64,
        /// The left indent of every line, in points (#867).
        #[serde(default, skip_serializing_if = "text::is_zero")]
        indent_pt: f64,
    },
    /// A map frame ([`frame`], #844): a `w` × `h` box spanning `(0, 0)–(w,
    /// h)` in the node's space that shows the project's layers as `view`
    /// says, clipped to the box when `clip` is set. Its fill draws under
    /// the map and its stroke (the neatline) over it.
    Frame {
        w: f64,
        h: f64,
        view: FrameView,
        #[serde(default = "clip_by_default")]
        clip: bool,
    },
    /// A saved 3D view clipped to its own point box. The camera alone
    /// can be forked here. The crop and appearance remain shared.
    TerrainFrame {
        w: f64,
        h: f64,
        scene_id: crate::SceneId,
        view_id: crate::scene_view::SceneViewId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        camera_override: Option<crate::scene_mesh::SceneCamera>,
        /// Page lettering and its own reviewed anchors never follow edits
        /// to another placement of the same view.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        #[schemars(length(max = 64))]
        labels: Vec<terrain_frame::TerrainLabel>,
        /// Persistent publication requirements, independent of the
        /// temporary feature selection used to compare cameras.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        #[schemars(length(max = 8))]
        required_features: Vec<terrain_frame::TerrainRequirement>,
    },
    /// A group ([`group`], #855): child nodes, bottom first, each placed in
    /// the group's own space by its transform. It has no fill or stroke of
    /// its own (#866 adds that); hiding or locking it hides or locks them.
    /// A clipping group (#879, [`mask`]) names in `clip` the child, a
    /// rectangle or path directly in it, whose outline clips the others;
    /// that child is not drawn while it clips. A masked group (#882,
    /// [`mask`]) names in `mask` the child directly in it whose luminance or
    /// alpha modulates the others; that child is not drawn while it masks.
    Group {
        children: Vec<ArtNode>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        clip: Option<ArtId>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mask: Option<GroupMask>,
    },
    /// An attribution block ([`attribution`], #884): point text whose
    /// content is `prefix`, the credits of the sources `scope` shows joined
    /// by `separator`, then `suffix`, set in `text_style` at `anchor`.
    /// `credits` is what the session last regenerated, stored as it was.
    /// Filled with the node's fill; no stroke.
    Attribution {
        scope: AttributionScope,
        text_style: AttributionTextStyle,
        /// `[x, y]` in the node's own space.
        #[serde(default)]
        anchor: [f64; 2],
        /// A line break when absent: one credit a line.
        #[serde(default = "attribution::default_separator")]
        separator: String,
        #[serde(default)]
        prefix: String,
        #[serde(default)]
        suffix: String,
        /// The distinct credits, in the order the sources first draw.
        #[serde(default)]
        credits: Vec<String>,
    },
    /// A placed image ([`image`], #874): the `crop_px` rectangle `[x, y, w,
    /// h]` of the package asset `asset`'s `px` source pixels drawn into a
    /// `w` × `h` point box spanning `(0, 0)–(w, h)` in the node's space.
    /// Its fill draws under the pixels and its stroke over them.
    Image {
        /// The asset's plain name under `assets/`.
        asset: String,
        /// The asset's sha256, 64 lowercase hex digits.
        sha256: String,
        /// `[width, height]` of the source, in pixels.
        px: [u32; 2],
        /// `[x, y, w, h]` of the source pixels shown, from its top-left.
        crop_px: [f64; 4],
        w: f64,
        h: f64,
        /// The name of the ICC profile the source carries, recorded only;
        /// drawn without colour management until M5-24.
        #[serde(default)]
        profile: Option<String>,
        /// An external source. Its grant lives on the linking account.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        link: Option<image::ImageLink>,
        /// The file name the image was placed from.
        source_name: String,
    },
    /// A scale bar ([`furniture`], #853) measuring the map frame `frame`
    /// on the same page: its units, segments, the longest it may be
    /// (`length_hint_pt`), its style and its labels. Its lengths and labels
    /// are derived from the frame when drawn, never stored. Drawn in the
    /// node's fill; no stroke.
    ScaleBar {
        frame: ArtId,
        #[serde(default)]
        units: ScaleUnits,
        #[serde(default = "furniture_segments")]
        segments: u8,
        length_hint_pt: f64,
        #[serde(default)]
        style: ScaleBarStyle,
        label_format: ScaleLabelFormat,
    },
    /// A north arrow ([`north_arrow`], #865) pointing to true or grid north
    /// (`mode`) of the map frame `frame` on the same page, taken at
    /// `reference`: the frame's centre or a geo-anchored point. Its
    /// direction is derived from the frame when drawn, never stored. It
    /// turns in the square `(0, 0)–(size_pt, size_pt)`; its "N" is set in
    /// `font`. Drawn in the node's fill; no stroke.
    NorthArrow {
        frame: ArtId,
        #[serde(default)]
        mode: NorthMode,
        #[serde(default)]
        reference: NorthReference,
        #[serde(default)]
        style: NorthArrowStyle,
        size_pt: f64,
        font: FontSpec,
    },
    /// A legend ([`legend`], #856) listing the style rules of the layers
    /// the map frame `frame` on the same page shows, each with a sample of
    /// its symbol: which entries (`entries_policy`), in how many `columns`,
    /// each column at most `max_height_pt` tall, under an optional
    /// `heading`, set in `text_style`. Its entries are derived from the
    /// frame when drawn, never stored. Labels and heading are drawn in the
    /// node's fill; no stroke.
    Legend {
        frame: ArtId,
        #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
        overrides: LegendOverrides,
        #[serde(default)]
        entries_policy: LegendPolicy,
        #[serde(default = "legend::default_columns")]
        columns: u8,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max_height_pt: Option<f64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        heading: Option<String>,
        text_style: AttributionTextStyle,
    },
}

const fn furniture_segments() -> u8 {
    furniture::DEFAULT_SCALE_BAR_SEGMENTS
}

fn clip_by_default() -> bool {
    true
}

/// The input a refused page or artwork value is in, named as the page and
/// artwork JSON shapes spell it ([`name`](Self::name)), so a caller can
/// point at the argument that holds it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArtField {
    Name,
    SizePt,
    MarginsPt,
    BleedPt,
    Guides,
    /// A page's artwork: too many items, a duplicate id or an invalid node.
    Items,
    Transform,
    CornerPt,
    Sides,
    Points,
    Inner,
    StrokeWidthPt,
    /// A path's nodes (#842).
    Subpaths,
    /// A path's nodes given as SVG path data (#842).
    SvgD,
    /// A path's fill rule (#842).
    FillRule,
    /// A text's content (#845).
    Content,
    /// A text's font as a whole (#845).
    Font,
    /// A text's font family, size and weight (#845).
    FontFamily,
    FontSizePt,
    FontWeight,
    /// A text's alignment and tracking (#845).
    Align,
    TrackingPt,
    /// A text's anchor in its own space (#845).
    Anchor,
    /// A node's stroke, which a text refuses (#845).
    Stroke,
    /// A map frame's view centre (#844).
    Center,
    /// A map frame's scale denominator (#844).
    ScaleDenominator,
    /// A map frame's view rotation (#844, #895).
    RotationDeg,
    /// Whether a map frame clips its map (#844).
    Clip,
    /// A map frame's own CRS (#850).
    Crs,
    /// A map frame's extent to fit (#850).
    FitExtent,
    /// A node's fill colour (#854).
    Fill,
    /// A text's frame as a whole (#851).
    TextFrame,
    /// An area text's box width, height and inset (#851).
    TextFrameW,
    TextFrameH,
    TextFrameInset,
    /// A path text's path and offset (#851).
    TextFramePath,
    TextFrameOffset,
    /// An appearance's slots as a whole (#866).
    Slots,
    /// One appearance slot's fields (#866), reported under `/slots/<i>`.
    SlotId,
    SlotPaint,
    SlotOpacity,
    SlotBlend,
    SlotWidthPt,
    SlotCap,
    SlotJoin,
    SlotDash,
    SlotAlign,
    SlotWidthProfile,
    SlotMarkers,
    SlotEnabled,
    SlotKind,
    /// A group's children (#855): too deep, a duplicate id or an invalid
    /// child.
    Children,
    /// An attribution block's scope, separator, prefix, suffix and credit
    /// lines (#884).
    Scope,
    Separator,
    Prefix,
    Suffix,
    Credits,
    /// An image's asset name (#874).
    Asset,
    /// An image's asset fingerprint (#874).
    Sha256,
    /// An image's source size in pixels (#874).
    Px,
    /// An image's crop in source pixels (#874).
    CropPx,
    /// An image's ICC profile name (#874).
    Profile,
    /// The file name an image was placed from (#874).
    SourceName,
    /// The map frame a scale bar is linked to (#853).
    LinkedFrame,
    /// The scene, saved view and optional page-local camera.
    SceneId,
    ViewId,
    CameraOverride,
    TerrainLabels,
    RequiredFeatures,
    /// A scale bar's units (#853).
    Units,
    /// A scale bar's segments (#853).
    Segments,
    /// The longest a scale bar may be, in points (#853).
    LengthHintPt,
    /// A scale bar's style (#853).
    BarStyle,
    /// Whether a scale bar draws its note (#853).
    ShowNote,
    /// An appearance's effects as a whole (#885).
    Effects,
    /// One effect's fields (#885), reported under `/effects/<i>`.
    EffectId,
    EffectDxPt,
    EffectDyPt,
    EffectBlurPt,
    EffectColor,
    EffectOpacity,
    EffectRadiusPt,
    EffectSizePt,
    EffectChoke,
    /// A group's mask (#882): a child that is not directly in it, a map
    /// frame, the clip child, or masked groups nested too deep.
    Mask,
    /// A map frame's graticules and projected grids (#872).
    Grids,
    /// A text's paragraph style, overrides, style runs and a run's range
    /// (#867).
    ParagraphStyle,
    Overrides,
    Runs,
    RunsRange,
    /// A text's leading, paragraph spacing and indent (#867).
    LeadingPt,
    SpaceBeforePt,
    SpaceAfterPt,
    IndentPt,
    /// Which north a north arrow shows (#865).
    NorthMode,
    /// Where a north arrow takes north (#865).
    NorthReference,
    /// A north arrow's style (#865).
    ArrowStyle,
    /// A north arrow's size, in points (#865).
    ArrowSizePt,
    /// Which entries a legend lists (#856).
    LegendOverrides,
    EntriesPolicy,
    /// A legend's columns (#856).
    Columns,
    /// The tallest a legend's column may be, in points (#856).
    MaxHeightPt,
    /// A legend's heading (#856).
    Heading,
}

impl ArtField {
    /// `"name"`, `"size_pt"`, `"margins_pt"`, `"bleed_pt"`, `"guides"`,
    /// `"items"`, `"transform"`, `"corner_pt"`, `"stroke_width_pt"`,
    /// `"subpaths"`, `"svg_d"`, `"fill_rule"`, `"content"`, `"font"`, `"align"`,
    /// `"tracking_pt"`, `"anchor"`, `"stroke"`, `"center"`,
    /// `"scale_denominator"`, `"rotation_deg"`, `"clip"`, `"crs"`,
    /// `"fit_extent"` or `"frame"`, an attribution block's (#884) `"scope"`,
    /// `"separator"`, `"prefix"`, `"suffix"` or `"credits"`, a scale
    /// bar's (#853) `"frame"` (its linked map frame: the same JSON key as a
    /// text's frame, since each kind owns one), `"units"`, `"segments"`,
    /// `"length_hint_pt"`, `"style"` and `"label_format/show_note"`, a
    /// legend's (#856) `"frame"`, `"entries_policy"`, `"columns"`,
    /// `"max_height_pt"` and `"heading"`, or a north arrow's (#865)
    /// `"frame"`, `"mode"`, `"reference"`, `"style"` and `"size_pt"`; a
    /// font's own fields are the JSON pointer
    /// below `font`: `"font/family"`, `"font/size_pt"`, `"font/weight"`, a
    /// text frame's below `frame`: `"frame/w"`, `"frame/h"`,
    /// `"frame/inset"`, `"frame/path"`, `"frame/offset"`; an appearance's
    /// `"slots"`, and a slot's own fields (#866) as the slot spells them:
    /// `"id"`, `"paint"`, `"opacity"`, `"blend"`, `"width_pt"`, `"cap"`,
    /// `"join"`, `"dash"`, `"align"`, `"enabled"`, `"kind"`; an
    /// appearance's `"effects"`, and an effect's own fields (#885) as the
    /// effect spells them: `"id"`, `"dx_pt"`, `"dy_pt"`, `"blur_pt"`,
    /// `"color"`, `"opacity"`, `"radius_pt"`; an image's `"asset"`,
    /// `"sha256"`, `"px"`, `"crop_px"`, `"profile"` or `"source_name"` (#874).
    pub const fn name(self) -> &'static str {
        match self {
            ArtField::Name => "name",
            ArtField::SizePt => "size_pt",
            ArtField::MarginsPt => "margins_pt",
            ArtField::BleedPt => "bleed_pt",
            ArtField::Guides => "guides",
            ArtField::Items => "items",
            ArtField::Transform => "transform",
            ArtField::CornerPt => "corner_pt",
            ArtField::Sides => "sides",
            ArtField::Points => "points",
            ArtField::Inner => "inner",
            ArtField::StrokeWidthPt => "stroke_width_pt",
            ArtField::Subpaths => "subpaths",
            ArtField::SvgD => "svg_d",
            ArtField::FillRule => "fill_rule",
            ArtField::Content => "content",
            ArtField::Font => "font",
            ArtField::FontFamily => "font/family",
            ArtField::FontSizePt => "font/size_pt",
            ArtField::FontWeight => "font/weight",
            ArtField::Align => "align",
            ArtField::TrackingPt => "tracking_pt",
            ArtField::Anchor => "anchor",
            ArtField::Stroke => "stroke",
            ArtField::Center => "center",
            ArtField::ScaleDenominator => "scale_denominator",
            ArtField::RotationDeg => "rotation_deg",
            ArtField::Clip => "clip",
            ArtField::Crs => "crs",
            ArtField::FitExtent => "fit_extent",
            ArtField::Fill => "fill",
            ArtField::TextFrame => "frame",
            ArtField::TextFrameW => "frame/w",
            ArtField::TextFrameH => "frame/h",
            ArtField::TextFrameInset => "frame/inset",
            ArtField::TextFramePath => "frame/path",
            ArtField::TextFrameOffset => "frame/offset",
            ArtField::Slots => "slots",
            ArtField::SlotId => "id",
            ArtField::SlotPaint => "paint",
            ArtField::SlotOpacity => "opacity",
            ArtField::SlotBlend => "blend",
            ArtField::SlotWidthPt => "width_pt",
            ArtField::SlotCap => "cap",
            ArtField::SlotJoin => "join",
            ArtField::SlotDash => "dash",
            ArtField::SlotAlign => "align",
            ArtField::SlotWidthProfile => "width_profile",
            ArtField::SlotMarkers => "markers",
            ArtField::SlotEnabled => "enabled",
            ArtField::SlotKind => "kind",
            ArtField::Children => "children",
            ArtField::Scope => "scope",
            ArtField::Separator => "separator",
            ArtField::Prefix => "prefix",
            ArtField::Suffix => "suffix",
            ArtField::Credits => "credits",
            ArtField::Asset => "asset",
            ArtField::Sha256 => "sha256",
            ArtField::Px => "px",
            ArtField::CropPx => "crop_px",
            ArtField::Profile => "profile",
            ArtField::SourceName => "source_name",
            ArtField::LinkedFrame => "frame",
            ArtField::SceneId => "scene_id",
            ArtField::ViewId => "view_id",
            ArtField::CameraOverride => "camera_override",
            ArtField::TerrainLabels => "labels",
            ArtField::RequiredFeatures => "required_features",
            ArtField::Units => "units",
            ArtField::Segments => "segments",
            ArtField::LengthHintPt => "length_hint_pt",
            ArtField::BarStyle => "style",
            ArtField::ShowNote => "label_format/show_note",
            ArtField::Effects => "effects",
            ArtField::EffectId => "id",
            ArtField::EffectDxPt => "dx_pt",
            ArtField::EffectDyPt => "dy_pt",
            ArtField::EffectBlurPt => "blur_pt",
            ArtField::EffectColor => "color",
            ArtField::EffectOpacity => "opacity",
            ArtField::EffectRadiusPt => "radius_pt",
            ArtField::EffectSizePt => "size_pt",
            ArtField::EffectChoke => "choke",
            ArtField::Mask => "mask",
            ArtField::Grids => "grids",
            ArtField::ParagraphStyle => "paragraph_style",
            ArtField::Overrides => "overrides",
            ArtField::Runs => "runs",
            ArtField::RunsRange => "runs/range",
            ArtField::LeadingPt => "leading_pt",
            ArtField::SpaceBeforePt => "space_before_pt",
            ArtField::SpaceAfterPt => "space_after_pt",
            ArtField::IndentPt => "indent_pt",
            ArtField::NorthMode => "mode",
            ArtField::NorthReference => "reference",
            ArtField::ArrowStyle => "style",
            ArtField::ArrowSizePt => "size_pt",
            ArtField::LegendOverrides => "overrides",
            ArtField::EntriesPolicy => "entries_policy",
            ArtField::Columns => "columns",
            ArtField::MaxHeightPt => "max_height_pt",
            ArtField::Heading => "heading",
        }
    }
}

/// A refused page or artwork value: the field it is in and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArtError {
    pub field: ArtField,
    pub message: String,
    /// Set when the value is well formed but asks for something not
    /// implemented yet: the issue that owns it. Callers report it as
    /// unavailable rather than out of range.
    pub unavailable_until: Option<&'static str>,
    /// The appearance slot the value is in, by index, for a slot's field
    /// (#866): reported at `/slots/<i>/<field>`.
    pub slot: Option<usize>,
    /// The appearance effect the value is in, by index, for an effect's
    /// field (#885): reported at `/effects/<i>/<field>`.
    pub effect: Option<usize>,
}

impl ArtError {
    pub fn new(field: ArtField, message: impl Into<String>) -> ArtError {
        ArtError {
            field,
            message: message.into(),
            unavailable_until: None,
            slot: None,
            effect: None,
        }
    }

    /// A value refused in field `field` of appearance slot `index` (#866).
    pub fn in_slot(index: usize, field: ArtField, message: impl Into<String>) -> ArtError {
        ArtError {
            slot: Some(index),
            ..ArtError::new(field, message)
        }
    }

    /// A value refused because what it asks for is owned by `issue` and not
    /// available yet.
    pub fn unavailable(
        field: ArtField,
        issue: &'static str,
        message: impl Into<String>,
    ) -> ArtError {
        ArtError {
            unavailable_until: Some(issue),
            ..ArtError::new(field, message)
        }
    }
}

impl fmt::Display for ArtError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for ArtError {}

impl From<ArtError> for String {
    fn from(error: ArtError) -> String {
        error.message
    }
}

/// The identity transform.
pub const IDENTITY: [f64; 6] = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];

/// Map a point from a node's local space to its parent's with the transform
/// `t = [a, b, c, d, e, f]`: `x' = a·x + c·y + e`, `y' = b·x + d·y + f`
/// (ADR 0015).
pub fn apply_transform(t: &[f64; 6], p: [f64; 2]) -> [f64; 2] {
    let [a, b, c, d, e, f] = *t;
    [a * p[0] + c * p[1] + e, b * p[0] + d * p[1] + f]
}

/// Whether `name` is 1 to [`MAX_NAME_BYTES`] bytes, not blank, without
/// control characters.
pub fn is_valid_name(name: &str) -> bool {
    !name.trim().is_empty() && name.len() <= MAX_NAME_BYTES && !name.chars().any(char::is_control)
}

fn check_name(what: &str, name: &str) -> Result<(), ArtError> {
    if is_valid_name(name) {
        Ok(())
    } else {
        Err(ArtError::new(
            ArtField::Name,
            format!("{what} name {name:?} must be 1–{MAX_NAME_BYTES} bytes of printable text"),
        ))
    }
}

impl Page {
    /// A page of `size_pt` without margins, bleed, guides or artwork.
    pub fn new(name: impl Into<String>, size_pt: [f64; 2]) -> Page {
        Page {
            id: PageId::new(),
            name: name.into(),
            size_pt,
            margins_pt: [0.0; 4],
            bleed_pt: 0.0,
            guides: Vec::new(),
            items: Vec::new(),
        }
    }

    /// Check the page and its artwork: finite values everywhere, each side 1
    /// to [`MAX_PAGE_SIDE_PT`], margins not negative and leaving room inside
    /// the trim box, bleed 0 to [`MAX_PAGE_SIDE_PT`], at most
    /// [`MAX_ITEMS_PER_PAGE`] items and [`MAX_GUIDES_PER_PAGE`] guides,
    /// artwork ids unique on the page and every node valid. A node's own
    /// failure is reported as [`ArtField::Items`].
    pub fn validate(&self) -> Result<(), ArtError> {
        check_name("page", &self.name)?;
        let name = &self.name;
        let fail = |field, message: String| Err(ArtError::new(field, message));
        let [w, h] = self.size_pt;
        if !(w.is_finite() && h.is_finite())
            || !(1.0..=MAX_PAGE_SIDE_PT).contains(&w)
            || !(1.0..=MAX_PAGE_SIDE_PT).contains(&h)
        {
            return fail(
                ArtField::SizePt,
                format!(
                    "page “{name}” size {w}×{h} pt: each side must be 1 to {MAX_PAGE_SIDE_PT} pt"
                ),
            );
        }
        let [top, right, bottom, left] = self.margins_pt;
        if self.margins_pt.iter().any(|m| !m.is_finite() || *m < 0.0) {
            return fail(
                ArtField::MarginsPt,
                format!("page “{name}” margins must be finite and not negative"),
            );
        }
        if left + right >= w || top + bottom >= h {
            return fail(
                ArtField::MarginsPt,
                format!("page “{name}” margins leave no room inside its {w}×{h} pt trim box"),
            );
        }
        if !(self.bleed_pt.is_finite() && (0.0..=MAX_PAGE_SIDE_PT).contains(&self.bleed_pt)) {
            return fail(
                ArtField::BleedPt,
                format!(
                    "page “{name}” bleed must be 0 to {MAX_PAGE_SIDE_PT} pt, not {}",
                    self.bleed_pt
                ),
            );
        }
        if self.guides.len() > MAX_GUIDES_PER_PAGE {
            return fail(
                ArtField::Guides,
                format!("page “{name}” has more than {MAX_GUIDES_PER_PAGE} guides"),
            );
        }
        if self.guides.iter().any(|g| !g.position_pt.is_finite()) {
            return fail(
                ArtField::Guides,
                format!("page “{name}” guide positions must be finite"),
            );
        }
        // Children of groups count (#855).
        if group::count(&self.items) > MAX_ITEMS_PER_PAGE {
            return fail(
                ArtField::Items,
                format!("page “{name}” has more than {MAX_ITEMS_PER_PAGE} items"),
            );
        }
        for node in &self.items {
            node.validate()
                .map_err(|e| ArtError::new(ArtField::Items, e.message))?;
        }
        if let Some(id) = group::collect_ids(&self.items, &mut HashSet::new()) {
            return fail(ArtField::Items, format!("artwork id {id} is used twice"));
        }
        Ok(())
    }

    /// The index of artwork `id` among the page's items.
    pub fn item_index(&self, id: ArtId) -> Option<usize> {
        self.items.iter().position(|n| n.id == id)
    }
}

impl ArtNode {
    pub(crate) fn has_versioned_content(&self) -> bool {
        self.required_reader() > crate::project::BASE_SCHEMA_VERSION
    }

    pub(crate) fn required_reader(&self) -> u32 {
        if let ArtKind::TerrainFrame {
            labels,
            required_features,
            ..
        } = &self.kind
        {
            return if !required_features.is_empty() {
                crate::project::TERRAIN_REQUIREMENTS_SCHEMA_VERSION
            } else if !labels.is_empty() {
                crate::project::TERRAIN_LABEL_SCHEMA_VERSION
            } else {
                crate::project::TERRAIN_FRAME_SCHEMA_VERSION
            };
        }
        if self.route_profile.is_some() {
            return crate::project::PROFILE_SCHEMA_VERSION;
        }
        if matches!(
            self.kind,
            ArtKind::Ellipse { .. }
                | ArtKind::Polygon { .. }
                | ArtKind::Star { .. }
                | ArtKind::Line { .. }
        ) {
            return crate::project::SHAPE_SCHEMA_VERSION;
        }
        if self.graphic_style.is_some() || matches!(self.kind, ArtKind::SymbolInstance { .. }) {
            return crate::project::LIBRARY_SCHEMA_VERSION;
        }
        let mut own = self.appearance.required_reader();
        if self.provenance.is_some() {
            own = own.max(crate::project::FREEZE_SCHEMA_VERSION);
        }
        if matches!(&self.kind, ArtKind::Image { link: Some(_), .. }) {
            own = own.max(crate::project::LINKED_IMAGE_SCHEMA_VERSION);
        }
        if let ArtKind::Group { children, .. } = &self.kind {
            children
                .iter()
                .map(Self::required_reader)
                .fold(own, u32::max)
        } else {
            own
        }
    }

    /// A visible, unlocked node of `kind` with the identity transform and no
    /// fill or stroke.
    pub fn new(name: impl Into<String>, kind: ArtKind) -> ArtNode {
        ArtNode {
            id: ArtId::new(),
            name: name.into(),
            visible: true,
            locked: false,
            transform: IDENTITY,
            appearance: Appearance::none(),
            provenance: None,
            route_profile: None,
            graphic_style: None,
            kind,
        }
    }

    /// Check the node: a valid name; a finite transform whose determinant
    /// is finite and not zero and whose entries are each at most
    /// [`MAX_ART_EXTENT_PT`] in magnitude (ADR 0015); a valid appearance and
    /// geometry; and [`page_bounds`](Self::page_bounds) within
    /// ±[`MAX_ART_EXTENT_PT`] on both axes, reported as
    /// [`ArtField::Transform`].
    pub fn validate(&self) -> Result<(), ArtError> {
        check_name("artwork", &self.name)?;
        if let Some(profile) = &self.route_profile {
            if !matches!(self.kind, ArtKind::Group { .. }) || self.provenance.is_some() {
                return Err(ArtError::new(
                    ArtField::Items,
                    "A route profile must be a standalone artwork group",
                ));
            }
            profile
                .validate()
                .map_err(|m| ArtError::new(ArtField::Items, m))?;
        }
        if let Some(source) = &self.provenance
            && (source.snapshot.len() != 64
                || !source.snapshot.bytes().all(|b| b.is_ascii_hexdigit())
                || source.key.is_empty()
                || source.key.len() > 256
                || source.credits.iter().map(String::len).sum::<usize>() > 65536
                || (source.bound && !matches!(self.kind, ArtKind::Group { .. })))
        {
            return Err(ArtError::new(
                ArtField::Items,
                "invalid frozen artwork provenance",
            ));
        }
        let name = &self.name;
        check_transform(name, &self.transform)?;
        let context = |e: ArtError| ArtError {
            message: format!("artwork “{name}”: {e}"),
            ..e
        };
        self.appearance.validate().map_err(context)?;
        self.kind
            .check_appearance(&self.appearance)
            .map_err(context)?;
        self.kind.validate().map_err(context)?;
        if let ArtKind::Frame { .. } = self.kind {
            frame::validate_transform(&self.transform).map_err(context)?;
        }
        if let ArtKind::TerrainFrame { .. } = self.kind {
            furniture::check_rigid("terrain frame", "size_pt", &self.transform).map_err(context)?;
        }
        // Each child's page transform is bounded as a node's own (#855).
        if let ArtKind::Group { children, .. } = &self.kind {
            group::check_nested(children, &self.transform).map_err(context)?;
        }
        if let ArtKind::ScaleBar { .. } = self.kind {
            furniture::validate_transform(&self.transform).map_err(context)?;
        }
        if let ArtKind::NorthArrow { .. } = self.kind {
            furniture::check_rigid("north arrow", "size_pt", &self.transform).map_err(context)?;
        }
        if let ArtKind::Legend { .. } = self.kind {
            legend::validate_transform(&self.transform).map_err(context)?;
        }
        self.check_reach_through(&self.transform)
    }

    /// Check the complete content, including clipped and masked children.
    pub(crate) fn check_reach_through(&self, transform: &[f64; 6]) -> Result<(), ArtError> {
        let name = &self.name;
        let reach = mask::content_bounds_through(self, transform)
            .iter()
            .fold(0.0_f64, |m, v| m.max(v.abs()));
        if !reach.is_finite() || reach > MAX_ART_EXTENT_PT {
            return Err(ArtError::new(
                ArtField::Transform,
                format!(
                    "artwork “{name}” reaches {reach} pt from the page origin once transformed; \
                 it must stay within ±{MAX_ART_EXTENT_PT} pt"
                ),
            ));
        }
        Ok(())
    }

    /// `[min_x, min_y, max_x, max_y]` of the geometry in the node's own
    /// space, before its transform.
    pub fn local_bounds(&self) -> [f64; 4] {
        self.kind.local_bounds()
    }

    /// `[min_x, min_y, max_x, max_y]` of the geometry on the page, through
    /// the node's transform: exact for every kind (a rectangle's mapped
    /// corners, a path's curve extremes after the transform), without the
    /// stroke's width. A text's is its anchor's page position, an area
    /// text's its box: its glyphs take the shaper (`carto_render::art_text`).
    pub fn page_bounds(&self) -> [f64; 4] {
        self.bounds_through(&self.transform)
    }

    /// Map object fractions to the geometry's tight bounds in its own space.
    /// Both editable handles and compiled paint use these same curve extrema.
    pub fn object_paint_to_local(&self) -> [f64; 6] {
        let [x0, y0, x1, y1] = self.local_bounds();
        [x1 - x0, 0., 0., y1 - y0, x0, y0]
    }

    /// [`page_bounds`](Self::page_bounds) of the node inside a group whose
    /// transform to the page is `parent` (#855): its geometry through
    /// `parent · transform`.
    pub fn bounds_in(&self, parent: &[f64; 6]) -> [f64; 4] {
        self.bounds_through(&transform::compose(parent, &self.transform))
    }

    /// The geometry's bounds through `t`, the node's whole transform to the
    /// space they are in. A group's are its children's, through `t`.
    pub fn bounds_through(&self, t: &[f64; 6]) -> [f64; 4] {
        let mut bounds = match &self.kind {
            ArtKind::Rect { w, h, .. }
            | ArtKind::Frame { w, h, .. }
            | ArtKind::TerrainFrame { w, h, .. }
            | ArtKind::Image { w, h, .. } => transformed_box(t, [0.0, 0.0, *w, *h]),
            ArtKind::Ellipse { .. }
            | ArtKind::Polygon { .. }
            | ArtKind::Star { .. }
            | ArtKind::Line { .. } => path::bounds(&[shape::outline(&self.kind)], t),
            ArtKind::Path { subpaths, .. } => path::bounds(subpaths, t),
            ArtKind::Text { anchor, frame, .. } => transformed_box(t, text::bounds(*anchor, frame)),
            ArtKind::Group { children, clip, .. } => match mask::clip_child(children, *clip) {
                Some(by) => by.bounds_in(t),
                None => group::bounds(children, t),
            },
            ArtKind::Attribution { anchor, .. } => transformed_box(t, attribution::bounds(*anchor)),
            ArtKind::SymbolInstance { .. }
            | ArtKind::ScaleBar { .. }
            | ArtKind::Legend { .. }
            | ArtKind::NorthArrow { .. } => transformed_box(t, self.kind.local_bounds()),
        };
        for slot in self
            .appearance
            .slots()
            .iter()
            .filter(|s| s.enabled && s.kind.uses_stroke_detail())
        {
            if let Some((paths, rule)) = stroke_detail::shape_paths(&self.kind)
                && let Ok(ink) = stroke_detail::outline(&paths, rule, slot)
                && !ink.is_empty()
            {
                let paint = path::bounds(&ink, t);
                bounds = [
                    bounds[0].min(paint[0]),
                    bounds[1].min(paint[1]),
                    bounds[2].max(paint[2]),
                    bounds[3].max(paint[3]),
                ];
            }
        }
        bounds
    }
}

/// A node transform's own bounds (ADR 0015, #840): finite, not singular,
/// translation and linear part each within ±[`MAX_ART_EXTENT_PT`]. `name`
/// is the node's, for the message.
pub(crate) fn check_transform(name: &str, t: &[f64; 6]) -> Result<(), ArtError> {
    let transform = |message: String| Err(ArtError::new(ArtField::Transform, message));
    if t.iter().any(|v| !v.is_finite()) {
        return transform(format!("artwork “{name}” transform must be finite"));
    }
    let [a, b, c, d, e, f] = *t;
    let det = a * d - b * c;
    if !det.is_finite() || det == 0.0 {
        return transform(format!(
            "artwork “{name}” transform must not be singular (its determinant is {det})"
        ));
    }
    if e.abs() > MAX_ART_EXTENT_PT || f.abs() > MAX_ART_EXTENT_PT {
        return transform(format!(
            "artwork “{name}” translation {e}, {f} pt must be within ±{MAX_ART_EXTENT_PT} pt"
        ));
    }
    if [a, b, c, d].iter().any(|v| v.abs() > MAX_ART_EXTENT_PT) {
        return transform(format!(
            "artwork “{name}” transform scales by more than {MAX_ART_EXTENT_PT}: \
             a, b, c and d must be within ±{MAX_ART_EXTENT_PT}"
        ));
    }
    Ok(())
}

/// `[min_x, min_y, max_x, max_y]` of box `b`'s four corners mapped through
/// `t`: exact for an affine map.
pub fn transformed_box(t: &[f64; 6], b: [f64; 4]) -> [f64; 4] {
    let corners =
        [[b[0], b[1]], [b[2], b[1]], [b[0], b[3]], [b[2], b[3]]].map(|p| apply_transform(t, p));
    corners.iter().fold(
        [
            f64::INFINITY,
            f64::INFINITY,
            f64::NEG_INFINITY,
            f64::NEG_INFINITY,
        ],
        |b, p| {
            [
                b[0].min(p[0]),
                b[1].min(p[1]),
                b[2].max(p[0]),
                b[3].max(p[1]),
            ]
        },
    )
}

impl ArtKind {
    /// The kind's name as serialized (`"rect"`), and as a label reads it.
    pub fn kind_name(&self) -> &'static str {
        match self {
            ArtKind::Rect { .. } => "rect",
            ArtKind::Ellipse { .. } => "ellipse",
            ArtKind::Polygon { .. } => "polygon",
            ArtKind::Star { .. } => "star",
            ArtKind::Line { .. } => "line",
            ArtKind::Path { .. } => "path",
            ArtKind::Text { .. } => "text",
            ArtKind::Frame { .. } => "frame",
            ArtKind::TerrainFrame { .. } => "terrain_frame",
            ArtKind::Group { .. } => "group",
            ArtKind::Attribution { .. } => "attribution",
            ArtKind::Image { .. } => "image",
            ArtKind::ScaleBar { .. } => "scale_bar",
            ArtKind::NorthArrow { .. } => "north_arrow",
            ArtKind::Legend { .. } => "legend",
            ArtKind::SymbolInstance { .. } => "symbol_instance",
        }
    }

    /// The noun an Undo label uses: "Add rectangle “Box”".
    pub fn noun(&self) -> &'static str {
        match self {
            ArtKind::Rect { .. } => "rectangle",
            ArtKind::Ellipse { .. } => "ellipse",
            ArtKind::Polygon { .. } => "polygon",
            ArtKind::Star { .. } => "star",
            ArtKind::Line { .. } => "line",
            ArtKind::Path { .. } => "path",
            ArtKind::Text { .. } => "text",
            ArtKind::Frame { .. } => "map frame",
            ArtKind::TerrainFrame { .. } => "terrain frame",
            ArtKind::Group { .. } => "group",
            ArtKind::Attribution { .. } => "attribution",
            ArtKind::Image { .. } => "image",
            ArtKind::ScaleBar { .. } => "scale bar",
            ArtKind::NorthArrow { .. } => "north arrow",
            ArtKind::SymbolInstance { .. } => "symbol instance",
            ArtKind::Legend { .. } => "legend",
        }
    }

    pub fn validate(&self) -> Result<(), ArtError> {
        match self {
            ArtKind::SymbolInstance {
                bounds_pt: [l, t, r, b],
                ..
            } => {
                if [*l, *t, *r, *b].iter().all(|n| n.is_finite()) && l <= r && t <= b {
                    Ok(())
                } else {
                    Err(ArtError::new(ArtField::Transform, "Invalid symbol bounds"))
                }
            }
            ArtKind::Rect { w, h, corner } => rect::validate(*w, *h, *corner),
            ArtKind::Ellipse { .. }
            | ArtKind::Polygon { .. }
            | ArtKind::Star { .. }
            | ArtKind::Line { .. } => shape::validate(self),
            ArtKind::Path { subpaths, .. } => path::validate_subpaths(subpaths),
            ArtKind::Text {
                content,
                font,
                tracking_pt,
                anchor,
                frame,
                ..
            } => text::validate(content, font, *tracking_pt, *anchor)
                .and_then(|()| text::validate_frame(frame))
                .and_then(|()| text::validate_styling(self)),
            ArtKind::Frame { w, h, view, .. } => frame::validate(*w, *h, view),
            ArtKind::TerrainFrame {
                w,
                h,
                scene_id,
                view_id,
                camera_override,
                labels,
                required_features,
            } => terrain_frame::validate(
                *w,
                *h,
                *scene_id,
                *view_id,
                *camera_override,
                labels,
                required_features,
            ),
            ArtKind::Attribution {
                text_style,
                anchor,
                separator,
                prefix,
                suffix,
                credits,
                ..
            } => attribution::validate(text_style, *anchor, separator, prefix, suffix, credits),
            ArtKind::Group {
                children,
                clip,
                mask,
            } => group::validate(children)
                .and_then(|()| mask::validate(children, *clip))
                .and_then(|()| mask::validate_mask(children, *clip, mask.as_ref())),
            ArtKind::Image {
                asset,
                sha256,
                px,
                crop_px,
                w,
                h,
                profile,
                source_name,
                link,
            } => image::validate(&image::ImageFields {
                asset,
                sha256,
                px: *px,
                crop_px: *crop_px,
                w: *w,
                h: *h,
                profile: profile.as_deref(),
                link: link.as_ref(),
                source_name,
            }),
            ArtKind::ScaleBar {
                segments,
                length_hint_pt,
                label_format,
                ..
            } => furniture::validate(*segments, *length_hint_pt, label_format),
            ArtKind::NorthArrow {
                size_pt,
                font,
                reference,
                ..
            } => north_arrow::validate(*size_pt, font, reference),
            ArtKind::Legend {
                columns,
                max_height_pt,
                heading,
                text_style,
                overrides,
                ..
            } => {
                legend::validate_overrides(overrides)?;
                legend::validate(*columns, *max_height_pt, heading.as_deref(), text_style)
            }
        }
    }

    /// Whether the kind takes `appearance`: every kind but text and group
    /// takes any valid stack of fill and stroke slots; text refuses a stroke
    /// ([`text`]) and takes at most one plain fill (#866); a group takes no
    /// slot of its own (#855): its items carry their own.
    pub fn check_appearance(&self, appearance: &Appearance) -> Result<(), ArtError> {
        if appearance
            .slots()
            .iter()
            .any(|s| s.kind.uses_stroke_detail())
        {
            self.validate()?;
        }
        for (i, slot) in appearance
            .slots()
            .iter()
            .enumerate()
            .filter(|(_, s)| s.kind.uses_stroke_detail())
        {
            let (paths, rule) = stroke_detail::shape_paths(self).ok_or_else(|| {
                ArtError::in_slot(
                    i,
                    ArtField::SlotKind,
                    "Detailed strokes require a path or shape",
                )
            })?;
            stroke_detail::outline(&paths, rule, slot)
                .map_err(|e| ArtError { slot: Some(i), ..e })?;
        }
        if appearance.contains_surface_paint()
            && !self.is_parametric_shape()
            && !matches!(self, ArtKind::Path { .. })
        {
            return Err(ArtError::new(
                ArtField::SlotPaint,
                "gradient and pattern paints require a shape or path",
            ));
        }
        if appearance.slots().iter().any(|s| {
            s.paint
                .gradient()
                .is_some_and(|g| g.units == surface_paint::GradientSpace::Object)
        }) {
            let [x0, y0, x1, y1] = self.local_bounds();
            if x1 <= x0 || y1 <= y0 {
                return Err(ArtError::new(
                    ArtField::SlotPaint,
                    "use page units for a gradient on a shape with zero width or height",
                ));
            }
        }

        match self {
            ArtKind::Ellipse { .. }
            | ArtKind::Polygon { .. }
            | ArtKind::Star { .. }
            | ArtKind::Line { .. }
            | ArtKind::Rect { .. }
            | ArtKind::Path { .. }
            | ArtKind::Frame { .. }
            | ArtKind::TerrainFrame { .. }
            | ArtKind::Image { .. } => Ok(()),
            ArtKind::Text { .. } => {
                text::check_appearance(appearance).and_then(|()| appearance.check_one_plain_fill())
            }
            // An attribution block is point text (#884).
            ArtKind::Attribution { .. } => attribution::check_appearance(appearance),
            ArtKind::Group { .. } | ArtKind::SymbolInstance { .. } => {
                let field = match (appearance.fill_paint(), appearance.stroke()) {
                    (None, None) => return Ok(()),
                    (Some(_), _) => ArtField::Fill,
                    (None, Some(_)) => ArtField::Stroke,
                };
                Err(ArtError::new(
                    field,
                    "a group has no fill or stroke of its own; give them to the items in it",
                ))
            }
            ArtKind::ScaleBar { .. } => furniture::check_appearance(appearance),
            ArtKind::NorthArrow { .. } => furniture::check_ink("north arrow", appearance),
            ArtKind::Legend { .. } => legend::check_appearance(appearance),
        }
    }

    pub fn local_bounds(&self) -> [f64; 4] {
        match self {
            ArtKind::Rect { w, h, .. } => rect::bounds(*w, *h),
            ArtKind::Ellipse { .. }
            | ArtKind::Polygon { .. }
            | ArtKind::Star { .. }
            | ArtKind::Line { .. } => path::bounds(&[shape::outline(self)], &IDENTITY),
            ArtKind::Path { subpaths, .. } => path::bounds(subpaths, &IDENTITY),
            ArtKind::Text { anchor, frame, .. } => text::bounds(*anchor, frame),
            ArtKind::Frame { w, h, .. } | ArtKind::TerrainFrame { w, h, .. } => {
                rect::bounds(*w, *h)
            }
            ArtKind::Group { children, clip, .. } => match mask::clip_child(children, *clip) {
                Some(by) => by.bounds_in(&IDENTITY),
                None => group::bounds(children, &IDENTITY),
            },
            ArtKind::Attribution { anchor, .. } => attribution::bounds(*anchor),
            ArtKind::Image { w, h, .. } => rect::bounds(*w, *h),
            ArtKind::ScaleBar {
                length_hint_pt,
                label_format,
                ..
            } => furniture::bounds(*length_hint_pt, label_format),
            ArtKind::NorthArrow { size_pt, .. } => north_arrow::bounds(*size_pt),
            ArtKind::Legend { .. } => legend::bounds(),
            ArtKind::SymbolInstance { bounds_pt, .. } => *bounds_pt,
        }
    }

    /// The display-list items that draw the kind with `appearance`, in the
    /// node's own space (`f32` points, y down), bottom first, one slot after
    /// another (`appearance::layer_items`, #866); the page
    /// compiler (`carto_render::page`, #840) puts them under the node's
    /// transform. Empty when nothing is drawn. Call it on a node that passed
    /// [`ArtNode::validate`], whose geometry is then finite as `f32`. A map
    /// frame's items are its fill and neatline only: its map needs the
    /// project's data, which the page compiler draws between them; an
    /// image's likewise, its pixels being the package's asset. A
    /// group's are its visible children's, each a display-list group under
    /// its own transform, so a map frame inside one draws as just said
    /// (`carto_render::page` compiles groups itself, maps included).
    pub fn to_items(&self, appearance: &Appearance) -> Vec<crate::display_list::Item> {
        self.to_items_with_paints(appearance, &mut AppearanceSlot::ir_paint)
    }

    /// Resolve page-space coordinates and package assets during page compilation.
    pub fn to_items_with_paints(
        &self,
        appearance: &Appearance,
        paint: &mut dyn FnMut(&AppearanceSlot) -> crate::display_list::Paint,
    ) -> Vec<crate::display_list::Item> {
        match self {
            ArtKind::Ellipse { .. }
            | ArtKind::Polygon { .. }
            | ArtKind::Star { .. }
            | ArtKind::Line { .. } => path::to_items_with(
                &[shape::outline(self)],
                FillRule::Nonzero,
                appearance,
                paint,
            ),
            ArtKind::Rect { w, h, corner } => {
                rect::to_items_with(*w, *h, *corner, appearance, paint)
            }
            ArtKind::Path {
                subpaths,
                fill_rule,
            } => path::to_items_with(subpaths, *fill_rule, appearance, paint),
            ArtKind::Text {
                content,
                font,
                align,
                tracking_pt,
                anchor,
                frame,
                ..
            } => {
                // Styled text (#867) takes the shaper's paragraph layout,
                // which `carto_render::art_text` draws.
                if text::is_styled(self) {
                    return Vec::new();
                }
                text::to_items(
                    content,
                    font,
                    *align,
                    *tracking_pt,
                    *anchor,
                    frame,
                    appearance,
                )
            }
            ArtKind::Frame { w, h, .. } | ArtKind::TerrainFrame { w, h, .. } => {
                frame::to_items(*w, *h, appearance)
            }
            ArtKind::Group {
                children,
                clip,
                mask,
            } => {
                let items: Vec<crate::display_list::Item> = children
                    .iter()
                    .filter(|c| mask::draws_in_group(c, *clip, mask.as_ref()))
                    .filter_map(|c| {
                        let items = c.kind.to_items(&c.appearance);
                        (!items.is_empty()).then(|| {
                            crate::display_list::Item::Group(crate::display_list::Group {
                                name: Some(c.name.clone()),
                                transform: c.transform.map(|v| v as f32),
                                items,
                                ..crate::display_list::Group::default()
                            })
                        })
                    })
                    .collect();
                // A clipping group's items draw inside its clip (#879), a
                // masked group's through its mask (#882).
                let outline = mask::clip_child(children, *clip).and_then(mask::clip_outline);
                let soft = mask::mask_items(children, mask.as_ref());
                if items.is_empty() || (outline.is_none() && soft.is_none()) {
                    return items;
                }
                vec![crate::display_list::Item::Group(
                    crate::display_list::Group {
                        clip: outline,
                        mask: soft,
                        items,
                        ..crate::display_list::Group::default()
                    },
                )]
            }
            ArtKind::Attribution {
                text_style,
                anchor,
                separator,
                prefix,
                suffix,
                credits,
                ..
            } => attribution::to_items(
                text_style, *anchor, separator, prefix, suffix, credits, appearance,
            ),
            ArtKind::Image { w, h, .. } => image::to_items(*w, *h, appearance),
            // Its lengths take the linked frame's measurement, which needs
            // PROJ: `carto_render::page::scale_bar` draws it.
            ArtKind::ScaleBar { .. } => Vec::new(),
            // Its entries take the project's layers and the shaper:
            // `carto_render::page::legend` draws it.
            ArtKind::Legend { .. } | ArtKind::SymbolInstance { .. } => Vec::new(),
            // Its direction takes the linked frame's convergence, which
            // needs PROJ: `carto_render::page::north_arrow` draws it.
            ArtKind::NorthArrow { .. } => Vec::new(),
        }
    }

    /// The map frame this node is linked to: a scale bar's (#853), a
    /// legend's (#856) or a north arrow's (#865) `frame`; `None` for a kind
    /// without a link. Links are found here and nowhere else.
    pub fn linked_frame(&self) -> Option<ArtId> {
        match self {
            ArtKind::ScaleBar { frame, .. }
            | ArtKind::Legend { frame, .. }
            | ArtKind::NorthArrow { frame, .. } => Some(*frame),
            ArtKind::Ellipse { .. }
            | ArtKind::Polygon { .. }
            | ArtKind::Star { .. }
            | ArtKind::Line { .. }
            | ArtKind::Rect { .. }
            | ArtKind::Path { .. }
            | ArtKind::Text { .. }
            | ArtKind::Frame { .. }
            | ArtKind::TerrainFrame { .. }
            | ArtKind::Group { .. }
            | ArtKind::Image { .. }
            | ArtKind::SymbolInstance { .. }
            | ArtKind::Attribution { .. } => None,
        }
    }
}

/// Check every page ([`Page::validate`]), and that page ids are unique and
/// artwork ids unique across all pages, children of groups included.
pub fn validate_pages(pages: &[Page]) -> Result<(), String> {
    let mut page_ids = HashSet::with_capacity(pages.len());
    let mut art_ids = HashSet::new();
    let mut image_grants = std::collections::HashMap::new();
    for page in pages {
        page.validate()?;
        if !page_ids.insert(page.id) {
            return Err(format!("page id {} is used twice", page.id));
        }
        if let Some(id) = group::collect_ids(&page.items, &mut art_ids) {
            return Err(format!("artwork id {id} is used on two pages"));
        }
        for node in &page.items {
            let mut conflict = None;
            group::walk(node, &mut |n| {
                if let ArtKind::Image {
                    link: Some(link),
                    source_name,
                    px,
                    ..
                } = &n.kind
                {
                    let identity = (
                        link.last_hash.as_str(),
                        link.portability,
                        source_name.as_str(),
                        *px,
                    );
                    if image_grants
                        .insert(link.bookmark, identity)
                        .is_some_and(|old| old != identity)
                    {
                        conflict = Some(link.bookmark);
                    }
                }
            });
            if let Some(id) = conflict {
                return Err(format!(
                    "Placements disagree on the source identity or copy permission of image grant {id}"
                ));
            }
        }
    }
    page_links::validate_references(pages)?;
    Ok(())
}

impl Project {
    pub fn page(&self, id: PageId) -> Option<&Page> {
        self.pages.iter().find(|p| p.id == id)
    }

    pub fn page_mut(&mut self, id: PageId) -> Option<&mut Page> {
        self.pages.iter_mut().find(|p| p.id == id)
    }

    /// The page's position in [`pages`](Project::pages).
    pub fn page_index(&self, id: PageId) -> Option<usize> {
        self.pages.iter().position(|p| p.id == id)
    }

    /// The page artwork `id` is on and its index among its siblings: the
    /// page's items, or the children of the group it is in (#855;
    /// [`art_location`](Self::art_location) names the groups).
    pub fn locate_art(&self, id: ArtId) -> Option<(PageId, usize)> {
        self.art_location(id).map(|l| (l.page, l.index))
    }

    /// Artwork `id`, at the top level of a page or inside a group.
    pub fn art(&self, id: ArtId) -> Option<&ArtNode> {
        self.pages.iter().find_map(|p| p.art(id))
    }

    pub fn art_mut(&mut self, id: ArtId) -> Option<&mut ArtNode> {
        self.pages.iter_mut().find_map(|p| p.art_mut(id))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::style::Color;

    fn rect(w: f64, h: f64) -> ArtNode {
        ArtNode::new("Box", ArtKind::Rect { w, h, corner: 0.0 })
    }

    #[test]
    fn presets_convert_exactly_and_turn_for_landscape() {
        let [w, h] = PageSize::A4.size_pt(false);
        assert!((w - 595.275_590_551_181_1).abs() < 1e-9, "{w}");
        assert!((h - 841.889_763_779_527_6).abs() < 1e-9, "{h}");
        assert_eq!(PageSize::A4.size_pt(true), [h, w]);
        assert_eq!(PageSize::Letter.size_pt(false), [612.0, 792.0]);
        assert_eq!(PageSize::Tabloid.size_pt(false), [792.0, 1224.0]);
        assert_eq!(PageSize::Legal.size_pt(false), [612.0, 1008.0]);
        assert_eq!("letter".parse::<PageSize>(), Ok(PageSize::Letter));
        assert!("A6".parse::<PageSize>().unwrap_err().contains("A0, A1"));
        for size in PageSize::ALL {
            let [w, h] = size.size_pt(false);
            assert!(w < h && h <= MAX_PAGE_SIDE_PT, "{size:?}");
            Page::new("p", [w, h]).validate().unwrap();
        }
    }

    #[test]
    fn a_page_with_a_rect_round_trips_as_documented_json() {
        let mut page = Page::new("Sheet", PageSize::A4.size_pt(false));
        page.guides.push(Guide {
            axis: GuideAxis::Vertical,
            position_pt: 36.0,
        });
        let mut node = rect(10.0, 20.0);
        node.transform = [1.0, 0.0, 0.0, 1.0, 5.0, 6.0];
        node.appearance = Appearance::fill(Paint::solid(Color::rgb(0xcc, 0x33, 0x33)))
            .with_stroke(Some(Stroke::solid(Color::BLACK, 0.5)));
        page.items.push(node.clone());
        let json = serde_json::to_value(&page).unwrap();
        assert_eq!(
            json["items"][0]["appearance"],
            serde_json::json!({
                "fill": {"type": "solid", "color": "#cc3333"},
                "stroke": {"paint": {"type": "solid", "color": "#000000"}, "width_pt": 0.5}
            })
        );
        assert_eq!(
            json["items"][0]["kind"],
            serde_json::json!({"type": "rect", "w": 10.0, "h": 20.0, "corner": 0.0})
        );
        let back: Page = serde_json::from_value(json).unwrap();
        assert_eq!(back, page);
        assert_eq!(back.items[0].local_bounds(), [0.0, 0.0, 10.0, 20.0]);
        assert_eq!(
            ArtNode::new("n", node.kind.clone()).appearance.fill_paint(),
            None
        );
    }

    #[test]
    fn unknown_kinds_and_fields_are_refused_not_dropped() {
        let node = serde_json::to_value(rect(1.0, 1.0)).unwrap();
        let mut future = node.clone();
        future["kind"] = serde_json::json!({"type": "spiral", "turns": 3});
        assert!(serde_json::from_value::<ArtNode>(future).is_err());
        let mut extra = node.clone();
        extra["kind"]["skew"] = 1.0.into();
        assert!(serde_json::from_value::<ArtNode>(extra).is_err());
        let mut extra = node.clone();
        extra["blend"] = "multiply".into();
        assert!(serde_json::from_value::<ArtNode>(extra).is_err());
        let mut extra = node;
        extra["appearance"]["stack"] = serde_json::json!([]);
        assert!(serde_json::from_value::<ArtNode>(extra).is_err());
        // The corner is optional on read.
        let plain: ArtKind = serde_json::from_str(r#"{"type":"rect","w":2,"h":3}"#).unwrap();
        assert_eq!(
            plain,
            ArtKind::Rect {
                w: 2.0,
                h: 3.0,
                corner: 0.0
            }
        );
    }

    #[test]
    fn adr0015_e7_transform_order_is_clockwise() {
        // T(56.693, 56.693) · R(30°) · S(2, 1), ADR 0015 example E7.
        let t = [1.732051, 1.0, -0.5, 0.866025, 56.692913, 56.692913];
        let [x, y] = apply_transform(&t, [10.0, 0.0]);
        assert!((x - 74.013).abs() < 1e-3, "x = {x}");
        assert!((y - 66.693).abs() < 1e-3, "y = {y}");
        // Positive θ turns the local x axis clockwise on a y-down page: down
        // and to the right.
        assert!(y > t[5] && x > t[4]);
        assert_eq!(apply_transform(&IDENTITY, [3.0, 4.0]), [3.0, 4.0]);
        let mut n = rect(1.0, 1.0);
        n.transform = t;
        n.validate().unwrap();
    }

    #[test]
    fn validation_refuses_non_finite_values_sizes_and_duplicate_ids() {
        let ok = Page::new("Sheet", [600.0, 800.0]);
        ok.validate().unwrap();
        let bad = |edit: &dyn Fn(&mut Page)| {
            let mut p = ok.clone();
            edit(&mut p);
            p.validate().unwrap_err().message
        };
        assert!(bad(&|p| p.size_pt[0] = f64::NAN).contains("each side"));
        assert!(bad(&|p| p.size_pt[1] = 0.5).contains("each side"));
        assert!(bad(&|p| p.size_pt[1] = MAX_PAGE_SIDE_PT + 1.0).contains("each side"));
        assert!(bad(&|p| p.margins_pt[2] = -1.0).contains("margins"));
        assert!(bad(&|p| p.margins_pt = [0.0, 300.0, 0.0, 300.0]).contains("no room"));
        assert!(bad(&|p| p.bleed_pt = f64::INFINITY).contains("bleed"));
        assert!(bad(&|p| p.name = " ".into()).contains("name"));
        assert!(bad(&|p| p.name = "x".repeat(257)).contains("name"));
        assert!(bad(&|p| p.name = "a\nb".into()).contains("name"));
        assert!(
            bad(&|p| p.guides.push(Guide {
                axis: GuideAxis::Horizontal,
                position_pt: f64::NAN
            }))
            .contains("guide")
        );
        assert!(bad(&|p| p.items.push(rect(-1.0, 1.0))).contains("width"));
        assert!(
            bad(&|p| p.items.push(ArtNode::new(
                "r",
                ArtKind::Rect {
                    w: 1.0,
                    h: 1.0,
                    corner: -2.0
                }
            )))
            .contains("corner")
        );
        assert!(
            bad(&|p| {
                let mut n = rect(1.0, 1.0);
                n.transform[4] = f64::NAN;
                p.items.push(n);
            })
            .contains("transform")
        );
        assert!(
            bad(&|p| {
                let mut n = rect(1.0, 1.0);
                n.transform = [2.0, 1.0, 4.0, 2.0, 0.0, 0.0];
                p.items.push(n);
            })
            .contains("singular")
        );
        assert!(
            bad(&|p| {
                let mut n = rect(1.0, 1.0);
                n.transform = [0.0, 0.0, 0.0, 0.0, 10.0, 10.0];
                p.items.push(n);
            })
            .contains("singular")
        );
        // Finite entries whose determinant overflows to NaN (∞ − ∞) are as
        // singular as a zero determinant (ADR 0015).
        assert!(
            bad(&|p| {
                let mut n = rect(1.0, 1.0);
                n.transform = [1e200, 1e200, 1e200, 1e200, 0.0, 0.0];
                p.items.push(n);
            })
            .contains("singular")
        );
        assert!(
            bad(&|p| {
                let mut n = rect(1.0, 1.0);
                n.appearance =
                    Appearance::none().with_stroke(Some(Stroke::solid(Color::BLACK, -1.0)));
                p.items.push(n);
            })
            .contains("stroke")
        );
        assert!(
            bad(&|p| {
                let n = rect(1.0, 1.0);
                p.items.push(n.clone());
                p.items.push(n);
            })
            .contains("twice")
        );
        // Across pages.
        let mut a = ok.clone();
        a.items.push(rect(1.0, 1.0));
        let mut b = Page::new("Other", [100.0, 100.0]);
        b.items.push(a.items[0].clone());
        assert!(
            validate_pages(&[a.clone(), b])
                .unwrap_err()
                .contains("two pages")
        );
        assert!(
            validate_pages(&[a.clone(), a.clone()])
                .unwrap_err()
                .contains("page id")
        );
        validate_pages(&[a, Page::new("Other", [100.0, 100.0])]).unwrap();
    }

    #[test]
    fn geometry_strokes_translations_and_bleed_are_bounded_and_name_their_field() {
        let page = Page::new("Sheet", [600.0, 800.0]);
        let node_error = |edit: &dyn Fn(&mut ArtNode)| {
            let mut n = rect(1.0, 1.0);
            edit(&mut n);
            n.validate().unwrap_err()
        };
        let max = MAX_ART_EXTENT_PT;
        assert_eq!(max, 57_600.0);
        // At the bound is accepted; past it, refused with its field.
        let mut edge = ArtNode::new(
            "Edge",
            ArtKind::Rect {
                w: max,
                h: max,
                corner: max,
            },
        );
        edge.transform = [1.0, 0.0, 0.0, 1.0, -max, 0.0];
        edge.appearance = Appearance::none().with_stroke(Some(Stroke::solid(Color::BLACK, max)));
        edge.validate().unwrap();
        assert_eq!(edge.page_bounds(), [-max, 0.0, 0.0, max]);
        // A translation and a size each at the bound reach twice as far.
        let mut far = edge.clone();
        far.transform[5] = max;
        let error = far.validate().unwrap_err();
        assert_eq!(error.field, ArtField::Transform, "{error}");
        assert!(error.message.contains("reaches"), "{error}");
        for (edit, field, words) in [
            (
                &(|n: &mut ArtNode| {
                    n.kind = ArtKind::Rect {
                        w: 1e300,
                        h: 1.0,
                        corner: 0.0,
                    }
                }) as &dyn Fn(&mut ArtNode),
                ArtField::SizePt,
                "width and height",
            ),
            (
                &|n: &mut ArtNode| {
                    n.kind = ArtKind::Rect {
                        w: 1.0,
                        h: max * 1.01,
                        corner: 0.0,
                    }
                },
                ArtField::SizePt,
                "width and height",
            ),
            (
                &|n: &mut ArtNode| {
                    n.kind = ArtKind::Rect {
                        w: 1.0,
                        h: 1.0,
                        corner: max + 1.0,
                    }
                },
                ArtField::CornerPt,
                "corner",
            ),
            (
                &|n: &mut ArtNode| {
                    n.appearance =
                        Appearance::none().with_stroke(Some(Stroke::solid(Color::BLACK, 1e300)))
                },
                ArtField::StrokeWidthPt,
                "stroke width",
            ),
            (
                &|n: &mut ArtNode| n.transform[4] = max + 1.0,
                ArtField::Transform,
                "translation",
            ),
            (
                &|n: &mut ArtNode| n.transform[5] = -1e300,
                ArtField::Transform,
                "translation",
            ),
            (
                &|n: &mut ArtNode| n.transform = [1e200, 1e200, 1e200, 1e200, 0.0, 0.0],
                ArtField::Transform,
                "singular",
            ),
            // #922's review: a finite, invertible linear part that maps the
            // geometry past what the display list's f32 can hold.
            (
                &|n: &mut ArtNode| n.transform = [1e150, 0.0, 0.0, 1e-150, 0.0, 0.0],
                ArtField::Transform,
                "scales",
            ),
            (
                &|n: &mut ArtNode| n.transform = [2.0, 0.0, 0.0, 1.0, max - 1.0, 0.0],
                ArtField::Transform,
                "reaches",
            ),
            (
                &|n: &mut ArtNode| n.transform = [1.0, 0.0, 0.0, max * 2.0, 0.0, 0.0],
                ArtField::Transform,
                "scales",
            ),
            (
                &|n: &mut ArtNode| n.name = "".into(),
                ArtField::Name,
                "name",
            ),
        ] {
            let error = node_error(edit);
            assert_eq!(error.field, field, "{error}");
            assert!(error.message.contains(words), "{error}");
        }
        // Each page value names its own field; a node's names the items.
        let page_error = |edit: &dyn Fn(&mut Page)| {
            let mut p = page.clone();
            edit(&mut p);
            p.validate().unwrap_err()
        };
        let mut at_bound = page.clone();
        at_bound.bleed_pt = MAX_PAGE_SIDE_PT;
        at_bound.validate().unwrap();
        for (edit, field) in [
            (
                &(|p: &mut Page| p.bleed_pt = MAX_PAGE_SIDE_PT + 1.0) as &dyn Fn(&mut Page),
                ArtField::BleedPt,
            ),
            (&|p: &mut Page| p.bleed_pt = 1e300, ArtField::BleedPt),
            (&|p: &mut Page| p.size_pt = [1e300, 1e300], ArtField::SizePt),
            (&|p: &mut Page| p.margins_pt[0] = -1.0, ArtField::MarginsPt),
            (
                &|p: &mut Page| p.margins_pt = [400.0, 0.0, 400.0, 0.0],
                ArtField::MarginsPt,
            ),
            (&|p: &mut Page| p.name = "a\tb".into(), ArtField::Name),
            (
                &|p: &mut Page| {
                    p.guides.push(Guide {
                        axis: GuideAxis::Vertical,
                        position_pt: f64::INFINITY,
                    })
                },
                ArtField::Guides,
            ),
            (
                &|p: &mut Page| p.items.push(rect(-1.0, 1.0)),
                ArtField::Items,
            ),
        ] {
            assert_eq!(page_error(edit).field, field);
        }
        assert_eq!(ArtField::StrokeWidthPt.name(), "stroke_width_pt");
        assert_eq!(ArtField::BleedPt.name(), "bleed_pt");
    }

    #[test]
    fn project_lookups_find_pages_and_art() {
        let mut p = Project::new("Lookups");
        let mut first = Page::new("One", [100.0, 100.0]);
        let second = Page::new("Two", [100.0, 100.0]);
        let node = rect(1.0, 2.0);
        let (art, page) = (node.id, second.id);
        first.items.push(rect(3.0, 3.0));
        let mut second = second;
        second.items.push(rect(4.0, 4.0));
        second.items.push(node);
        p.pages = vec![first, second];
        assert_eq!(p.page_index(page), Some(1));
        assert_eq!(p.page(page).unwrap().name, "Two");
        assert_eq!(p.locate_art(art), Some((page, 1)));
        assert_eq!(p.art(art).unwrap().local_bounds(), [0.0, 0.0, 1.0, 2.0]);
        p.art_mut(art).unwrap().visible = false;
        assert!(!p.art(art).unwrap().visible);
        p.page_mut(page).unwrap().bleed_pt = 9.0;
        assert_eq!(p.pages[1].bleed_pt, 9.0);
        assert_eq!(p.locate_art(ArtId::new()), None);
        assert_eq!(p.page(PageId::new()), None);
        let id = PageId::new();
        assert_eq!(id.to_string().parse::<PageId>().unwrap(), id);
        assert!("x".parse::<ArtId>().is_err());
    }
}
