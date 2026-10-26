//! `carto art add rect|list|set|remove` (#837): artwork on a package's
//! pages, through `Session::add_rect`, `art_list`, `set_art`,
//! `set_art_locked` and `remove_art`. Positions and sizes are page lengths
//! (`20mm`, `1.5in`, `12pt`, a bare number of points), x right and y down
//! from the trim box's top-left corner; `--json` prints the engine's JSON
//! exactly (`ArtRecord`, as `Engine.art_*` and the `art.*` rows return it).

use std::path::PathBuf;

use anyhow::{Context, Result};
use carto_core::{ArtKind, Color};
use carto_session::{ArtPatch, ArtRecord, RectSpec, Session};
use clap::{ArgGroup, Subcommand};

use crate::page::{mm, parse_length, parse_length_pair, resolve_page};
use crate::{open_cli_session, save_cli_session};

#[derive(Subcommand, Debug)]
pub(crate) enum ArtAction {
    /// Put artwork on a page, as one undo step.
    Add {
        package: PathBuf,
        #[command(subcommand)]
        kind: ArtAddKind,
    },
    /// The artwork of every page in page order, or of one page, bottom
    /// first, one line each:
    /// `<page>.<n> <id> <kind> “<name>” at <x>,<y> mm size <w>×<h> mm fill <c>|none stroke <c> <w> mm|none [hidden] [locked]`.
    List {
        package: PathBuf,
        /// A 1-based page number or a page id.
        #[arg(long)]
        page: Option<String>,
        /// Print the `ArtRecord` array as JSON instead.
        #[arg(long)]
        json: bool,
    },
    /// Edit one artwork node, as one undo step per change. A locked node
    /// takes no edit but --unlock, which runs first; --lock runs last.
    #[command(group(ArgGroup::new("visibility").args(["show", "hide"])))]
    #[command(group(ArgGroup::new("locking").args(["lock", "unlock"])))]
    Set {
        package: PathBuf,
        /// The node's id, as `art list` prints it.
        art_id: String,
        #[arg(long)]
        name: Option<String>,
        /// The top-left corner, `x,y`: moves the node (its transform's
        /// translation).
        #[arg(long, value_parser = parse_length_pair, allow_hyphen_values = true)]
        at: Option<[f64; 2]>,
        /// A rectangle's `w,h`.
        #[arg(long, value_parser = parse_length_pair)]
        size: Option<[f64; 2]>,
        /// A rectangle's corner radius.
        #[arg(long, value_parser = parse_length)]
        corner: Option<f64>,
        /// A colour (`#rgb`, `#rrggbb`, `#rrggbbaa`) or `none`.
        #[arg(long, value_parser = parse_color_or_none)]
        fill: Option<ColorOrNone>,
        /// A colour or `none`.
        #[arg(long, value_parser = parse_color_or_none)]
        stroke: Option<ColorOrNone>,
        #[arg(long, value_parser = parse_length)]
        stroke_width: Option<f64>,
        #[arg(long)]
        show: bool,
        #[arg(long)]
        hide: bool,
        #[arg(long)]
        lock: bool,
        #[arg(long)]
        unlock: bool,
    },
    /// Remove artwork nodes, from any pages, as one undo step. Nothing is
    /// removed when any is missing or locked.
    Remove {
        package: PathBuf,
        #[arg(required = true)]
        art_ids: Vec<String>,
    },
}

#[derive(Subcommand, Debug)]
pub(crate) enum ArtAddKind {
    /// A rectangle, and print its `art list` line.
    Rect {
        /// A 1-based page number or a page id.
        #[arg(long)]
        page: String,
        /// The top-left corner, `x,y`.
        #[arg(long, value_parser = parse_length_pair, allow_hyphen_values = true)]
        at: [f64; 2],
        /// `w,h`.
        #[arg(long, value_parser = parse_length_pair)]
        size: [f64; 2],
        #[arg(long, value_parser = parse_length)]
        corner: Option<f64>,
        /// "Rectangle <n>" when omitted.
        #[arg(long)]
        name: Option<String>,
        /// A colour: `#rgb`, `#rrggbb` or `#rrggbbaa`.
        #[arg(long, value_parser = parse_color)]
        fill: Option<Color>,
        #[arg(long, value_parser = parse_color)]
        stroke: Option<Color>,
        /// 1 pt when --stroke is given without it.
        #[arg(long, value_parser = parse_length, requires = "stroke")]
        stroke_width: Option<f64>,
        /// Print the new node's `ArtRecord` JSON instead.
        #[arg(long)]
        json: bool,
    },
}

/// A colour, or `none` to remove one.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct ColorOrNone(Option<Color>);

fn parse_color(text: &str) -> Result<Color, String> {
    Color::from_hex(text).map_err(|e| e.to_string())
}

fn parse_color_or_none(text: &str) -> Result<ColorOrNone, String> {
    if text.trim().eq_ignore_ascii_case("none") {
        Ok(ColorOrNone(None))
    } else {
        parse_color(text).map(|c| ColorOrNone(Some(c)))
    }
}

fn art_line(r: &ArtRecord) -> String {
    let node = &r.node;
    let [_, _, _, _, x, y] = node.transform;
    let size = match &node.kind {
        ArtKind::Rect { w, h, .. } => format!("{}×{}", mm(*w), mm(*h)),
    };
    let fill = node
        .appearance
        .fill_paint()
        .map_or("none".to_string(), |p| p.color().to_hex());
    let stroke = node.appearance.stroke().map_or("none".to_string(), |s| {
        format!("{} {} mm", s.paint().color().to_hex(), mm(s.width_pt()))
    });
    let mut line = format!(
        "{}.{} {} {} “{}” at {},{} mm size {size} mm fill {fill} stroke {stroke}",
        r.page_index + 1,
        r.index + 1,
        node.id,
        node.kind.kind_name(),
        node.name,
        mm(x),
        mm(y)
    );
    if !node.visible {
        line.push_str(" hidden");
    }
    if node.locked {
        line.push_str(" locked");
    }
    line
}

fn record(s: &Session, id: &str) -> Result<ArtRecord> {
    s.art_get(id).context("reading the artwork")
}

pub(crate) fn run(action: ArtAction, events: bool) -> Result<()> {
    match action {
        ArtAction::Add {
            package,
            kind:
                ArtAddKind::Rect {
                    page,
                    at,
                    size,
                    corner,
                    name,
                    fill,
                    stroke,
                    stroke_width,
                    json,
                },
        } => {
            let mut s = open_cli_session(&package)?;
            let page = resolve_page(&s, &page)?;
            let added = s
                .add_rect(
                    &page,
                    RectSpec {
                        name,
                        at_pt: at,
                        size_pt: size,
                        corner_pt: corner,
                        fill,
                        stroke,
                        stroke_width_pt: stroke_width,
                        index: None,
                    },
                )
                .context("adding the rectangle")?;
            save_cli_session(&mut s, &package, events)?;
            if json {
                println!("{}", serde_json::to_string(&added)?);
            } else {
                println!("added {}", art_line(&added));
            }
        }
        ArtAction::List {
            package,
            page,
            json,
        } => {
            let s = open_cli_session(&package)?;
            let page = page.map(|p| resolve_page(&s, &p)).transpose()?;
            let records = s.art_list(page.as_deref()).context("listing artwork")?;
            if json {
                println!("{}", serde_json::to_string(&records)?);
            } else {
                for r in &records {
                    println!("{}", art_line(r));
                }
            }
        }
        ArtAction::Set {
            package,
            art_id,
            name,
            at,
            size,
            corner,
            fill,
            stroke,
            stroke_width,
            show,
            hide,
            lock,
            unlock,
        } => {
            let mut s = open_cli_session(&package)?;
            let mut changes = Vec::new();
            if unlock && s.set_art_locked(&art_id, false).context("unlocking")? {
                changes.push("unlocked");
            }
            let transform = match at {
                Some([x, y]) => {
                    let mut t = record(&s, &art_id)?.node.transform;
                    (t[4], t[5]) = (x, y);
                    Some(t)
                }
                None => None,
            };
            let patch = ArtPatch {
                name,
                visible: (show || hide).then_some(show),
                transform,
                fill: fill.map(|c| c.0),
                stroke: stroke.map(|c| c.0),
                stroke_width_pt: stroke_width,
                size_pt: size,
                corner_pt: corner,
            };
            if patch != ArtPatch::default() && s.set_art(&art_id, patch).context("editing")? {
                changes.push("edited");
            }
            if lock && s.set_art_locked(&art_id, true).context("locking")? {
                changes.push("locked");
            }
            let line = art_line(&record(&s, &art_id)?);
            if changes.is_empty() {
                println!("unchanged {line}");
            } else {
                save_cli_session(&mut s, &package, events)?;
                println!("{} {line}", changes.join(", "));
            }
        }
        ArtAction::Remove { package, art_ids } => {
            let mut s = open_cli_session(&package)?;
            let ids: Vec<&str> = art_ids.iter().map(String::as_str).collect();
            let removed = s.remove_art(&ids).context("removing artwork")?;
            save_cli_session(&mut s, &package, events)?;
            println!("removed {removed} artwork item(s)");
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colours_read_hex_or_none() {
        assert_eq!(
            parse_color_or_none("#c33"),
            Ok(ColorOrNone(Some(Color::rgb(0xcc, 0x33, 0x33))))
        );
        assert_eq!(parse_color_or_none("None"), Ok(ColorOrNone(None)));
        assert!(parse_color_or_none("red").is_err());
        assert!(parse_color("none").is_err());
    }
}
