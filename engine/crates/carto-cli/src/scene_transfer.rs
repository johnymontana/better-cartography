//! Review exact per-layer losses and author attestations without a build.
use crate::{open_cli_session, scene_view::Edit};
use anyhow::Result;
use carto_session::scene_transfer::TransferApproval;
use clap::{Args, Subcommand};

#[derive(Debug, Args)]
pub(crate) struct Selection {
    #[command(flatten)]
    edit: Edit,
    #[arg(long)]
    profile_id: String,
    /// Select baked or relightable for a material-specific GLB review.
    #[arg(long)]
    material: Option<carto_session::scene_glb::GlbMaterial>,
    /// Artist kit options as JSON booleans (geographic, height, normals, occlusion, camera, annotations). Use {} for defaults.
    #[arg(long, conflicts_with = "material")]
    kit: Option<String>,
}

#[derive(Debug, Subcommand)]
pub(crate) enum TransferAction {
    /// Show private layer details, blockers, exclusions and a blank approval template.
    Plan(Selection),
    /// Check the reviewed template against these exact inputs and print only public credits.
    Check {
        #[command(flatten)]
        selection: Selection,
        /// Inline JSON from plan.template with the author's confirmations and safe local credits.
        #[arg(long)]
        approval: String,
    },
}

pub(crate) fn run(action: TransferAction) -> Result<()> {
    let (
        Selection {
            edit,
            profile_id,
            material,
            kit,
        },
        review,
    ) = match action {
        TransferAction::Plan(s) => (s, None),
        TransferAction::Check {
            selection,
            approval,
        } => (
            selection,
            Some(serde_json::from_str::<TransferApproval>(&approval)?),
        ),
    };
    let session = open_cli_session(&edit.scene.package)?;
    let id = &edit.scene.scene_id;
    let revision = edit.expected_revision;
    let json = if let Some(options) = kit {
        let options = serde_json::from_str(&options)?;
        match review {
            Some(approval) => serde_json::to_string_pretty(&session.authorize_scene_kit(
                id,
                &profile_id,
                revision,
                options,
                &approval,
            )?)?,
            None => serde_json::to_string_pretty(&session.scene_kit_plan(
                id,
                &profile_id,
                revision,
                options,
            )?)?,
        }
    } else if let Some(approval) = review {
        let checked = match material {
            Some(mode) => {
                session.authorize_scene_material(id, &profile_id, revision, mode, &approval)?
            }
            None => session.authorize_scene_transfer(id, &profile_id, revision, &approval)?,
        };
        serde_json::to_string_pretty(&checked.manifest)?
    } else if let Some(mode) = material {
        serde_json::to_string_pretty(&session.scene_material_plan(
            id,
            &profile_id,
            revision,
            mode,
        )?)?
    } else {
        serde_json::to_string_pretty(&session.scene_transfer_plan(id, &profile_id, revision)?)?
    };
    println!("{json}");
    Ok(())
}
