//! `carto art node move|mode|insert|delete` and `carto art path
//! split|join|close|open|reverse` (#861): edit a package's path nodes
//! through `Session::path_node_move`, `path_node_set_mode`,
//! `path_node_insert`, `path_node_delete`, `path_split`, `path_join`,
//! `path_close`, `path_open` and `path_reverse`, one undo step each. Nodes
//! are named by their ids, as `art get` prints them; coordinates are page
//! lengths (`50mm`, `1in`, `12pt`, a bare number of points) on the page,
//! through the path's transform, as the Layout path bar shows them. Each
//! edit prints the path's node lines as `art get` does (after `unchanged`
//! when it changed nothing); `--json` prints its `PathRecord` instead. A
//! refused edit leaves the package untouched.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use carto_core::art::NodeMode;
use carto_core::art::path_edit::NodePart;
use carto_session::{PageNode, PathRecord, Session, SessionError};
use clap::{Subcommand, ValueEnum};

use crate::page::{mm, parse_length};
use crate::{open_cli_session, save_cli_session};

#[derive(Subcommand, Debug)]
pub(crate) enum PathEditAction {
    /// Move, convert, insert or delete one node of a path (#861).
    Node {
        #[command(subcommand)]
        action: NodeAction,
    },
    /// Split, join, close, open or reverse a path's subpaths (#861).
    Path {
        #[command(subcommand)]
        action: SubpathAction,
    },
}

/// Which handle `node move --handle` moves.
#[derive(Debug, Clone, Copy, ValueEnum)]
pub(crate) enum Handle {
    /// The handle towards the previous node.
    In,
    /// The handle towards the next node.
    Out,
}

#[derive(Subcommand, Debug)]
pub(crate) enum NodeAction {
    /// Move a node's anchor (its handles with it), or with --handle one of
    /// its handles (keeping the node's mode), to --x and/or --y on the
    /// page, as one undo step.
    Move {
        package: PathBuf,
        /// The path's id, as `art list` prints it.
        art_id: String,
        /// The node's id, as `art get` prints it.
        node_id: u32,
        /// Move this handle instead of the anchor.
        #[arg(long, value_enum)]
        handle: Option<Handle>,
        /// The new x on the page; kept when omitted.
        #[arg(long, value_parser = parse_length, allow_hyphen_values = true)]
        x: Option<f64>,
        /// The new y on the page, down from the top; kept when omitted.
        #[arg(long, value_parser = parse_length, allow_hyphen_values = true)]
        y: Option<f64>,
        #[arg(long)]
        json: bool,
    },
    /// Set a node's mode, `corner`, `smooth` or `symmetric`, as one undo
    /// step; smooth and symmetric make its handles collinear.
    Mode {
        package: PathBuf,
        art_id: String,
        node_id: u32,
        #[arg(value_parser = parse_mode)]
        mode: NodeMode,
        #[arg(long)]
        json: bool,
    },
    /// Insert a node at --t of the segment that starts at a node, keeping
    /// the curve, as one undo step; prints `inserted node <id>` first.
    Insert {
        package: PathBuf,
        art_id: String,
        /// The node the segment starts at.
        node_id: u32,
        /// Where on the segment, strictly between 0 and 1.
        #[arg(long, default_value_t = 0.5)]
        t: f64,
        #[arg(long)]
        json: bool,
    },
    /// Delete a node, as one undo step; a subpath keeps at least two.
    Delete {
        package: PathBuf,
        art_id: String,
        node_id: u32,
        #[arg(long)]
        json: bool,
    },
}

#[derive(Subcommand, Debug)]
pub(crate) enum SubpathAction {
    /// Split a path at a node, as one undo step: an open subpath becomes
    /// two, a closed one opens there; prints `split at <id>, copy <id>`
    /// first.
    Split {
        package: PathBuf,
        art_id: String,
        node_id: u32,
        #[arg(long)]
        json: bool,
    },
    /// Join two end nodes of open subpaths, as one undo step: merged when
    /// they are the same point, else joined by a segment.
    Join {
        package: PathBuf,
        art_id: String,
        node_id: u32,
        other_node_id: u32,
        #[arg(long)]
        json: bool,
    },
    /// Close the subpath holding a node, as one undo step.
    Close {
        package: PathBuf,
        art_id: String,
        node_id: u32,
        #[arg(long)]
        json: bool,
    },
    /// Open the subpath holding a node, as one undo step.
    Open {
        package: PathBuf,
        art_id: String,
        node_id: u32,
        #[arg(long)]
        json: bool,
    },
    /// Reverse the subpath holding a node, or every subpath, as one undo
    /// step.
    Reverse {
        package: PathBuf,
        art_id: String,
        node_id: Option<u32>,
        #[arg(long)]
        json: bool,
    },
}

fn parse_mode(s: &str) -> Result<NodeMode, String> {
    s.parse()
}

/// `x,y mm` of a page point.
fn at(p: [f64; 2]) -> String {
    format!("{},{} mm", mm(p[0]), mm(p[1]))
}

/// One line per node, subpath by subpath, on the page:
/// `node <id> subpath <n> <mode> at <x>,<y> mm in <x>,<y> mm|none out <x>,<y> mm|none`,
/// the subpath numbered from 1.
pub(crate) fn node_lines(path: &PathRecord) -> Vec<String> {
    path.page_nodes.iter().map(node_line).collect()
}

fn node_line(n: &PageNode) -> String {
    let handle = |h: Option<[f64; 2]>| h.map_or_else(|| "none".to_string(), at);
    format!(
        "node {} subpath {} {} at {} in {} out {}",
        n.id,
        n.subpath + 1,
        n.mode.name(),
        at(n.p),
        handle(n.in_handle),
        handle(n.out_handle)
    )
}

/// Run one edit and save the package when it committed; print `first`
/// (when given), `unchanged` when nothing changed, and the node lines, or
/// the `PathRecord` JSON.
fn edit<T>(
    package: &Path,
    art_id: &str,
    events: bool,
    json: bool,
    run: impl FnOnce(&mut Session) -> Result<T, SessionError>,
    first: impl FnOnce(&T) -> Option<String>,
) -> Result<()> {
    let mut s = open_cli_session(package)?;
    let revision = s.revision();
    let value = run(&mut s).context("editing the path's nodes; the package is unchanged")?;
    let changed = s.revision() != revision;
    if changed {
        save_cli_session(&mut s, package, events)?;
    }
    let path = s.path_get(art_id).context("reading the path")?;
    if json {
        println!("{}", serde_json::to_string(&path)?);
        return Ok(());
    }
    if let Some(line) = first(&value) {
        println!("{line}");
    }
    if !changed {
        println!("unchanged");
    }
    for line in node_lines(&path) {
        println!("{line}");
    }
    Ok(())
}

pub(crate) fn run(action: PathEditAction, events: bool) -> Result<()> {
    let none = |_: &bool| -> Option<String> { None };
    match action {
        PathEditAction::Node { action } => match action {
            NodeAction::Move {
                package,
                art_id,
                node_id,
                handle,
                x,
                y,
                json,
            } => {
                let part = match handle {
                    None => NodePart::Anchor,
                    Some(Handle::In) => NodePart::In,
                    Some(Handle::Out) => NodePart::Out,
                };
                anyhow::ensure!(
                    x.is_some() || y.is_some(),
                    "give --x, --y or both: where the node goes on the page"
                );
                edit(
                    &package,
                    &art_id,
                    events,
                    json,
                    |s| s.path_node_move(&art_id, node_id, part, x, y),
                    none,
                )
            }
            NodeAction::Mode {
                package,
                art_id,
                node_id,
                mode,
                json,
            } => edit(
                &package,
                &art_id,
                events,
                json,
                |s| s.path_node_set_mode(&art_id, node_id, mode),
                none,
            ),
            NodeAction::Insert {
                package,
                art_id,
                node_id,
                t,
                json,
            } => edit(
                &package,
                &art_id,
                events,
                json,
                |s| s.path_node_insert(&art_id, node_id, t),
                |new| Some(format!("inserted node {new}")),
            ),
            NodeAction::Delete {
                package,
                art_id,
                node_id,
                json,
            } => edit(
                &package,
                &art_id,
                events,
                json,
                |s| s.path_node_delete(&art_id, node_id),
                none,
            ),
        },
        PathEditAction::Path { action } => match action {
            SubpathAction::Split {
                package,
                art_id,
                node_id,
                json,
            } => edit(
                &package,
                &art_id,
                events,
                json,
                |s| s.path_split(&art_id, node_id),
                |copy| Some(format!("split at {node_id}, copy {copy}")),
            ),
            SubpathAction::Join {
                package,
                art_id,
                node_id,
                other_node_id,
                json,
            } => edit(
                &package,
                &art_id,
                events,
                json,
                |s| s.path_join(&art_id, node_id, other_node_id),
                none,
            ),
            SubpathAction::Close {
                package,
                art_id,
                node_id,
                json,
            } => edit(
                &package,
                &art_id,
                events,
                json,
                |s| s.path_close(&art_id, node_id),
                none,
            ),
            SubpathAction::Open {
                package,
                art_id,
                node_id,
                json,
            } => edit(
                &package,
                &art_id,
                events,
                json,
                |s| s.path_open(&art_id, node_id),
                none,
            ),
            SubpathAction::Reverse {
                package,
                art_id,
                node_id,
                json,
            } => edit(
                &package,
                &art_id,
                events,
                json,
                |s| s.path_reverse(&art_id, node_id),
                none,
            ),
        },
    }
}
