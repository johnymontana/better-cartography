//! Named terrain scenes. Only successful edits write the supplied package.
use std::path::PathBuf;

use anyhow::Result;
use carto_session::Bbox;
use clap::Subcommand;

use crate::{open_cli_session, parse_extent, save_cli_session};

#[derive(Debug, Subcommand)]
pub(crate) enum SceneAction {
    /// Print scenes, available terrain sources and the document revision as JSON.
    List { package: PathBuf },
    /// Add a named scene to this package using an existing terrain layer.
    Create {
        package: PathBuf,
        /// Terrain layer UUID from 'scene list'.
        #[arg(long)]
        layer_id: String,
        #[arg(long)]
        name: String,
        /// minx,miny,maxx,maxy in metres in the terrain processing CRS.
        /// Omit to use the full grid.
        #[arg(long, value_parser = parse_extent, allow_hyphen_values = true)]
        crop: Option<Bbox>,
        /// N in 1:N. Defaults to the source terrain's scale.
        #[arg(long)]
        style_scale_denominator: Option<f64>,
        /// Document revision from 'scene list'.
        #[arg(long)]
        expected_revision: u64,
    },
    /// Change only the name of an existing scene.
    Rename {
        package: PathBuf,
        /// Scene UUID from 'scene list'.
        #[arg(long)]
        scene_id: String,
        #[arg(long)]
        name: String,
        /// Document revision from 'scene list'.
        #[arg(long)]
        expected_revision: u64,
    },
}

pub(crate) fn run(action: SceneAction, events: bool) -> Result<()> {
    let session = match action {
        SceneAction::List { package } => open_cli_session(&package)?,
        SceneAction::Create {
            package,
            layer_id,
            name,
            crop,
            style_scale_denominator,
            expected_revision,
        } => {
            let mut session = open_cli_session(&package)?;
            session.create_terrain_scene(
                &layer_id,
                &name,
                crop,
                style_scale_denominator,
                expected_revision,
            )?;
            save_cli_session(&mut session, &package, events)?;
            session
        }
        SceneAction::Rename {
            package,
            scene_id,
            name,
            expected_revision,
        } => {
            let mut session = open_cli_session(&package)?;
            if session.rename_terrain_scene(&scene_id, &name, expected_revision)? {
                save_cli_session(&mut session, &package, events)?;
            }
            session
        }
    };
    println!(
        "{}",
        serde_json::to_string_pretty(&session.terrain_scenes())?
    );
    Ok(())
}
