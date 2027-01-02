//! Page-local terrain frame edits. Every command prints the resolved pose.
use crate::{
    open_cli_session,
    page::{parse_length_pair, resolve_page},
    save_cli_session,
    scene_view::Target,
};
use anyhow::Result;
use carto_session::terrain_frame::TerrainFrameSpec;
use clap::Subcommand;
use std::path::PathBuf;

#[derive(Debug, Subcommand)]
pub(crate) enum Action {
    /// Insert a linked terrain view on a page. Length pairs use points, mm or inches.
    Add {
        #[command(flatten)]
        target: Target,
        /// Page UUID or one-based page number.
        #[arg(long)]
        page: String,
        /// Top-left page position, x,y.
        #[arg(long,value_parser = parse_length_pair, allow_hyphen_values=true)]
        at: [f64; 2],
        /// Page width,height.
        #[arg(long,value_parser = parse_length_pair)]
        size: [f64; 2],
        /// Copy a map frame's current extent on this page into a local camera once.
        #[arg(long)]
        copy_map_id: Option<String>,
    },
    /// Resolve saved view, local camera and missing links without changing the document.
    Get {
        package: PathBuf,
        #[arg(long)]
        art_id: String,
    },
    /// Set this frame's required landmarks for Final. Use --clear to remove the requirement.
    SetRequirements {
        package: PathBuf,
        #[arg(long)]
        art_id: String,
        #[arg(
            long = "feature-id",
            conflicts_with = "clear",
            required_unless_present = "clear"
        )]
        feature_ids: Vec<String>,
        #[arg(long)]
        clear: bool,
        #[arg(long)]
        expected_revision: u64,
    },
    /// Compare up to eight required landmarks at the current and alternative bearings without editing the frame.
    Compare {
        package: PathBuf,
        #[arg(long)]
        art_id: String,
        /// One scene feature UUID per flag, from scene feature list.
        #[arg(long = "feature-id", required = true)]
        feature_ids: Vec<String>,
        #[arg(long)]
        expected_revision: u64,
    },
    /// Inspect visible runs, gaps, and ground lengths of one to eight required route features.
    Routes {
        package: PathBuf,
        #[arg(long)]
        art_id: String,
        /// One scene feature UUID per flag, from scene feature list.
        #[arg(long = "feature-id", required = true)]
        feature_ids: Vec<String>,
        #[arg(long)]
        expected_revision: u64,
    },
    /// Inspect saved wording, leader approvals, suggested anchors, obstacles and unlinked labels.
    Labels {
        package: PathBuf,
        #[arg(long)]
        art_id: String,
        #[arg(long)]
        expected_revision: u64,
    },
    /// Change one label on this frame. Approvals require the exact displayed anchor.
    SetLabel {
        package: PathBuf,
        #[arg(long)]
        art_id: String,
        #[arg(long)]
        expected_revision: u64,
        /// Tagged JSON. Actions are pin, approve, reset, suppress, relink or detach.
        #[arg(long)]
        edit: String,
    },
    /// Apply a local camera or resume the supplied saved view with --inherit.
    Set {
        #[command(flatten)]
        target: Target,
        #[arg(long)]
        art_id: String,
        /// Inline SceneCamera JSON, independent of later edits to the saved camera.
        #[arg(long, conflicts_with = "inherit", required_unless_present = "inherit")]
        camera: Option<String>,
        /// Clear the local override, including when relinking the frame.
        #[arg(long)]
        inherit: bool,
    },
}

pub(crate) fn run(action: Action, events: bool) -> Result<()> {
    let info = match action {
        Action::SetRequirements {
            package,
            art_id,
            feature_ids,
            expected_revision,
            ..
        } => {
            let mut session = open_cli_session(&package)?;
            let info =
                session.set_terrain_requirements(&art_id, &feature_ids, expected_revision)?;
            if info.revision != expected_revision {
                save_cli_session(&mut session, &package, events)?;
            }
            info
        }
        Action::Compare {
            package,
            art_id,
            feature_ids,
            expected_revision,
        } => {
            let session = open_cli_session(&package)?;
            let control = carto_session::terrain::TerrainReadControl::new(256 << 20)?;
            let comparison =
                session.compare_terrain_frame(&art_id, &feature_ids, expected_revision, control)?;
            println!("{}", serde_json::to_string_pretty(&comparison)?);
            return Ok(());
        }
        Action::Routes {
            package,
            art_id,
            feature_ids,
            expected_revision,
        } => {
            let session = open_cli_session(&package)?;
            let control = carto_session::terrain::TerrainReadControl::new(256 << 20)?;
            let report = session.inspect_terrain_routes(
                &art_id,
                &feature_ids,
                expected_revision,
                control,
            )?;
            println!("{}", serde_json::to_string_pretty(&report)?);
            return Ok(());
        }
        Action::Labels {
            package,
            art_id,
            expected_revision,
        } => {
            let session = open_cli_session(&package)?;
            let control = carto_session::terrain::TerrainReadControl::new(
                carto_session::terrain_proof::PROOF_MEMORY_BYTES,
            )?;
            let review = session.review_terrain_labels(&art_id, expected_revision, control)?;
            println!("{}", serde_json::to_string_pretty(&review)?);
            return Ok(());
        }
        Action::SetLabel {
            package,
            art_id,
            expected_revision,
            edit,
        } => {
            let mut session = open_cli_session(&package)?;
            let changed = session.set_terrain_label(
                &art_id,
                serde_json::from_str(&edit)?,
                expected_revision,
            )?;
            if changed {
                save_cli_session(&mut session, &package, events)?;
            }
            println!(
                "{}",
                serde_json::json!({"changed":changed,"revision":session.revision()})
            );
            return Ok(());
        }
        Action::Get { package, art_id } => open_cli_session(&package)?.terrain_frame(&art_id)?,
        Action::Add {
            target,
            page,
            at: [x, y],
            size: [width, height],
            copy_map_id,
        } => {
            let package = target.edit.scene.package;
            let mut session = open_cli_session(&package)?;
            let page_id = resolve_page(&session, &page)?;
            let frame = TerrainFrameSpec {
                x,
                y,
                width,
                height,
                scene_id: target.edit.scene.scene_id,
                view_id: target.view_id,
                copy_map_id,
            };
            let info = session.add_terrain_frame(&page_id, frame, target.edit.expected_revision)?;
            save_cli_session(&mut session, &package, events)?;
            info
        }
        Action::Set {
            target,
            art_id,
            camera,
            inherit: _,
        } => {
            let package = target.edit.scene.package;
            let mut session = open_cli_session(&package)?;
            let camera = camera.as_deref().map(serde_json::from_str).transpose()?;
            let before = session.revision();
            let info = session.set_terrain_frame(
                &art_id,
                &target.edit.scene.scene_id,
                &target.view_id,
                camera,
                target.edit.expected_revision,
            )?;
            if session.revision() != before {
                save_cli_session(&mut session, &package, events)?;
            }
            info
        }
    };
    println!("{}", serde_json::to_string_pretty(&info)?);
    Ok(())
}

#[cfg(test)]
mod tests {
    use crate::Cli;
    use clap::Parser;

    #[test]
    fn terrain_frame_compare_requires_targets_and_revision() {
        let mut args = vec![
            "carto",
            "art",
            "terrain-frame",
            "compare",
            "test.bcarto",
            "--art-id",
            "frame",
        ];
        assert!(Cli::try_parse_from(&args).is_err());
        args.extend(["--expected-revision", "7"]);
        assert!(Cli::try_parse_from(&args).is_err());
        args.extend(["--feature-id", "first", "--feature-id", "second"]);
        Cli::try_parse_from(&args).unwrap();
        args[3] = "routes";
        Cli::try_parse_from(&args).unwrap();
        args.push("--inherit");
        assert!(Cli::try_parse_from(&args).is_err());
    }

    #[test]
    fn terrain_frame_cli_requires_an_explicit_local_or_shared_camera() {
        let parse = |args: &[&str]| {
            Cli::try_parse_from(
                ["carto", "art", "terrain-frame"]
                    .into_iter()
                    .chain(args.iter().copied()),
            )
            .is_ok()
        };
        assert!(parse(&["get", "layout.bcarto", "--art-id", "frame"]));
        assert!(parse(&[
            "add",
            "layout.bcarto",
            "--scene-id",
            "scene",
            "--view-id",
            "view",
            "--expected-revision",
            "4",
            "--at",
            "1mm,2mm",
            "--size",
            "100pt,50pt",
            "--page",
            "1",
            "--copy-map-id",
            "plan"
        ]));
        let mut args = vec![
            "set",
            "layout.bcarto",
            "--art-id",
            "frame",
            "--scene-id",
            "scene",
            "--view-id",
            "view",
            "--expected-revision",
            "5",
        ];
        assert!(!parse(&args));
        args.push("--inherit");
        assert!(parse(&args));
        args.extend(["--camera", "{}"]);
        assert!(!parse(&args));
    }
}
