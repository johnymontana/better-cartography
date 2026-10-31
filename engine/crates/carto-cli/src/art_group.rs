//! `carto art group|ungroup|reparent` (#855): put a package's page artwork
//! into groups, take groups apart and move a node into a group, out of one
//! or among its siblings, through `Session::art_group`, `art_ungroup` and
//! `art_reparent`. Each is one undo step that keeps every node where it is
//! on the page; a missing or locked node (or one in a locked group, named
//! in the message) refuses the edit without touching the package. `--json`
//! prints the engine's JSON exactly (an `ArtRecord`, or the `ArtRecord`
//! array of the ungrouped children), as `Engine.art_group`, `art_ungroup`
//! and `art_reparent` and the `art.tree.group`, `art.tree.ungroup` and
//! `art.tree.move` rows return them.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use carto_session::{ArtRecord, Session, SessionError};
use clap::Subcommand;

use crate::page::mm;
use crate::{open_cli_session, save_cli_session};

#[derive(Subcommand, Debug)]
pub(crate) enum GroupAction {
    /// Put artwork that shares one parent (the top level of one page, or
    /// one group) into a new group at the place of the topmost of them, as
    /// one undo step; prints the group.
    Group {
        package: PathBuf,
        #[arg(required = true)]
        art_ids: Vec<String>,
        /// The group's name; `Group <n>` when omitted.
        #[arg(long)]
        name: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// Put a group's children in its place, each where it is on the page,
    /// as one undo step; prints them.
    Ungroup {
        package: PathBuf,
        art_id: String,
        #[arg(long)]
        json: bool,
    },
    /// Move a node into a group (`--into <group id>`) or to its page's top
    /// level (no `--into`), at a position among its new siblings, keeping
    /// where it is on the page, as one undo step.
    Reparent {
        package: PathBuf,
        art_id: String,
        /// The group to move into; the page's top level when omitted.
        #[arg(long)]
        into: Option<String>,
        /// The 1-based position among the new siblings, bottom first; on
        /// top when omitted.
        #[arg(long, value_parser = clap::value_parser!(u64).range(1..))]
        position: Option<u64>,
        #[arg(long)]
        json: bool,
    },
}

/// `children <n> bounds <x0>,<y0>–<x1>,<y1> mm`: a group's geometry in
/// `carto art list`.
pub(crate) fn geometry(children: usize, bounds_pt: &[f64; 4]) -> String {
    let [x0, y0, x1, y1] = bounds_pt.map(mm);
    format!("children {children} bounds {x0},{y0}–{x1},{y1} mm")
}

/// `<page>.<n> <id> <kind> “<name>”[ in <group>]`.
fn record_line(r: &ArtRecord) -> String {
    let mut line = format!(
        "{}.{} {} {} “{}”",
        r.page_index + 1,
        r.index + 1,
        r.node.id,
        r.node.kind.kind_name(),
        r.node.name
    );
    if let Some(parent) = r.parent_id {
        line.push_str(&format!(" in {parent}"));
    }
    line
}

/// Run one edit on the package and save it when it committed: print the
/// records (`verb` and one line each), or their JSON (the one record alone
/// when `single`), or `unchanged`.
fn edit(
    package: &Path,
    events: bool,
    json: bool,
    single: bool,
    verb: &str,
    run: impl FnOnce(&mut Session) -> Result<Vec<ArtRecord>, SessionError>,
) -> Result<()> {
    let mut s = open_cli_session(package)?;
    let revision = s.revision();
    let records = run(&mut s).context("changing the artwork; the package is unchanged")?;
    let changed = s.revision() != revision;
    if changed {
        save_cli_session(&mut s, package, events)?;
    }
    if json && single {
        println!("{}", serde_json::to_string(&records[0])?);
    } else if json {
        println!("{}", serde_json::to_string(&records)?);
    } else {
        let word = if changed { verb } else { "unchanged" };
        for r in &records {
            println!("{word} {}", record_line(r));
        }
    }
    Ok(())
}

pub(crate) fn run(action: GroupAction, events: bool) -> Result<()> {
    match action {
        GroupAction::Group {
            package,
            art_ids,
            name,
            json,
        } => edit(&package, events, json, true, "grouped", |s| {
            s.art_group(&art_ids, name.as_deref()).map(|r| vec![r])
        }),
        GroupAction::Ungroup {
            package,
            art_id,
            json,
        } => edit(&package, events, json, false, "ungrouped", |s| {
            s.art_ungroup(&art_id)
        }),
        GroupAction::Reparent {
            package,
            art_id,
            into,
            position,
            json,
        } => {
            let index = position.map(|p| (p - 1) as usize);
            edit(&package, events, json, true, "moved", |s| {
                s.art_reparent(&art_id, into.as_deref(), index)
                    .map(|r| vec![r])
            })
        }
    }
}
