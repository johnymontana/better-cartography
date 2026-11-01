//! `carto art boolean` and `carto art compound make|release` (#873): unite,
//! subtract, intersect or exclude a package's paths and rectangles, combine
//! them into a compound path with an explicit fill rule and release one,
//! through `Session::art_boolean`, `art_compound_make` and
//! `art_compound_release`. Each is one undo step; a missing or locked node
//! (or one in a locked group, named in the message), a node of another
//! kind, an open subpath in a boolean and an empty result refuse the edit
//! without touching the package. `--json` prints the engine's JSON exactly
//! (an `ArtRecord`, or the `ArtRecord` array of the released paths), as
//! `Engine.art_boolean`, `art_compound_make` and `art_compound_release`
//! and the `art.boolean.apply`, `art.compound.group` and
//! `art.compound.ungroup` rows return them.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use carto_core::art::FillRule;
use carto_core::art::boolean::BooleanOp;
use carto_session::{ArtRecord, Session, SessionError};
use clap::Subcommand;

use crate::{open_cli_session, save_cli_session};

#[derive(Subcommand, Debug)]
pub(crate) enum BooleanAction {
    /// Unite, subtract, intersect or exclude paths and rectangles that share
    /// one parent, as one undo step: they become one path (evenodd) with the
    /// topmost one's name and style, at its place. `subtract` takes the
    /// bottom-most minus all the others. Prints the new path.
    Boolean {
        /// `union`, `subtract`, `intersect` or `exclude`.
        #[arg(value_parser = parse_op)]
        op: BooleanOp,
        package: PathBuf,
        /// The operands' ids, as `art list` prints them; at least two.
        #[arg(required = true, num_args = 2..)]
        art_ids: Vec<String>,
        /// Print the new path's `ArtRecord` JSON instead.
        #[arg(long)]
        json: bool,
    },
    /// Make a compound path of paths and rectangles, or release one.
    Compound {
        #[command(subcommand)]
        action: CompoundAction,
    },
}

#[derive(Subcommand, Debug)]
pub(crate) enum CompoundAction {
    /// Combine paths and rectangles that share one parent into one compound
    /// path under `--fill-rule`, as one undo step; prints it.
    Make {
        package: PathBuf,
        /// The operands' ids, as `art list` prints them; at least two.
        #[arg(required = true, num_args = 2..)]
        art_ids: Vec<String>,
        /// `nonzero` or `evenodd` (an inner subpath is a hole).
        #[arg(long, value_parser = parse_fill_rule)]
        fill_rule: FillRule,
        #[arg(long)]
        json: bool,
    },
    /// Release a compound path into one path per subpath, as one undo step;
    /// prints them.
    Release {
        package: PathBuf,
        art_id: String,
        #[arg(long)]
        json: bool,
    },
}

fn parse_op(s: &str) -> Result<BooleanOp, String> {
    s.parse()
}

fn parse_fill_rule(s: &str) -> Result<FillRule, String> {
    s.parse()
}

/// Run one edit on the package and save it when it committed: print the
/// records (`verb` and one `art list` line each), or their JSON (the one
/// record alone when `single`).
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
    if s.revision() != revision {
        save_cli_session(&mut s, package, events)?;
    }
    if json && single {
        println!("{}", serde_json::to_string(&records[0])?);
    } else if json {
        println!("{}", serde_json::to_string(&records)?);
    } else {
        for r in &records {
            println!("{verb} {}", crate::art::art_line(r));
        }
    }
    Ok(())
}

pub(crate) fn run(action: BooleanAction, events: bool) -> Result<()> {
    match action {
        BooleanAction::Boolean {
            op,
            package,
            art_ids,
            json,
        } => {
            let verb = match op {
                BooleanOp::Union => "united",
                BooleanOp::Subtract => "subtracted",
                BooleanOp::Intersect => "intersected",
                BooleanOp::Exclude => "excluded",
            };
            edit(&package, events, json, true, verb, |s| {
                s.art_boolean(op, &art_ids).map(|r| vec![r])
            })
        }
        BooleanAction::Compound {
            action:
                CompoundAction::Make {
                    package,
                    art_ids,
                    fill_rule,
                    json,
                },
        } => edit(&package, events, json, true, "combined", |s| {
            s.art_compound_make(&art_ids, fill_rule).map(|r| vec![r])
        }),
        BooleanAction::Compound {
            action:
                CompoundAction::Release {
                    package,
                    art_id,
                    json,
                },
        } => edit(&package, events, json, false, "released", |s| {
            s.art_compound_release(&art_id)
        }),
    }
}
