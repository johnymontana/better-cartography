use crate::{
    open_cli_session, save_cli_session,
    scene_view::{Edit, Scene},
};
use anyhow::Result;
use clap::Subcommand;

#[derive(Debug, Subcommand)]
pub(crate) enum FeatureAction {
    /// Show selected objects, candidate layers and the document revision.
    List(Scene),
    /// Apply one add, move, height, visible or remove operation.
    Edit {
        #[command(flatten)]
        target: Edit,
        /// JSON such as {"action":"add","layer_id":"…","key_column":"code","key":"peak","height":{"mode":"relative","metres":10}}.
        #[arg(long)]
        edit: String,
    },
}

pub(crate) fn run(action: FeatureAction, events: bool) -> Result<()> {
    let (session, scene_id) = match action {
        FeatureAction::List(scene) => (open_cli_session(&scene.package)?, scene.scene_id),
        FeatureAction::Edit { target, edit } => {
            let Scene { package, scene_id } = target.scene;
            let mut session = open_cli_session(&package)?;
            if session.edit_scene_feature(
                &scene_id,
                serde_json::from_str(&edit)?,
                target.expected_revision,
            )? {
                save_cli_session(&mut session, &package, events)?;
            }
            (session, scene_id)
        }
    };
    println!(
        "{}",
        serde_json::to_string_pretty(&session.scene_features(&scene_id)?)?
    );
    Ok(())
}
