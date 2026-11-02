//! `carto art grid` (#872): a map frame's graticules and projected grids,
//! through `Session::frame_grids` and `Session::set_frame_grids`.
//!
//! `carto art grid <package> <frame>` lists the frame's grids, one line
//! each: `grid <n> graticule|projected[ crs <CRS>] every <interval>
//! [(auto)] <lines> lines stroke <colour> <width> pt`, followed by an
//! indented line for each portion that does not project and each warning.
//! `--graticule <degrees|auto>` (or `--auto`, a graticule at an automatic
//! interval) sets the frame's first graticule, adding one when it has
//! none; `--projected <units|auto>` with `--grid-crs` (the frame CRS when
//! omitted) sets its projected grid in that CRS the same way. `--stroke`
//! and `--width` style the grid set (a new grid is a 0.25 pt grey line).
//! `--clear` removes every grid. A change is one undo step; it prints
//! `grids set` (or `unchanged`) and the list.

use std::path::PathBuf;

use anyhow::{Context, Result, bail};
use carto_core::art::frame_grid::{GridLabels, default_style};
use carto_core::art::{FrameGrid, GridInterval, GridKind, Paint, Stroke};
use carto_core::color::PaintRef;
use carto_core::{Appearance, Crs};
use carto_session::{FrameGridRow, FrameGrids, Session};
use clap::Args;

use crate::{open_cli_session, save_cli_session};

/// `carto art grid`'s arguments.
#[derive(Args, Debug)]
pub(crate) struct GridFrame {
    pub package: PathBuf,
    /// The map frame's id, as `art list` prints it.
    pub art_id: String,
    /// A graticule every this many degrees, or `auto`.
    #[arg(long, value_parser = parse_interval, conflicts_with_all = ["projected", "auto", "clear"])]
    pub graticule: Option<GridInterval>,
    /// A projected grid every this many units of its CRS, or `auto`.
    #[arg(long, value_parser = parse_interval, conflicts_with_all = ["auto", "clear"])]
    pub projected: Option<GridInterval>,
    /// The projected grid's CRS (`EPSG:32632`); the frame's when omitted.
    #[arg(long, requires = "projected")]
    pub grid_crs: Option<String>,
    /// A graticule at an automatic interval.
    #[arg(long, conflicts_with = "clear")]
    pub auto: bool,
    /// The grid's line colour (`#rrggbb`, `cmyk:c,m,y,k`,
    /// `spot:<ink>@<alternate>`, `swatch:<id>`).
    #[arg(long, value_parser = crate::color::parse_paint_ref)]
    pub stroke: Option<PaintRef>,
    /// The grid's line width (`0.25pt`, `0.1mm`).
    #[arg(long, value_parser = crate::page::parse_length)]
    pub width: Option<f64>,
    /// Label this grid's edges using a GridLabels JSON object.
    #[arg(long, value_name = "JSON", conflicts_with = "no_labels")]
    pub labels: Option<String>,
    /// Remove this grid's edge labels.
    #[arg(long)]
    pub no_labels: bool,
    /// Remove every grid of the frame.
    #[arg(long, conflicts_with_all = ["stroke", "width", "labels", "no_labels"])]
    pub clear: bool,
    /// Print the frame's `FrameGrids` JSON instead.
    #[arg(long)]
    pub json: bool,
}

fn parse_interval(text: &str) -> Result<GridInterval, String> {
    let text = text.trim();
    if text.eq_ignore_ascii_case("auto") {
        return Ok(GridInterval::Auto);
    }
    let lower = text.to_ascii_lowercase();
    let number = lower
        .strip_suffix('°')
        .or_else(|| lower.strip_suffix("deg"))
        .or_else(|| lower.strip_suffix('m'))
        .unwrap_or(&lower);
    number
        .trim()
        .parse::<f64>()
        .map(GridInterval::Value)
        .map_err(|_| format!("{text:?} is not an interval: a number or auto"))
}

fn num(v: f64) -> String {
    let s = format!("{v:.6}");
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

/// One grid's lines (see the module documentation).
pub(crate) fn grid_lines(row: &FrameGridRow) -> Vec<String> {
    let kind = match &row.kind {
        GridKind::Graticule {} => "graticule".to_string(),
        GridKind::Projected { crs: Some(c) } => format!("projected crs {}", c.to_auth_string()),
        GridKind::Projected { crs: None } => "projected".to_string(),
    };
    let unit = match row.unit.as_str() {
        "degree" => "°".to_string(),
        "metre" => " m".to_string(),
        "" => String::new(),
        other => format!(" × {other}"),
    };
    let every = match (row.interval, row.resolved_interval) {
        (GridInterval::Value(v), _) => format!("every {}{unit}", num(v)),
        (GridInterval::Auto, Some(v)) => format!("every {}{unit} (auto)", num(v)),
        (GridInterval::Auto, None) => "auto".to_string(),
    };
    let stroke = row
        .style
        .stroke()
        .map(|s| {
            format!(
                " stroke {} {} pt",
                s.paint().color().to_hex(),
                num(s.width_pt())
            )
        })
        .unwrap_or_default();
    let mut lines = vec![format!(
        "grid {} {kind} {every} {} lines{stroke}",
        row.index + 1,
        row.line_count
    )];
    if row.labels.is_some() {
        lines.push(format!(
            "  edge labels: {} placed, {} suppressed",
            row.placed_labels, row.suppressed_labels
        ));
    }
    for u in &row.untransformable {
        lines.push(format!(
            "  untransformable {:?} {} from {} to {}",
            u.axis,
            num(u.value),
            num(u.from),
            num(u.to)
        ));
    }
    lines.extend(row.warnings.iter().map(|w| format!("  warning {w}")));
    lines
}

fn print(list: &FrameGrids, json: bool) -> Result<()> {
    if json {
        println!("{}", serde_json::to_string(list)?);
        return Ok(());
    }
    if list.grids.is_empty() {
        println!("no grids");
    }
    for row in &list.grids {
        for line in grid_lines(row) {
            println!("{line}");
        }
    }
    Ok(())
}

/// The frame's grids with the one the options set replaced or added.
fn next_grids(s: &Session, o: &GridFrame, current: &FrameGrids) -> Result<Vec<FrameGrid>> {
    let mut grids: Vec<FrameGrid> = current
        .grids
        .iter()
        .map(|r| FrameGrid {
            kind: r.kind.clone(),
            interval: r.interval,
            style: r.style.clone(),
            labels: r.labels.clone(),
        })
        .collect();
    if o.clear {
        return Ok(Vec::new());
    }
    let (kind, interval) = match (o.graticule, o.projected, o.auto) {
        (Some(i), None, false) => (GridKind::Graticule {}, i),
        (None, None, true) => (GridKind::Graticule {}, GridInterval::Auto),
        (None, Some(i), false) => (
            GridKind::Projected {
                crs: o.grid_crs.as_deref().map(Crs::parse_auth_string),
            },
            i,
        ),
        _ => bail!("give one of --graticule, --projected or --auto"),
    };
    let at = grids.iter().position(|g| g.kind == kind);
    let base = at.map_or_else(default_style, |i| grids[i].style.clone());
    let paint = match &o.stroke {
        Some(r) => Some(
            Paint::resolve(r, &s.swatch_list()).map_err(|e| anyhow::anyhow!("--stroke: {e}"))?,
        ),
        None => None,
    };
    let style = match (paint, o.width) {
        (None, None) => base,
        (paint, width) => {
            let old = base.stroke();
            let paint = paint
                .or_else(|| old.as_ref().map(|s| s.paint().clone()))
                .unwrap_or_else(|| default_style().stroke().expect("a stroke").paint().clone());
            let width = width
                .or_else(|| old.as_ref().map(Stroke::width_pt))
                .unwrap_or(carto_core::art::frame_grid::DEFAULT_GRID_STROKE_PT);
            if base.slots().is_empty() {
                Appearance::none().with_stroke(Some(Stroke::new(paint, width)))
            } else {
                base.with_stroke(Some(Stroke::new(paint, width)))
            }
        }
    };
    let grid = FrameGrid {
        labels: if let Some(text) = &o.labels {
            Some(serde_json::from_str::<GridLabels>(text).context("reading --labels")?)
        } else if o.no_labels {
            None
        } else {
            at.and_then(|i| grids[i].labels.clone())
        },
        kind,
        interval,
        style,
    };
    match at {
        Some(i) => grids[i] = grid,
        None => grids.push(grid),
    }
    Ok(grids)
}

/// `carto art grid`.
pub(crate) fn run(o: GridFrame, events: bool) -> Result<()> {
    let change = o.clear || o.auto || o.graticule.is_some() || o.projected.is_some();
    if !change {
        if o.stroke.is_some() || o.width.is_some() || o.labels.is_some() || o.no_labels {
            bail!("grid styling and labels need --graticule, --projected or --auto");
        }
        let s = open_cli_session(&o.package)?;
        let list = s
            .frame_grids(&o.art_id)
            .context("reading the frame's grids")?;
        return print(&list, o.json);
    }
    let mut s = open_cli_session(&o.package)?;
    let current = s
        .frame_grids(&o.art_id)
        .context("reading the frame's grids")?;
    let grids = next_grids(&s, &o, &current)?;
    let changed = s
        .set_frame_grids(&o.art_id, grids)
        .context("setting the frame's grids")?;
    save_cli_session(&mut s, &o.package, events)?;
    let list = s.frame_grids(&o.art_id)?;
    if !o.json {
        println!("{}", if changed { "grids set" } else { "unchanged" });
    }
    print(&list, o.json)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn intervals_parse_with_or_without_units() {
        assert_eq!(parse_interval("30"), Ok(GridInterval::Value(30.0)));
        assert_eq!(parse_interval("30°"), Ok(GridInterval::Value(30.0)));
        assert_eq!(parse_interval("1000m"), Ok(GridInterval::Value(1000.0)));
        assert_eq!(parse_interval("AUTO"), Ok(GridInterval::Auto));
        assert!(parse_interval("often").is_err());
    }
}
