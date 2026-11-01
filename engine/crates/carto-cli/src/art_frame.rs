//! `carto art add frame` and the frame options of `art get` and `art set`
//! (#844, #850): map frames on a package's pages, through
//! `Session::add_frame`, `frame_get` and `set_frame`. A frame's position
//! and size are page lengths, as for every artwork; its centre is two
//! numbers in the frame CRS's units (`652049.037,5207105.327`), its scale
//! the N of 1 : N, and a fit extent four (`x0,y0,x1,y1`). A frame's CRS is
//! the project's until `art set --crs` gives it one of its own. Each of
//! `--at`, `--size`, `--center` and `--scale` may be omitted (#847): the
//! frame then fills the page's margin box and shows the map view's centre
//! at a round scale that fits the view's extent, read once
//! (`Session::add_frame`). `--rotation <deg>` turns the map in the box
//! (#895), degrees clockwise, kept as given (390 draws as 30); `art list`
//! and `art get` print a turned frame's angle, and `art rotate` turns its
//! box on the page.

use anyhow::{Context, Result};
use carto_core::art::FrameView;
use carto_core::color::PaintRef;
use carto_session::{ArtRecord, FramePatch, FrameRecord, FrameScalePolicy, FrameSpec, Session};
use clap::Args;

use crate::page::{mm, parse_length, parse_length_pair};

/// `carto art add frame`'s options.
#[derive(Args, Debug)]
pub(crate) struct AddFrame {
    /// A 1-based page number or a page id.
    #[arg(long)]
    pub page: String,
    /// The top-left corner, `x,y`; the page's margin box's when omitted.
    #[arg(long, value_parser = parse_length_pair, allow_hyphen_values = true)]
    pub at: Option<[f64; 2]>,
    /// The box, `w,h`; the page's margin box when omitted.
    #[arg(long, value_parser = parse_length_pair)]
    pub size: Option<[f64; 2]>,
    /// The map point at the box's centre, `x,y` in the project CRS's units;
    /// the map view's centre when omitted.
    #[arg(long, value_parser = parse_point, allow_hyphen_values = true)]
    pub center: Option<[f64; 2]>,
    /// The scale's N of 1 : N (`25000`); when omitted, the smallest round
    /// scale at which the map view's extent fits the box.
    #[arg(long)]
    pub scale: Option<f64>,
    /// Degrees clockwise the map turns in the box (#895); 0 when omitted.
    #[arg(long, allow_hyphen_values = true)]
    pub rotation: Option<f64>,
    /// Draw the whole map scene instead of clipping it to the box.
    #[arg(long)]
    pub no_clip: bool,
    /// "Map <n>" when omitted.
    #[arg(long)]
    pub name: Option<String>,
    /// Under the map: `#rrggbb[aa]`, `cmyk:c,m,y,k[@profile]`,
    /// `spot:<ink>@<alternate>[:<tint>]` or `swatch:<id>`.
    #[arg(long, value_parser = crate::color::parse_paint_ref)]
    pub fill: Option<PaintRef>,
    /// The neatline, over the map.
    #[arg(long, value_parser = crate::color::parse_paint_ref)]
    pub stroke: Option<PaintRef>,
    /// 1 pt when --stroke is given without it.
    #[arg(long, value_parser = parse_length, requires = "stroke")]
    pub stroke_width: Option<f64>,
    /// Print the new node's `ArtRecord` JSON instead.
    #[arg(long)]
    pub json: bool,
}

/// `carto art set`'s map-frame options: one more undo step, after the
/// other edits.
#[derive(Args, Debug, Default)]
pub(crate) struct SetFrame {
    /// A map frame's centre, `x,y` in the frame CRS's units.
    #[arg(long, value_parser = parse_point, allow_hyphen_values = true)]
    pub center: Option<[f64; 2]>,
    /// A map frame's fixed scale, the N of 1 : N; ends a fit.
    #[arg(long, conflicts_with = "fit_extent")]
    pub scale: Option<f64>,
    /// Degrees clockwise a map frame's map turns in its box (#895), kept
    /// as given; 0 turns it back.
    #[arg(long, allow_hyphen_values = true)]
    pub rotation: Option<f64>,
    /// Whether a map frame clips its map to its box: `true` or `false`.
    #[arg(long)]
    pub clip: Option<bool>,
    /// A map frame's own CRS (`EPSG:3035`, a PROJ string or WKT). Without
    /// --center or --fit-extent the frame keeps the same place in view.
    #[arg(long, conflicts_with = "project_crs")]
    pub crs: Option<String>,
    /// Draw a map frame in the project CRS again.
    #[arg(long)]
    pub project_crs: bool,
    /// Fit `x0,y0,x1,y1` (frame-CRS units) in a map frame's box: its
    /// aspect wins, so the extent widens and is never cropped. --scale
    /// returns to a fixed scale.
    #[arg(long, value_parser = parse_extent, allow_hyphen_values = true, conflicts_with = "center")]
    pub fit_extent: Option<[f64; 4]>,
}

/// `x0,y0,x1,y1`, four finite numbers.
fn parse_extent(text: &str) -> Result<[f64; 4], String> {
    let bad = || format!("{text:?} is not four numbers x0,y0,x1,y1 separated by commas");
    let numbers: Vec<f64> = text
        .split(',')
        .map(|s| s.trim().parse::<f64>().ok().filter(|v| v.is_finite()))
        .collect::<Option<_>>()
        .ok_or_else(bad)?;
    numbers.try_into().map_err(|_| bad())
}

/// `x,y`, two finite numbers.
fn parse_point(text: &str) -> Result<[f64; 2], String> {
    let number = |s: &str| match s.trim().parse::<f64>() {
        Ok(v) if v.is_finite() => Ok(v),
        _ => Err(format!("{text:?} is not two numbers separated by a comma")),
    };
    match text.split(',').collect::<Vec<_>>().as_slice() {
        [x, y] => Ok([number(x)?, number(y)?]),
        _ => Err(format!("{text:?} is not two numbers separated by a comma")),
    }
}

/// A number without trailing zeros, to `places` decimals.
fn num(v: f64, places: usize) -> String {
    let text = format!("{v:.places$}");
    let text = if text.contains('.') {
        text.trim_end_matches('0').trim_end_matches('.')
    } else {
        &text
    };
    if text == "-0" {
        "0".into()
    } else {
        text.into()
    }
}

/// `art list`'s geometry for a frame: `size <w>×<h> mm` then `centre
/// <x>,<y> scale 1:<n>` for a fixed scale or `fit <x0>,<y0>–<x1>,<y1>` for
/// a fit (#850), then `turned <deg>°` when its view is turned (#895), `crs
/// <crs>` when it has its own and `unclipped`.
pub(crate) fn geometry(w: f64, h: f64, view: &FrameView, clip: bool) -> String {
    let mut g = format!("size {}×{} mm ", mm(w), mm(h));
    match view.fit_extent {
        Some(e) => {
            let [x0, y0, x1, y1] = e.map(|v| num(v, 3));
            g.push_str(&format!("fit {x0},{y0}–{x1},{y1}"));
        }
        None => {
            let [x, y] = view.center;
            g.push_str(&format!(
                "centre {},{} scale 1:{}",
                num(x, 3),
                num(y, 3),
                num(view.scale_denominator, 3)
            ));
        }
    }
    if view.rotation_deg != 0.0 {
        g.push_str(&format!(" turned {}°", num(view.rotation_deg, 3)));
    }
    if let Some(crs) = &view.crs {
        g.push_str(&format!(" crs {}", crs.to_auth_string()));
    }
    if !clip {
        g.push_str(" unclipped");
    }
    g
}

/// `art get`'s second line for a frame:
/// `map <crs> extent <x0>,<y0>–<x1>,<y1>`.
pub(crate) fn map_line(frame: &FrameRecord) -> String {
    let [x0, y0, x1, y1] = frame.extent.map(|v| num(v, 3));
    format!("map {} extent {x0},{y0}–{x1},{y1}", frame.crs)
}

/// `art get`'s third line for a frame (#850): its scale policy and the
/// scale it resolves to, `scale fixed 1:<n>` or `scale fit 1:<n> centre
/// <x>,<y>`, then ` turned <deg>°` when its view is turned (#895).
pub(crate) fn scale_line(frame: &FrameRecord) -> String {
    let scale = num(frame.scale_denominator, 3);
    let mut line = match frame.scale_policy {
        FrameScalePolicy::Fixed => format!("scale fixed 1:{scale}"),
        FrameScalePolicy::FitExtent => {
            let [x, y] = frame.center.map(|v| num(v, 3));
            format!("scale fit 1:{scale} centre {x},{y}")
        }
    };
    if frame.rotation_deg != 0.0 {
        line.push_str(&format!(" turned {}°", num(frame.rotation_deg, 3)));
    }
    line
}

/// Add the frame `add` describes on page `page` (an id).
pub(crate) fn add(s: &mut Session, page: &str, add: AddFrame) -> Result<ArtRecord> {
    s.add_frame(
        page,
        FrameSpec {
            name: add.name,
            at_pt: add.at,
            size_pt: add.size,
            center: add.center,
            scale_denominator: add.scale,
            rotation_deg: add.rotation,
            clip: Some(!add.no_clip),
            fill: add.fill,
            stroke: add.stroke,
            stroke_width_pt: add.stroke_width,
            index: None,
        },
    )
    .context("adding the map frame")
}

/// Apply `set`'s frame options to `art_id`; `true` when that changed it.
/// No options, no call: a node of another kind is refused only when a
/// frame option is given.
pub(crate) fn set(s: &mut Session, art_id: &str, set: SetFrame) -> Result<bool> {
    let crs = match (set.crs, set.project_crs) {
        (Some(crs), _) => Some(Some(crs)),
        (None, true) => Some(None),
        (None, false) => None,
    };
    let patch = FramePatch {
        center: set.center,
        scale_denominator: set.scale,
        rotation_deg: set.rotation,
        clip: set.clip,
        crs,
        fit_extent: set.fit_extent.map(Some),
    };
    if patch == FramePatch::default() {
        return Ok(false);
    }
    s.set_frame(art_id, patch)
        .context("changing the map frame's view")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn points_read_two_finite_numbers() {
        assert_eq!(
            parse_point("652049.037,5207105.327"),
            Ok([652_049.037, 5_207_105.327])
        );
        assert_eq!(parse_point(" -11.5 , 47 "), Ok([-11.5, 47.0]));
        for bad in ["1", "1,2,3", "a,b", "NaN,1", "1,inf", ""] {
            assert!(parse_point(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn extents_read_four_finite_numbers() {
        assert_eq!(parse_extent("-1, 2,3.5,4"), Ok([-1.0, 2.0, 3.5, 4.0]));
        for bad in ["1,2,3", "1,2,3,4,5", "a,b,c,d", "1,2,NaN,4", ""] {
            assert!(parse_extent(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn geometry_names_the_view() {
        let view = FrameView::fixed([652_049.037, 5_207_105.327], 25_000.0);
        assert_eq!(
            geometry(288.0, 216.0, &view, true),
            "size 101.6×76.2 mm centre 652049.037,5207105.327 scale 1:25000"
        );
        let fitted = FrameView {
            crs: Some(carto_core::Crs::Epsg { code: 3035 }),
            fit_extent: Some([1.0, 2.0, 3.0, 4.5]),
            ..view.clone()
        };
        assert_eq!(
            geometry(288.0, 216.0, &fitted, false),
            "size 101.6×76.2 mm fit 1,2–3,4.5 crs EPSG:3035 unclipped"
        );
        assert!(geometry(10.0, 10.0, &view, false).ends_with(" unclipped"));
        let turned = FrameView {
            rotation_deg: 390.0,
            ..view.clone()
        };
        assert_eq!(
            geometry(288.0, 216.0, &turned, true),
            "size 101.6×76.2 mm centre 652049.037,5207105.327 scale 1:25000 turned 390°"
        );
        assert_eq!(num(-0.0001, 3), "0");
        assert_eq!(num(1200.0, 3), "1200");
    }
}
