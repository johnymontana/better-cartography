//! Profiles are project edits. These commands never write a delivery.
use crate::{
    open_cli_session, save_cli_session,
    scene_view::{Edit, Scene},
};
use anyhow::Result;
use carto_session::scene_profile::ProfileEdit;
use clap::Subcommand;

#[derive(Debug, Subcommand)]
pub(crate) enum ProfileAction {
    /// Show settings, transfer rules, stale inputs and the current revision.
    List(Scene),
    /// Resolve all dependencies of this profile or fail with the repair needed.
    Validate {
        #[command(flatten)]
        edit: Edit,
        #[arg(long)]
        profile_id: String,
    },
    /// Add a named profile with the versioned settings object from profile list.
    Create {
        #[command(flatten)]
        edit: Edit,
        #[arg(long)]
        name: String,
        #[arg(long)]
        settings: String,
    },
    /// Save reviewed inputs or change settings without changing the profile UUID.
    Update {
        #[command(flatten)]
        edit: Edit,
        #[arg(long)]
        profile_id: String,
        #[arg(long)]
        name: String,
        #[arg(long)]
        settings: String,
    },
    Duplicate {
        #[command(flatten)]
        edit: Edit,
        #[arg(long)]
        profile_id: String,
        #[arg(long)]
        name: String,
    },
    Delete {
        #[command(flatten)]
        edit: Edit,
        #[arg(long)]
        profile_id: String,
    },
}
pub(crate) fn run(action: ProfileAction, events: bool) -> Result<()> {
    let (edit, request) = match action {
        ProfileAction::List(scene) => {
            let s = open_cli_session(&scene.package)?;
            println!(
                "{}",
                serde_json::to_string_pretty(&s.scene_profiles(&scene.scene_id)?)?
            );
            return Ok(());
        }
        ProfileAction::Validate { edit, profile_id } => {
            let s = open_cli_session(&edit.scene.package)?;
            let value =
                s.resolve_scene_profile(&edit.scene.scene_id, &profile_id, edit.expected_revision)?;
            println!("{}", serde_json::to_string_pretty(&value)?);
            return Ok(());
        }
        ProfileAction::Create {
            edit,
            name,
            settings,
        } => (
            edit,
            ProfileEdit::Create {
                name,
                settings: serde_json::from_str(&settings)?,
            },
        ),
        ProfileAction::Update {
            edit,
            profile_id,
            name,
            settings,
        } => (
            edit,
            ProfileEdit::Update {
                id: profile_id.parse()?,
                name,
                settings: serde_json::from_str(&settings)?,
            },
        ),
        ProfileAction::Duplicate {
            edit,
            profile_id,
            name,
        } => (
            edit,
            ProfileEdit::Duplicate {
                id: profile_id.parse()?,
                name,
            },
        ),
        ProfileAction::Delete { edit, profile_id } => (
            edit,
            ProfileEdit::Delete {
                id: profile_id.parse()?,
            },
        ),
    };
    let mut s = open_cli_session(&edit.scene.package)?;
    let id = s.edit_scene_profile(&edit.scene.scene_id, request, edit.expected_revision)?;
    if s.revision() != edit.expected_revision {
        save_cli_session(&mut s, &edit.scene.package, events)?;
    }
    println!(
        "{}",
        serde_json::json!({"profile_id":id,"revision":s.revision()})
    );
    Ok(())
}
