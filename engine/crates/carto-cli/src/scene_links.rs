//! Review scene dependencies before a revision-checked change.
use crate::scene_view::{Edit, Scene, Target};
use crate::{open_cli_session, save_cli_session};
use anyhow::Result;
use carto_session::scene_links::SceneLinkEdit;
use clap::Subcommand;
use serde_json::json;

#[derive(Debug, Subcommand)]
pub(crate) enum LinkAction {
    /// List the surface, other scenes sharing it, compatible replacements and view users.
    List(Scene),
    /// Copy all saved views with fresh IDs and share the existing terrain layer.
    Duplicate {
        #[command(flatten)]
        edit: Edit,
        #[arg(long)]
        name: String,
    },
    /// Remove the scene and its unlocked views, leaving the terrain intact.
    Delete(Edit),
    /// Replace the terrain layer for this scene only.
    Rebind {
        #[command(flatten)]
        edit: Edit,
        #[arg(long)]
        layer_id: String,
    },
    /// Delete one view. For the default, choose a replacement if other views exist.
    RemoveView {
        #[command(flatten)]
        target: Target,
        #[arg(long)]
        replacement: Option<String>,
    },
}

pub(crate) fn run(action: LinkAction, events: bool) -> Result<()> {
    let (target, request) = match action {
        LinkAction::List(scene) => {
            let session = open_cli_session(&scene.package)?;
            let references = session.scene_references(&scene.scene_id)?;
            let views = session.scene_views(&scene.scene_id)?;
            println!(
                "{}",
                serde_json::to_string_pretty(
                    &json!({"revision":references.revision,"references":references,"views":views.views})
                )?
            );
            return Ok(());
        }
        LinkAction::Duplicate { edit, name } => (edit, SceneLinkEdit::Duplicate { name }),
        LinkAction::Delete(edit) => (edit, SceneLinkEdit::Delete),
        LinkAction::Rebind { edit, layer_id } => (edit, SceneLinkEdit::Rebind { layer_id }),
        LinkAction::RemoveView {
            target,
            replacement,
        } => (
            target.edit,
            SceneLinkEdit::RemoveView {
                view_id: target.view_id,
                replacement,
            },
        ),
    };
    let Scene { package, scene_id } = target.scene;
    let mut session = open_cli_session(&package)?;
    let result = session.change_scene_links(&scene_id, request, target.expected_revision)?;
    save_cli_session(&mut session, &package, events)?;
    println!(
        "{}",
        json!({"scene_id":result,"revision":session.revision()})
    );
    Ok(())
}
