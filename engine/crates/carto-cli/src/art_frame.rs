//! `carto art add frame` and the frame options of `art get` and `art set`
//! (#844): map frames on a package's pages, through `Session::add_frame`,
//! `frame_get` and `set_frame`. A frame's position and size are page
//! lengths, as for every artwork; its centre is two numbers in the
//! project CRS's units (`652049.037,5207105.327`) and its scale the N of
//! 1 : N. A frame's map is turned by #895, so there is no rotation option.

use anyhow::{Context, Result};
use carto_core::Color;
use carto_core::art::FrameView;
use carto_session::{ArtRecord, FramePatch, FrameRecord, FrameSpec, Session};
use clap::Args;

use crate::page::{mm, parse_length, parse_length_pair};

/// `carto art add frame`'s options.
#[derive(Args, Debug)]
pub(crate) struct AddFrame {
    /// A 1-based page number or a page id.
    #[arg(long)]
    pub page: String,
    /// The top-left corner, `x,y`.
    #[arg(long, value_parser = parse_length_pair, allow_hyphen_values = true)]
    pub at: [f64; 2],
    /// The box, `w,h`.
    #[arg(long, value_parser = parse_length_pair)]
    pub size: [f64; 2],
    /// The map point at the box's centre, `x,y` in the project CRS's units.
    #[arg(long, value_parser = parse_point, allow_hyphen_values = true)]
    pub center: [f64; 2],
    /// The scale's N of 1 : N (`25000`).
    #[arg(long)]
    pub scale: f64,
    /// Draw the whole map scene instead of clipping it to the box.
    #[arg(long)]
    pub no_clip: bool,
    /// "Map <n>" when omitted.
    #[arg(long)]
    pub name: Option<String>,
    /// Under the map: `#rgb`, `#rrggbb` or `#rrggbbaa`.
    #[arg(long, value_parser = parse_color)]
    pub fill: Option<Color>,
    /// The neatline, over the map.
    #[arg(long, value_parser = parse_color)]
    pub stroke: Option<Color>,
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
    /// A map frame's centre, `x,y` in the project CRS's units.
    #[arg(long, value_parser = parse_point, allow_hyphen_values = true)]
    pub center: Option<[f64; 2]>,
    /// A map frame's scale, the N of 1 : N.
    #[arg(long)]
    pub scale: Option<f64>,
    /// Whether a map frame clips its map to its box: `true` or `false`.
    #[arg(long)]
    pub clip: Option<bool>,
}

fn parse_color(text: &str) -> Result<Color, String> {
    Color::from_hex(text).map_err(|e| e.to_string())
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

/// `art list`'s geometry for a frame:
/// `size <w>×<h> mm centre <x>,<y> scale 1:<n>[ unclipped]`.
pub(crate) fn geometry(w: f64, h: f64, view: &FrameView, clip: bool) -> String {
    let [x, y] = view.center;
    let mut g = format!(
        "size {}×{} mm centre {},{} scale 1:{}",
        mm(w),
        mm(h),
        num(x, 3),
        num(y, 3),
        num(view.scale_denominator, 3)
    );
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
            rotation_deg: None,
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
    let patch = FramePatch {
        center: set.center,
        scale_denominator: set.scale,
        rotation_deg: None,
        clip: set.clip,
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
    fn geometry_names_the_view() {
        let view = FrameView {
            center: [652_049.037, 5_207_105.327],
            scale_denominator: 25_000.0,
            rotation_deg: 0.0,
        };
        assert_eq!(
            geometry(288.0, 216.0, &view, true),
            "size 101.6×76.2 mm centre 652049.037,5207105.327 scale 1:25000"
        );
        assert!(geometry(10.0, 10.0, &view, false).ends_with(" unclipped"));
        assert_eq!(num(-0.0001, 3), "0");
        assert_eq!(num(1200.0, 3), "1200");
    }
}
