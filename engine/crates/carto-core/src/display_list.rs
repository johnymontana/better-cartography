//! Display-list intermediate representation.
//!
//! Every renderer backend (Skia GPU, Skia raster, PDF, SVG) consumes this
//! and nothing else, which is what makes screen and export identical. It is
//! also the representation of "frozen" vector art.

use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::color::ColorValue;
use crate::project::LayerId;
use crate::style::Color;

mod label_diagnostics;
pub use label_diagnostics::{
    LabelDecision, LabelDiagnostics, LabelReason, LabelState, RequiredLabel, RequiredName,
};
mod image_pixels;
pub use image_pixels::{ImagePixels, TerrainImageOrigin};

#[derive(Debug, Clone, PartialEq, Default)]
pub struct DisplayList {
    pub root: Group,
    /// Problems met while building the scene that did not stop it, e.g. a
    /// style expression DuckDB rejected or features drawn with a default
    /// colour. Backends ignore them; the session reports them.
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Group {
    /// Only set on a compiled map root. Inspection metadata, never painted.
    pub label_diagnostics: Option<Arc<LabelDiagnostics>>,
    /// Stable id (layer id, feature id…) carried into SVG/PDF output.
    pub id: Option<String>,
    pub name: Option<String>,
    /// The resulting alpha erases preceding marks in the nearest isolation boundary.
    pub knockout: bool,
    pub opacity: f32,
    pub blend: BlendMode,
    /// Only what falls inside this path is drawn; its fill rule decides
    /// which side is inside. Written as a `<clipPath>` in SVG.
    ///
    /// A clip makes the group isolated, as an opacity below 1 or a blend
    /// mode do: its items are composited together first, and the result is
    /// clipped and composited with what is under the group. A blend mode
    /// inside therefore blends only with the group's own items. This is what
    /// SVG does with `clip-path` on a `<g>` (Compositing and Blending 1,
    /// §3.2), and the Skia backends draw such a group into a layer of its
    /// own. A PDF clip does not isolate, so the PDF writer has to draw a
    /// clipped group as an isolated transparency group (`/I true`).
    ///
    /// The clip is in the group's own space, after [`transform`](Self::transform),
    /// as SVG's `clip-path` on a transformed `<g>` is.
    pub clip: Option<Path>,
    /// `[a, b, c, d, e, f]`, mapping the group's own space (its clip and
    /// items) to its parent's: `x' = a·x + c·y + e`, `y' = b·x + d·y + f`,
    /// the order of SVG `matrix()`, CoreGraphics and PDF `cm` (ADR 0015).
    /// [`IDENTITY_TRANSFORM`] by default, which every backend skips, so a
    /// display list without transforms draws exactly as before. Stroke
    /// widths, text sizes, gradients and patterns are in the group's space
    /// and scale with it, as in SVG. A transform does not isolate the group.
    pub transform: [f32; 6],
    /// Image effects (#885) applied, in order, to the group's composite:
    /// each one to what the one before produced, starting from the group's
    /// items. Lengths are in the group's own space, after
    /// [`transform`](Self::transform), as stroke widths are. Effects make
    /// the group isolated, as an opacity does; its [`clip`](Self::clip)
    /// then clips their result too. Empty by default, which every backend
    /// skips. PDF samples the affected region at its export resolution.
    pub effects: Vec<Effect>,
    pub items: Vec<Item>,
    /// A soft mask (#882, [`Mask`]): the luminance or alpha of its items
    /// modulates the group's composite, as SVG's `mask` on a `<g>` does. In
    /// the group's own space, after [`transform`](Self::transform), as
    /// [`clip`](Self::clip) is. A mask isolates the group, as a clip does.
    pub mask: Option<Mask>,
}

/// An image effect of a [`Group`] (#885). A Gaussian's `sigma` is its
/// standard deviation, in the group's own space; a backend maps it to
/// device pixels through its transform, so the effect keeps its physical
/// size at every resolution.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub enum Effect {
    /// The composite's alpha, blurred by `sigma`, moved by `offset` and
    /// filled with `color` (whose alpha is the shadow's opacity), drawn
    /// under the composite.
    DropShadow {
        offset: [f32; 2],
        sigma: f32,
        color: Color,
    },
    /// An inward or outward contour of the source alpha. Erode or dilate by
    /// `spread`, offset and soften, then colour the resulting edge.
    EdgeLight {
        inner: bool,
        spread: f32,
        offset: [f32; 2],
        sigma: f32,
        color: Color,
        blend: BlendMode,
    },
    /// The composite blurred by `sigma`, colour and alpha alike.
    Blur { sigma: f32 },
}

/// How far a Gaussian of standard deviation `sigma` reaches, in units of
/// `sigma`: 3σ, past which less than 0.14 % of an edge is left, less than
/// half of one 8-bit level.
pub const EFFECT_REACH_SIGMAS: f32 = 3.0;

impl Effect {
    /// Box `b` (`[min_x, min_y, max_x, max_y]`) grown by what the effect
    /// draws outside it: a blur's reach on every side, a shadow's moved
    /// and blurred copy of the box joined with the box.
    pub fn bounds(&self, b: [f32; 4]) -> [f32; 4] {
        match *self {
            Effect::Blur { sigma } => {
                let r = sigma.max(0.0) * EFFECT_REACH_SIGMAS;
                [b[0] - r, b[1] - r, b[2] + r, b[3] + r]
            }
            Effect::EdgeLight { inner: true, .. } => b,
            Effect::EdgeLight { spread, sigma, .. } => {
                let r = spread + sigma * EFFECT_REACH_SIGMAS;
                [b[0] - r, b[1] - r, b[2] + r, b[3] + r]
            }
            Effect::DropShadow {
                offset: [dx, dy],
                sigma,
                ..
            } => {
                let r = sigma.max(0.0) * EFFECT_REACH_SIGMAS;
                [
                    b[0].min(b[0] + dx - r),
                    b[1].min(b[1] + dy - r),
                    b[2].max(b[2] + dx + r),
                    b[3].max(b[3] + dy + r),
                ]
            }
        }
    }
}

/// Box `b` grown by every effect of `effects` in turn ([`Effect::bounds`]):
/// what a group with those effects can draw, given its items' bounds.
pub fn effects_bounds(effects: &[Effect], b: [f32; 4]) -> [f32; 4] {
    effects.iter().fold(b, |b, e| e.bounds(b))
}

/// How far `effects` draw past their group's items on each side,
/// `[left, top, right, bottom]`, each 0 or more.
pub fn effects_outset(effects: &[Effect]) -> [f32; 4] {
    let [x0, y0, x1, y1] = effects_bounds(effects, [0.0; 4]);
    [-x0, -y0, x1, y1].map(|v| v.max(0.0))
}

/// The identity of [`Group::transform`].
pub const IDENTITY_TRANSFORM: [f32; 6] = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];

impl Default for Group {
    fn default() -> Self {
        Group {
            label_diagnostics: None,
            id: None,
            name: None,
            knockout: false,
            opacity: 1.0,
            blend: BlendMode::Normal,
            clip: None,
            transform: IDENTITY_TRANSFORM,
            effects: Vec::new(),
            items: Vec::new(),
            mask: None,
        }
    }
}

impl Group {
    pub fn named(name: impl Into<String>) -> Self {
        Group {
            name: Some(name.into()),
            ..Default::default()
        }
    }

    pub fn push(&mut self, item: Item) {
        self.items.push(item);
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// Whether [`transform`](Self::transform) is not the identity.
    pub fn is_transformed(&self) -> bool {
        self.transform != IDENTITY_TRANSFORM
    }

    pub fn isolates(&self) -> bool {
        self.opacity < 1.0
            || self.blend != BlendMode::Normal
            || self.clip.is_some()
            || !self.effects.is_empty()
            || self.mask.is_some()
    }

    /// Whether rendering this subtree erases its parent's existing marks.
    pub fn erases_backdrop(&self) -> bool {
        self.knockout
            || (!self.isolates()
                && self
                    .items
                    .iter()
                    .any(|item| matches!(item, Item::Group(child) if child.erases_backdrop())))
    }

    pub fn contains_knockout(&self) -> bool {
        self.knockout
            || self
                .items
                .iter()
                .any(|item| matches!(item, Item::Group(child) if child.contains_knockout()))
            || self.mask.as_ref().is_some_and(|mask| {
                mask.items
                    .iter()
                    .any(|item| matches!(item, Item::Group(child) if child.contains_knockout()))
            })
    }

    /// Total number of leaf items, recursively.
    pub fn leaf_count(&self) -> usize {
        self.items
            .iter()
            .map(|i| match i {
                Item::Group(g) => g.leaf_count(),
                _ => 1,
            })
            .sum()
    }
}

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum BlendMode {
    #[default]
    Normal,
    Multiply,
    Screen,
    Overlay,
    Darken,
    Lighten,
    SoftLight,
    HardLight,
}

impl BlendMode {
    /// Every blend mode, in the order a picker lists them.
    pub const ALL: [BlendMode; 8] = [
        BlendMode::Normal,
        BlendMode::Multiply,
        BlendMode::Screen,
        BlendMode::Overlay,
        BlendMode::Darken,
        BlendMode::Lighten,
        BlendMode::SoftLight,
        BlendMode::HardLight,
    ];

    /// The name used in `project.json`, the CLI and the FFI, e.g. `soft_light`.
    pub fn name(self) -> &'static str {
        match self {
            BlendMode::Normal => "normal",
            BlendMode::Multiply => "multiply",
            BlendMode::Screen => "screen",
            BlendMode::Overlay => "overlay",
            BlendMode::Darken => "darken",
            BlendMode::Lighten => "lighten",
            BlendMode::SoftLight => "soft_light",
            BlendMode::HardLight => "hard_light",
        }
    }

    pub fn is_normal(&self) -> bool {
        *self == BlendMode::Normal
    }
}

impl std::fmt::Display for BlendMode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.name())
    }
}

/// Parses the names of [`BlendMode::name`], ignoring case and accepting `-`
/// for `_` (`soft-light`); the error lists the names.
impl std::str::FromStr for BlendMode {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let wanted = s.trim().to_ascii_lowercase().replace('-', "_");
        BlendMode::ALL
            .into_iter()
            .find(|b| b.name() == wanted)
            .ok_or_else(|| {
                let names: Vec<&str> = BlendMode::ALL.iter().map(|b| b.name()).collect();
                format!(
                    "unknown blend mode “{}” (expected one of {})",
                    s.trim(),
                    names.join(", ")
                )
            })
    }
}

/// A group's soft mask (#882): its items are drawn in the group's space,
/// never on the page, and each pixel of the group's composite is kept by the
/// mask's value there: for [`MaskKind::Luminance`] the luminance of the
/// mask's colour times its alpha (SVG's `mask-type: luminance`), for
/// [`MaskKind::Alpha`] its alpha. With `clip` set (Illustrator's “Clip”,
/// the default) the mask is drawn on nothing, so where it draws nothing its
/// value is 0 and it hides what it does not cover; without, it is drawn
/// over opaque white, so a luminance mask keeps what it does not cover
/// (an alpha mask would keep everything; the art model refuses it).
/// `invert` then takes `1 − value`, so an inverted clipping mask hides what
/// it covers and keeps the rest.
#[derive(Debug, Clone, PartialEq)]
pub struct Mask {
    pub kind: MaskKind,
    pub invert: bool,
    pub clip: bool,
    pub items: Vec<Item>,
}

impl Default for Mask {
    /// A clipping luminance mask of nothing.
    fn default() -> Self {
        Mask {
            kind: MaskKind::Luminance,
            invert: false,
            clip: true,
            items: Vec::new(),
        }
    }
}

/// What of a [`Mask`]'s drawing keeps its group (#882): its luminance, as
/// Illustrator's opacity masks and SVG's default masks, or its alpha.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Default, Hash, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum MaskKind {
    /// The luminance of the mask's colour times its alpha: white keeps,
    /// black hides.
    #[default]
    Luminance,
    /// The mask's alpha: anything opaque keeps, whatever its colour.
    Alpha,
}

impl MaskKind {
    /// `"luminance"` or `"alpha"`, as the JSON spells it.
    pub const fn name(self) -> &'static str {
        match self {
            MaskKind::Luminance => "luminance",
            MaskKind::Alpha => "alpha",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Item {
    Group(Group),
    Path(PathItem),
    Text(TextItem),
    Image(ImageItem),
}

#[derive(Debug, Clone, PartialEq)]
pub struct PathItem {
    pub path: Path,
    pub fill: Option<Paint>,
    pub stroke: Option<Stroke>,
    pub feature: Option<FeatureRef>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
pub struct FeatureRef {
    pub layer: LayerId,
    pub feature_id: i64,
}

/// What a fill, a stroke or text is painted with: a solid colour, or a
/// gradient.
#[derive(Debug, Clone, PartialEq)]
pub struct Paint {
    /// The solid colour, and where a [`gradient`](Self::gradient) cannot be
    /// drawn (see [`Gradient::applies_to`]) its fallback. For a
    /// [`tagged`](Self::tagged) paint, the sRGB it is displayed in.
    pub color: Color,
    /// Drawn instead of [`color`](Self::color) when set and applicable.
    pub gradient: Option<Box<Gradient>>,
    /// A repeating image in page coordinates; takes precedence over a gradient.
    pub pattern: Option<Pattern>,
    /// The CMYK or spot-ink value page artwork is painted in (#868), which
    /// the PDF writer prints as process colour or a Separation; the screen
    /// and the other backends draw [`color`](Self::color). Only page
    /// compilation sets it, and never to sRGB: map layers, images and
    /// terrain stay untagged. A CMYK value's (or a spot's CMYK alternate's)
    /// `profile` is the ICC profile it was resolved in (`asset:<name>.icc`),
    /// or `None` when it is printed as DeviceCMYK. Boxed, so an untagged
    /// paint, which is every paint of a map, stays as small as before.
    pub tagged: Option<Box<ColorValue>>,
    /// Overprint the inks under this paint instead of knocking them out
    /// (#868): a fill's `op`, a stroke's `OP`, with `OPM 1`. Only a
    /// [`tagged`](Self::tagged) paint overprints in PDF; the other backends
    /// ignore it.
    pub overprint: bool,
}

impl std::hash::Hash for Paint {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.color.hash(state);
        self.gradient.hash(state);
        self.pattern.hash(state);
        self.tagged.is_some().hash(state);
        if let Some(value) = &self.tagged {
            hash_color_value(value, state);
        }
        self.overprint.hash(state);
    }
}

/// `0.0` and `-0.0` are equal, so they hash alike.
fn hash_f64<H: std::hash::Hasher>(v: f64, state: &mut H) {
    use std::hash::Hash as _;
    (v + 0.0).to_bits().hash(state);
}

fn hash_color_value<H: std::hash::Hasher>(value: &ColorValue, state: &mut H) {
    use std::hash::Hash as _;
    std::mem::discriminant(value).hash(state);
    match value {
        ColorValue::Rgb { color, profile } => {
            color.hash(state);
            profile.hash(state);
        }
        ColorValue::Cmyk {
            c,
            m,
            y,
            k,
            profile,
        } => {
            for v in [c, m, y, k] {
                hash_f64(*v, state);
            }
            profile.hash(state);
        }
        ColorValue::Spot {
            name,
            tint,
            alternate,
        } => {
            name.hash(state);
            hash_f64(*tint, state);
            hash_color_value(alternate, state);
        }
    }
}

/// Shared unpremultiplied RGBA pixels of a pattern asset.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ImageData {
    pub width: u32,
    pub height: u32,
    pub rgba: Arc<Vec<u8>>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Pattern {
    pub image: Arc<ImageData>,
    /// Page points per image pixel.
    pub scale: f32,
    pub origin: PatternOrigin,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
pub enum PatternOrigin {
    Page,
    Placed(PaintTransform),
}

impl PatternOrigin {
    pub fn matrix(self) -> [f32; 6] {
        match self {
            Self::Page => IDENTITY_TRANSFORM,
            Self::Placed(t) => t.matrix(),
        }
    }
}

/// Affine placement of a paint within its drawing item's coordinate system.
/// Keyed by canonical float bits so reusable SVG and PDF resources agree.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
pub struct PaintTransform([u32; 6]);

impl PaintTransform {
    pub fn new(m: [f32; 6]) -> Self {
        Self(m.map(|v| (v + 0.).to_bits()))
    }
    pub fn matrix(self) -> [f32; 6] {
        self.0.map(f32::from_bits)
    }
}

impl std::hash::Hash for Pattern {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.image.hash(state);
        // Equal floating point values must hash equally.
        (if self.scale == 0.0 {
            0
        } else {
            self.scale.to_bits()
        })
        .hash(state);
        self.origin.hash(state);
    }
}

impl From<Color> for Paint {
    fn from(color: Color) -> Self {
        Paint {
            pattern: None,
            color,
            gradient: None,
            tagged: None,
            overprint: false,
        }
    }
}

impl Paint {
    /// A solid paint displayed as `display` and printed as `value` (#868):
    /// tagged when `value` is CMYK or a spot ink, plain `display` for sRGB.
    pub fn tagged(display: Color, value: &ColorValue) -> Self {
        Paint {
            tagged: value.is_tagged().then(|| Box::new(value.clone())),
            ..Paint::from(display)
        }
    }

    /// The gradient to draw an item whose path has `bounds` with, if any:
    /// `None` when there is none or it [does not apply](Gradient::applies_to),
    /// and the item is drawn in [`color`](Self::color).
    pub fn gradient_for(&self, bounds: Option<[f32; 4]>) -> Option<&Gradient> {
        self.gradient.as_deref().filter(|g| g.applies_to(bounds))
    }
}

/// A linear or radial colour gradient (SVG `<linearGradient>`,
/// `<radialGradient>`). Outside its stops the end colours continue (SVG
/// `spreadMethod="pad"`, Skia's clamp), and colours are interpolated in
/// sRGB, not premultiplied, as SVG does.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Gradient {
    pub kind: GradientKind,
    /// At least one, offsets ascending in `0..=1`.
    pub stops: Vec<GradientStop>,
    pub units: GradientUnits,
}

/// The geometry of a [`Gradient`], in its [`GradientUnits`].
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub enum GradientKind {
    /// Offset 0 at `start`, 1 at `end`, constant across the line between.
    Linear { start: [f32; 2], end: [f32; 2] },
    /// Offset 0 at `center`, 1 at `radius` from it.
    Radial { center: [f32; 2], radius: f32 },
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct GradientStop {
    /// `0..=1` along the gradient.
    pub offset: f32,
    pub color: Color,
}

/// What a [`Gradient`]'s coordinates are measured in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize)]
pub enum GradientUnits {
    /// Fractions of the item's bounding box ([`Path::bounds`]): `[0, 0]` is
    /// its top-left corner, `[1, 1]` its bottom-right, so one gradient
    /// serves every feature. The box is stretched to a unit square, so a
    /// radial gradient is an ellipse in a box that is not square and a
    /// linear one's angle follows the box. SVG
    /// `gradientUnits="objectBoundingBox"`.
    #[default]
    Bounds,
    /// Scene units (points, y down), the same for every item. SVG
    /// `gradientUnits="userSpaceOnUse"`.
    Points,
    /// Page coordinates mapped into the local space of transformed artwork.
    TransformedPoints(PaintTransform),
}

impl Gradient {
    /// Whether the gradient can be drawn on an item whose path has `bounds`:
    /// it has stops, and in [`GradientUnits::Bounds`] the box has a finite,
    /// positive width and height. A horizontal or vertical line has no
    /// height or width, so SVG ignores a bounding-box gradient on it (SVG 1.1
    /// §7.11); every backend then draws the [`Paint::color`] instead.
    pub fn applies_to(&self, bounds: Option<[f32; 4]>) -> bool {
        if self.stops.is_empty() {
            return false;
        }
        match self.units {
            GradientUnits::Points | GradientUnits::TransformedPoints(_) => true,
            GradientUnits::Bounds => bounds.is_some_and(|[x0, y0, x1, y1]| {
                let (w, h) = (x1 - x0, y1 - y0);
                w.is_finite() && h.is_finite() && w > 0.0 && h > 0.0
            }),
        }
    }

    /// A linear gradient across the bounding box at `angle_deg`: 0 runs
    /// left to right, 90 bottom to top, 180 right to left. The line goes
    /// through the box's centre and is as long as the box measured along
    /// it (as CSS `linear-gradient` does), so offset 0 and 1 fall on the
    /// box's corners or edges whatever the angle.
    pub fn linear_at_angle(angle_deg: f64, stops: Vec<GradientStop>) -> Self {
        let a = angle_deg.to_radians();
        // y grows downwards: an angle of 90 points up the page.
        let (dx, dy) = (a.cos(), -a.sin());
        let half = 0.5 * (dx.abs() + dy.abs());
        let point = |t: f64| [(0.5 + t * dx) as f32, (0.5 + t * dy) as f32];
        Gradient {
            kind: GradientKind::Linear {
                start: point(-half),
                end: point(half),
            },
            stops,
            units: GradientUnits::Bounds,
        }
    }

    /// A radial gradient from the bounding box's centre (offset 0) to its
    /// edges (offset 1): an ellipse that touches the box's sides.
    pub fn radial_in_bounds(stops: Vec<GradientStop>) -> Self {
        Gradient {
            kind: GradientKind::Radial {
                center: [0.5, 0.5],
                radius: 0.5,
            },
            stops,
            units: GradientUnits::Bounds,
        }
    }
}

/// `0.0` and `-0.0` are equal, so they hash alike.
fn hash_f32<H: std::hash::Hasher>(v: f32, state: &mut H) {
    use std::hash::Hash as _;
    (v + 0.0).to_bits().hash(state);
}

impl std::hash::Hash for Gradient {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.kind.hash(state);
        self.stops.hash(state);
        self.units.hash(state);
    }
}

impl std::hash::Hash for GradientKind {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        std::mem::discriminant(self).hash(state);
        let values = match self {
            GradientKind::Linear { start, end } => [start[0], start[1], end[0], end[1]],
            GradientKind::Radial { center, radius } => [center[0], center[1], *radius, 0.0],
        };
        for v in values {
            hash_f32(v, state);
        }
    }
}

impl std::hash::Hash for GradientStop {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        hash_f32(self.offset, state);
        self.color.hash(state);
    }
}

/// How a stroke's open ends (and its dashes) end: `"butt"`, `"round"`
/// or `"square"`, as styles write them.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Default,
    serde::Serialize,
    serde::Deserialize,
    schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum LineCap {
    Butt,
    #[default]
    Round,
    Square,
}

/// How a stroke's corners are drawn: `"miter"`, `"round"` or `"bevel"`,
/// as styles write them.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Default,
    serde::Serialize,
    serde::Deserialize,
    schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum LineJoin {
    Miter,
    #[default]
    Round,
    Bevel,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Stroke {
    pub paint: Paint,
    /// Width in output pixels/points. Zero or less draws no line in any
    /// backend (see [`Stroke::is_drawn`]).
    pub width: f32,
    pub cap: LineCap,
    pub join: LineJoin,
    pub dash: Option<Vec<f32>>,
}

impl Stroke {
    pub fn new(color: Color, width: f32) -> Self {
        Stroke {
            paint: color.into(),
            width,
            cap: LineCap::default(),
            join: LineJoin::default(),
            dash: None,
        }
    }

    /// Whether the stroke draws a line: its width is positive and finite.
    ///
    /// A width of zero draws nothing, as in SVG and Illustrator, rather
    /// than Skia's one-device-pixel hairline. A hairline has no size on
    /// paper, differs between the canvas and an export at another scale,
    /// and SVG cannot express it.
    pub fn is_drawn(&self) -> bool {
        self.width.is_finite() && self.width > 0.0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize)]
pub enum FillRule {
    #[default]
    NonZero,
    EvenOdd,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize)]
pub struct Path {
    pub commands: Vec<PathCmd>,
    pub fill_rule: FillRule,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub enum PathCmd {
    MoveTo([f32; 2]),
    LineTo([f32; 2]),
    QuadTo([f32; 2], [f32; 2]),
    CubicTo([f32; 2], [f32; 2], [f32; 2]),
    Close,
}

impl Path {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn move_to(&mut self, p: [f32; 2]) -> &mut Self {
        self.commands.push(PathCmd::MoveTo(p));
        self
    }

    pub fn line_to(&mut self, p: [f32; 2]) -> &mut Self {
        self.commands.push(PathCmd::LineTo(p));
        self
    }

    pub fn quad_to(&mut self, c: [f32; 2], p: [f32; 2]) -> &mut Self {
        self.commands.push(PathCmd::QuadTo(c, p));
        self
    }

    pub fn cubic_to(&mut self, c1: [f32; 2], c2: [f32; 2], p: [f32; 2]) -> &mut Self {
        self.commands.push(PathCmd::CubicTo(c1, c2, p));
        self
    }

    pub fn close(&mut self) -> &mut Self {
        self.commands.push(PathCmd::Close);
        self
    }

    pub fn is_empty(&self) -> bool {
        self.commands.is_empty()
    }

    /// Append a closed ring. Rings with fewer than three points are ignored.
    pub fn add_ring(&mut self, points: &[[f32; 2]]) -> &mut Self {
        if points.len() < 3 {
            return self;
        }
        self.move_to(points[0]);
        for p in &points[1..] {
            self.line_to(*p);
        }
        self.close()
    }

    /// Append an open polyline. Fewer than two points are ignored.
    pub fn add_polyline(&mut self, points: &[[f32; 2]]) -> &mut Self {
        if points.len() < 2 {
            return self;
        }
        self.move_to(points[0]);
        for p in &points[1..] {
            self.line_to(*p);
        }
        self
    }

    pub fn polygon(points: &[[f32; 2]]) -> Self {
        let mut p = Path::new();
        p.add_ring(points);
        p
    }

    pub fn polyline(points: &[[f32; 2]]) -> Self {
        let mut p = Path::new();
        p.add_polyline(points);
        p
    }

    /// Circle from four cubic Béziers.
    pub fn circle(cx: f32, cy: f32, r: f32) -> Self {
        const K: f32 = 0.552_284_8;
        let k = K * r;
        let mut p = Path::new();
        p.move_to([cx + r, cy]);
        p.cubic_to([cx + r, cy + k], [cx + k, cy + r], [cx, cy + r]);
        p.cubic_to([cx - k, cy + r], [cx - r, cy + k], [cx - r, cy]);
        p.cubic_to([cx - r, cy - k], [cx - k, cy - r], [cx, cy - r]);
        p.cubic_to([cx + k, cy - r], [cx + r, cy - k], [cx + r, cy]);
        p.close();
        p
    }

    /// Bounding box of all control points as `[min_x, min_y, max_x, max_y]`.
    pub fn bounds(&self) -> Option<[f32; 4]> {
        let mut b: Option<[f32; 4]> = None;
        let mut add = |p: &[f32; 2]| {
            b = Some(match b {
                None => [p[0], p[1], p[0], p[1]],
                Some(c) => [
                    c[0].min(p[0]),
                    c[1].min(p[1]),
                    c[2].max(p[0]),
                    c[3].max(p[1]),
                ],
            });
        };
        for cmd in &self.commands {
            match cmd {
                PathCmd::MoveTo(p) | PathCmd::LineTo(p) => add(p),
                PathCmd::QuadTo(c, p) => {
                    add(c);
                    add(p);
                }
                PathCmd::CubicTo(c1, c2, p) => {
                    add(c1);
                    add(c2);
                    add(p);
                }
                PathCmd::Close => {}
            }
        }
        b
    }
}

/// Canvas picking metadata. A rotated straight baseline can itself be
/// represented by a path, so retain how it was placed before turning it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LabelOrigin {
    /// Zero-based rule and symbol layer, from the actual label request.
    pub class: [usize; 2],
    /// Rotation needs a manual anchor to leave this automatic path.
    pub follows_path: bool,
}

/// A run of text. Each drawing field maps 1:1 onto SVG (`<text>`, or `<textPath>`
/// when [`path`](Self::path) is set), so the vector writers can emit real,
/// selectable text that matches the raster backends.
#[derive(Debug, Clone, PartialEq)]
pub struct TextItem {
    /// UTF-8 text. A `\n` starts a new line below the previous one, at the
    /// font's natural line spacing; each line is aligned on its own.
    pub text: String,
    /// Without [`path`](Self::path): the point on the first line's baseline
    /// where the text is anchored (SVG `x`, `y`); [`align`](Self::align) says
    /// which end of the text sits there.
    ///
    /// With a path: `origin[0]` is the distance along the path to the anchor
    /// (SVG `startOffset`, in output units) and `origin[1]` moves the baseline
    /// off the path, perpendicular to it (SVG `dy`): positive values move it
    /// toward the bottom of the glyphs.
    pub origin: [f32; 2],
    /// Font size (the em) in output pixels/points. SVG `font-size`.
    pub size: f32,
    /// Glyph fill. SVG `fill`.
    pub paint: Paint,
    /// Typeface and OpenType settings.
    pub font: FontSpec,
    /// Extra advance after each character (grapheme cluster), in output
    /// units; negative values tighten. SVG `letter-spacing`.
    pub tracking: f32,
    /// Outline drawn under the glyphs to lift them off the map.
    pub halo: Option<Halo>,
    /// Which end of the text sits at the anchor. SVG `text-anchor`.
    pub align: TextAlign,
    /// Baseline path for text on a path (SVG `<textPath>`). Glyphs follow it
    /// from the anchor at `origin[0]`; a glyph whose midpoint falls before the
    /// start or past the end of the path is not drawn, as in SVG. Moves
    /// between subpaths add no length.
    pub path: Option<Path>,
    /// The feature a label labels; `None` for other text. Lets the SVG
    /// writer name a label after its feature and the canvas find it.
    pub feature: Option<FeatureRef>,
    /// Only for a placed feature label. Does not affect rendered output.
    pub label_origin: Option<LabelOrigin>,
}

impl TextItem {
    /// Straight text in the default font, anchored at its start, with no
    /// tracking and no halo.
    pub fn new(text: impl Into<String>, origin: [f32; 2], size: f32, color: Color) -> Self {
        TextItem {
            text: text.into(),
            origin,
            size,
            paint: color.into(),
            ..Default::default()
        }
    }
}

impl Default for TextItem {
    fn default() -> Self {
        TextItem {
            text: String::new(),
            origin: [0.0, 0.0],
            size: 12.0,
            paint: Color::BLACK.into(),
            font: FontSpec::default(),
            tracking: 0.0,
            halo: None,
            align: TextAlign::default(),
            path: None,
            feature: None,
            label_origin: None,
        }
    }
}

/// Typeface selection. Any font installed on the system can be named,
/// variable fonts included; characters the face lacks fall back to a system
/// font that has them.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct FontSpec {
    /// Family name as the system knows it ("Avenir Next", "Skia"). `None`, or
    /// a family that is not installed, uses the system default. SVG
    /// `font-family`.
    pub family: Option<String>,
    /// CSS weight, 1–1000: 400 regular, 700 bold; the nearest installed face
    /// is used. SVG `font-weight`.
    pub weight: u16,
    /// Italic (or oblique) face. SVG `font-style: italic`.
    pub italic: bool,
    /// Variable-font axis positions as (four-letter tag, value), e.g.
    /// `("wght", 650.0)`. Axes the face does not have are ignored. SVG
    /// `font-variation-settings`.
    pub variations: Vec<(String, f32)>,
    /// OpenType features as (four-letter tag, value), e.g. `("smcp", 1)` for
    /// small caps or `("liga", 0)` to turn ligatures off. Tags that are not
    /// four ASCII characters are ignored. SVG `font-feature-settings`.
    pub features: Vec<(String, u32)>,
}

impl Default for FontSpec {
    fn default() -> Self {
        FontSpec {
            family: None,
            weight: 400,
            italic: false,
            variations: Vec::new(),
            features: Vec::new(),
        }
    }
}

/// An outline around the glyphs, drawn first so the fill sits on top. SVG: a
/// twin of the text written just before it, with `fill="none"`, a `stroke`
/// of `2 × width` and `stroke-linejoin="round"`. Not `paint-order="stroke"`
/// on the text itself, which Illustrator ignores.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Halo {
    pub color: Color,
    /// How far the halo reaches beyond the glyph outlines, in output units.
    /// Zero or less draws no halo.
    pub width: f32,
}

/// Which end of the text sits at the anchor (SVG `text-anchor`). The ends are
/// those of the laid-out line, left and right, also for right-to-left text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TextAlign {
    #[default]
    Start,
    Center,
    End,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ImageItem {
    pub width: u32,
    pub height: u32,
    /// RGBA8, row-major, unpremultiplied.
    pub rgba: ImagePixels,
    /// Destination rectangle `[x, y, w, h]`.
    pub dest: [f32; 4],
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn effects_grow_bounds_by_their_reach_and_offset() {
        let shadow = Effect::DropShadow {
            offset: [6.0, -2.0],
            sigma: 2.0,
            color: Color::BLACK,
        };
        // 3σ = 6 on every side of the moved copy, joined with the box.
        assert_eq!(
            shadow.bounds([0.0, 0.0, 10.0, 10.0]),
            [0.0, -8.0, 22.0, 14.0]
        );
        assert_eq!(effects_outset(&[shadow]), [0.0, 8.0, 12.0, 4.0]);
        let blur = Effect::Blur { sigma: 1.0 };
        assert_eq!(effects_outset(&[blur]), [3.0; 4]);
        // In order: the shadow of the blurred box reaches further.
        assert_eq!(effects_outset(&[blur, shadow]), [3.0, 11.0, 15.0, 7.0]);
        assert_eq!(effects_outset(&[]), [0.0; 4]);
        assert!(Group::default().effects.is_empty());
    }

    #[test]
    fn circle_bounds() {
        let c = Path::circle(10.0, 10.0, 5.0);
        let b = c.bounds().unwrap();
        assert!((b[0] - 5.0).abs() < 1e-5 && (b[2] - 15.0).abs() < 1e-5);
        assert_eq!(c.commands.len(), 6);
    }

    #[test]
    fn leaf_count_recurses() {
        let mut inner = Group::named("inner");
        inner.push(Item::Path(PathItem {
            path: Path::polygon(&[[0.0, 0.0], [1.0, 0.0], [0.0, 1.0]]),
            fill: Some(Color::BLACK.into()),
            stroke: None,
            feature: None,
        }));
        let mut root = Group::default();
        root.push(Item::Group(inner));
        root.push(Item::Text(TextItem::new(
            "x",
            [0.0, 0.0],
            12.0,
            Color::BLACK,
        )));
        assert_eq!(root.leaf_count(), 2);
    }

    #[test]
    fn new_text_is_plain_and_anchored_at_its_start() {
        let t = TextItem::new("Mediterranean Sea", [10.0, 20.0], 24.0, Color::WHITE);
        assert_eq!(t.paint.color, Color::WHITE);
        assert_eq!((t.origin, t.size), ([10.0, 20.0], 24.0));
        assert_eq!(t.font, FontSpec::default());
        assert_eq!((t.font.weight, t.font.italic), (400, false));
        assert_eq!(t.tracking, 0.0);
        assert_eq!(t.align, TextAlign::Start);
        assert!(t.halo.is_none() && t.path.is_none());
    }

    fn close(a: [f32; 2], b: [f32; 2]) -> bool {
        (a[0] - b[0]).abs() < 1e-6 && (a[1] - b[1]).abs() < 1e-6
    }

    fn ends(g: &Gradient) -> ([f32; 2], [f32; 2]) {
        match g.kind {
            GradientKind::Linear { start, end } => (start, end),
            GradientKind::Radial { .. } => panic!("not linear: {g:?}"),
        }
    }

    #[test]
    fn linear_angles_run_across_the_box() {
        let stops = || {
            vec![
                GradientStop {
                    offset: 0.0,
                    color: Color::WHITE,
                },
                GradientStop {
                    offset: 1.0,
                    color: Color::BLACK,
                },
            ]
        };
        for (angle, start, end) in [
            (0.0, [0.0, 0.5], [1.0, 0.5]),
            // Bottom to top: y grows downwards.
            (90.0, [0.5, 1.0], [0.5, 0.0]),
            (180.0, [1.0, 0.5], [0.0, 0.5]),
            (-90.0, [0.5, 0.0], [0.5, 1.0]),
            // The corners, whatever the angle.
            (45.0, [0.0, 1.0], [1.0, 0.0]),
            (135.0, [1.0, 1.0], [0.0, 0.0]),
        ] {
            let g = Gradient::linear_at_angle(angle, stops());
            let (s, e) = ends(&g);
            assert!(close(s, start) && close(e, end), "{angle}: {s:?} {e:?}");
            assert_eq!(g.units, GradientUnits::Bounds);
        }
        let r = Gradient::radial_in_bounds(stops());
        assert_eq!(
            r.kind,
            GradientKind::Radial {
                center: [0.5, 0.5],
                radius: 0.5
            }
        );
    }

    /// A bounding-box gradient needs a box with area, as in SVG; one in
    /// points applies anywhere.
    #[test]
    fn gradients_apply_to_boxes_with_area() {
        let stop = GradientStop {
            offset: 0.0,
            color: Color::WHITE,
        };
        let g = Gradient::radial_in_bounds(vec![stop]);
        assert!(g.applies_to(Some([0.0, 0.0, 2.0, 1.0])));
        assert!(
            !g.applies_to(Some([0.0, 5.0, 10.0, 5.0])),
            "a horizontal line"
        );
        assert!(!g.applies_to(Some([0.0, 0.0, f32::INFINITY, 1.0])));
        assert!(!g.applies_to(None));
        let points = Gradient {
            units: GradientUnits::Points,
            ..g.clone()
        };
        assert!(points.applies_to(Some([0.0, 5.0, 10.0, 5.0])) && points.applies_to(None));
        let empty = Gradient {
            stops: Vec::new(),
            ..g.clone()
        };
        assert!(!empty.applies_to(Some([0.0, 0.0, 1.0, 1.0])));

        let paint = Paint {
            gradient: Some(Box::new(g.clone())),
            ..Paint::from(Color::BLACK)
        };
        assert_eq!(paint.gradient_for(Some([0.0, 0.0, 1.0, 1.0])), Some(&g));
        assert_eq!(paint.gradient_for(Some([0.0, 0.0, 0.0, 1.0])), None);
        assert_eq!(Paint::from(Color::BLACK).gradient_for(None), None);
    }

    #[test]
    fn paints_hash_with_their_gradient() {
        use std::hash::{BuildHasher, BuildHasherDefault, DefaultHasher};
        let hash = |p: &Paint| BuildHasherDefault::<DefaultHasher>::default().hash_one(p);
        let stop = |offset: f32| GradientStop {
            offset,
            color: Color::WHITE,
        };
        let a = Paint {
            gradient: Some(Box::new(Gradient::radial_in_bounds(vec![stop(0.0)]))),
            ..Paint::from(Color::BLACK)
        };
        let negative_zero = Paint {
            gradient: Some(Box::new(Gradient::radial_in_bounds(vec![stop(-0.0)]))),
            ..Paint::from(Color::BLACK)
        };
        let other = Paint {
            gradient: Some(Box::new(Gradient::radial_in_bounds(vec![stop(0.5)]))),
            ..Paint::from(Color::BLACK)
        };
        assert_eq!(a, negative_zero);
        assert_eq!(hash(&a), hash(&negative_zero), "equal paints hash alike");
        assert_ne!(hash(&a), hash(&other));
        assert_ne!(hash(&a), hash(&Paint::from(Color::BLACK)));
    }

    #[test]
    fn blend_mode_names_are_the_serde_names() {
        for b in BlendMode::ALL {
            assert_eq!(
                serde_json::to_value(b).unwrap(),
                serde_json::Value::from(b.name())
            );
            assert_eq!(b.name().parse::<BlendMode>(), Ok(b));
            assert_eq!(b.to_string(), b.name());
        }
        assert_eq!(" Soft-Light ".parse(), Ok(BlendMode::SoftLight));
        assert_eq!("MULTIPLY".parse(), Ok(BlendMode::Multiply));
        let err = "dissolve".parse::<BlendMode>().unwrap_err();
        assert_eq!(
            err,
            "unknown blend mode “dissolve” (expected one of normal, multiply, screen, overlay, \
             darken, lighten, soft_light, hard_light)"
        );
    }

    /// A tag (#868) costs an untagged paint, which is every paint of a map,
    /// one pointer and a flag.
    #[test]
    fn a_paint_stays_small() {
        assert_eq!(std::mem::size_of::<Option<Box<ColorValue>>>(), 8);
        let bytes = std::mem::size_of::<Paint>();
        assert!(bytes <= 80, "a display-list paint occupies {bytes} bytes");
    }
}
