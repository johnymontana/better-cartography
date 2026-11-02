//! `carto art hit|move|scale|rotate|reflect|transform|align|order` (#846):
//! target and transform a package's page artwork through
//! `Session::art_hit`, `art_transform`, `art_align` and `art_order`.
//! Positions and distances are page lengths (`20mm`, `1.5in`, `12pt`, a bare
//! number of points), x right and y down from the trim box's top-left
//! corner; angles are degrees, positive clockwise on the page (ADR 0015).
//! Each edit of several nodes is one undo step, and a missing or locked id
//! refuses the whole edit without touching the package. `--json` prints the
//! engine's JSON exactly (`ArtHits`, or the `ArtRecord` array), as
//! `Engine.art_*` and the `art.*` rows return them.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use carto_core::art::transform::ReflectAxis;
use carto_core::command::ArtOrder;
use carto_session::{
    AlignEdge, AlignRequest, AlignTo, ArtRecord, Session, TransformOp, TransformRequest,
};
use clap::{ArgGroup, Subcommand, ValueEnum};

use crate::page::{mm, parse_length, parse_length_pair, resolve_page};
use crate::{open_cli_session, save_cli_session};

#[derive(Subcommand, Debug)]
pub(crate) enum TransformAction {
    /// Inspect the same smart-guide targets used by the layout gestures.
    Snap {
        package: PathBuf,
        #[arg(long)]
        page: String,
        #[arg(long, value_parser = parse_length_pair, allow_hyphen_values = true)]
        at: [f64; 2],
        /// Proposed moving selection bounds: left,top,right,bottom (page lengths).
        /// Omit when targeting a single pointer, node or resize handle.
        #[arg(long, value_parser = parse_snap_bounds, allow_hyphen_values = true)]
        moving_bounds: Option<[f64; 4]>,
        /// Screen points per page point.
        #[arg(long, default_value_t = 1.0)]
        zoom: f64,
        /// Screen-space tolerance in logical pixels (independent of display density).
        #[arg(long, default_value_t = 6.0)]
        tolerance_px: f64,
        /// Regular grid spacing in page units. Omit to disable grid targets.
        #[arg(long,value_parser = parse_length)]
        grid: Option<f64>,
        /// Exclude a moving artwork UUID and its descendants. Repeat for a selection.
        #[arg(long)]
        exclude: Vec<carto_core::art::ArtId>,
        #[arg(long)]
        json: bool,
    },
    /// The visible, unlocked artwork at a page point, topmost first, one
    /// line each: `<id> fill|stroke <kind> “<name>”`. Hidden and locked
    /// nodes are skipped.
    Hit {
        package: PathBuf,
        /// A 1-based page number or a page id.
        #[arg(long)]
        page: String,
        /// The point, `x,y`.
        #[arg(long, value_parser = parse_length_pair, allow_hyphen_values = true)]
        at: [f64; 2],
        /// How far outside a stroke still hits, a page length; at zoom z,
        /// a screen tolerance divided by z. 0 when omitted.
        #[arg(long, value_parser = parse_length, default_value = "0")]
        tolerance: f64,
        /// Print the `ArtHits` JSON instead.
        #[arg(long)]
        json: bool,
    },
    /// Move artwork by `dx,dy`, as one undo step.
    Move {
        package: PathBuf,
        #[arg(required = true)]
        art_ids: Vec<String>,
        /// The distance, `dx,dy` (y down).
        #[arg(long, value_parser = parse_length_pair, allow_hyphen_values = true)]
        by: [f64; 2],
        #[arg(long)]
        json: bool,
    },
    /// Scale artwork about an origin (the centre of their bounds when
    /// omitted), as one undo step. A negative factor reflects.
    Scale {
        package: PathBuf,
        #[arg(required = true)]
        art_ids: Vec<String>,
        /// One factor for both axes, or `sx,sy`; `150%` is 1.5.
        #[arg(long, value_parser = parse_factors, allow_hyphen_values = true)]
        factor: [f64; 2],
        /// Keep every stroke slot's width and dash on the page: a uniform
        /// scale divides them, a non-uniform one is baked into an unrotated
        /// node's size or nodes.
        #[arg(long)]
        keep_stroke_width: bool,
        /// The fixed point, `x,y`.
        #[arg(long, value_parser = parse_length_pair, allow_hyphen_values = true)]
        origin: Option<[f64; 2]>,
        #[arg(long)]
        json: bool,
    },
    /// Rotate artwork by an angle in degrees, clockwise on the page, about
    /// an origin (the centre of their bounds when omitted), as one undo
    /// step: `carto art rotate a.bcarto <id> 30`.
    Rotate {
        package: PathBuf,
        /// The nodes' ids, then the angle.
        #[arg(required = true, num_args = 1.., allow_negative_numbers = true)]
        art_ids: Vec<String>,
        /// Degrees, positive clockwise; `-30` turns anticlockwise.
        #[arg(allow_negative_numbers = true)]
        angle: f64,
        /// The fixed point, `x,y`.
        #[arg(long, value_parser = parse_length_pair, allow_hyphen_values = true)]
        origin: Option<[f64; 2]>,
        #[arg(long)]
        json: bool,
    },
    /// Mirror artwork across the horizontal or vertical line through an
    /// origin (the centre of their bounds when omitted), as one undo step.
    Reflect {
        package: PathBuf,
        #[arg(required = true)]
        art_ids: Vec<String>,
        /// `horizontal` swaps top and bottom, `vertical` left and right.
        #[arg(long, value_parser = parse_axis)]
        axis: ReflectAxis,
        #[arg(long, value_parser = parse_length_pair, allow_hyphen_values = true)]
        origin: Option<[f64; 2]>,
        #[arg(long)]
        json: bool,
    },
    /// Set artwork's transform to `a,b,c,d,e,f` (`x' = a·x + c·y + e`,
    /// `y' = b·x + d·y + f`, e and f in points), as one undo step.
    Transform {
        package: PathBuf,
        #[arg(required = true)]
        art_ids: Vec<String>,
        #[arg(long, value_parser = parse_matrix, allow_hyphen_values = true)]
        matrix: [f64; 6],
        #[arg(long)]
        json: bool,
    },
    /// Align artwork by an edge or centre line of its bounds to the
    /// selection, the margins or the page, or distribute three or more
    /// evenly, as one undo step. Moves only.
    #[command(group(
        ArgGroup::new("edge")
            .args(["left", "center", "right", "top", "middle", "bottom"])
            .required(true)
    ))]
    Align {
        package: PathBuf,
        #[arg(required = true)]
        art_ids: Vec<String>,
        #[arg(long)]
        left: bool,
        /// The vertical centre line.
        #[arg(long)]
        center: bool,
        #[arg(long)]
        right: bool,
        #[arg(long)]
        top: bool,
        /// The horizontal centre line.
        #[arg(long)]
        middle: bool,
        #[arg(long)]
        bottom: bool,
        /// What to align to.
        #[arg(long, value_enum, default_value_t = AlignTarget::Selection)]
        to: AlignTarget,
        /// Space the edges evenly instead (at least three nodes).
        #[arg(long)]
        distribute: bool,
        #[arg(long)]
        json: bool,
    },
    /// Move artwork in its page's stacking order, keeping its relative
    /// order, as one undo step.
    #[command(group(
        ArgGroup::new("order")
            .args(["front", "back", "forward", "backward"])
            .required(true)
    ))]
    Order {
        package: PathBuf,
        #[arg(required = true)]
        art_ids: Vec<String>,
        /// On top of everything else.
        #[arg(long)]
        front: bool,
        /// Below everything else.
        #[arg(long)]
        back: bool,
        /// One step up.
        #[arg(long)]
        forward: bool,
        /// One step down.
        #[arg(long)]
        backward: bool,
        #[arg(long)]
        json: bool,
    },
}

/// `--to` of `carto art align`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub(crate) enum AlignTarget {
    Selection,
    Margins,
    Page,
}

/// A scale factor, `2`, `150%` or `-1`.
fn parse_factor(text: &str) -> Result<f64, String> {
    let text = text.trim();
    let (number, scale) = match text.strip_suffix('%') {
        Some(n) => (n, 0.01),
        None => (text, 1.0),
    };
    let value: f64 = number
        .trim()
        .parse()
        .map_err(|_| format!("{text:?} is not a scale factor: a number or a percentage"))?;
    if !value.is_finite() {
        return Err(format!("{text:?} is not a finite scale factor"));
    }
    Ok(value * scale)
}

/// One factor for both axes, or `sx,sy`.
fn parse_factors(text: &str) -> Result<[f64; 2], String> {
    match text.split(',').collect::<Vec<_>>().as_slice() {
        [both] => parse_factor(both).map(|f| [f, f]),
        [x, y] => Ok([parse_factor(x)?, parse_factor(y)?]),
        _ => Err(format!("{text:?} is not one factor or two (sx,sy)")),
    }
}

fn parse_axis(text: &str) -> Result<ReflectAxis, String> {
    text.parse()
}

/// Six numbers, `a,b,c,d,e,f`; `e` and `f` may carry a length unit.
fn parse_matrix(text: &str) -> Result<[f64; 6], String> {
    let parts: Vec<&str> = text.split(',').collect();
    let [a, b, c, d, e, f] = parts.as_slice() else {
        return Err(format!("{text:?} is not six numbers a,b,c,d,e,f"));
    };
    let mut out = [0.0; 6];
    for (i, part) in [a, b, c, d].into_iter().enumerate() {
        out[i] = parse_factor(part)?;
    }
    out[4] = parse_length(e)?;
    out[5] = parse_length(f)?;
    Ok(out)
}

/// `<page>.<n> <id> <kind> “<name>” bounds <x0>,<y0>–<x1>,<y1> mm`.
fn record_line(r: &ArtRecord) -> String {
    let [x0, y0, x1, y1] = r.bounds_pt.map(mm);
    format!(
        "{}.{} {} {} “{}” bounds {x0},{y0}–{x1},{y1} mm",
        r.page_index + 1,
        r.index + 1,
        r.node.id,
        r.node.kind.kind_name(),
        r.node.name
    )
}

/// Run one edit on the package and save it when it committed: print the
/// records (`verb` and one line each, or their JSON), or `unchanged`.
fn edit(
    package: &Path,
    events: bool,
    json: bool,
    verb: &str,
    run: impl FnOnce(&mut Session) -> Result<Vec<ArtRecord>, carto_session::SessionError>,
) -> Result<()> {
    let mut s = open_cli_session(package)?;
    let revision = s.revision();
    let records = run(&mut s).context("changing the artwork; the package is unchanged")?;
    let changed = s.revision() != revision;
    if changed {
        save_cli_session(&mut s, package, events)?;
    }
    if json {
        println!("{}", serde_json::to_string(&records)?);
    } else {
        let word = if changed { verb } else { "unchanged" };
        for r in &records {
            println!("{word} {}", record_line(r));
        }
    }
    Ok(())
}

fn transform(
    package: &Path,
    events: bool,
    json: bool,
    verb: &str,
    request: TransformRequest,
) -> Result<()> {
    edit(package, events, json, verb, |s| s.art_transform(request))
}

fn parse_snap_bounds(text: &str) -> std::result::Result<[f64; 4], String> {
    text.split(',')
        .map(parse_length)
        .collect::<std::result::Result<Vec<_>, _>>()?
        .try_into()
        .map_err(|_| "moving bounds need four page lengths: left,top,right,bottom".to_string())
}

pub(crate) fn run(action: TransformAction, events: bool) -> Result<()> {
    match action {
        TransformAction::Snap {
            package,
            page,
            at,
            zoom,
            tolerance_px,
            moving_bounds,
            grid,
            exclude,
            json,
        } => {
            let s = open_cli_session(&package)?;
            let page = resolve_page(&s, &page)?;
            let result = s
                .snap(
                    &page,
                    carto_session::SnapRequest {
                        point_pt: at,
                        moving_bounds_pt: moving_bounds,
                        exclude,
                        settings: carto_session::SnapSettings {
                            zoom,
                            tolerance_px,
                            grid_spacing_pt: grid,
                            ..Default::default()
                        },
                    },
                )
                .context("inspecting page snap targets")?;
            if json {
                println!("{}", serde_json::to_string(&result)?);
            } else {
                println!("Point ({}, {}) pt", result.point_pt[0], result.point_pt[1]);
                for (axis, target) in [("x", result.x), ("y", result.y)] {
                    if let Some(t) = target {
                        println!(
                            "{axis} at {} pt, {}",
                            t.position_pt,
                            serde_json::to_string(&t.source)?
                        );
                    }
                }
            }
        }
        TransformAction::Hit {
            package,
            page,
            at,
            tolerance,
            json,
        } => {
            let s = open_cli_session(&package)?;
            let page = resolve_page(&s, &page)?;
            let hits = s
                .art_hit(&page, at, tolerance)
                .context("hit-testing the page")?;
            if json {
                println!("{}", serde_json::to_string(&hits)?);
            } else {
                for hit in &hits.hits {
                    let r = s.art_get(&hit.art_id.to_string())?;
                    let part = match hit.part {
                        carto_core::art::hit::HitPart::Fill => "fill",
                        carto_core::art::hit::HitPart::Stroke => "stroke",
                    };
                    println!(
                        "{} {part} {} “{}”",
                        hit.art_id,
                        r.node.kind.kind_name(),
                        r.node.name
                    );
                }
            }
        }
        TransformAction::Move {
            package,
            art_ids,
            by: [dx_pt, dy_pt],
            json,
        } => {
            let request = TransformRequest {
                art_ids,
                op: TransformOp::Move { dx_pt, dy_pt },
                origin_pt: None,
            };
            transform(&package, events, json, "moved", request)?;
        }
        TransformAction::Scale {
            package,
            art_ids,
            factor: [sx, sy],
            keep_stroke_width,
            origin,
            json,
        } => {
            let request = TransformRequest {
                art_ids,
                op: TransformOp::Scale {
                    sx,
                    sy,
                    keep_stroke_width,
                },
                origin_pt: origin,
            };
            transform(&package, events, json, "scaled", request)?;
        }
        TransformAction::Rotate {
            package,
            art_ids,
            angle,
            origin,
            json,
        } => {
            let request = TransformRequest {
                art_ids,
                op: TransformOp::Rotate { angle_deg: angle },
                origin_pt: origin,
            };
            transform(&package, events, json, "rotated", request)?;
        }
        TransformAction::Reflect {
            package,
            art_ids,
            axis,
            origin,
            json,
        } => {
            let request = TransformRequest {
                art_ids,
                op: TransformOp::Reflect { axis },
                origin_pt: origin,
            };
            transform(&package, events, json, "reflected", request)?;
        }
        TransformAction::Transform {
            package,
            art_ids,
            matrix,
            json,
        } => {
            let request = TransformRequest {
                art_ids,
                op: TransformOp::Set { transform: matrix },
                origin_pt: None,
            };
            transform(&package, events, json, "transformed", request)?;
        }
        TransformAction::Align {
            package,
            art_ids,
            left,
            center,
            right,
            top,
            middle,
            bottom,
            to,
            distribute,
            json,
        } => {
            let edge = match (left, center, right, top, middle, bottom) {
                (true, ..) => AlignEdge::Left,
                (_, true, ..) => AlignEdge::Center,
                (_, _, true, ..) => AlignEdge::Right,
                (_, _, _, true, ..) => AlignEdge::Top,
                (_, _, _, _, true, _) => AlignEdge::Middle,
                (.., true) => AlignEdge::Bottom,
                _ => bail!("give one of --left, --center, --right, --top, --middle, --bottom"),
            };
            let request = AlignRequest {
                art_ids,
                edge,
                to: match to {
                    AlignTarget::Selection => AlignTo::Selection,
                    AlignTarget::Margins => AlignTo::Margins,
                    AlignTarget::Page => AlignTo::Page,
                },
                distribute,
            };
            let verb = if distribute { "distributed" } else { "aligned" };
            edit(&package, events, json, verb, |s| s.art_align(request))?;
        }
        TransformAction::Order {
            package,
            art_ids,
            front,
            back,
            forward,
            backward,
            json,
        } => {
            let order = match (front, back, forward, backward) {
                (true, ..) => ArtOrder::Front,
                (_, true, ..) => ArtOrder::Back,
                (_, _, true, _) => ArtOrder::Forward,
                (.., true) => ArtOrder::Backward,
                _ => bail!("give one of --front, --back, --forward, --backward"),
            };
            edit(&package, events, json, "reordered", |s| {
                s.art_order(&art_ids, order)
            })?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn factors_matrices_and_axes_parse_with_their_units() {
        assert_eq!(parse_factors("2"), Ok([2.0, 2.0]));
        assert_eq!(parse_factors("150%,-1"), Ok([1.5, -1.0]));
        assert!(parse_factors("2,3,4").is_err());
        assert!(parse_factors("inf").is_err());
        assert!(parse_factor("x").unwrap_err().contains("scale factor"));
        let m = parse_matrix("1,0,0,1,10mm,-5").unwrap();
        assert_eq!(m[..4], [1.0, 0.0, 0.0, 1.0]);
        assert!((m[4] - 28.346_456_692_913_385).abs() < 1e-9 && m[5] == -5.0);
        assert!(parse_matrix("1,0,0,1").is_err());
        assert_eq!(parse_axis("Horizontal"), Ok(ReflectAxis::Horizontal));
        assert!(parse_axis("diagonal").is_err());
    }
}
