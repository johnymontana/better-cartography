//! Typed JSON is deserialized into the same session contracts used by native
//! controls. Only successful mutations reach the explicit package save below.
use anyhow::{Context, Result, bail};
use carto_session::{Session, terrain::*};
use clap::{Args, Subcommand};
use std::{
    io::Read,
    path::{Path, PathBuf},
};

#[derive(Args)]
pub struct ProjectArgs {
    package: PathBuf,
    #[command(subcommand)]
    action: ProjectAction,
}

#[derive(Subcommand)]
enum ProjectAction {
    /// Prepare sources without mutation, then add one layer and save the package.
    Add {
        #[arg(long)]
        spec: PathBuf,
        #[arg(long, default_value = "Terrain")]
        name: String,
    },
    /// Show durable terrain metadata and structural diagnostics.
    Show {
        layer: String,
    },
    /// Describe stable mask definitions; --verify prepares their current vector dependencies without mutation.
    Masks {
        layer: String,
        #[arg(long)]
        verify: bool,
    },
    /// Validate one terrain document. Does not save or refresh its sources.
    Validate {
        layer: String,
    },
    Remove {
        layer: String,
    },
    /// Replace a complete typed pipeline from JSON after validation.
    Pipeline {
        layer: String,
        file: PathBuf,
    },
    /// Replace one typed node from JSON, retaining its stable ID.
    Node {
        layer: String,
        file: PathBuf,
    },
    /// Change authoring order, without rewiring graph connections.
    Reorder {
        layer: String,
        #[arg(required = true)]
        nodes: Vec<String>,
    },
    /// Enable/disable a node; a type-changing bypass must be supplied explicitly.
    Enable {
        layer: String,
        node: String,
        #[arg(action = clap::ArgAction::Set)]
        enabled: bool,
        #[arg(long)]
        bypass: Option<PathBuf>,
    },
    Scale {
        layer: String,
        denominator: f64,
    },
    Presets,
    /// Save the current layer's settings as a project-scoped preset.
    PresetSave {
        layer: String,
        name: String,
    },
    /// Import one complete typed preset from JSON.
    PresetPut {
        file: PathBuf,
    },
    PresetRemove {
        name: String,
    },
    /// Apply versioned built-in starter settings through the shared undoable command.
    PresetBuiltin {
        layer: String,
        name: String,
    },
    PresetApply {
        layer: String,
        name: String,
    },
}

fn json(path: &Path) -> Result<serde_json::Value> {
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .with_context(|| format!("reading {}", path.display()))?
        .take(4 * 1024 * 1024 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() > 4 * 1024 * 1024 {
        bail!("terrain specification exceeds 4 MiB");
    }
    serde_json::from_slice(&bytes).with_context(|| format!("decoding {}", path.display()))
}
fn node_id(text: String) -> Result<TerrainNodeId> {
    serde_json::from_value(serde_json::Value::String(text)).context("invalid terrain node ID")
}

pub fn run(args: ProjectArgs) -> Result<()> {
    let mut session = Session::open_package(&args.package).context("opening terrain project")?;
    let mut added_layer = None;
    let changed = match args.action {
        ProjectAction::Add { spec, name } => {
            let spec: TerrainImportSpec = serde_json::from_value(json(&spec)?)?;
            let snapshot = session
                .snapshot_terrain_import(spec, TerrainReadControl::new(128 * 1024 * 1024)?)?;
            let prepared = snapshot
                .prepare()
                .context("preparing terrain without changing the project")?;
            let layer = session.commit_terrain_import(prepared, &name)?;
            added_layer = Some(layer.id);
            true
        }
        ProjectAction::Show { layer } => {
            println!(
                "{}",
                serde_json::to_string_pretty(&session.terrain_summary(&layer)?)?
            );
            false
        }
        ProjectAction::Masks { layer, verify } => {
            println!(
                "{}",
                serde_json::to_string_pretty(&session.terrain_mask_metadata(&layer)?)?
            );
            if verify {
                let control = TerrainReadControl::new(128 * 1024 * 1024)?;
                let prepared = session.snapshot_terrain_masks(&layer)?.prepare(&control)?;
                if session.terrain_masks_publication(&prepared)?
                    != carto_session::terrain_masks::TerrainMaskPublication::Ready
                {
                    bail!("mask dependencies changed during verification; retry");
                }
                println!(
                    "{}",
                    serde_json::to_string_pretty(&prepared.dependencies())?
                );
            }
            false
        }
        ProjectAction::Validate { layer } => {
            let document = session.terrain_document(&layer)?;
            let diagnostics = Session::validate_terrain_document(&document);
            if !diagnostics.is_empty() {
                bail!(
                    "{}",
                    diagnostics
                        .iter()
                        .map(ToString::to_string)
                        .collect::<Vec<_>>()
                        .join("; ")
                );
            }
            println!("Terrain document is structurally valid");
            false
        }
        ProjectAction::Remove { layer } => {
            session.remove_terrain_layer(&layer)?;
            true
        }
        ProjectAction::Pipeline { layer, file } => {
            session.set_terrain_pipeline(&layer, serde_json::from_value(json(&file)?)?)?
        }
        ProjectAction::Node { layer, file } => {
            session.set_terrain_node(&layer, serde_json::from_value(json(&file)?)?)?
        }
        ProjectAction::Reorder { layer, nodes } => {
            let nodes = nodes.into_iter().map(node_id).collect::<Result<Vec<_>>>()?;
            session.reorder_terrain_nodes(&layer, &nodes)?
        }
        ProjectAction::Enable {
            layer,
            node,
            enabled,
            bypass,
        } => {
            let bypass = bypass
                .as_deref()
                .map(|path| Ok::<TerrainInput, anyhow::Error>(serde_json::from_value(json(path)?)?))
                .transpose()?;
            session.set_terrain_node_enabled(&layer, node_id(node)?, enabled, bypass)?
        }
        ProjectAction::Scale { layer, denominator } => session.set_terrain_settings(
            &layer,
            TerrainSettings {
                map_scale_denominator: denominator,
            },
        )?,
        ProjectAction::Presets => {
            println!(
                "{}",
                serde_json::to_string_pretty(&session.list_terrain_presets())?
            );
            false
        }
        ProjectAction::PresetSave { layer, name } => session.save_terrain_preset(&layer, &name)?,
        ProjectAction::PresetPut { file } => {
            session.put_terrain_preset(serde_json::from_value(json(&file)?)?)?
        }
        ProjectAction::PresetRemove { name } => session.remove_terrain_preset(&name)?,
        ProjectAction::PresetBuiltin { layer, name } => {
            session.apply_builtin_terrain_preset(&layer, &name)?
        }
        ProjectAction::PresetApply { layer, name } => {
            session.apply_named_terrain_preset(&layer, &name)?
        }
    };
    if changed {
        session
            .save_package(&args.package)
            .context("saving terrain project")?;
    }
    if let Some(id) = added_layer {
        println!("{id}");
    }
    Ok(())
}
