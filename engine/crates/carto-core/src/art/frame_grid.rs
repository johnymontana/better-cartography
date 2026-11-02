//! Frame grids (#872): graticules and projected grids drawn over a map
//! frame's map, under its neatline.
//!
//! A map frame's view keeps its grids in
//! [`FrameView::grids`](super::FrameView::grids), bottom first; a frame without any is written
//! exactly as before (#844, #850, #859). Each [`FrameGrid`] is
//!
//! - a [`GridKind::Graticule`]: meridians and parallels of WGS 84 every
//!   `interval` degrees, or
//! - a [`GridKind::Projected`] grid: lines of constant easting and northing
//!   every `interval` units of its `crs`, the frame CRS when absent (which
//!   must then be projected; in a geographic frame such a grid draws
//!   nothing and warns);
//!
//! at a fixed `interval` or [`GridInterval::Auto`], resolved when drawn
//! from what the frame shows (`carto_render::page::grid`), and drawn with
//! `style`: stroke slots only ([`Appearance`] as every artwork node has
//! it), so a dash, a CMYK or spot paint and an opacity reach the display
//! list as a node's strokes do ([`style_items`]).
//!
//! This module holds the model and its structure checks ([`validate`]).
//! What depends on PROJ (that a grid CRS is a projected CRS, how many lines
//! an interval makes in the frame) is checked by `carto_session`, and the
//! geometry (densified curves, antimeridian and pole handling, the
//! untransformable report) is `carto_render::page::grid`'s.

use serde::{Deserialize, Serialize};

use super::appearance::layer_items;
use super::{Appearance, ArtError, ArtField, SlotKind, Stroke};
use crate::display_list::{Item, Path, PathItem};
use crate::geo::Crs;
use crate::style::Color;

/// The most grids one frame holds.
pub const MAX_FRAME_GRIDS: usize = 8;
/// The most lines one grid draws in its frame: a fixed interval that makes
/// more is refused when set, and skipped with a warning when a later frame
/// edit makes it reach that many.
pub const MAX_GRID_LINES: usize = 1000;
/// The largest graticule interval, in degrees.
pub const MAX_GRATICULE_INTERVAL: f64 = 180.0;
/// The largest projected-grid interval, in grid-CRS units.
pub const MAX_PROJECTED_INTERVAL: f64 = 1e12;
/// A new grid's stroke width, in points.
pub const DEFAULT_GRID_STROKE_PT: f64 = 0.25;
/// A new grid's stroke colour: a mid grey.
pub const DEFAULT_GRID_COLOR: Color = Color::rgb(0x80, 0x80, 0x80);

/// What a grid's lines are.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum GridKind {
    /// Meridians and parallels of WGS 84, every `interval` degrees. (A
    /// struct variant, so a stray field such as `crs` is refused.)
    Graticule {},
    /// Lines of constant x and y of `crs` (the frame CRS when absent), every
    /// `interval` units of it. `crs` must be a projected CRS.
    Projected {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        crs: Option<Crs>,
    },
}

impl GridKind {
    /// `"graticule"` or `"projected"`.
    pub fn name(&self) -> &'static str {
        match self {
            GridKind::Graticule {} => "graticule",
            GridKind::Projected { .. } => "projected",
        }
    }
}

/// How far apart a grid's lines are: chosen from what the frame shows
/// (`"auto"`, 3 to 12 lines an axis where the frame's aspect allows), or a
/// fixed value (`{"value": 30}`): degrees for a graticule, grid-CRS units
/// for a projected grid.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum GridInterval {
    #[default]
    Auto,
    Value(f64),
}

/// Requested labelled edges, in the frame's local coordinates.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum GridSide {
    Top,
    Right,
    Bottom,
    Left,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum GridLabelFormat {
    Metres,
    DecimalDegrees,
    Dms,
}

/// Tick and text offsets are physical page points. Precision counts fractional
/// metres, degrees or seconds, according to the selected format.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GridLabels {
    pub sides: std::collections::BTreeSet<GridSide>,
    pub format: GridLabelFormat,
    pub precision: u8,
    pub inside: bool,
    pub offset_pt: f64,
    pub font: super::FontSpec,
    pub color: Color,
}

/// One grid of a map frame (see the module documentation).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FrameGrid {
    pub kind: GridKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub labels: Option<GridLabels>,
    /// `"auto"` when absent.
    #[serde(default)]
    pub interval: GridInterval,
    /// Stroke slots only; [`default_style`] when absent.
    #[serde(default = "default_style")]
    pub style: Appearance,
}

impl FrameGrid {
    /// A graticule at `interval` in [`default_style`].
    pub fn graticule(interval: GridInterval) -> FrameGrid {
        FrameGrid {
            kind: GridKind::Graticule {},
            interval,
            labels: None,
            style: default_style(),
        }
    }

    /// A projected grid in `crs` (the frame CRS when `None`) at `interval`
    /// in [`default_style`].
    pub fn projected(crs: Option<Crs>, interval: GridInterval) -> FrameGrid {
        FrameGrid {
            kind: GridKind::Projected { crs },
            interval,
            labels: None,
            style: default_style(),
        }
    }
}

/// A new grid's style: one solid [`DEFAULT_GRID_COLOR`] stroke
/// [`DEFAULT_GRID_STROKE_PT`] wide.
pub fn default_style() -> Appearance {
    Appearance::none().with_stroke(Some(Stroke::solid(
        DEFAULT_GRID_COLOR,
        DEFAULT_GRID_STROKE_PT,
    )))
}

/// The part of a grid a refused value is in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GridField {
    /// The list as a whole: too many grids.
    Grids,
    Kind,
    Interval,
    Style,
    Labels,
}

/// A refused grid: which one (by index), the field and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GridError {
    pub index: usize,
    pub field: GridField,
    pub message: String,
}

impl GridError {
    pub fn new(index: usize, field: GridField, message: impl Into<String>) -> GridError {
        GridError {
            index,
            field,
            message: message.into(),
        }
    }

    /// Where the value is in a `grids` argument: `/grids` for the list,
    /// otherwise `/grids/<i>/kind`, `/grids/<i>/interval` or
    /// `/grids/<i>/style`.
    pub fn path(&self) -> String {
        match self.field {
            GridField::Grids => "/grids".into(),
            GridField::Kind => format!("/grids/{}/kind", self.index),
            GridField::Interval => format!("/grids/{}/interval", self.index),
            GridField::Style => format!("/grids/{}/style", self.index),
            GridField::Labels => format!("/grids/{}/labels", self.index),
        }
    }

    /// The refusal as a frame's [`ArtError`], at [`ArtField::Grids`],
    /// naming the grid (1-based, as the warnings do).
    pub fn into_art_error(self) -> ArtError {
        let message = match self.field {
            GridField::Grids => self.message,
            _ => format!("grid {}: {}", self.index + 1, self.message),
        };
        ArtError::new(ArtField::Grids, message)
    }
}

/// At most [`MAX_FRAME_GRIDS`] grids, each with a fixed interval finite and
/// more than 0 (at most [`MAX_GRATICULE_INTERVAL`] degrees for a
/// graticule, [`MAX_PROJECTED_INTERVAL`] for a projected grid), a grid CRS
/// definition not empty, and a style of one or more valid stroke slots,
/// centred (a grid line has no inside or outside). Structure only: see the
/// module documentation for what `carto_session` checks.
pub fn validate(grids: &[FrameGrid]) -> Result<(), GridError> {
    if grids.len() > MAX_FRAME_GRIDS {
        return Err(GridError::new(
            0,
            GridField::Grids,
            format!(
                "a map frame holds at most {MAX_FRAME_GRIDS} grids, not {}",
                grids.len()
            ),
        ));
    }
    for (i, grid) in grids.iter().enumerate() {
        if let Some(labels) = &grid.labels {
            let projected = matches!(grid.kind, GridKind::Projected { .. });
            if labels.sides.is_empty()
                || labels.precision > 6
                || !labels.offset_pt.is_finite()
                || !(0.0..=144.0).contains(&labels.offset_pt)
                || projected != (labels.format == GridLabelFormat::Metres)
            {
                return Err(GridError::new(
                    i,
                    GridField::Labels,
                    "choose an edge, 0–6 decimal places, a 0–144 pt offset, and a format appropriate for this grid",
                ));
            }
            super::text::validate("0", &labels.font, 0.0, [0.0, 0.0])
                .map_err(|err| GridError::new(i, GridField::Labels, err.to_string()))?;
        }
        if let GridKind::Projected {
            crs: Some(Crs::Proj { definition }),
        } = &grid.kind
            && definition.trim().is_empty()
        {
            return Err(GridError::new(
                i,
                GridField::Kind,
                "a projected grid's CRS must not be empty",
            ));
        }
        if let GridInterval::Value(v) = grid.interval {
            let (max, unit) = match grid.kind {
                GridKind::Graticule {} => (MAX_GRATICULE_INTERVAL, "°"),
                GridKind::Projected { .. } => (MAX_PROJECTED_INTERVAL, " grid-CRS units"),
            };
            if !(v.is_finite() && v > 0.0 && v <= max) {
                return Err(GridError::new(
                    i,
                    GridField::Interval,
                    format!(
                        "a {} interval must be more than 0 and at most {max}{unit}, not {v}",
                        grid.kind.name()
                    ),
                ));
            }
        }
        validate_style(&grid.style).map_err(|m| GridError::new(i, GridField::Style, m))?;
    }
    Ok(())
}

fn validate_style(style: &Appearance) -> Result<(), String> {
    if style.slots().is_empty() {
        return Err("a grid's style needs a stroke".into());
    }
    style.validate().map_err(|e| match e.slot {
        Some(j) => format!("slot {j}: {}", e.message),
        None => e.message,
    })?;
    for (j, slot) in style.slots().iter().enumerate() {
        match &slot.kind {
            SlotKind::Fill => {
                return Err(format!(
                    "slot {j}: a grid draws lines only, so its style takes strokes, not a fill"
                ));
            }
            SlotKind::Stroke { .. } if slot.kind.uses_stroke_detail() => {
                return Err(format!(
                    "slot {j}: a grid line is centred on the line; it has no inside or outside"
                ));
            }
            SlotKind::Stroke { .. } => {}
        }
    }
    Ok(())
}

/// The display-list items that draw `path` (a grid's lines, one subpath a
/// line part) in `style`'s stroke slots, bottom first, as a node's strokes
/// are drawn: a dash, a tagged CMYK or spot paint, an opacity and a blend
/// mode reach the list as they do for any artwork.
pub fn style_items(style: &Appearance, path: &Path) -> Vec<Item> {
    if path.is_empty() {
        return Vec::new();
    }
    layer_items(style, |_, stroke| {
        vec![Item::Path(PathItem {
            path: path.clone(),
            fill: None,
            stroke,
            feature: None,
        })]
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::art::{AppearanceSlot, FrameView, Paint, SlotId};
    use crate::color::ColorValue;

    #[test]
    fn a_grid_round_trips_as_documented_json_with_defaults() {
        let g: FrameGrid = serde_json::from_value(serde_json::json!({
            "kind": {"type": "graticule"}, "interval": {"value": 30}}))
        .unwrap();
        assert_eq!(g.kind, GridKind::Graticule {});
        assert_eq!(g.interval, GridInterval::Value(30.0));
        assert_eq!(g.style, default_style());
        let auto: FrameGrid =
            serde_json::from_value(serde_json::json!({"kind": {"type": "projected"}})).unwrap();
        assert_eq!(auto, FrameGrid::projected(None, GridInterval::Auto));
        let utm = FrameGrid::projected(Some(Crs::Epsg { code: 32632 }), GridInterval::Value(1e3));
        let json = serde_json::to_value(&utm).unwrap();
        assert_eq!(
            json,
            serde_json::json!({
                "kind": {"type": "projected", "crs": {"kind": "epsg", "code": 32632}},
                "interval": {"value": 1000.0},
                "style": {"fill": null, "stroke": {"paint": {"type": "solid", "color": "#808080"},
                          "width_pt": 0.25}}})
        );
        assert_eq!(serde_json::from_value::<FrameGrid>(json).unwrap(), utm);
        assert_eq!(
            serde_json::to_value(GridInterval::Auto).unwrap(),
            serde_json::json!("auto")
        );
        for bad in [
            serde_json::json!({"kind": {"type": "graticule"}, "every": 3}),
            serde_json::json!({"kind": {"type": "graticule", "crs": null}, "interval": "auto"}),
            serde_json::json!({"kind": {"type": "mgrs"}}),
            serde_json::json!({"kind": {"type": "graticule"}, "interval": "often"}),
        ] {
            assert!(
                serde_json::from_value::<FrameGrid>(bad.clone()).is_err(),
                "{bad}"
            );
        }
    }

    /// No grids, no field: a frame's JSON is byte-identical to #859's.
    #[test]
    fn a_frame_view_writes_its_grids_only_when_it_has_some() {
        let plain = FrameView::fixed([1.0, 2.0], 5000.0);
        assert_eq!(
            serde_json::to_string(&plain).unwrap(),
            r#"{"center":[1.0,2.0],"scale_denominator":5000.0,"rotation_deg":0.0}"#
        );
        let mut view = plain.clone();
        view.grids = vec![
            FrameGrid::graticule(GridInterval::Value(30.0)),
            FrameGrid::projected(None, GridInterval::Auto),
        ];
        let text = serde_json::to_string(&view).unwrap();
        assert!(
            text.contains(r#""grids":[{"kind":{"type":"graticule"}"#),
            "{text}"
        );
        assert_eq!(serde_json::from_str::<FrameView>(&text).unwrap(), view);
    }

    #[test]
    fn bad_grids_are_refused_at_their_field() {
        let refused = |grids: Vec<FrameGrid>| validate(&grids).unwrap_err();
        let value = |v| FrameGrid::graticule(GridInterval::Value(v));
        for (v, words) in [
            (0.0, "more than 0"),
            (-5.0, "more than 0"),
            (f64::NAN, "more than 0"),
            (f64::INFINITY, "more than 0"),
            (181.0, "at most 180"),
        ] {
            let e = refused(vec![value(30.0), value(v)]);
            assert_eq!((e.index, e.field), (1, GridField::Interval), "{e:?}");
            assert_eq!(e.path(), "/grids/1/interval");
            assert!(e.message.contains(words), "{e:?}");
        }
        let projected = FrameGrid::projected(None, GridInterval::Value(5e5));
        validate(&[projected, value(180.0)]).unwrap();
        let empty_crs = FrameGrid::projected(
            Some(Crs::Proj {
                definition: " ".into(),
            }),
            GridInterval::Auto,
        );
        assert_eq!(refused(vec![empty_crs]).path(), "/grids/0/kind");
        let e = refused(vec![value(1.0); MAX_FRAME_GRIDS + 1]);
        assert_eq!(e.path(), "/grids");
        // Styles: strokes only, centred, valid, at least one.
        let styled = |style: Appearance| FrameGrid {
            style,
            ..value(10.0)
        };
        for (style, words) in [
            (Appearance::none(), "needs a stroke"),
            (Appearance::fill(Paint::solid(Color::BLACK)), "not a fill"),
            (
                Appearance::none().with_stroke(Some(Stroke::solid(Color::BLACK, -1.0))),
                "width",
            ),
        ] {
            let e = refused(vec![styled(style)]);
            assert_eq!(e.path(), "/grids/0/style", "{e:?}");
            assert!(e.message.contains(words), "{e:?}");
        }
        let art = refused(vec![value(0.0)]).into_art_error();
        assert_eq!(art.field, ArtField::Grids);
        assert!(art.message.starts_with("grid 1: "), "{art:?}");
    }

    /// A dashed CMYK stroke reaches the display list tagged and dashed, as
    /// a node's stroke does; nothing for an empty path.
    #[test]
    fn style_items_draw_the_strokes_tagged_and_dashed() {
        let mut slot = AppearanceSlot::new(
            SlotId::new(),
            SlotKind::Stroke {
                width_pt: 0.5,
                cap: Default::default(),
                join: Default::default(),
                dash: Some(vec![2.0, 1.0]),
                align: super::super::StrokeAlign::Center,
                width_profile: Vec::new(),
                markers: Default::default(),
            },
            Paint::from_value(ColorValue::cmyk(0.0, 0.0, 0.0, 60.0)),
        );
        slot.opacity = 0.5;
        let style = Appearance::from_slots(vec![slot]);
        let mut path = Path::new();
        path.move_to([0.0, 0.0]).line_to([10.0, 0.0]);
        let items = style_items(&style, &path);
        let [Item::Group(group)] = items.as_slice() else {
            panic!("{items:?}")
        };
        assert_eq!(group.opacity, 0.5);
        let [Item::Path(p)] = group.items.as_slice() else {
            panic!("{group:?}")
        };
        let stroke = p.stroke.as_ref().unwrap();
        assert_eq!(stroke.dash.as_deref(), Some([2.0f32, 1.0].as_slice()));
        assert!(stroke.paint.tagged.is_some(), "tagged CMYK");
        assert!(p.fill.is_none());
        assert!(style_items(&style, &Path::new()).is_empty());
    }
}
