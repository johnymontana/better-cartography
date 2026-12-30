//! Typed style records and the style inspector's engine calls (#161). The
//! app edits a style through these records rather than through JSON or a
//! Swift mirror of it: the conversion lives here, in Rust, where every
//! `match` on the style model is exhaustive (no `_` arm), so a new symbol
//! layer kind, placement or obstacle mode fails to compile until it has a
//! record, instead of being dropped silently by an edit.

use crate::{Engine, EngineError, StyleColor};
use carto_session::style::{
    Arrows, Expr, FillSymbol, GradientShape, GradientSpec as CoreGradientSpec, HatchSymbol,
    LabelFont, LabelHalo, LabelObstacle, LabelSymbol, LineCap, LineJoin, MarkerPlacement,
    MarkerShape, MarkerSymbol, PatternSymbol, Placement, Rule, StopSpec as CoreStopSpec,
    StrokeSymbol, SvgMarkerSymbol, Symbol, SymbolLayer, VectorStyle,
};

/// A colour property: a constant, or SQL giving a hex colour per feature.
#[derive(Debug, Clone, PartialEq, uniffi::Enum)]
pub enum ColorValue {
    Constant(StyleColor),
    Sql(String),
}

/// A number property (points, a priority): a constant, or SQL.
#[derive(Debug, Clone, PartialEq, uniffi::Enum)]
pub enum NumberValue {
    Constant(f64),
    Sql(String),
}

/// A text property (a label's text): a constant, or SQL.
#[derive(Debug, Clone, PartialEq, uniffi::Enum)]
pub enum TextValue {
    Constant(String),
    Sql(String),
}

impl From<Expr<carto_session::Color>> for ColorValue {
    fn from(e: Expr<carto_session::Color>) -> Self {
        match e {
            Expr::Constant(c) => ColorValue::Constant(c.into()),
            Expr::Sql { sql } => ColorValue::Sql(sql),
        }
    }
}

impl From<ColorValue> for Expr<carto_session::Color> {
    fn from(v: ColorValue) -> Self {
        match v {
            ColorValue::Constant(c) => Expr::Constant(c.into()),
            ColorValue::Sql(sql) => Expr::Sql { sql },
        }
    }
}

impl From<Expr<f64>> for NumberValue {
    fn from(e: Expr<f64>) -> Self {
        match e {
            Expr::Constant(v) => NumberValue::Constant(v),
            Expr::Sql { sql } => NumberValue::Sql(sql),
        }
    }
}

impl From<NumberValue> for Expr<f64> {
    fn from(v: NumberValue) -> Self {
        match v {
            NumberValue::Constant(v) => Expr::Constant(v),
            NumberValue::Sql(sql) => Expr::Sql { sql },
        }
    }
}

impl From<Expr<String>> for TextValue {
    fn from(e: Expr<String>) -> Self {
        match e {
            Expr::Constant(v) => TextValue::Constant(v),
            Expr::Sql { sql } => TextValue::Sql(sql),
        }
    }
}

impl From<TextValue> for Expr<String> {
    fn from(v: TextValue) -> Self {
        match v {
            TextValue::Constant(v) => Expr::Constant(v),
            TextValue::Sql(sql) => Expr::Sql { sql },
        }
    }
}

/// Which of a layer's symbols keep other layers' labels off them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum ObstacleMode {
    /// Labels may go over the layer.
    Off,
    /// No label over the layer's strokes; labels may sit inside its polygons.
    Outline,
    /// No label over its strokes or inside its filled polygons.
    Full,
}

impl From<LabelObstacle> for ObstacleMode {
    fn from(o: LabelObstacle) -> Self {
        match o {
            LabelObstacle::Off => ObstacleMode::Off,
            LabelObstacle::Outline => ObstacleMode::Outline,
            LabelObstacle::Full => ObstacleMode::Full,
        }
    }
}

impl From<ObstacleMode> for LabelObstacle {
    fn from(o: ObstacleMode) -> Self {
        match o {
            ObstacleMode::Off => LabelObstacle::Off,
            ObstacleMode::Outline => LabelObstacle::Outline,
            ObstacleMode::Full => LabelObstacle::Full,
        }
    }
}

/// A vector layer's style: rules drawn in order, later ones on top.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct StyleRules {
    pub rules: Vec<StyleRule>,
    /// Draw one symbol-layer index at a time across all features (casings
    /// under all fills).
    pub symbol_levels: bool,
    pub obstacle: ObstacleMode,
    /// Draw lines and polygons simplified for the scale when zoomed out
    /// (sub-pixel; on by default). Off draws the geometry as stored.
    pub generalize: bool,
}

/// One rule: the features its filter and scale range select, drawn with a
/// stack of symbol layers, bottom to top.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct StyleRule {
    pub name: String,
    /// SQL `WHERE` fragment; `None` selects every feature.
    pub filter: Option<String>,
    /// Scale denominators: the rule draws between 1 : `min_scale` and
    /// 1 : `max_scale`; `None` leaves that end open.
    pub min_scale: Option<f64>,
    pub max_scale: Option<f64>,
    pub layers: Vec<SymbolLayerSpec>,
}

/// One symbol layer of a rule.
#[derive(Debug, Clone, PartialEq, uniffi::Enum)]
pub enum SymbolLayerSpec {
    Knockout {
        width_pt: NumberValue,
        feather_pt: f64,
    },
    Fill {
        /// The colour, or with a gradient the colour of stops whose SQL
        /// gives nothing usable.
        color: ColorValue,
        gradient: Option<GradientSpec>,
    },
    Hatch {
        color: ColorValue,
        width: NumberValue,
        spacing: f64,
        angle_deg: f64,
        cross: bool,
        background: Option<ColorValue>,
    },
    Pattern {
        asset: String,
        scale: f64,
        opacity: f64,
    },
    Stroke {
        stroke: StrokeSpec,
    },
    Marker {
        shape: MarkerShapeSpec,
        /// Diameter in points.
        size: NumberValue,
        fill: ColorValue,
        stroke: Option<StrokeSpec>,
        /// Degrees clockwise.
        rotation: NumberValue,
        placement: MarkerPlacementSpec,
        offset: NumberValue,
        smooth: u8,
    },
    /// An SVG from the document's assets drawn as a marker.
    SvgMarker {
        /// The asset's name, e.g. `pin.svg` (`Engine.import_asset`).
        asset: String,
        /// The longer side of the SVG's canvas in points.
        size: NumberValue,
        /// Degrees clockwise.
        rotation: NumberValue,
        placement: MarkerPlacementSpec,
        /// Recolours every filled path; `None` keeps the file's colours.
        fill: Option<ColorValue>,
        /// Recolours every stroked path; `None` keeps the file's colours.
        stroke: Option<ColorValue>,
        offset: NumberValue,
        smooth: u8,
    },
    /// Text for each feature, placed by the label engine.
    Label {
        label: LabelSpec,
    },
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct StrokeSpec {
    pub color: ColorValue,
    /// Points.
    pub width: NumberValue,
    /// Dash and gap lengths in points; `None` is a solid line.
    pub dash: Option<Vec<f64>>,
    /// Paint the line with a gradient; `None` on a marker's outline.
    pub gradient: Option<GradientSpec>,
    pub cap: LineCapSpec,
    pub join: LineJoinSpec,
    /// Points beside the line, positive to the left of its direction.
    pub offset: NumberValue,
    /// Chaikin smoothing iterations, 0–4.
    pub smooth: u8,
    /// `None` draws no arrow heads.
    pub arrows: Option<ArrowsSpec>,
}

/// How a stroke's open ends are drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum LineCapSpec {
    Butt,
    Round,
    Square,
}

/// How a stroke's corners are drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum LineJoinSpec {
    Miter,
    Round,
    Bevel,
}

/// Arrow heads on a line's stroke.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct ArrowsSpec {
    pub start: bool,
    pub end: bool,
    /// Head length as a multiple of the stroke's width.
    pub size: f64,
    /// A filled head, rather than two stroked sides.
    pub closed: bool,
}

/// A colour gradient across each feature's bounding box: 2 to 8 stops at
/// ascending offsets in 0..1.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct GradientSpec {
    pub kind: GradientKindSpec,
    pub stops: Vec<StopSpec>,
}

#[derive(Debug, Clone, Copy, PartialEq, uniffi::Enum)]
pub enum GradientKindSpec {
    /// `angle_deg` 0 runs left to right, 90 bottom to top.
    Linear { angle_deg: f64 },
    /// From the centre out to the sides.
    Radial,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct StopSpec {
    /// 0 to 1 along the gradient.
    pub offset: f64,
    pub color: ColorValue,
}

impl From<CoreGradientSpec> for GradientSpec {
    fn from(g: CoreGradientSpec) -> Self {
        let CoreGradientSpec { kind, stops } = g;
        GradientSpec {
            kind: match kind {
                GradientShape::Linear { angle_deg } => GradientKindSpec::Linear { angle_deg },
                GradientShape::Radial => GradientKindSpec::Radial,
            },
            stops: stops
                .into_iter()
                .map(|CoreStopSpec { offset, color }| StopSpec {
                    offset,
                    color: color.into(),
                })
                .collect(),
        }
    }
}

impl From<GradientSpec> for CoreGradientSpec {
    fn from(g: GradientSpec) -> Self {
        let GradientSpec { kind, stops } = g;
        CoreGradientSpec {
            kind: match kind {
                GradientKindSpec::Linear { angle_deg } => GradientShape::Linear { angle_deg },
                GradientKindSpec::Radial => GradientShape::Radial,
            },
            stops: stops
                .into_iter()
                .map(|StopSpec { offset, color }| CoreStopSpec {
                    offset,
                    color: color.into(),
                })
                .collect(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum MarkerShapeSpec {
    Circle,
    Square,
    Triangle,
    Diamond,
    Cross,
    X,
    Star,
    Bar,
}

/// Where a marker layer puts markers on a feature; distances in points.
#[derive(Debug, Clone, Copy, PartialEq, uniffi::Enum)]
pub enum MarkerPlacementSpec {
    /// At points; a line's midpoint, a polygon's pole.
    Point,
    /// At every vertex of lines and rings.
    Vertices,
    /// Along lines and rings every `spacing`, the first `offset` from the
    /// start, turned to the line when `align`.
    Interval {
        spacing: f64,
        align: bool,
        offset: f64,
    },
}

#[derive(Debug, Clone, PartialEq, uniffi::Enum)]
pub enum ShieldSpec {
    Road,
    Trail,
    Callout,
}

impl From<ShieldSpec> for carto_core::LabelShield {
    fn from(s: ShieldSpec) -> Self {
        match s {
            ShieldSpec::Road => Self::Road,
            ShieldSpec::Trail => Self::Trail,
            ShieldSpec::Callout => Self::Callout,
        }
    }
}

impl From<carto_core::LabelShield> for ShieldSpec {
    fn from(s: carto_core::LabelShield) -> Self {
        match s {
            carto_core::LabelShield::Road => Self::Road,
            carto_core::LabelShield::Trail => Self::Trail,
            carto_core::LabelShield::Callout => Self::Callout,
        }
    }
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct LabelSpec {
    pub shield: Option<ShieldSpec>,
    pub suppress_duplicates: bool,
    pub text: TextValue,
    /// Font size in points.
    pub size: NumberValue,
    pub color: ColorValue,
    pub font: LabelFontSpec,
    pub halo: Option<HaloSpec>,
    /// `None` follows the geometry: next to points, along lines, inside
    /// polygons.
    pub placement: Option<PlacementSpec>,
    /// Higher priorities are placed first, across all layers.
    pub priority: NumberValue,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct LabelFontSpec {
    /// `None`, or a family that is not installed, uses the system font.
    pub family: Option<String>,
    /// CSS weight, 1–1000.
    pub weight: u16,
    pub italic: bool,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct HaloSpec {
    pub color: ColorValue,
    /// Points beyond the glyphs.
    pub width: NumberValue,
}

/// Where a label goes relative to its feature; distances in points.
#[derive(Debug, Clone, PartialEq, uniffi::Enum)]
pub enum PlacementSpec {
    Point {
        offset: f64,
        /// Leader length; `None` draws no leaders.
        leader: Option<f64>,
        /// `None` draws leaders in the text's colour.
        leader_color: Option<StyleColor>,
        leader_width: f64,
    },
    Line {
        /// Distance between repeats; `None` labels each line once.
        repeat: Option<f64>,
        upright: bool,
    },
    Polygon {
        follow_shape: bool,
    },
}

impl From<VectorStyle> for StyleRules {
    fn from(s: VectorStyle) -> Self {
        let VectorStyle {
            rules,
            symbol_levels,
            obstacle,
            generalize,
        } = s;
        StyleRules {
            rules: rules.into_iter().map(Into::into).collect(),
            symbol_levels,
            obstacle: obstacle.into(),
            generalize,
        }
    }
}

impl From<StyleRules> for VectorStyle {
    fn from(s: StyleRules) -> Self {
        let StyleRules {
            rules,
            symbol_levels,
            obstacle,
            generalize,
        } = s;
        VectorStyle {
            rules: rules.into_iter().map(Into::into).collect(),
            symbol_levels,
            obstacle: obstacle.into(),
            generalize,
        }
    }
}

impl From<Rule> for StyleRule {
    fn from(r: Rule) -> Self {
        let Rule {
            name,
            filter,
            min_scale,
            max_scale,
            symbol: Symbol { layers },
        } = r;
        StyleRule {
            name,
            filter,
            min_scale,
            max_scale,
            layers: layers.into_iter().map(Into::into).collect(),
        }
    }
}

impl From<StyleRule> for Rule {
    fn from(r: StyleRule) -> Self {
        let StyleRule {
            name,
            filter,
            min_scale,
            max_scale,
            layers,
        } = r;
        Rule {
            name,
            filter,
            min_scale,
            max_scale,
            symbol: Symbol {
                layers: layers.into_iter().map(Into::into).collect(),
            },
        }
    }
}

impl From<SymbolLayer> for SymbolLayerSpec {
    fn from(l: SymbolLayer) -> Self {
        // No `_` arm: a new kind of symbol layer must get a record.
        match l {
            SymbolLayer::Fill(FillSymbol { color, gradient }) => SymbolLayerSpec::Fill {
                color: color.into(),
                gradient: gradient.map(Into::into),
            },
            SymbolLayer::Hatch(HatchSymbol {
                color,
                width,
                spacing,
                angle_deg,
                cross,
                background,
            }) => SymbolLayerSpec::Hatch {
                color: color.into(),
                width: width.into(),
                spacing,
                angle_deg,
                cross,
                background: background.map(Into::into),
            },
            SymbolLayer::Pattern(PatternSymbol {
                asset,
                scale,
                opacity,
            }) => SymbolLayerSpec::Pattern {
                asset,
                scale,
                opacity,
            },
            SymbolLayer::Knockout(k) => SymbolLayerSpec::Knockout {
                width_pt: k.width_pt.into(),
                feather_pt: k.feather_pt,
            },
            SymbolLayer::Stroke(s) => SymbolLayerSpec::Stroke { stroke: s.into() },
            SymbolLayer::Marker(MarkerSymbol {
                shape,
                size,
                fill,
                stroke,
                rotation,
                placement,
                offset,
                smooth,
            }) => SymbolLayerSpec::Marker {
                shape: shape.into(),
                size: size.into(),
                fill: fill.into(),
                stroke: stroke.map(Into::into),
                rotation: rotation.into(),
                placement: placement.into(),
                offset: offset.into(),
                smooth,
            },
            SymbolLayer::SvgMarker(SvgMarkerSymbol {
                asset,
                size,
                rotation,
                placement,
                offset,
                smooth,
                fill,
                stroke,
            }) => SymbolLayerSpec::SvgMarker {
                asset,
                size: size.into(),
                rotation: rotation.into(),
                placement: placement.into(),
                offset: offset.into(),
                smooth,
                fill: fill.map(Into::into),
                stroke: stroke.map(Into::into),
            },
            SymbolLayer::Label(label) => SymbolLayerSpec::Label {
                label: label.into(),
            },
        }
    }
}

impl From<SymbolLayerSpec> for SymbolLayer {
    fn from(l: SymbolLayerSpec) -> Self {
        match l {
            SymbolLayerSpec::Fill { color, gradient } => SymbolLayer::Fill(FillSymbol {
                color: color.into(),
                gradient: gradient.map(Into::into),
            }),
            SymbolLayerSpec::Hatch {
                color,
                width,
                spacing,
                angle_deg,
                cross,
                background,
            } => SymbolLayer::Hatch(HatchSymbol {
                color: color.into(),
                width: width.into(),
                spacing,
                angle_deg,
                cross,
                background: background.map(Into::into),
            }),
            SymbolLayerSpec::Pattern {
                asset,
                scale,
                opacity,
            } => SymbolLayer::Pattern(PatternSymbol {
                asset,
                scale,
                opacity,
            }),
            SymbolLayerSpec::Knockout {
                width_pt,
                feather_pt,
            } => SymbolLayer::Knockout(carto_core::style::KnockoutSymbol {
                width_pt: width_pt.into(),
                feather_pt,
            }),
            SymbolLayerSpec::Stroke { stroke } => SymbolLayer::Stroke(stroke.into()),
            SymbolLayerSpec::Marker {
                shape,
                size,
                fill,
                stroke,
                rotation,
                placement,
                offset,
                smooth,
            } => SymbolLayer::Marker(MarkerSymbol {
                shape: shape.into(),
                size: size.into(),
                fill: fill.into(),
                stroke: stroke.map(Into::into),
                rotation: rotation.into(),
                placement: placement.into(),
                offset: offset.into(),
                smooth,
            }),
            SymbolLayerSpec::SvgMarker {
                asset,
                size,
                rotation,
                placement,
                offset,
                smooth,
                fill,
                stroke,
            } => SymbolLayer::SvgMarker(SvgMarkerSymbol {
                asset,
                size: size.into(),
                rotation: rotation.into(),
                placement: placement.into(),
                offset: offset.into(),
                smooth,
                fill: fill.map(Into::into),
                stroke: stroke.map(Into::into),
            }),
            SymbolLayerSpec::Label { label } => SymbolLayer::Label(label.into()),
        }
    }
}

impl From<StrokeSymbol> for StrokeSpec {
    fn from(s: StrokeSymbol) -> Self {
        let StrokeSymbol {
            color,
            width,
            dash,
            gradient,
            cap,
            join,
            offset,
            smooth,
            arrows,
        } = s;
        StrokeSpec {
            color: color.into(),
            width: width.into(),
            dash,
            gradient: gradient.map(Into::into),
            cap: cap.into(),
            join: join.into(),
            offset: offset.into(),
            smooth,
            arrows: arrows.map(Into::into),
        }
    }
}

impl From<StrokeSpec> for StrokeSymbol {
    fn from(s: StrokeSpec) -> Self {
        let StrokeSpec {
            color,
            width,
            dash,
            gradient,
            cap,
            join,
            offset,
            smooth,
            arrows,
        } = s;
        StrokeSymbol {
            color: color.into(),
            width: width.into(),
            dash,
            gradient: gradient.map(Into::into),
            cap: cap.into(),
            join: join.into(),
            offset: offset.into(),
            smooth,
            arrows: arrows.map(Into::into),
        }
    }
}

impl From<LineCap> for LineCapSpec {
    fn from(c: LineCap) -> Self {
        match c {
            LineCap::Butt => LineCapSpec::Butt,
            LineCap::Round => LineCapSpec::Round,
            LineCap::Square => LineCapSpec::Square,
        }
    }
}

impl From<LineCapSpec> for LineCap {
    fn from(c: LineCapSpec) -> Self {
        match c {
            LineCapSpec::Butt => LineCap::Butt,
            LineCapSpec::Round => LineCap::Round,
            LineCapSpec::Square => LineCap::Square,
        }
    }
}

impl From<LineJoin> for LineJoinSpec {
    fn from(j: LineJoin) -> Self {
        match j {
            LineJoin::Miter => LineJoinSpec::Miter,
            LineJoin::Round => LineJoinSpec::Round,
            LineJoin::Bevel => LineJoinSpec::Bevel,
        }
    }
}

impl From<LineJoinSpec> for LineJoin {
    fn from(j: LineJoinSpec) -> Self {
        match j {
            LineJoinSpec::Miter => LineJoin::Miter,
            LineJoinSpec::Round => LineJoin::Round,
            LineJoinSpec::Bevel => LineJoin::Bevel,
        }
    }
}

impl From<Arrows> for ArrowsSpec {
    fn from(a: Arrows) -> Self {
        let Arrows {
            start,
            end,
            size,
            closed,
        } = a;
        ArrowsSpec {
            start,
            end,
            size,
            closed,
        }
    }
}

impl From<ArrowsSpec> for Arrows {
    fn from(a: ArrowsSpec) -> Self {
        let ArrowsSpec {
            start,
            end,
            size,
            closed,
        } = a;
        Arrows {
            start,
            end,
            size,
            closed,
        }
    }
}

impl From<MarkerShape> for MarkerShapeSpec {
    fn from(s: MarkerShape) -> Self {
        match s {
            MarkerShape::Circle => MarkerShapeSpec::Circle,
            MarkerShape::Square => MarkerShapeSpec::Square,
            MarkerShape::Triangle => MarkerShapeSpec::Triangle,
            MarkerShape::Diamond => MarkerShapeSpec::Diamond,
            MarkerShape::Cross => MarkerShapeSpec::Cross,
            MarkerShape::X => MarkerShapeSpec::X,
            MarkerShape::Star => MarkerShapeSpec::Star,
            MarkerShape::Bar => MarkerShapeSpec::Bar,
        }
    }
}

impl From<MarkerShapeSpec> for MarkerShape {
    fn from(s: MarkerShapeSpec) -> Self {
        match s {
            MarkerShapeSpec::Circle => MarkerShape::Circle,
            MarkerShapeSpec::Square => MarkerShape::Square,
            MarkerShapeSpec::Triangle => MarkerShape::Triangle,
            MarkerShapeSpec::Diamond => MarkerShape::Diamond,
            MarkerShapeSpec::Cross => MarkerShape::Cross,
            MarkerShapeSpec::X => MarkerShape::X,
            MarkerShapeSpec::Star => MarkerShape::Star,
            MarkerShapeSpec::Bar => MarkerShape::Bar,
        }
    }
}

impl From<MarkerPlacement> for MarkerPlacementSpec {
    fn from(p: MarkerPlacement) -> Self {
        match p {
            MarkerPlacement::Point => MarkerPlacementSpec::Point,
            MarkerPlacement::Vertices => MarkerPlacementSpec::Vertices,
            MarkerPlacement::Interval {
                spacing,
                align,
                offset,
            } => MarkerPlacementSpec::Interval {
                spacing,
                align,
                offset,
            },
        }
    }
}

impl From<MarkerPlacementSpec> for MarkerPlacement {
    fn from(p: MarkerPlacementSpec) -> Self {
        match p {
            MarkerPlacementSpec::Point => MarkerPlacement::Point,
            MarkerPlacementSpec::Vertices => MarkerPlacement::Vertices,
            MarkerPlacementSpec::Interval {
                spacing,
                align,
                offset,
            } => MarkerPlacement::Interval {
                spacing,
                align,
                offset,
            },
        }
    }
}

impl From<LabelSymbol> for LabelSpec {
    fn from(l: LabelSymbol) -> Self {
        let LabelSymbol {
            shield,
            suppress_duplicates,
            text,
            size,
            color,
            font:
                LabelFont {
                    family,
                    weight,
                    italic,
                },
            halo,
            placement,
            priority,
        } = l;
        LabelSpec {
            shield: shield.map(Into::into),
            suppress_duplicates,
            text: text.into(),
            size: size.into(),
            color: color.into(),
            font: LabelFontSpec {
                family,
                weight,
                italic,
            },
            halo: halo.map(|LabelHalo { color, width }| HaloSpec {
                color: color.into(),
                width: width.into(),
            }),
            placement: placement.map(Into::into),
            priority: priority.into(),
        }
    }
}

impl From<LabelSpec> for LabelSymbol {
    fn from(l: LabelSpec) -> Self {
        let LabelSpec {
            shield,
            suppress_duplicates,
            text,
            size,
            color,
            font:
                LabelFontSpec {
                    family,
                    weight,
                    italic,
                },
            halo,
            placement,
            priority,
        } = l;
        LabelSymbol {
            shield: shield.map(Into::into),
            suppress_duplicates,
            text: text.into(),
            size: size.into(),
            color: color.into(),
            font: LabelFont {
                family,
                weight,
                italic,
            },
            halo: halo.map(|HaloSpec { color, width }| LabelHalo {
                color: color.into(),
                width: width.into(),
            }),
            placement: placement.map(Into::into),
            priority: priority.into(),
        }
    }
}

impl From<Placement> for PlacementSpec {
    fn from(p: Placement) -> Self {
        match p {
            Placement::Point {
                offset,
                leader,
                leader_color,
                leader_width,
            } => PlacementSpec::Point {
                offset,
                leader,
                leader_color: leader_color.map(Into::into),
                leader_width,
            },
            Placement::Line { repeat, upright } => PlacementSpec::Line { repeat, upright },
            Placement::Polygon { follow_shape } => PlacementSpec::Polygon { follow_shape },
        }
    }
}

impl From<PlacementSpec> for Placement {
    fn from(p: PlacementSpec) -> Self {
        match p {
            PlacementSpec::Point {
                offset,
                leader,
                leader_color,
                leader_width,
            } => Placement::Point {
                offset,
                leader,
                leader_color: leader_color.map(Into::into),
                leader_width,
            },
            PlacementSpec::Line { repeat, upright } => Placement::Line { repeat, upright },
            PlacementSpec::Polygon { follow_shape } => Placement::Polygon { follow_shape },
        }
    }
}

/// One column of a layer's table, with DuckDB's type name.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ColumnInfo {
    pub name: String,
    pub data_type: String,
}

/// What `Engine.describe_layer` tells about a vector layer's table.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct LayerSchema {
    pub table: String,
    pub geometry_column: String,
    /// The first feature's geometry type, e.g. `MULTIPOLYGON`.
    pub geometry_type: Option<String>,
    /// The geometry column's CRS, e.g. `EPSG:4326`.
    pub crs: String,
    pub row_count: i64,
    /// Every column in table order, the geometry column included.
    pub columns: Vec<ColumnInfo>,
    pub json_properties: Vec<ColumnInfo>,
}

impl From<carto_session::LayerSchema> for LayerSchema {
    fn from(s: carto_session::LayerSchema) -> Self {
        LayerSchema {
            json_properties: s
                .json_properties
                .into_iter()
                .map(|c| ColumnInfo {
                    name: c.name,
                    data_type: c.data_type,
                })
                .collect(),
            table: s.table,
            geometry_column: s.geometry_column,
            geometry_type: s.geometry_type,
            crs: s.crs,
            row_count: s.row_count,
            columns: s
                .columns
                .into_iter()
                .map(|c| ColumnInfo {
                    name: c.name,
                    data_type: c.data_type,
                })
                .collect(),
        }
    }
}

/// What style SQL `Engine.check_style_sql` checks: a rule's filter, or an
/// expression giving a colour, a number or text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum StyleSqlKind {
    Filter,
    Color,
    Number,
    Text,
}

impl From<StyleSqlKind> for carto_session::StyleSqlKind {
    fn from(k: StyleSqlKind) -> Self {
        match k {
            StyleSqlKind::Filter => carto_session::StyleSqlKind::Filter,
            StyleSqlKind::Color => carto_session::StyleSqlKind::Color,
            StyleSqlKind::Number => carto_session::StyleSqlKind::Number,
            StyleSqlKind::Text => carto_session::StyleSqlKind::Text,
        }
    }
}

// The style inspector's part of the engine (#161).
#[uniffi::export]
impl Engine {
    /// The vector layer's style as typed records, every property and rule
    /// included, SQL as written.
    pub fn style_rules(&self, layer_id: String) -> Result<StyleRules, EngineError> {
        self.with(|s| s.style(&layer_id).map(Into::into))
    }

    /// Render the registered rule without installing or changing a style.
    pub fn symbol_sample_png(
        &self,
        layer_id: String,
        index: u32,
        expected: StyleRule,
    ) -> Result<Option<Vec<u8>>, EngineError> {
        self.with(|s| s.symbol_sample_png(&layer_id, index, &expected.into()))
    }

    /// Replace the vector layer's style with `rules` as one undo step,
    /// validated as `set_style` validates JSON; refused when the layer is
    /// locked. Returns `false` when the style is unchanged (no undo step).
    pub fn set_style_rules(
        &self,
        layer_id: String,
        rules: StyleRules,
    ) -> Result<bool, EngineError> {
        self.with(|s| s.set_style(&layer_id, rules.into()))
    }

    pub fn set_style_rules_native(
        &self,
        admission: std::sync::Arc<crate::NativeEditAdmission>,
        layer_id: String,
        expected: StyleRules,
        rules: StyleRules,
    ) -> Result<bool, EngineError> {
        self.with_native_edit(&admission, |s| {
            s.set_style_if_current(&layer_id, &expected.into(), rules.into())
        })
    }

    /// The columns of the vector layer's table with their DuckDB types, its
    /// geometry column, type and CRS, and its row count.
    pub fn describe_layer(&self, layer_id: String) -> Result<LayerSchema, EngineError> {
        self.with(|s| s.describe_layer(&layer_id).map(Into::into))
    }

    /// Check style SQL for the layer without running it: `None` when DuckDB
    /// accepts it, else the one-line message a render warning would end
    /// with (`Binder Error: Referenced column "POP" not found…`).
    pub fn check_style_sql(
        &self,
        layer_id: String,
        kind: StyleSqlKind,
        sql: String,
    ) -> Result<Option<String>, EngineError> {
        self.with(|s| s.check_style_sql(&layer_id, kind.into(), &sql))
    }

    /// Field calculator: add a column to the layer's table computed from
    /// `expr` for every feature (`POP_EST / ST_Area(geom)`), as one undo
    /// step. `data_type` (`DOUBLE`, `BIGINT`, `VARCHAR`, …) casts the
    /// values; without it the column takes the expression's type. Checked
    /// before anything runs; the canvas rebuilds.
    pub fn add_column(
        &self,
        layer_id: String,
        name: String,
        data_type: Option<String>,
        expr: String,
    ) -> Result<(), EngineError> {
        self.with(|s| s.add_column(&layer_id, &name, data_type.as_deref(), &expr))
    }

    /// Field calculator: recompute an existing column from `expr`, as one
    /// undo step that restores the old values exactly.
    pub fn set_column(
        &self,
        layer_id: String,
        name: String,
        expr: String,
    ) -> Result<(), EngineError> {
        self.with(|s| s.set_column(&layer_id, &name, &expr))
    }

    /// Field calculator: drop a column (not the geometry), as one undo step.
    pub fn drop_column(&self, layer_id: String, name: String) -> Result<(), EngineError> {
        self.with(|s| s.drop_column(&layer_id, &name))
    }

    /// Check a field calculator expression without running it: `None` when
    /// DuckDB accepts it, else its one-line objection, as
    /// `check_style_sql` words it.
    pub fn check_column_expr(
        &self,
        layer_id: String,
        expr: String,
    ) -> Result<Option<String>, EngineError> {
        self.with(|s| s.check_column_expr(&layer_id, &expr))
    }

    /// The names style SQL may use besides the layer's columns and DuckDB's
    /// functions (`color_ramp`, `interpolate_linear`, `step`,
    /// `size_by_scale`, `scale_denominator`, `view_bbox`), for completion.
    pub fn style_sql_helpers(&self) -> Vec<String> {
        carto_session::style_sql_helpers()
    }

    /// A new symbol layer of `kind` with the engine's defaults, for the
    /// vector layer: what the inspector's "+" adds to a rule, and where a
    /// property switched back from SQL takes its constant from. A label's
    /// text is the layer's `name` (else `name_en`) column, else the
    /// constant "Label". Changes nothing.
    pub fn new_symbol_layer(
        &self,
        layer_id: String,
        kind: SymbolLayerKind,
    ) -> Result<SymbolLayerSpec, EngineError> {
        self.with(|s| s.new_symbol_layer(&layer_id, kind.into()).map(Into::into))
    }
}

/// The kinds of symbol layer, for `Engine.new_symbol_layer`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum SymbolLayerKind {
    Fill,
    Knockout,
    Hatch,
    Pattern,
    Stroke,
    Marker,
    Label,
}

impl From<SymbolLayerKind> for carto_session::SymbolLayerKind {
    fn from(k: SymbolLayerKind) -> Self {
        match k {
            SymbolLayerKind::Fill => carto_session::SymbolLayerKind::Fill,
            SymbolLayerKind::Hatch => carto_session::SymbolLayerKind::Hatch,
            SymbolLayerKind::Pattern => carto_session::SymbolLayerKind::Pattern,
            SymbolLayerKind::Knockout => carto_session::SymbolLayerKind::Knockout,
            SymbolLayerKind::Stroke => carto_session::SymbolLayerKind::Stroke,
            SymbolLayerKind::Marker => carto_session::SymbolLayerKind::Marker,
            SymbolLayerKind::Label => carto_session::SymbolLayerKind::Label,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The README's places label (`style.rs`'s `PLACES_LABEL`): a marker
    /// and a label with SQL text and priority, a font, a halo and leaders.
    const PLACES_LABEL: &str = r##"{"rules": [{"name": "places", "symbol": {"layers": [
        {"type": "marker", "shape": "circle", "size": 4, "fill": "#333333"},
        {"type": "label", "text": {"sql": "NAME"}, "size": 11, "color": "#222222",
         "font": {"family": "Helvetica", "weight": 600},
         "halo": {"color": "#ffffff", "width": 1.5},
         "placement": {"type": "point", "offset": 3, "leader": 12},
         "priority": {"sql": "POP_MAX"}}]}}]}"##;

    /// `tests/golden.rs`'s ramp scene: SQL in every property and the filter.
    const RAMP_STYLE: &str = r##"{"rules": [{"name": "pop", "filter": "pop IS NOT NULL",
      "symbol": {"layers": [
        {"type": "fill", "color": {"sql": "color_ramp('viridis', pop / 100)"}},
        {"type": "stroke", "color": {"sql": "step(pop, '#ffffff', 50, '#000000')"},
         "width": {"sql": "interpolate_linear(pop, 0, 0.5, 100, 3)"}}]}}]}"##;

    /// `tests/golden.rs`'s rules scene: symbol levels and scale ranges.
    const RULES_STYLE: &str = r##"{"symbol_levels": true, "rules": [
      {"name": "streets", "filter": "highway <> 'motorway'", "max_scale": 2e7,
       "symbol": {"layers": [
         {"type": "stroke", "color": "#78909c", "width": 7},
         {"type": "stroke", "color": "#ffffff", "width": 5}]}},
      {"name": "primary overview", "filter": "highway = 'primary'", "min_scale": 2e7, "max_scale": 8e7,
       "symbol": {"layers": [
         {"type": "stroke", "color": "#78909c", "width": 1.5}]}},
      {"name": "motorway", "filter": "highway = 'motorway'",
       "symbol": {"layers": [
         {"type": "stroke", "color": "#bf360c", "width": 9},
         {"type": "stroke", "color": "#ffb74d", "width": 6}]}}]}"##;

    /// `tests/golden.rs`'s obstacles scene: a marker with an outline and a
    /// label whose halo is SQL.
    const TOWNS_STYLE: &str = r##"{"rules": [{"name": "towns", "symbol": {"layers": [
      {"type": "marker", "shape": "circle", "size": 6, "fill": "#e53935",
       "stroke": {"color": "#ffffff", "width": 1}},
      {"type": "label", "text": {"sql": "name"}, "size": 11, "color": "#1a237e",
       "font": {"family": "Helvetica"},
       "halo": {"color": {"sql": "CASE WHEN name = 'Hole' THEN '#fff59d' ELSE '#ffffff' END"},
                "width": {"sql": "CASE WHEN name = 'Hole' THEN 2.5 ELSE 1.5 END"}},
       "placement": {"type": "point"}}]}}]}"##;

    /// `style.rs`'s SQL halo and leader style.
    const LEADERS: &str = r##"{"rules": [{"name": "r", "symbol": {"layers": [
        {"type": "label", "text": {"sql": "NAME"},
         "halo": {"color": {"sql": "CASE WHEN CAPITAL THEN '#fff59d' ELSE '#ffffff' END"},
                  "width": {"sql": "POP_MAX / 1e7"}},
         "placement": {"type": "point", "leader": 20, "leader_color": "#90a4ae",
                       "leader_width": 1.5}}]}}]}"##;

    /// What no other style here has: an outline obstacle, dashes, square
    /// and triangle markers with SQL sizes, translucent colours, line and
    /// polygon placements, an italic constant label, SQL label sizes and
    /// colours.
    /// Gradients (#208): a linear fill with an SQL stop and a radial
    /// stroke with a hard stop; a gradient stroke with an SQL offset,
    /// smoothing, caps, joins and arrow heads (#210).
    const GRADIENTS: &str = r##"{"rules": [{"name": "lakes", "symbol": {"layers": [
        {"type": "fill", "color": "#90caf9", "gradient": {"kind": {"type": "linear", "angle_deg": 90},
         "stops": [{"offset": 0, "color": "#bbdefb"},
                   {"offset": 1, "color": {"sql": "CASE WHEN name_len > 10 THEN '#0d47a1' END"}}]}},
        {"type": "stroke", "color": "#1565c0", "width": 1, "gradient": {"kind": {"type": "radial"},
         "stops": [{"offset": 0, "color": "#ffffff"}, {"offset": 0.5, "color": "#ffffff"},
                   {"offset": 0.5, "color": "#000000"}]}}]}},
      {"name": "flows", "symbol": {"layers": [
        {"type": "stroke", "color": "#1565c0", "width": 2, "cap": "butt", "join": "bevel",
         "offset": {"sql": "flow / 10"}, "smooth": 3, "arrows": {"end": true, "closed": false},
         "gradient": {"kind": {"type": "linear"},
          "stops": [{"offset": 0, "color": "#e3f2fd"}, {"offset": 1, "color": {"sql": "'#0d47a1'"}}]}}]}}]}"##;

    const EVERYTHING_ELSE: &str = r##"{"obstacle": "outline", "rules": [
      {"name": "trails", "min_scale": 1000, "symbol": {"layers": [
        {"type": "stroke", "color": "#6d4c41cc", "width": 1.25, "dash": [4, 2, 0.5, 2]},
        {"type": "label", "text": "Trail", "size": {"sql": "size_by_scale(9, scale_denominator, 1e6)"},
         "color": {"sql": "'#3e2723'"}, "font": {"weight": 300, "italic": true},
         "placement": {"type": "line", "repeat": 200, "upright": false}, "priority": -1}]}},
      {"name": "lakes", "symbol": {"layers": [
        {"type": "fill", "color": "#90caf980"},
        {"type": "label", "text": {"sql": "name"}, "placement": {"type": "polygon", "follow_shape": true}}]}},
      {"name": "peaks", "filter": "ele > 3000", "symbol": {"layers": [
        {"type": "marker", "shape": "triangle", "size": {"sql": "ele / 1000"},
         "fill": {"sql": "color_ramp('magma', ele / 9000)"},
         "stroke": {"color": {"sql": "'#000000'"}, "width": {"sql": "0.5"}, "dash": [1, 1]}},
        {"type": "marker", "shape": "square", "size": 2, "fill": "#fff"}]}},
      {"name": "flows", "symbol": {"layers": [
        {"type": "stroke", "color": "#1565c0", "width": 1.2, "dash": [3, 1], "cap": "butt",
         "join": "miter", "offset": 1.5, "smooth": 2,
         "arrows": {"start": true, "end": true, "size": 3, "closed": false}},
        {"type": "stroke", "color": "#0d47a1", "width": 0.5, "join": "bevel", "cap": "square",
         "offset": {"sql": "-flow / 10"}, "arrows": {"end": true}}]}}]}"##;

    /// Every marker shape, SQL and constant rotation, and every placement.
    const MARKERS: &str = r##"{"symbol_levels": true, "rules": [{"name": "rail", "symbol": {"layers": [
        {"type": "stroke", "color": "#37474f", "width": 3},
        {"type": "marker", "shape": "bar", "size": 5, "fill": "#37474f", "offset": {"sql": "-width"}, "smooth": 2,
         "placement": {"type": "interval", "spacing": 12, "align": true}},
        {"type": "marker", "shape": "triangle", "size": 8, "fill": "#000",
         "rotation": {"sql": "BEARING"}},
        {"type": "marker", "shape": "diamond", "size": 3, "fill": "#000", "rotation": -30,
         "placement": {"type": "vertices"}},
        {"type": "marker", "shape": "cross", "size": 3, "fill": "#000",
         "placement": {"type": "interval", "spacing": 40, "offset": 20}},
        {"type": "marker", "shape": "x", "size": 3, "fill": "#000"},
        {"type": "marker", "shape": "star", "size": 3, "fill": "#000",
         "placement": {"type": "point"}}]}}]}"##;

    const SVG_MARKERS: &str = r##"{"rules": [{"name": "pins", "symbol": {"layers": [
        {"type": "svg_marker", "asset": "pin.svg", "size": 14, "fill": "#e53935"},
        {"type": "svg_marker", "asset": "arrow.svg", "size": {"sql": "pop / 1e6"},
         "rotation": 90, "stroke": {"sql": "'#000'"}, "offset": 3, "smooth": 2,
         "placement": {"type": "interval", "spacing": 30, "align": true}}]}}]}"##;

    fn styles() -> Vec<(&'static str, VectorStyle)> {
        let mut styles = vec![
            ("default polygon", VectorStyle::default_polygon()),
            ("default line", VectorStyle::default_line()),
            ("default point", VectorStyle::default_point()),
            ("empty", VectorStyle::default()),
        ];
        let full = VectorStyle {
            obstacle: LabelObstacle::Full,
            ..VectorStyle::default_polygon()
        };
        styles.push(("full obstacle", full));
        let raw = VectorStyle {
            generalize: false,
            ..VectorStyle::default_line()
        };
        styles.push(("not generalized", raw));
        for (name, json) in [
            ("places label", PLACES_LABEL),
            ("ramp", RAMP_STYLE),
            ("rules", RULES_STYLE),
            ("towns", TOWNS_STYLE),
            ("leaders", LEADERS),
            ("everything else", EVERYTHING_ELSE),
            ("gradients", GRADIENTS),
            ("markers", MARKERS),
            ("SVG markers", SVG_MARKERS),
            (
                "hatch and pattern",
                r##"{"rules":[{"name":"fills","symbol":{"layers":[
                {"type":"hatch","color":{"sql":"'#555'"},"width":{"sql":"0.5"},"spacing":4,"angle_deg":45,"cross":true,"background":{"sql":"'#fff'"}},
                {"type":"pattern","asset":"sand.png","scale":2,"opacity":0.6}]}}]}"##,
            ),
        ] {
            let style = VectorStyle::from_json(json).unwrap_or_else(|e| panic!("{name}: {e}"));
            styles.push((name, style));
        }
        styles
    }

    /// Every style the tests use survives the typed records unchanged, and
    /// so does its JSON.
    #[test]
    fn styles_round_trip_through_the_typed_records() {
        for (name, style) in styles() {
            let rules = StyleRules::from(style.clone());
            let back = VectorStyle::from(rules.clone());
            assert_eq!(back, style, "{name}");
            assert_eq!(back.to_json().unwrap(), style.to_json().unwrap(), "{name}");
            assert_eq!(StyleRules::from(back), rules, "{name}");
        }
    }

    /// The app's label editor (#163) writes a placement switched to Point
    /// as `offset 2, leader width 0.75` and a halo switched on as 1 point
    /// wide, then edits fields: the README's places label built that way
    /// is the README's JSON, with nothing extra written for the defaults.
    #[test]
    fn label_built_as_the_editor_builds_it_is_the_readme_example() {
        let readme = VectorStyle::from_json(
            r##"{"rules": [{"name": "places", "symbol": {"layers": [
              {"type": "marker", "shape": "circle", "size": 4, "fill": "#e53935"},
              {"type": "label", "text": {"sql": "NAME"}, "size": 11, "color": "#222222",
               "font": {"family": "Helvetica", "weight": 600},
               "halo": {"color": {"sql": "CASE WHEN ADM0CAP = 1 THEN '#fff59d' ELSE '#ffffff' END"},
                        "width": 1.5},
               "placement": {"type": "point", "leader": 14, "leader_color": "#e53935"},
               "priority": {"sql": "POP_MAX"}}]}}]}"##,
        )
        .unwrap();
        let mut rules = StyleRules::from(readme.clone());
        let SymbolLayerSpec::Label { label } = &mut rules.rules[0].layers[1] else {
            panic!("a label: {rules:?}");
        };
        // The editor's defaults are the engine's.
        let editor_point = PlacementSpec::Point {
            offset: 2.0,
            leader: None,
            leader_color: None,
            leader_width: 0.75,
        };
        assert_eq!(PlacementSpec::from(Placement::point()), editor_point);
        assert_eq!(LabelHalo::DEFAULT_WIDTH, 1.0);
        let PlacementSpec::Point {
            offset,
            leader_width,
            ..
        } = editor_point
        else {
            unreachable!()
        };
        label.placement = Some(PlacementSpec::Point {
            offset,
            leader: Some(14.0),
            leader_color: Some(StyleColor {
                r: 0xe5,
                g: 0x39,
                b: 0x35,
                a: 255,
            }),
            leader_width,
        });
        let built = VectorStyle::from(rules);
        assert_eq!(built, readme);
        assert_eq!(built.to_json().unwrap(), readme.to_json().unwrap());
    }

    #[test]
    fn records_carry_sql_and_constants_apart() {
        let rules = StyleRules::from(VectorStyle::from_json(PLACES_LABEL).unwrap());
        assert_eq!(rules.obstacle, ObstacleMode::Off);
        let [_, SymbolLayerSpec::Label { label }] = &rules.rules[0].layers[..] else {
            panic!("a marker and a label: {rules:?}");
        };
        assert_eq!(label.text, TextValue::Sql("NAME".into()));
        assert_eq!(label.size, NumberValue::Constant(11.0));
        assert_eq!(label.priority, NumberValue::Sql("POP_MAX".into()));
        assert_eq!(
            label.placement,
            Some(PlacementSpec::Point {
                offset: 3.0,
                leader: Some(12.0),
                leader_color: None,
                leader_width: Placement::DEFAULT_LEADER_WIDTH,
            })
        );
        let rules = StyleRules::from(VectorStyle::from_json(EVERYTHING_ELSE).unwrap());
        assert_eq!(rules.obstacle, ObstacleMode::Outline);

        let rules = StyleRules::from(VectorStyle::from_json(GRADIENTS).unwrap());
        let [
            SymbolLayerSpec::Fill {
                gradient: Some(fill),
                ..
            },
            SymbolLayerSpec::Stroke { stroke },
        ] = &rules.rules[0].layers[..]
        else {
            panic!("a gradient fill and stroke: {rules:?}");
        };
        assert_eq!(fill.kind, GradientKindSpec::Linear { angle_deg: 90.0 });
        assert_eq!(
            fill.stops[1],
            StopSpec {
                offset: 1.0,
                color: ColorValue::Sql("CASE WHEN name_len > 10 THEN '#0d47a1' END".into()),
            }
        );
        let stroke_gradient = stroke.gradient.as_ref().unwrap();
        assert_eq!(stroke_gradient.kind, GradientKindSpec::Radial);
        assert_eq!(stroke_gradient.stops.len(), 3);
        let [SymbolLayerSpec::Stroke { stroke: flow }] = &rules.rules[1].layers[..] else {
            panic!("a gradient stroke with offset and arrows: {rules:?}");
        };
        assert!(flow.gradient.is_some());
        assert_eq!(
            (flow.cap, flow.join, flow.smooth),
            (LineCapSpec::Butt, LineJoinSpec::Bevel, 3)
        );
        assert_eq!(flow.offset, NumberValue::Sql("flow / 10".into()));
        assert_eq!(
            flow.arrows,
            Some(ArrowsSpec {
                start: false,
                end: true,
                size: 4.0,
                closed: false,
            })
        );

        let rules = StyleRules::from(VectorStyle::from_json(MARKERS).unwrap());
        let [_, bar, triangle, ..] = &rules.rules[0].layers[..] else {
            panic!("markers: {rules:?}");
        };
        let SymbolLayerSpec::Marker {
            shape: MarkerShapeSpec::Bar,
            rotation: NumberValue::Constant(0.0),
            placement:
                MarkerPlacementSpec::Interval {
                    spacing: 12.0,
                    align: true,
                    offset: 0.0,
                },
            ..
        } = bar
        else {
            panic!("aligned bars every 12 pt: {bar:?}");
        };
        let SymbolLayerSpec::Marker {
            rotation: NumberValue::Sql(sql),
            placement: MarkerPlacementSpec::Point,
            ..
        } = triangle
        else {
            panic!("a triangle turned by SQL: {triangle:?}");
        };
        assert_eq!(sql, "BEARING");

        let rules = StyleRules::from(VectorStyle::from_json(SVG_MARKERS).unwrap());
        let [pin, arrow] = &rules.rules[0].layers[..] else {
            panic!("two SVG markers: {rules:?}");
        };
        assert_eq!(
            *pin,
            SymbolLayerSpec::SvgMarker {
                asset: "pin.svg".into(),
                size: NumberValue::Constant(14.0),
                rotation: NumberValue::Constant(0.0),
                placement: MarkerPlacementSpec::Point,
                fill: Some(ColorValue::Constant(StyleColor {
                    r: 0xe5,
                    g: 0x39,
                    b: 0x35,
                    a: 255
                })),
                stroke: None,
                offset: NumberValue::Constant(0.0),
                smooth: 0,
            }
        );
        let SymbolLayerSpec::SvgMarker {
            size: NumberValue::Sql(_),
            fill: None,
            stroke: Some(ColorValue::Sql(_)),
            placement: MarkerPlacementSpec::Interval { align: true, .. },
            ..
        } = arrow
        else {
            panic!("an aligned arrow sized by SQL: {arrow:?}");
        };
    }

    const LAYER: &str = "6a1f0f0e-8d3b-4c55-9a51-2b7f1e0c9d41";

    fn engine_with(style: &str) -> std::sync::Arc<Engine> {
        let engine = Engine::new();
        let project = format!(
            r##"{{"schema_version": 1, "name": "t", "crs": {{"kind": "epsg", "code": 3857}},
            "view": {{"extent": {{"min_x": 0, "min_y": 0, "max_x": 1, "max_y": 1}}, "rotation_deg": 0}},
            "layers": [{{"id": "{LAYER}", "name": "Places", "type": "vector",
                "source": {{"kind": "table", "table": "places", "geometry_column": "geom",
                    "crs": {{"kind": "epsg", "code": 4326}}}},
                "style": {style}}}]}}"##
        );
        engine.load_project_json(project).unwrap();
        engine
    }

    #[test]
    fn pending_native_style_cannot_overwrite_a_new_edit_or_closed_document() {
        let style = VectorStyle::default_line();
        let engine = engine_with(&style.to_json().unwrap());
        let original = engine.style_rules(LAYER.into()).unwrap();
        let mut draft = original.clone();
        draft.rules[0].name = "My road".into();
        let mut competing = original.clone();
        competing.rules[0].name = "Updated road".into();
        let owner = engine.document_lifecycle_control();
        let admission = owner.begin_native_edit().unwrap();
        engine
            .set_style_rules(LAYER.into(), competing.clone())
            .unwrap();
        let revision = engine.revision();
        assert!(
            engine
                .set_style_rules_native(admission.clone(), LAYER.into(), original, draft.clone())
                .is_err()
        );
        assert_eq!(engine.style_rules(LAYER.into()).unwrap(), competing);
        assert_eq!(engine.revision(), revision);
        engine.set_terrain_writable(false).unwrap();
        assert!(
            engine
                .set_style_rules_native(
                    admission.clone(),
                    LAYER.into(),
                    competing.clone(),
                    draft.clone()
                )
                .is_err()
        );
        engine.set_terrain_writable(true).unwrap();
        owner.invalidate();
        assert!(
            engine
                .set_style_rules_native(admission, LAYER.into(), competing.clone(), draft)
                .is_err()
        );
        assert_eq!(engine.style_rules(LAYER.into()).unwrap(), competing);
        assert_eq!(engine.revision(), revision);
    }

    #[test]
    fn symbol_sample_tracks_casing_order_and_rejects_replaced_rules() {
        let engine = engine_with(RULES_STYLE);
        let mut style = engine.style_rules(LAYER.into()).unwrap();
        let first = style.rules[0].clone();
        let sample = |rule: StyleRule| engine.symbol_sample_png(LAYER.into(), 0, rule).unwrap();
        let original = sample(first.clone()).unwrap();
        assert!(original.starts_with(b"\x89PNG"));
        assert!(!engine.can_undo());
        style.rules[0].layers.reverse();
        let reversed = style.rules[0].clone();
        assert!(engine.set_style_rules(LAYER.into(), style).unwrap());
        assert!(sample(first.clone()).is_none());
        assert_ne!(original, sample(reversed.clone()).unwrap());
        engine.undo().unwrap();
        assert!(sample(reversed).is_none());
        assert_eq!(original, sample(first).unwrap());
    }

    /// The inspector's path: read the places label, write it back
    /// unchanged (no undo step), change its halo, undo.
    #[test]
    fn style_rules_edit_and_undo_through_the_engine() {
        for (name, style) in styles() {
            let engine = engine_with(&style.to_json().unwrap());
            let rules = engine.style_rules(LAYER.into()).unwrap();
            assert!(
                !engine.set_style_rules(LAYER.into(), rules).unwrap(),
                "{name}"
            );
            assert!(!engine.can_undo(), "{name}");
        }

        let engine = engine_with(PLACES_LABEL);
        let before = engine.style_rules(LAYER.into()).unwrap();
        let mut edit = before.clone();
        let SymbolLayerSpec::Label { label } = &mut edit.rules[0].layers[1] else {
            panic!("a label");
        };
        label.halo = Some(HaloSpec {
            color: ColorValue::Sql("CASE WHEN CAPITAL THEN '#fff59d' ELSE '#ffffff' END".into()),
            width: NumberValue::Constant(2.0),
        });
        edit.obstacle = ObstacleMode::Outline;
        assert!(engine.set_style_rules(LAYER.into(), edit.clone()).unwrap());
        assert_eq!(engine.style_rules(LAYER.into()).unwrap(), edit);
        let json = engine.get_style(LAYER.into()).unwrap();
        assert!(json.contains("CASE WHEN CAPITAL"), "{json}");
        assert!(json.contains("\"obstacle\": \"outline\""), "{json}");
        assert_eq!(engine.undo().unwrap().as_deref(), Some("Change style"));
        assert_eq!(engine.style_rules(LAYER.into()).unwrap(), before);

        // Validated as JSON is.
        let mut bad = before;
        bad.rules[0].min_scale = Some(10.0);
        bad.rules[0].max_scale = Some(5.0);
        let err = engine.set_style_rules(LAYER.into(), bad).unwrap_err();
        assert!(err.to_string().starts_with("invalid style"), "{err}");
    }

    /// The field calculator through the engine: each change one undo step
    /// `Engine.undo` reverts, the schema following, refusals as messages.
    #[test]
    fn field_calculator_through_the_engine() {
        let dir = tempfile::tempdir().unwrap();
        let geojson = dir.path().join("named.geojson");
        std::fs::write(
            &geojson,
            r#"{"type": "FeatureCollection", "features": [{"type": "Feature",
            "properties": {"NAME": "A", "POP_EST": 5}, "geometry": {"type": "Polygon",
            "coordinates": [[[0, 0], [2, 0], [2, 2], [0, 2], [0, 0]]]}}]}"#,
        )
        .unwrap();
        let engine = Engine::new();
        let Ok(layer) = engine.import_vector(geojson.to_string_lossy().into_owned(), None) else {
            eprintln!("skipped field_calculator_through_the_engine: spatial extension unavailable");
            return;
        };
        let id = || layer.id.clone();
        let columns = || -> Vec<(String, String)> {
            engine
                .describe_layer(id())
                .unwrap()
                .columns
                .into_iter()
                .map(|c| (c.name, c.data_type))
                .collect()
        };
        let density = ("density".to_string(), "DOUBLE".to_string());
        assert_eq!(
            engine
                .check_column_expr(id(), "POP_EST / ST_Area(geom)".into())
                .unwrap(),
            None
        );
        engine
            .add_column(
                id(),
                "density".into(),
                None,
                "POP_EST / ST_Area(geom)".into(),
            )
            .unwrap();
        assert!(columns().contains(&density));
        engine
            .set_column(id(), "density".into(), "POP_EST * 2".into())
            .unwrap();
        engine.drop_column(id(), "NAME".into()).unwrap();
        assert!(!columns().iter().any(|(n, _)| n == "NAME"));
        assert_eq!(
            engine.undo().unwrap().as_deref(),
            Some("Delete column “NAME”")
        );
        assert_eq!(
            engine.undo().unwrap().as_deref(),
            Some("Recompute column “density”")
        );
        assert_eq!(
            engine.undo().unwrap().as_deref(),
            Some("Add column “density”")
        );
        assert!(!columns().contains(&density));
        engine.redo().unwrap();
        assert!(columns().contains(&density));

        let smuggled = "1); DROP TABLE named; SELECT (1";
        assert_eq!(
            engine
                .check_column_expr(id(), smuggled.into())
                .unwrap()
                .as_deref(),
            Some("Multiple statements provided")
        );
        let error = engine
            .add_column(id(), "x".into(), Some("DOUBLE".into()), smuggled.into())
            .unwrap_err();
        assert!(
            error.to_string().contains("Multiple statements provided"),
            "{error}"
        );
        let error = engine.drop_column(id(), "geom".into()).unwrap_err();
        assert!(error.to_string().contains("geometry column"), "{error}");
    }

    /// The inspector's schema and SQL check, on an imported layer.
    #[test]
    fn describe_and_check_through_the_engine() {
        let dir = tempfile::tempdir().unwrap();
        let geojson = dir.path().join("named.geojson");
        std::fs::write(
            &geojson,
            r#"{"type": "FeatureCollection", "features": [{"type": "Feature",
            "properties": {"NAME": "A", "POP_EST": 5}, "geometry": {"type": "Point",
            "coordinates": [1, 2]}}]}"#,
        )
        .unwrap();
        let engine = Engine::new();
        let layer = engine
            .import_vector(geojson.to_string_lossy().into_owned(), None)
            .unwrap();
        let schema = engine.describe_layer(layer.id.clone()).unwrap();
        assert_eq!(schema.row_count, 1);
        assert_eq!(schema.geometry_type.as_deref(), Some("POINT"));
        let names: Vec<_> = schema.columns.iter().map(|c| c.name.as_str()).collect();
        // GDAL may add its feature id first.
        assert!(names.ends_with(&["NAME", "POP_EST", "geom"]), "{names:?}");

        let check = |kind, sql: &str| {
            engine
                .check_style_sql(layer.id.clone(), kind, sql.into())
                .unwrap()
        };
        assert_eq!(check(StyleSqlKind::Text, "NAME"), None);
        assert_eq!(check(StyleSqlKind::Number, "POP_EST / 2"), None);
        let unknown = check(StyleSqlKind::Filter, "POP > 1").unwrap();
        assert!(
            unknown.starts_with("Binder Error: Referenced column \"POP\" not found"),
            "{unknown}"
        );
        let helpers = engine.style_sql_helpers();
        for name in ["color_ramp", "step", "scale_denominator"] {
            assert!(helpers.iter().any(|h| h == name), "{name}: {helpers:?}");
        }

        // The inspector's "+": a label reads the layer's name column, and
        // asking changes nothing.
        let Ok(SymbolLayerSpec::Label { label }) =
            engine.new_symbol_layer(layer.id.clone(), SymbolLayerKind::Label)
        else {
            panic!("a label");
        };
        assert_eq!(label.text, TextValue::Sql("NAME".into()));
        assert_eq!(label.size, NumberValue::Constant(10.0));
        assert_eq!(
            engine
                .new_symbol_layer(layer.id.clone(), SymbolLayerKind::Stroke)
                .unwrap(),
            SymbolLayerSpec::Stroke {
                stroke: StrokeSpec {
                    color: ColorValue::Constant(StyleColor {
                        r: 0,
                        g: 0,
                        b: 0,
                        a: 255
                    }),
                    width: NumberValue::Constant(1.0),
                    dash: None,
                    gradient: None,
                    cap: LineCapSpec::Round,
                    join: LineJoinSpec::Round,
                    offset: NumberValue::Constant(0.0),
                    smooth: 0,
                    arrows: None,
                }
            }
        );
        let before = engine.style_rules(layer.id.clone()).unwrap();
        let mut rules = before.clone();
        for kind in [
            SymbolLayerKind::Fill,
            SymbolLayerKind::Stroke,
            SymbolLayerKind::Marker,
            SymbolLayerKind::Label,
        ] {
            let added = engine.new_symbol_layer(layer.id.clone(), kind).unwrap();
            rules.rules[0].layers.push(added);
        }
        assert_eq!(engine.style_rules(layer.id.clone()).unwrap(), before);
        assert!(engine.set_style_rules(layer.id.clone(), rules).unwrap());
    }

    /// A layer without a name column gets a constant label text.
    #[test]
    fn new_label_without_a_name_column_is_constant() {
        let engine = engine_with(PLACES_LABEL);
        let Ok(SymbolLayerSpec::Label { label }) =
            engine.new_symbol_layer(LAYER.into(), SymbolLayerKind::Label)
        else {
            panic!("a label");
        };
        assert_eq!(label.text, TextValue::Constant("Label".into()));
    }
}
