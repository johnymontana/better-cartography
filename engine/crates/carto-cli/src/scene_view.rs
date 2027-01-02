//! Saved cameras share one contract with Studio and controlled local edits.
use crate::{open_cli_session, save_cli_session};
use anyhow::{Context, Result};
use carto_core::scene_view::{ScenePose, ViewEdit};
use carto_session::scene_view::SceneViewSummary;
use clap::{Args, Subcommand};
use std::path::PathBuf;

#[derive(Debug, Args)]
pub(crate) struct Scene {
    pub(crate) package: PathBuf,
    /// Stable scene UUID from 'scene list'.
    #[arg(long)]
    pub(crate) scene_id: String,
}
#[derive(Debug, Args)]
// Keep this flattened group distinct from the scene feature edit command.
#[group(id = "SceneEditArguments")]
pub(crate) struct Edit {
    #[command(flatten)]
    pub(crate) scene: Scene,
    /// Top-level document revision from 'scene view list'.
    #[arg(long)]
    pub(crate) expected_revision: u64,
}
#[derive(Debug, Args)]
pub(crate) struct Target {
    #[command(flatten)]
    pub(crate) edit: Edit,
    /// Stable saved view UUID in this scene.
    #[arg(long)]
    pub(crate) view_id: String,
}

#[derive(Debug, Subcommand)]
pub(crate) enum ViewAction {
    /// Print the document revision, views, reset destination and consumers.
    List(Scene),
    /// Save a new view. The first view is the default for camera reset.
    Save {
        #[command(flatten)]
        edit: Edit,
        #[arg(long)]
        name: String,
        /// Inline ScenePose JSON with camera, show_colors and optional crop.
        #[arg(long)]
        pose: String,
    },
    /// Create an independent view at the selected view's current camera.
    Duplicate {
        #[command(flatten)]
        target: Target,
        #[arg(long)]
        name: String,
    },
    /// Change the view's name, preserving its UUID and camera.
    Rename {
        #[command(flatten)]
        target: Target,
        #[arg(long)]
        name: String,
    },
    /// Replace the pose after reviewing consumers in 'scene view list'.
    Update {
        #[command(flatten)]
        target: Target,
        /// Inline ScenePose JSON with camera, show_colors and optional crop.
        #[arg(long)]
        pose: String,
    },
    /// Restore a view's original camera, crop and visibility.
    Reset(Target),
    /// Select the destination for Reset Camera.
    Default(Target),
    /// Lock or unlock this saved view.
    Lock {
        #[command(flatten)]
        target: Target,
        #[arg(long, required = true, action = clap::ArgAction::Set)]
        locked: bool,
    },
}

fn parse(json: &str) -> Result<ScenePose> {
    serde_json::from_str(json)
        .context("expected ScenePose JSON with camera, show_colors and optional crop")
}

pub(crate) fn run(action: ViewAction, events: bool) -> Result<()> {
    let (target, request) = match action {
        ViewAction::List(scene) => {
            let session = open_cli_session(&scene.package)?;
            println!(
                "{}",
                serde_json::to_string_pretty(&session.scene_views(&scene.scene_id)?)?
            );
            return Ok(());
        }
        ViewAction::Save { edit, name, pose } => (
            edit,
            ViewEdit::Save {
                name,
                pose: parse(&pose)?,
            },
        ),
        ViewAction::Duplicate { target, name } => (
            target.edit,
            ViewEdit::Duplicate {
                id: SceneViewSummary::parse_id(&target.view_id)?,
                name,
            },
        ),
        ViewAction::Rename { target, name } => (
            target.edit,
            ViewEdit::Rename {
                id: SceneViewSummary::parse_id(&target.view_id)?,
                name,
            },
        ),
        ViewAction::Update { target, pose } => (
            target.edit,
            ViewEdit::Update {
                id: SceneViewSummary::parse_id(&target.view_id)?,
                pose: parse(&pose)?,
            },
        ),
        ViewAction::Reset(target) => (
            target.edit,
            ViewEdit::Reset {
                id: SceneViewSummary::parse_id(&target.view_id)?,
            },
        ),
        ViewAction::Default(target) => (
            target.edit,
            ViewEdit::MakeDefault {
                id: SceneViewSummary::parse_id(&target.view_id)?,
            },
        ),
        ViewAction::Lock { target, locked } => (
            target.edit,
            ViewEdit::Lock {
                id: SceneViewSummary::parse_id(&target.view_id)?,
                locked,
            },
        ),
    };
    let Scene { package, scene_id } = target.scene;
    let mut session = open_cli_session(&package)?;
    if session
        .edit_scene_view(&scene_id, request, target.expected_revision)?
        .is_some()
    {
        save_cli_session(&mut session, &package, events)?;
    }
    println!(
        "{}",
        serde_json::to_string_pretty(&session.scene_views(&scene_id)?)?
    );
    Ok(())
}
