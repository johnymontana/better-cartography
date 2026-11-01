//! `carto art mask make|set|release` (#882): make a group of a package's
//! page artwork a masked group, its other children drawn through one
//! child's luminance or alpha (inverted on request), change the mask and
//! release it, through `Session::art_mask_make`, `art_mask_set` and
//! `art_mask_release`. Each is one undo step; a missing or locked node (or
//! one in a locked group, named in the message) refuses the edit without
//! touching the package. `--json` prints the group's `ArtRecord` exactly,
//! as `Engine.art_mask_*` and the `art.mask.add`, `art.mask.set` and
//! `art.mask.remove` rows return it.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use carto_core::art::{GroupMask, MaskKind};
use carto_session::{ArtRecord, Session, SessionError};
use clap::{Args, Subcommand};

use crate::{open_cli_session, save_cli_session};

/// `--luminance` or `--alpha`.
#[derive(Args, Debug)]
#[group(multiple = false)]
pub(crate) struct KindFlags {
    /// Mask by luminance: white keeps, black hides (the default for make).
    #[arg(long)]
    luminance: bool,
    /// Mask by alpha: anything opaque keeps, whatever its colour.
    #[arg(long)]
    alpha: bool,
}

impl KindFlags {
    fn kind(&self) -> Option<MaskKind> {
        if self.alpha {
            Some(MaskKind::Alpha)
        } else if self.luminance {
            Some(MaskKind::Luminance)
        } else {
            None
        }
    }
}

#[derive(Subcommand, Debug)]
pub(crate) enum MaskAction {
    /// Mask a group by one of its children (`--by`, the topmost child when
    /// omitted; any item directly in it but a map frame or a scale bar), as
    /// one undo step:
    /// the other children draw through its luminance (`--luminance`, the
    /// default) or alpha (`--alpha`), inverted with `--invert`, and it is
    /// not drawn itself. It clips (hides what it does not cover) unless
    /// `--no-clip`, when a luminance mask keeps it. Prints the group's
    /// `art list` line.
    Make {
        package: PathBuf,
        /// The group's id, as `art list` prints it.
        group: String,
        /// The id of the item that masks.
        #[arg(long)]
        by: Option<String>,
        #[command(flatten)]
        kind: KindFlags,
        /// Keep what the mask does not cover and hide what it does.
        #[arg(long)]
        invert: bool,
        /// Keep what a luminance mask does not cover (Illustrator's Clip
        /// unchecked); an alpha mask always clips.
        #[arg(long)]
        no_clip: bool,
        /// Print the group's `ArtRecord` JSON instead.
        #[arg(long)]
        json: bool,
    },
    /// Change a group's mask, as one undo step: `--luminance` or `--alpha`,
    /// `--invert` or `--no-invert`, `--clip` or `--no-clip`; what is not
    /// given is kept.
    Set {
        package: PathBuf,
        /// The group's id, as `art list` prints it.
        group: String,
        #[command(flatten)]
        kind: KindFlags,
        /// Invert the mask.
        #[arg(long, conflicts_with = "no_invert")]
        invert: bool,
        /// Stop inverting the mask.
        #[arg(long)]
        no_invert: bool,
        /// Hide what the mask does not cover.
        #[arg(long, conflicts_with = "no_clip")]
        clip: bool,
        /// Keep what a luminance mask does not cover.
        #[arg(long)]
        no_clip: bool,
        #[arg(long)]
        json: bool,
    },
    /// Release a group's mask, as one undo step: every child draws again.
    /// Prints the group's `art list` line.
    Release {
        package: PathBuf,
        /// The group's id, as `art list` prints it.
        group: String,
        #[arg(long)]
        json: bool,
    },
}

/// ` mask <id> luminance[ inverted][ unclipped]` after a masked group's
/// geometry in `carto art list`; nothing for a group without a mask.
pub(crate) fn geometry(mask: Option<&GroupMask>) -> String {
    mask.map_or(String::new(), |m| {
        let inverted = if m.invert { " inverted" } else { "" };
        let unclipped = if m.clip { "" } else { " unclipped" };
        format!(" mask {} {}{inverted}{unclipped}", m.by, m.kind.name())
    })
}

/// `Some(true)` for `--yes`, `Some(false)` for `--no`, `None` for neither.
fn either(yes: bool, no: bool) -> Option<bool> {
    match (yes, no) {
        (true, _) => Some(true),
        (_, true) => Some(false),
        _ => None,
    }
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

pub(crate) fn run(action: MaskAction, events: bool) -> Result<()> {
    match action {
        MaskAction::Make {
            package,
            group,
            by,
            kind,
            invert,
            no_clip,
            json,
        } => edit(&package, events, json, "masked", |s| {
            s.art_mask_make(
                &group,
                by.as_deref(),
                kind.kind().unwrap_or_default(),
                invert,
                !no_clip,
            )
        }),
        MaskAction::Set {
            package,
            group,
            kind,
            invert,
            no_invert,
            clip,
            no_clip,
            json,
        } => edit(&package, events, json, "changed", |s| {
            s.art_mask_set(
                &group,
                kind.kind(),
                either(invert, no_invert),
                either(clip, no_clip),
            )
        }),
        MaskAction::Release {
            package,
            group,
            json,
        } => edit(&package, events, json, "released", |s| {
            s.art_mask_release(&group)
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use carto_core::art::ArtId;

    #[test]
    fn list_suffix_names_the_mask() {
        let by = ArtId::new();
        assert_eq!(geometry(None), "");
        let mask = GroupMask::new(by, MaskKind::Luminance, true);
        assert_eq!(
            geometry(Some(&mask)),
            format!(" mask {by} luminance inverted")
        );
        let mask = GroupMask {
            kind: MaskKind::Alpha,
            invert: false,
            ..mask
        };
        assert_eq!(geometry(Some(&mask)), format!(" mask {by} alpha"));
        let mask = GroupMask {
            kind: MaskKind::Luminance,
            clip: false,
            ..mask
        };
        assert_eq!(
            geometry(Some(&mask)),
            format!(" mask {by} luminance unclipped")
        );
    }
}
