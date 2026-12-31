use crate::{
    open_cli_session, save_cli_session,
    scene_view::{Edit, Scene},
};
use anyhow::Result;
use carto_session::scene_repair::{FeatureAddress, RepairRequest};
use clap::{Args, Subcommand};

#[derive(Debug, Args)]
pub(crate) struct Choice {
    #[arg(long)]
    feature_id: String,
    #[arg(long,requires_all=["key_column","key"], conflicts_with="suppress")]
    layer_id: Option<String>,
    #[arg(long, requires = "layer_id")]
    key_column: Option<String>,
    #[arg(long, requires = "layer_id")]
    key: Option<String>,
    #[arg(long)]
    suppress: bool,
}
impl From<Choice> for RepairRequest {
    fn from(c: Choice) -> Self {
        Self {
            feature_id: c.feature_id,
            suppress: c.suppress,
            replacement: c.layer_id.zip(c.key_column).zip(c.key).map(
                |((layer_id, key_column), key)| FeatureAddress {
                    layer_id,
                    key_column,
                    key,
                },
            ),
        }
    }
}
#[derive(Debug, Subcommand)]
pub(crate) enum RepairAction {
    /// Inspect the current key or an explicit replacement without changing the document.
    Review {
        #[command(flatten)]
        scene: Scene,
        #[command(flatten)]
        choice: Choice,
    },
    /// Accept the exact feature change returned by review.
    Apply {
        #[command(flatten)]
        edit: Edit,
        #[command(flatten)]
        choice: Choice,
        #[arg(long)]
        signature: String,
    },
}

pub(crate) fn run(action: RepairAction, events: bool) -> Result<()> {
    match action {
        RepairAction::Review { scene, choice } => {
            let session = open_cli_session(&scene.package)?;
            let result = session.review_scene_repair(&scene.scene_id, choice.into())?;
            println!("{}", serde_json::to_string_pretty(&result)?);
        }
        RepairAction::Apply {
            edit,
            choice,
            signature,
        } => {
            let Scene { package, scene_id } = edit.scene;
            let mut session = open_cli_session(&package)?;
            let changed = session.apply_scene_repair(
                &scene_id,
                choice.into(),
                &signature,
                edit.expected_revision,
            )?;
            if changed {
                save_cli_session(&mut session, &package, events)?;
            }
            println!(
                "{}",
                serde_json::json!({"changed":changed,"revision":session.revision()})
            );
        }
    }
    Ok(())
}
