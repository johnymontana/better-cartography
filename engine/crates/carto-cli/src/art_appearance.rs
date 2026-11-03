//! `carto art appearance get|add|set|remove|reorder` (#866): a node's
//! appearance stack, its fill and stroke slots bottom first, through
//! `Session::art_appearance_get`, `art_appearance_add`, `art_appearance_set`,
//! `art_appearance_remove` and `art_appearance_reorder`. Every edit that
//! changes something is one undo step; `--json` prints the engine's JSON
//! exactly (`AppearanceRecord`, `AppearanceSlot`), as `Engine.art_appearance_*`
//! and the `art.appearance.*` rows return it.
//!
//! Paints take the syntax of every `--fill` and `--stroke`
//! (`crate::color::parse_paint_ref`: `#rrggbb[aa]`, `cmyk:c,m,y,k[@profile]`,
//! `spot:<ink>@<alternate>[:<tint>]`, `swatch:<id>`); widths and dash
//! lengths are lengths (`4pt`, `1mm`, a bare number of points). Values are
//! not checked here: the session refuses them, and the refusal is printed
//! with the argument it names (`/opacity`, `/width_pt`, …).

use std::path::PathBuf;

use anyhow::{Context, Result, anyhow};
use carto_core::art::{AppearanceSlot, SlotKind, StrokeAlign};
use carto_core::color::PaintRef;
use carto_core::display_list::{BlendMode, LineCap, LineJoin};
use carto_session::{SessionError, SlotKindName, SlotPatch, SlotSpec, StrokeAlignRequest};
use clap::{ArgGroup, Subcommand};

use crate::color::parse_paint_ref;
use crate::page::parse_length;
use crate::{open_cli_session, save_cli_session};

#[derive(Subcommand, Debug)]
pub(crate) enum AppearanceAction {
    /// Apply a typed stack operation, including a gradient or pattern, at the inspected revision.
    Edit {
        package: PathBuf,
        art_id: String,
        #[arg(long)]
        expected_revision: u64,
        #[arg(long)]
        edit_json: String,
    },
    /// A node's slots, bottom first, one line each:
    /// `<i> <slot_id> fill <paint>` or
    /// `<i> <slot_id> stroke <paint> <w> pt cap <cap> join <join> solid|dash <a,b,…> align center`,
    /// then ` opacity <o>` when below 1, ` blend <mode>` when not normal,
    /// ` disabled` when disabled and ` overprint` when it overprints;
    /// `<i>` counts from 0 at the bottom.
    Get {
        package: PathBuf,
        art_id: String,
        /// Print the `AppearanceRecord` JSON instead.
        #[arg(long)]
        json: bool,
    },
    /// Add a fill or a stroke slot, as one undo step, on top unless
    /// --index puts it lower; print `added slot <its get line>`.
    #[command(group(ArgGroup::new("slot").args(["fill", "stroke"]).required(true)))]
    Add {
        package: PathBuf,
        art_id: String,
        /// A fill slot painted with this colour.
        #[arg(long, value_parser = parse_paint_ref)]
        fill: Option<PaintRef>,
        /// A stroke slot: its width (`4pt`, `1mm`) and colour.
        #[arg(long, num_args = 2, value_names = ["WIDTH", "PAINT"])]
        stroke: Option<Vec<String>>,
        /// A stroke's caps: butt (default), round or square.
        #[arg(long, value_parser = parse_cap)]
        cap: Option<LineCap>,
        /// A stroke's joins: miter (default), round or bevel.
        #[arg(long, value_parser = parse_join)]
        join: Option<LineJoin>,
        /// A stroke's dash and gap lengths, `a,b,…`; solid when omitted.
        // Fully qualified so clap takes one `a,b,…` value, not many f64s.
        #[arg(long, value_parser = parse_dash)]
        dash: Option<::std::vec::Vec<f64>>,
        /// Center, or inside/outside a closed contour.
        #[arg(long, value_parser = parse_align)]
        align: Option<StrokeAlignRequest>,
        /// JSON pairs [fraction,width in points], for example [[0,0],[0.5,6],[1,0]].
        #[arg(long)]
        width_profile: Option<String>,
        /// JSON start/end marker shapes and sizes in points, or {} to clear.
        #[arg(long)]
        markers: Option<String>,
        /// 0 to 1; 1 when omitted.
        #[arg(long)]
        opacity: Option<f64>,
        /// How the slot composites with what is under it: normal, multiply,
        /// screen, overlay, darken, lighten, soft_light or hard_light.
        #[arg(long, value_parser = parse_blend)]
        blend: Option<BlendMode>,
        /// Add the slot switched off: kept, but drawing nothing.
        #[arg(long)]
        disabled: bool,
        /// Overprint the inks under the slot in print (#868): a CMYK or
        /// spot paint's op/OP in PDF; an sRGB paint is knocked out.
        #[arg(long)]
        overprint: bool,
        /// Its zero-based position, bottom first; on top when omitted.
        #[arg(long)]
        index: Option<usize>,
        /// Print the new `AppearanceSlot` JSON instead.
        #[arg(long)]
        json: bool,
    },
    /// Edit one slot, as one undo step; print `edited slot <slot_id>`, or
    /// `unchanged` when nothing changes. The stroke options are refused for
    /// a fill slot.
    #[command(group(ArgGroup::new("dash_or_solid").args(["dash", "solid"])))]
    #[command(group(ArgGroup::new("on_off").args(["enable", "disable"])))]
    #[command(group(ArgGroup::new("overprint_or_not").args(["overprint", "no_overprint"])))]
    Set {
        package: PathBuf,
        art_id: String,
        /// The slot's id, as `art appearance get` prints it.
        slot_id: String,
        #[arg(long, value_parser = parse_paint_ref)]
        paint: Option<PaintRef>,
        /// A stroke's width (`4pt`, `1mm`).
        #[arg(long, value_parser = parse_length)]
        width: Option<f64>,
        #[arg(long, value_parser = parse_cap)]
        cap: Option<LineCap>,
        #[arg(long, value_parser = parse_join)]
        join: Option<LineJoin>,
        /// Dash and gap lengths, `a,b,…`.
        // Fully qualified so clap takes one `a,b,…` value, not many f64s.
        #[arg(long, value_parser = parse_dash)]
        dash: Option<::std::vec::Vec<f64>>,
        /// A solid line: no dash.
        #[arg(long)]
        solid: bool,
        #[arg(long, value_parser = parse_align)]
        align: Option<StrokeAlignRequest>,
        /// JSON pairs [fraction,width in points], for example [[0,0],[0.5,6],[1,0]].
        #[arg(long)]
        width_profile: Option<String>,
        /// JSON start/end marker shapes and sizes in points, or {} to clear.
        #[arg(long)]
        markers: Option<String>,
        #[arg(long)]
        opacity: Option<f64>,
        #[arg(long, value_parser = parse_blend)]
        blend: Option<BlendMode>,
        /// Switch the slot on.
        #[arg(long)]
        enable: bool,
        /// Switch the slot off: kept, but drawing nothing.
        #[arg(long)]
        disable: bool,
        /// Overprint the inks under the slot in print (#868).
        #[arg(long)]
        overprint: bool,
        /// Knock out the inks under the slot again.
        #[arg(long)]
        no_overprint: bool,
    },
    /// Remove one slot, as one undo step; print `removed slot <slot_id>`.
    Remove {
        package: PathBuf,
        art_id: String,
        slot_id: String,
    },
    /// Put the slots in a new order, bottom first, as one undo step: every
    /// slot id exactly once. Print `reordered <n> slots` or `unchanged`.
    Reorder {
        package: PathBuf,
        art_id: String,
        #[arg(required = true)]
        slot_ids: Vec<String>,
    },
}

/// One of `names`, ignoring case, as the engine's JSON writes it.
fn pick<T: Copy>(text: &str, names: &[(&str, T)]) -> Result<T, String> {
    let wanted = text.trim().to_ascii_lowercase();
    names
        .iter()
        .find(|(name, _)| *name == wanted)
        .map(|(_, v)| *v)
        .ok_or_else(|| {
            let all: Vec<&str> = names.iter().map(|(n, _)| *n).collect();
            format!("{text:?}: expected one of {}", all.join(", "))
        })
}

const CAPS: [(&str, LineCap); 3] = [
    ("butt", LineCap::Butt),
    ("round", LineCap::Round),
    ("square", LineCap::Square),
];
const JOINS: [(&str, LineJoin); 3] = [
    ("miter", LineJoin::Miter),
    ("round", LineJoin::Round),
    ("bevel", LineJoin::Bevel),
];
const ALIGNS: [(&str, StrokeAlignRequest); 3] = [
    ("center", StrokeAlignRequest::Center),
    ("inside", StrokeAlignRequest::Inside),
    ("outside", StrokeAlignRequest::Outside),
];

fn parse_cap(text: &str) -> Result<LineCap, String> {
    pick(text, &CAPS)
}

fn parse_join(text: &str) -> Result<LineJoin, String> {
    pick(text, &JOINS)
}

fn parse_align(text: &str) -> Result<StrokeAlignRequest, String> {
    pick(text, &ALIGNS)
}

fn name_of<T: Copy + PartialEq>(value: T, names: &[(&'static str, T)]) -> &'static str {
    names
        .iter()
        .find(|(_, v)| *v == value)
        .map_or("", |(n, _)| n)
}

fn parse_blend(text: &str) -> Result<BlendMode, String> {
    text.parse()
}

/// `a,b,…`: lengths (`6pt`, `2mm`, bare points).
fn parse_dash(text: &str) -> Result<Vec<f64>, String> {
    text.split(',').map(parse_length).collect()
}

/// Points to two decimals, without trailing zeros.
fn pt(v: f64) -> String {
    let text = format!("{v:.2}");
    let text = text.trim_end_matches('0').trim_end_matches('.');
    if text == "-0" {
        "0".into()
    } else {
        text.into()
    }
}

/// A slot as `art appearance get` prints it, without its index.
fn slot_line(slot: &AppearanceSlot) -> String {
    let paint = crate::art::paint_text(&slot.paint);
    let mut line = match &slot.kind {
        SlotKind::Fill => format!("{} fill {paint}", slot.id),
        SlotKind::Stroke {
            width_pt,
            cap,
            join,
            dash,
            align,
            ..
        } => {
            let dash = match dash {
                Some(d) => format!(
                    "dash {}",
                    d.iter().map(|v| pt(*v)).collect::<Vec<_>>().join(",")
                ),
                None => "solid".into(),
            };
            format!(
                "{} stroke {paint} {} pt cap {} join {} {dash} align {}",
                slot.id,
                pt(*width_pt),
                name_of(*cap, &CAPS),
                name_of(*join, &JOINS),
                match align {
                    StrokeAlign::Center => "center",
                    StrokeAlign::Inside => "inside",
                    StrokeAlign::Outside => "outside",
                },
            )
        }
    };
    if let SlotKind::Stroke {
        width_profile,
        markers,
        ..
    } = &slot.kind
    {
        if !width_profile.is_empty() {
            let values = width_profile
                .iter()
                .map(|[t, w]| format!("{}% {} pt", pt(t * 100.), pt(*w)))
                .collect::<Vec<_>>();
            line.push_str(&format!(" profile [{}]", values.join(", ")));
        }
        for (end, marker) in [("start", markers.start), ("end", markers.end)] {
            if let Some(marker) = marker {
                line.push_str(&format!(
                    " {end} {:?} {} pt",
                    marker.shape,
                    pt(marker.size_pt)
                ));
            }
        }
    }
    if slot.opacity < 1.0 {
        line.push_str(&format!(" opacity {}", pt(slot.opacity)));
    }
    if !slot.blend.is_normal() {
        line.push_str(&format!(" blend {}", slot.blend));
    }
    if !slot.enabled {
        line.push_str(" disabled");
    }
    if slot.overprint {
        line.push_str(" overprint");
    }
    line
}

/// A session refusal with the argument each problem names, as
/// `<path>: <message> (<code>)`.
fn refusal(e: SessionError) -> anyhow::Error {
    match e {
        SessionError::Validation(problems) => anyhow!(
            "{}",
            problems
                .iter()
                .map(|p| format!("{}: {} ({})", p.path, p.message, p.code))
                .collect::<Vec<_>>()
                .join("; ")
        ),
        e => e.into(),
    }
}

pub(crate) fn run(action: AppearanceAction, events: bool) -> Result<()> {
    match action {
        AppearanceAction::Edit {
            package,
            art_id,
            expected_revision,
            edit_json,
        } => {
            let mut s = open_cli_session(&package)?;
            let edit = serde_json::from_str(&edit_json).context("reading appearance edit JSON")?;
            let changed = s
                .art_appearance_edit(&art_id, expected_revision, edit)
                .map_err(refusal)?;
            if changed {
                save_cli_session(&mut s, &package, events)?;
            }
            println!("{changed}");
        }
        AppearanceAction::Get {
            package,
            art_id,
            json,
        } => {
            let s = open_cli_session(&package)?;
            let record = s.art_appearance_get(&art_id).map_err(refusal)?;
            if json {
                println!("{}", serde_json::to_string(&record)?);
            } else {
                for (i, slot) in record.slots.iter().enumerate() {
                    println!("{i} {}", slot_line(slot));
                }
            }
        }
        AppearanceAction::Add {
            package,
            art_id,
            fill,
            stroke,
            cap,
            join,
            dash,
            align,
            width_profile,
            markers,
            opacity,
            blend,
            disabled,
            overprint,
            index,
            json,
        } => {
            let mut spec = match (fill, stroke) {
                (Some(paint), _) => SlotSpec::new(SlotKindName::Fill, paint),
                (None, Some(stroke)) => {
                    let [width, paint] = stroke.as_slice() else {
                        unreachable!("clap takes exactly two values for --stroke");
                    };
                    let width = parse_length(width).map_err(|e| anyhow!("--stroke WIDTH: {e}"))?;
                    let paint =
                        parse_paint_ref(paint).map_err(|e| anyhow!("--stroke PAINT: {e}"))?;
                    let mut spec = SlotSpec::new(SlotKindName::Stroke, paint);
                    spec.width_pt = Some(width);
                    spec
                }
                (None, None) => unreachable!("clap requires --fill or --stroke"),
            };
            spec.cap = cap;
            spec.join = join;
            spec.dash = dash;
            spec.align = align;
            spec.width_profile = width_profile
                .as_deref()
                .map(serde_json::from_str)
                .transpose()?;
            spec.markers = markers.as_deref().map(serde_json::from_str).transpose()?;
            spec.opacity = opacity;
            spec.blend = blend;
            spec.enabled = disabled.then_some(false);
            spec.overprint = overprint.then_some(true);
            spec.index = index;
            let mut s = open_cli_session(&package)?;
            let slot = s
                .art_appearance_add(&art_id, spec)
                .map_err(refusal)
                .context("adding the appearance slot")?;
            save_cli_session(&mut s, &package, events)?;
            if json {
                println!("{}", serde_json::to_string(&slot)?);
            } else {
                println!("added slot {}", slot_line(&slot));
            }
        }
        AppearanceAction::Set {
            package,
            art_id,
            slot_id,
            paint,
            width,
            cap,
            join,
            dash,
            solid,
            align,
            width_profile,
            markers,
            opacity,
            blend,
            enable,
            disable,
            overprint,
            no_overprint,
        } => {
            let patch = SlotPatch {
                surface: None,
                paint,
                width_pt: width,
                cap,
                join,
                dash: if solid { Some(None) } else { dash.map(Some) },
                align,
                width_profile: width_profile
                    .as_deref()
                    .map(serde_json::from_str)
                    .transpose()?,
                markers: markers.as_deref().map(serde_json::from_str).transpose()?,
                opacity,
                blend,
                enabled: (enable || disable).then_some(enable),
                overprint: (overprint || no_overprint).then_some(overprint),
            };
            let mut s = open_cli_session(&package)?;
            let changed = s
                .art_appearance_set(&art_id, &slot_id, patch)
                .map_err(refusal)
                .context("editing the appearance slot")?;
            if changed {
                save_cli_session(&mut s, &package, events)?;
                println!("edited slot {}", slot_id.trim());
            } else {
                println!("unchanged");
            }
        }
        AppearanceAction::Remove {
            package,
            art_id,
            slot_id,
        } => {
            let mut s = open_cli_session(&package)?;
            s.art_appearance_remove(&art_id, &slot_id)
                .map_err(refusal)
                .context("removing the appearance slot")?;
            save_cli_session(&mut s, &package, events)?;
            println!("removed slot {}", slot_id.trim());
        }
        AppearanceAction::Reorder {
            package,
            art_id,
            slot_ids,
        } => {
            let mut s = open_cli_session(&package)?;
            let ids: Vec<&str> = slot_ids.iter().map(String::as_str).collect();
            let changed = s
                .art_appearance_reorder(&art_id, &ids)
                .map_err(refusal)
                .context("reordering the appearance slots")?;
            if changed {
                save_cli_session(&mut s, &package, events)?;
                println!("reordered {} slots", ids.len());
            } else {
                println!("unchanged");
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_dash_is_one_comma_separated_value() {
        use clap::Parser;
        #[derive(Parser)]
        struct Cli {
            #[command(subcommand)]
            command: AppearanceAction,
        }
        let cli = Cli::try_parse_from([
            "carto", "add", "a.bcarto", "id", "--stroke", "2pt", "#333", "--dash", "6,2",
        ])
        .unwrap();
        let AppearanceAction::Add { dash, .. } = cli.command else {
            panic!("not add");
        };
        assert_eq!(dash, Some(vec![6.0, 2.0]));
        let cli =
            Cli::try_parse_from(["carto", "set", "a.bcarto", "id", "slot", "--dash", "4,4pt"])
                .unwrap();
        let AppearanceAction::Set { dash, .. } = cli.command else {
            panic!("not set");
        };
        assert_eq!(dash, Some(vec![4.0, 4.0]));
    }

    #[test]
    fn names_and_dashes_read_as_the_engine_writes_them() {
        assert_eq!(parse_cap("Round"), Ok(LineCap::Round));
        assert_eq!(parse_join("bevel"), Ok(LineJoin::Bevel));
        assert_eq!(parse_align("outside"), Ok(StrokeAlignRequest::Outside));
        assert!(parse_cap("pointy").is_err());
        assert_eq!(parse_dash("6,2pt"), Ok(vec![6.0, 2.0]));
        assert!(parse_dash("6,x").is_err());
        assert_eq!(name_of(LineCap::Butt, &CAPS), "butt");
        assert_eq!(pt(4.0), "4");
        assert_eq!(pt(0.5), "0.5");
    }
}
