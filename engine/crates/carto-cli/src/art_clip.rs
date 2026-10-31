//! `carto art clip make|release` (#879): make a group of a package's page
//! artwork a clipping group, its other children drawn only inside one
//! child's outline, and release it, through `Session::art_clip_make` and
//! `art_clip_release`. Each is one undo step; a missing or locked node (or
//! one in a locked group, named in the message) refuses the edit without
//! touching the package. `--json` prints the group's `ArtRecord` exactly,
//! as `Engine.art_clip_make` and `art_clip_release` and the `art.clip.add`
//! and `art.clip.remove` rows return it.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use carto_core::art::ArtId;
use carto_session::{ArtRecord, Session, SessionError};
use clap::Subcommand;

use crate::{open_cli_session, save_cli_session};

#[derive(Subcommand, Debug)]
pub(crate) enum ClipAction {
    /// Clip a group by one of its children, a rectangle or path directly in
    /// it (`--by`, the topmost child when omitted), as one undo step: the
    /// other children draw only inside its outline, which itself is not
    /// drawn. Prints the group's `art list` line.
    Make {
        package: PathBuf,
        /// The group's id, as `art list` prints it.
        group: String,
        /// The id of the rectangle or path that clips.
        #[arg(long)]
        by: Option<String>,
        /// Print the group's `ArtRecord` JSON instead.
        #[arg(long)]
        json: bool,
    },
    /// Release a group's clip, as one undo step: every child draws again.
    /// Prints the group's `art list` line.
    Release {
        package: PathBuf,
        /// The group's id, as `art list` prints it.
        group: String,
        #[arg(long)]
        json: bool,
    },
}

/// ` clip <id>` after a clipping group's geometry in `carto art list`;
/// nothing for a group without a clip.
pub(crate) fn geometry(clip: Option<ArtId>) -> String {
    clip.map_or(String::new(), |id| format!(" clip {id}"))
}

/// Run one edit on the package and save it when it committed: print the
/// group's `art list` line after `verb` (or `unchanged`), or its JSON.
fn edit(
    package: &Path,
    events: bool,
    json: bool,
    verb: &str,
    run: impl FnOnce(&mut Session) -> Result<ArtRecord, SessionError>,
) -> Result<()> {
    let mut s = open_cli_session(package)?;
    let revision = s.revision();
    let record = run(&mut s).context("changing the artwork; the package is unchanged")?;
    let changed = s.revision() != revision;
    if changed {
        save_cli_session(&mut s, package, events)?;
    }
    if json {
        println!("{}", serde_json::to_string(&record)?);
    } else {
        let word = if changed { verb } else { "unchanged" };
        println!("{word} {}", crate::art::art_line(&record));
    }
    Ok(())
}

pub(crate) fn run(action: ClipAction, events: bool) -> Result<()> {
    match action {
        ClipAction::Make {
            package,
            group,
            by,
            json,
        } => edit(&package, events, json, "clipped", |s| {
            s.art_clip_make(&group, by.as_deref())
        }),
        ClipAction::Release {
            package,
            group,
            json,
        } => edit(&package, events, json, "released", |s| {
            s.art_clip_release(&group)
        }),
    }
}
