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
    /// Add fixed-grid shade artwork or an independent painted mask.
    RetouchAdd {
        layer: String,
        #[arg(long)]
        shade: Option<String>,
        #[arg(long)]
        mask: bool,
    },
    /// Append one canonical georeferenced stroke JSON as one shared command.
    RetouchStroke {
        layer: String,
        edits: String,
        file: PathBuf,
    },
    RetouchEnable {
        layer: String,
        edits: String,
        #[arg(action=clap::ArgAction::Set)]
        enabled: bool,
    },
    RetouchReset {
        layer: String,
        edits: String,
    },
    /// List engine-owned node defaults, named ports and parameter domains.
    Catalog,
    /// Validate candidate graph and scale against this terrain's fixed grid.
    EditorValidate {
        layer: String,
        file: PathBuf,
        #[arg(long)]
        scale: f64,
    },
    /// Set a typed parameter value (number/choice/pairs/stops record) from a file.
    Parameter {
        layer: String,
        node: String,
        key: String,
        value: PathBuf,
    },
    Insert {
        layer: String,
        node: PathBuf,
        #[arg(long)]
        index: usize,
    },
    NodeRemove {
        layer: String,
        node: String,
        #[arg(long)]
        replacement: Option<PathBuf>,
    },
    Output {
        layer: String,
        node: String,
    },
    Tone {
        layer: String,
        shade: String,
        #[arg(long, default_value = "curve_v1")]
        kind: String,
    },
    LakeFlatten {
        layer: String,
        shade: String,
        polygon: String,
        #[arg(long)]
        filter: Option<String>,
        #[arg(long, default_value_t = 60.)]
        feather_m: f64,
    },
    Tint {
        layer: String,
        shade: String,
        #[arg(long, default_value_t = 1.)]
        strength: f64,
    },
    PresetRename {
        name: String,
        revision: u32,
        new_name: String,
    },
    PresetDuplicate {
        name: String,
        revision: u32,
        new_name: String,
    },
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
        ProjectAction::RetouchAdd { layer, shade, mask } => {
            if mask && shade.is_some() {
                bail!("painted mask does not take --shade");
            }
            let shade = shade
                .map(node_id)
                .transpose()?
                .map(|id| TerrainInput::Node { id });
            let id = session.add_terrain_retouch(
                &layer,
                if mask {
                    TerrainRetouchKind::Mask
                } else {
                    TerrainRetouchKind::Shade
                },
                shade,
            )?;
            println!("{}", id.0);
            true
        }
        ProjectAction::RetouchStroke { layer, edits, file } => {
            let stroke: TerrainStrokeV1 = serde_json::from_value(json(&file)?)?;
            let edits = TerrainRetouchId(edits.parse()?);
            let control = carto_session::terrain_render::terrain_authoring_control()?;
            let token = session.begin_terrain_stroke(&layer, edits)?;
            let result = (|| -> Result<bool> {
                let prepared = session
                    .capture_terrain_stroke(token, &stroke, &control)?
                    .prepare()?;
                session.preview_terrain_stroke(prepared)?;
                Ok(session.commit_terrain_stroke(token)?)
            })();
            if result.is_err() {
                session.cancel_terrain_stroke(token);
            }
            result?
        }
        ProjectAction::RetouchEnable {
            layer,
            edits,
            enabled,
        } => session.set_terrain_retouch_enabled(
            &layer,
            TerrainRetouchId(edits.parse()?),
            enabled,
        )?,
        ProjectAction::RetouchReset { layer, edits } => {
            session.reset_terrain_retouch(&layer, TerrainRetouchId(edits.parse()?))?
        }
        ProjectAction::Catalog => {
            println!(
                "{}",
                serde_json::to_string_pretty(&terrain_operation_catalog()?)?
            );
            false
        }
        ProjectAction::EditorValidate { layer, file, scale } => {
            let mut document = session.terrain_document(&layer)?;
            document.pipeline = serde_json::from_value(json(&file)?)?;
            document.map_scale_denominator = Some(scale);
            let errors = terrain_editor_diagnostics(&document);
            if !errors.is_empty() {
                bail!("{}", errors.join("; "));
            }
            println!(
                "Terrain graph and fixed-grid support are valid; source/mask availability is checked separately."
            );
            false
        }
        ProjectAction::Parameter {
            layer,
            node,
            key,
            value,
        } => {
            let node_id = node_id(node)?;
            let mut pipeline = session.terrain_document(&layer)?.pipeline;
            let node = pipeline
                .nodes
                .iter_mut()
                .find(|n| n.id == node_id)
                .context("terrain node not found")?;
            *node = update_terrain_node_parameter(
                node.clone(),
                &key,
                serde_json::from_value(json(&value)?)?,
            )?;
            session.set_terrain_editor_pipeline(&layer, pipeline)?
        }
        ProjectAction::Insert { layer, node, index } => {
            let pipeline = insert_terrain_pipeline_node(
                session.terrain_document(&layer)?.pipeline,
                serde_json::from_value(json(&node)?)?,
                index,
            )?;
            session.set_terrain_editor_pipeline(&layer, pipeline)?
        }
        ProjectAction::NodeRemove {
            layer,
            node,
            replacement,
        } => {
            let replacement = replacement
                .as_deref()
                .map(|path| Ok::<TerrainInput, anyhow::Error>(serde_json::from_value(json(path)?)?))
                .transpose()?;
            let pipeline = remove_terrain_pipeline_node(
                session.terrain_document(&layer)?.pipeline,
                node_id(node)?,
                replacement,
            )?;
            session.set_terrain_editor_pipeline(&layer, pipeline)?
        }
        ProjectAction::Output { layer, node } => {
            let pipeline = set_terrain_pipeline_output(
                session.terrain_document(&layer)?.pipeline,
                TerrainInput::Node { id: node_id(node)? },
            )?;
            session.set_terrain_editor_pipeline(&layer, pipeline)?
        }
        ProjectAction::Tone { layer, shade, kind } => {
            let pipeline = compose_terrain_tone(
                session.terrain_document(&layer)?.pipeline,
                TerrainInput::Node {
                    id: node_id(shade)?,
                },
                &kind,
            )?;
            session.set_terrain_editor_pipeline(&layer, pipeline)?
        }
        ProjectAction::LakeFlatten {
            layer,
            shade,
            polygon,
            filter,
            feather_m,
        } => {
            let polygon = serde_json::from_value(serde_json::Value::String(polygon))?;
            let pipeline = compose_terrain_lake_flattening(
                session.terrain_document(&layer)?.pipeline,
                TerrainInput::Node {
                    id: node_id(shade)?,
                },
                polygon,
                filter,
                feather_m,
            )?;
            session.set_terrain_editor_pipeline(&layer, pipeline)?
        }
        ProjectAction::Tint {
            layer,
            shade,
            strength,
        } => {
            let pipeline = compose_terrain_tint(
                session.terrain_document(&layer)?.pipeline,
                TerrainInput::Node {
                    id: node_id(shade)?,
                },
                TerrainInput::OriginalElevation,
                strength,
            )?;
            session.set_terrain_editor_pipeline(&layer, pipeline)?
        }
        ProjectAction::PresetRename {
            name,
            revision,
            new_name,
        } => session.rename_terrain_preset(&name, revision, &new_name)?,
        ProjectAction::PresetDuplicate {
            name,
            revision,
            new_name,
        } => session.duplicate_terrain_preset(&name, revision, &new_name)?,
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
