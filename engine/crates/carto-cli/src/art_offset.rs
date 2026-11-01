//! `carto art offset` and `carto art outline-stroke` (#889): offset a
//! package's path or rectangle by a distance, or turn one of its strokes
//! into a filled compound path, through `Session::art_offset_apply` and
//! `art_outline_stroke_apply` (each one undo step), or with `--preview`
//! through `art_offset_preview` and `art_outline_stroke_preview`, which
//! print the result and save nothing. A refused edit (a missing or locked
//! node, an open path to offset, a collapse, a fill slot, …) leaves the
//! package untouched. `--json` prints the engine's JSON exactly (the
//! `ArtRecord` array of the nodes in the node's place, or the
//! `ArtPathPreview`), as `Engine.art_offset_*` and
//! `art_outline_stroke_*` and the `art.offset.*` and
//! `art.outline_stroke.*` rows return them.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use carto_core::art::offset::{DEFAULT_MITER_LIMIT, OffsetOptions, parse_join};
use carto_core::display_list::LineJoin;
use carto_session::{ArtPathPreview, ArtRecord, Session, SessionError};
use clap::Subcommand;

use crate::{open_cli_session, save_cli_session};

#[derive(Subcommand, Debug)]
pub(crate) enum OffsetAction {
    /// Offset a rectangle or a closed path by --distance points in its
    /// parent's space (outward when positive, inward when negative), as
    /// one undo step: it becomes a path (evenodd) with its id, name and
    /// style. Prints it; with --preview prints the result and saves
    /// nothing.
    Offset {
        package: PathBuf,
        /// The node's id, as `art list` prints it.
        art_id: String,
        /// Points; negative insets.
        #[arg(long, allow_negative_numbers = true)]
        distance: f64,
        /// `miter`, `round` or `bevel`: how corners going outward join.
        #[arg(long, value_parser = parse_join, default_value = "miter")]
        join: LineJoin,
        /// A miter longer than this times the band's width (2 × |distance|)
        /// is beveled (SVG's ratio), 1 to 100.
        #[arg(long, default_value_t = DEFAULT_MITER_LIMIT)]
        miter_limit: f64,
        /// Compute and print the result without changing the package.
        #[arg(long)]
        preview: bool,
        #[arg(long)]
        json: bool,
    },
    /// Turn stroke slot --slot of a rectangle or a path into a filled
    /// compound path (evenodd) in the stroke's paint, as one undo step:
    /// above the node when it has other slots, in its place otherwise.
    /// Prints the nodes; with --preview prints the result and saves
    /// nothing.
    OutlineStroke {
        package: PathBuf,
        /// The node's id, as `art list` prints it.
        art_id: String,
        /// The stroke slot's id, as `art appearance get` prints it.
        #[arg(long)]
        slot: String,
        #[arg(long)]
        preview: bool,
        #[arg(long)]
        json: bool,
    },
}

/// Print a preview: its JSON, or one line per node it would make.
fn print_preview(preview: &ArtPathPreview, json: bool) -> Result<()> {
    if json {
        println!("{}", serde_json::to_string(preview)?);
        return Ok(());
    }
    println!(
        "preview {} of {} at revision {}: {} node(s), within {:.3} pt; nothing saved",
        preview.preview_id,
        preview.art_id,
        preview.revision,
        preview.nodes.len(),
        preview.error_pt
    );
    for node in &preview.nodes {
        println!(
            "would make {} ({} {})",
            node.id,
            node.kind.noun(),
            node.name
        );
    }
    Ok(())
}

/// Run one edit on the package and save it when it committed: print the
/// records (`verb` and one `art list` line each), or their JSON array.
fn edit(
    package: &Path,
    events: bool,
    json: bool,
    verb: &str,
    run: impl FnOnce(&mut Session) -> Result<Vec<ArtRecord>, SessionError>,
) -> Result<()> {
    let mut s = open_cli_session(package)?;
    let revision = s.revision();
    let records = run(&mut s).context("changing the artwork; the package is unchanged")?;
    if s.revision() != revision {
        save_cli_session(&mut s, package, events)?;
    }
    if json {
        println!("{}", serde_json::to_string(&records)?);
    } else {
        for r in &records {
            println!("{verb} {}", crate::art::art_line(r));
        }
    }
    Ok(())
}

/// Preview one edit on the package, which is not saved.
fn preview(
    package: &Path,
    json: bool,
    run: impl FnOnce(&mut Session) -> Result<ArtPathPreview, SessionError>,
) -> Result<()> {
    let mut s = open_cli_session(package)?;
    let preview = run(&mut s).context("previewing the edit; the package is unchanged")?;
    print_preview(&preview, json)
}

pub(crate) fn run(action: OffsetAction, events: bool) -> Result<()> {
    match action {
        OffsetAction::Offset {
            package,
            art_id,
            distance,
            join,
            miter_limit,
            preview: true,
            json,
        } => preview(&package, json, |s| {
            s.art_offset_preview(
                &art_id,
                OffsetOptions {
                    distance_pt: distance,
                    join,
                    miter_limit,
                },
            )
        }),
        OffsetAction::Offset {
            package,
            art_id,
            distance,
            join,
            miter_limit,
            preview: false,
            json,
        } => edit(&package, events, json, "offset", |s| {
            let options = OffsetOptions {
                distance_pt: distance,
                join,
                miter_limit,
            };
            s.art_offset_apply(&art_id, options, None)
        }),
        OffsetAction::OutlineStroke {
            package,
            art_id,
            slot,
            preview: true,
            json,
        } => preview(&package, json, |s| {
            s.art_outline_stroke_preview(&art_id, &slot)
        }),
        OffsetAction::OutlineStroke {
            package,
            art_id,
            slot,
            preview: false,
            json,
        } => edit(&package, events, json, "outlined", |s| {
            s.art_outline_stroke_apply(&art_id, &slot, None)
        }),
    }
}
