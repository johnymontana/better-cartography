//! The undoable terrain edits as preparers (ADR 0012, amended 2026-10-14
//! for #44 and #328): each `prepare_<name>` makes the direct call's checks
//! (writable document, unlocked layer, the document still the one read,
//! storage validation, managed assets present) and returns the one command
//! that would apply the edit, or `None` when it changes nothing. The direct
//! `Session` calls, the capability handlers (`capabilities/adapters/terrain.rs`)
//! and the change-set step preparers (`changeset.rs`) all go through these,
//! so an agent's edit, a CLI edit and a native edit are the same command.
//!
//! Nothing here touches history: [`Session::execute_terrain_command`] records
//! a prepared command as one undo step and retires transient previews and
//! comparisons, as every direct terrain edit did before.
use super::*;
use carto_core::command::Command;

impl Session {
    /// The checks every terrain edit makes before its command exists: the
    /// document is writable and the layer (and its groups) unlocked.
    fn check_terrain_editable(&self, id: &str) -> Result<LayerId, SessionError> {
        self.terrain_writable()?;
        let layer = self.existing_layer(id)?;
        self.check_unlocked(layer)?;
        Ok(layer)
    }

    /// One complete replacement of a terrain document, checked: writable,
    /// unlocked, still `expected`, valid storage, managed files present.
    /// `None` when the replacement equals what is there.
    pub(crate) fn prepare_terrain_replacement(
        &self,
        edit: TerrainEdit,
    ) -> Result<Option<Box<dyn Command>>, SessionError> {
        self.terrain_writable()?;
        self.check_unlocked(edit.layer)?;
        if self.terrain_document(&edit.layer.to_string())? != edit.expected {
            return Err(error("terrain changed since the edit began"));
        }
        edit.replacement.validate_storage().map_err(diagnostics)?;
        self.terrain_assets
            .require(&edit.replacement.managed_files)?;
        if edit.expected == edit.replacement {
            return Ok(None);
        }
        Ok(Some(Box::new(ApplyTerrainEdit(edit))))
    }

    /// The current document of layer `id` changed by `edit`, as one command.
    pub(crate) fn prepare_terrain_edit(
        &self,
        id: &str,
        edit: impl FnOnce(&mut TerrainDocument) -> Result<(), SessionError>,
    ) -> Result<Option<Box<dyn Command>>, SessionError> {
        let expected = self.terrain_document(id)?;
        let layer = self.check_terrain_editable(id)?;
        let mut replacement = expected.clone();
        edit(&mut replacement)?;
        self.prepare_terrain_replacement(TerrainEdit {
            layer,
            expected,
            replacement,
        })
    }

    /// An editor-style graph edit: the pipeline transformed by `edit`, then
    /// the same fixed-grid support preflight the editor and the CLI's
    /// `terrain project` graph commands apply (`set_terrain_editor_pipeline`).
    fn prepare_terrain_graph(
        &self,
        id: &str,
        edit: impl FnOnce(TerrainPipeline) -> Result<TerrainPipeline, SessionError>,
    ) -> Result<Option<Box<dyn Command>>, SessionError> {
        self.prepare_terrain_edit(id, |document| {
            document.pipeline = edit(document.pipeline.clone())?;
            validate_editor(document)
        })
    }

    /// A complete editor candidate, including both Preview and Final support
    /// preflight. Preparation never creates or replaces a native gesture.
    pub(crate) fn prepare_terrain_editor_candidate(
        &self,
        id: &str,
        pipeline: TerrainPipeline,
        map_scale_denominator: Option<f64>,
    ) -> Result<Option<Box<dyn Command>>, SessionError> {
        self.prepare_terrain_edit(id, |document| {
            document.pipeline = pipeline;
            if let Some(scale) = map_scale_denominator {
                document.map_scale_denominator = Some(scale);
            }
            validate_editor(document)
        })
    }

    /// Record a prepared terrain command as one undo step; `false` when
    /// there was nothing to record. Transient previews and comparisons end,
    /// as after every committed terrain edit.
    pub(crate) fn execute_terrain_command(
        &mut self,
        command: Option<Box<dyn Command>>,
    ) -> Result<bool, SessionError> {
        let Some(command) = command else {
            return Ok(false);
        };
        self.history.execute(&mut self.project, command)?;
        self.invalidate_terrain_edits();
        Ok(true)
    }

    /// `terrain.scale.set`: the map scale generalization is designed for.
    pub(crate) fn prepare_terrain_scale(
        &self,
        id: &str,
        map_scale_denominator: f64,
    ) -> Result<Option<Box<dyn Command>>, SessionError> {
        self.prepare_terrain_edit(id, |d| {
            d.map_scale_denominator = Some(map_scale_denominator);
            Ok(())
        })
    }

    /// `terrain.pipeline.set`: a complete pipeline (structural validation
    /// only, as `set_terrain_pipeline`), and the map scale when given. Also
    /// the inverse of every terrain change-set step.
    pub(crate) fn prepare_terrain_pipeline(
        &self,
        id: &str,
        pipeline: TerrainPipeline,
        map_scale_denominator: Option<f64>,
    ) -> Result<Option<Box<dyn Command>>, SessionError> {
        self.prepare_terrain_edit(id, |d| {
            d.pipeline = pipeline;
            if let Some(scale) = map_scale_denominator {
                d.map_scale_denominator = Some(scale);
            }
            Ok(())
        })
    }

    /// The revert of a terrain change-set step: the pipeline and the scale
    /// exactly as recorded, so `None` clears a scale an unresolved legacy
    /// document did not have (which `terrain.pipeline.set` cannot express).
    /// Crate-internal; no capability row reaches it.
    pub(crate) fn prepare_terrain_restore(
        &self,
        id: &str,
        pipeline: TerrainPipeline,
        map_scale_denominator: Option<f64>,
    ) -> Result<Option<Box<dyn Command>>, SessionError> {
        self.prepare_terrain_edit(id, |d| {
            d.pipeline = pipeline;
            d.map_scale_denominator = map_scale_denominator;
            Ok(())
        })
    }

    /// `terrain.node.set`: one node replaced, keeping its id.
    pub(crate) fn prepare_terrain_node(
        &self,
        id: &str,
        node: TerrainNode,
    ) -> Result<Option<Box<dyn Command>>, SessionError> {
        self.prepare_terrain_edit(id, |d| {
            let target = d
                .pipeline
                .nodes
                .iter_mut()
                .find(|n| n.id == node.id)
                .ok_or_else(|| error("terrain node not found"))?;
            *target = node;
            Ok(())
        })
    }

    /// `terrain.node.set_parameter`: one typed parameter of one node,
    /// validated against its domain (`update_terrain_node_parameter`).
    pub(crate) fn prepare_terrain_node_parameter(
        &self,
        id: &str,
        node: TerrainNodeId,
        key: &str,
        value: TerrainParameterValue,
    ) -> Result<Option<Box<dyn Command>>, SessionError> {
        self.prepare_terrain_graph(id, |mut pipeline| {
            let target = pipeline
                .nodes
                .iter_mut()
                .find(|n| n.id == node)
                .ok_or_else(|| error("terrain node not found"))?;
            *target = update_terrain_node_parameter(target.clone(), key, value)?;
            Ok(pipeline)
        })
    }

    /// `terrain.node.set_port`: connect or disconnect one named input.
    pub(crate) fn prepare_terrain_node_port(
        &self,
        id: &str,
        node: TerrainNodeId,
        key: &str,
        input: Option<TerrainInput>,
    ) -> Result<Option<Box<dyn Command>>, SessionError> {
        self.prepare_terrain_graph(id, |mut pipeline| {
            let target = pipeline
                .nodes
                .iter_mut()
                .find(|n| n.id == node)
                .ok_or_else(|| error("terrain node not found"))?;
            *target = update_terrain_node_port(target.clone(), key, input)?;
            Ok(pipeline)
        })
    }

    /// `terrain.node.add`: a node inserted at `index` of authoring order.
    pub(crate) fn prepare_terrain_node_add(
        &self,
        id: &str,
        node: TerrainNode,
        index: usize,
    ) -> Result<Option<Box<dyn Command>>, SessionError> {
        self.prepare_terrain_graph(id, |pipeline| {
            insert_terrain_pipeline_node(pipeline, node, index)
        })
    }

    /// `terrain.node.remove`: a node removed, its consumers rewired to
    /// `replacement`.
    pub(crate) fn prepare_terrain_node_remove(
        &self,
        id: &str,
        node: TerrainNodeId,
        replacement: Option<TerrainInput>,
    ) -> Result<Option<Box<dyn Command>>, SessionError> {
        self.prepare_terrain_graph(id, |pipeline| {
            remove_terrain_pipeline_node(pipeline, node, replacement)
        })
    }

    /// `terrain.node.move`: every node in a new authoring order, without
    /// rewiring (as `reorder_terrain_nodes`).
    pub(crate) fn prepare_terrain_node_order(
        &self,
        id: &str,
        order: &[TerrainNodeId],
    ) -> Result<Option<Box<dyn Command>>, SessionError> {
        self.prepare_terrain_edit(id, |d| {
            let mut nodes: BTreeMap<_, _> = d
                .pipeline
                .nodes
                .iter()
                .cloned()
                .map(|n| (n.id, n))
                .collect();
            if order.len() != nodes.len() {
                return Err(error("node order must list every node exactly once"));
            }
            let reordered = order
                .iter()
                .map(|id| {
                    nodes
                        .remove(id)
                        .ok_or_else(|| error("node order has a duplicate or unknown node"))
                })
                .collect::<Result<Vec<_>, _>>()?;
            d.pipeline.nodes = reordered;
            Ok(())
        })
    }

    /// `terrain.node.set_enabled`: enable or disable one node, with the
    /// bypass its consumers read while it is disabled.
    pub(crate) fn prepare_terrain_node_enabled(
        &self,
        id: &str,
        node: TerrainNodeId,
        enabled: bool,
        bypass: Option<TerrainInput>,
    ) -> Result<Option<Box<dyn Command>>, SessionError> {
        self.prepare_terrain_edit(id, |d| {
            let target = d
                .pipeline
                .nodes
                .iter_mut()
                .find(|n| n.id == node)
                .ok_or_else(|| error("terrain node not found"))?;
            target.enabled = enabled;
            target.bypass = bypass;
            Ok(())
        })
    }

    /// `terrain.output.set`: which node's result the layer draws.
    pub(crate) fn prepare_terrain_output(
        &self,
        id: &str,
        output: TerrainInput,
    ) -> Result<Option<Box<dyn Command>>, SessionError> {
        self.prepare_terrain_graph(id, |pipeline| set_terrain_pipeline_output(pipeline, output))
    }

    /// `terrain.preset.apply` and `terrain.builtin_preset.apply`: a preset's
    /// pipeline (node ids remapped onto the layer's, position by position)
    /// and map scale.
    pub(crate) fn prepare_terrain_preset_apply(
        &self,
        id: &str,
        preset: &TerrainPreset,
    ) -> Result<Option<Box<dyn Command>>, SessionError> {
        preset.validate().map_err(diagnostics)?;
        self.prepare_terrain_edit(id, |document| {
            document.pipeline = remapped_preset_pipeline(&document.pipeline, preset);
            document.map_scale_denominator = Some(preset.map_scale_denominator);
            Ok(())
        })
    }

    /// `terrain.tone.add`: a tone step after `shade`.
    pub(crate) fn prepare_terrain_tone(
        &self,
        id: &str,
        shade: TerrainInput,
        kind: &str,
    ) -> Result<Option<Box<dyn Command>>, SessionError> {
        self.prepare_terrain_graph(id, |pipeline| compose_terrain_tone(pipeline, shade, kind))
    }

    /// `terrain.lake_flattening.add`: shading flattened under the polygons
    /// of `polygon`, feathered by `feather_m` metres.
    pub(crate) fn prepare_terrain_lake_flattening(
        &self,
        id: &str,
        shade: TerrainInput,
        polygon: LayerId,
        filter: Option<String>,
        feather_m: f64,
    ) -> Result<Option<Box<dyn Command>>, SessionError> {
        self.prepare_terrain_graph(id, |pipeline| {
            compose_terrain_lake_flattening(pipeline, shade, polygon, filter, feather_m)
        })
    }

    /// `terrain.tint.add`: a hypsometric tint over `shade` by `elevation`.
    pub(crate) fn prepare_terrain_tint(
        &self,
        id: &str,
        shade: TerrainInput,
        elevation: TerrainInput,
        strength: f64,
    ) -> Result<Option<Box<dyn Command>>, SessionError> {
        self.prepare_terrain_graph(id, |pipeline| {
            compose_terrain_tint(pipeline, shade, elevation, strength)
        })
    }
}

/// `preset`'s pipeline with its node ids replaced by `current`'s, position
/// by position (new ids beyond `current`'s length), every edge, bypass and
/// the output remapped with them.
pub(super) fn remapped_preset_pipeline(
    current: &TerrainPipeline,
    preset: &TerrainPreset,
) -> TerrainPipeline {
    let mut pipeline = preset.pipeline.clone();
    let ids: BTreeMap<_, _> = pipeline
        .nodes
        .iter()
        .enumerate()
        .map(|(i, n)| {
            (
                n.id,
                current
                    .nodes
                    .get(i)
                    .map_or_else(TerrainNodeId::new, |n| n.id),
            )
        })
        .collect();
    for node in &mut pipeline.nodes {
        node.id = ids[&node.id];
        if let Some(input) = &mut node.bypass {
            remap_input(input, &ids);
        }
        remap_operation(&mut node.operation, &ids);
    }
    remap_input(&mut pipeline.output, &ids);
    pipeline
}
