//! Pure graph editing and transient editor state. No source or database I/O.
use super::*;
use carto_terrain::executor::CompiledTerrainPlan;

/// Original means the settings when this editor opened. Sources, preprocessing,
/// grid and asset identity must still match; ordinary settings edits are allowed.
#[derive(Debug, Clone)]
pub struct TerrainEditorBaseline {
    instance: u64,
    layer: LayerId,
    pub(super) document: TerrainDocument,
}
impl TerrainEditorBaseline {
    pub(super) fn matches(
        &self,
        session: &Session,
        layer: LayerId,
        current: &TerrainDocument,
    ) -> bool {
        self.instance == session.terrain_instance()
            && self.layer == layer
            && session.terrain_writable().is_ok()
            && session.check_unlocked(layer).is_ok()
            && self.document.sources == current.sources
            && self.document.processing == current.processing
            && self.document.preprocessing == current.preprocessing
            && self.document.managed_files == current.managed_files
            && self.document.version == current.version
    }
}

/// Structural and fixed-grid support diagnostics, without native CRS, source or
/// selected-feature inspection. Those remain separate off-thread checks.
pub fn terrain_editor_diagnostics(document: &TerrainDocument) -> Vec<String> {
    if let Err(errors) = document.validate_storage() {
        return errors.into_iter().map(|e| e.to_string()).collect();
    }
    let Some(processing) = &document.processing else {
        return vec!["Resolve the processing grid before editing executable terrain.".into()];
    };
    let mut errors = Vec::new();
    for quality in [TerrainQuality::Preview, TerrainQuality::Final] {
        if let Err(e) = CompiledTerrainPlan::procedural_with_scale(
            &document.pipeline,
            &processing.grid,
            quality,
            "editor-preflight",
            document.map_scale_denominator.unwrap_or(f64::NAN),
        ) {
            errors.push(format!("{quality:?} support: {e}"));
        }
    }
    errors
}
pub(super) fn validate_editor(document: &TerrainDocument) -> Result<(), SessionError> {
    let errors = terrain_editor_diagnostics(document);
    if errors.is_empty() {
        Ok(())
    } else {
        Err(error(errors.join("; ")))
    }
}
impl Session {
    /// Apply a complete editor candidate in one command, with the same pure
    /// support preflight as interactive previews. Failed candidates never
    /// create a gesture or change durable state/history.
    pub fn set_terrain_editor_pipeline(
        &mut self,
        layer: &str,
        pipeline: TerrainPipeline,
    ) -> Result<bool, SessionError> {
        self.edit_terrain(layer, |document| {
            document.pipeline = pipeline;
            validate_editor(document)
        })
    }
    pub fn begin_terrain_editor_edit(
        &mut self,
        baseline: &TerrainEditorBaseline,
        expected_pipeline: &TerrainPipeline,
        expected_map_scale_denominator: f64,
    ) -> Result<TerrainEditToken, SessionError> {
        self.check_terrain_baseline(baseline)?;
        let current = self.terrain_document(&baseline.layer.to_string())?;
        if &current.pipeline != expected_pipeline
            || current.map_scale_denominator != Some(expected_map_scale_denominator)
        {
            return Err(error(
                "terrain settings changed since the editor loaded; reload before editing",
            ));
        }
        self.begin_terrain_edit(&baseline.layer.to_string())
    }
    pub fn preview_terrain_candidate(
        &mut self,
        token: TerrainEditToken,
        pipeline: TerrainPipeline,
        map_scale_denominator: f64,
    ) -> Result<(), SessionError> {
        let mut replacement = self.check_token(token)?.replacement.clone();
        replacement.pipeline = pipeline;
        replacement.map_scale_denominator = Some(map_scale_denominator);
        self.install_terrain_preview(token, replacement)
    }
    pub fn preview_terrain_pipeline(
        &mut self,
        token: TerrainEditToken,
        pipeline: TerrainPipeline,
    ) -> Result<(), SessionError> {
        let mut replacement = self.check_token(token)?.replacement.clone();
        replacement.pipeline = pipeline;
        self.install_terrain_preview(token, replacement)
    }
    pub fn preview_terrain_node(
        &mut self,
        token: TerrainEditToken,
        node: TerrainNode,
    ) -> Result<(), SessionError> {
        let mut pipeline = self.check_token(token)?.replacement.pipeline.clone();
        let target = pipeline
            .nodes
            .iter_mut()
            .find(|n| n.id == node.id)
            .ok_or_else(|| error("terrain node not found"))?;
        *target = node;
        self.preview_terrain_pipeline(token, pipeline)
    }
    fn install_terrain_preview(
        &mut self,
        token: TerrainEditToken,
        replacement: TerrainDocument,
    ) -> Result<(), SessionError> {
        self.check_token(token)?;
        validate_editor(&replacement)?;
        self.terrain_authoring
            .previews
            .get_mut(&token.id)
            .ok_or_else(|| error("terrain gesture has ended"))?
            .replacement = replacement;
        self.terrain_authoring.generation = self.terrain_authoring.generation.wrapping_add(1);
        self.terrain_model_changed();
        Ok(())
    }
    pub fn capture_terrain_editor_baseline(
        &self,
        id: &str,
    ) -> Result<TerrainEditorBaseline, SessionError> {
        self.terrain_read_guard()?.check()?;
        let layer = self.existing_layer(id)?;
        Ok(TerrainEditorBaseline {
            instance: self.terrain_instance(),
            layer,
            document: self.terrain_document(id)?,
        })
    }
    fn check_terrain_baseline(&self, baseline: &TerrainEditorBaseline) -> Result<(), SessionError> {
        let document = self.terrain_document(&baseline.layer.to_string())?;
        if !baseline.matches(self, baseline.layer, &document) {
            return Err(error(
                "Original settings belong to a closed, locked or changed terrain source; reopen the editor.",
            ));
        }
        Ok(())
    }
    pub fn set_terrain_compare_original(
        &mut self,
        baseline: &TerrainEditorBaseline,
        enabled: bool,
    ) -> Result<bool, SessionError> {
        self.publish_terrain_comparison(baseline, enabled, false)
    }
    /// The controlled adapter captures its original and changes presentation in
    /// one admission. A refused toggle must not leave an editor baseline behind.
    pub(crate) fn set_terrain_comparison(
        &mut self,
        id: &str,
        enabled: bool,
    ) -> Result<bool, SessionError> {
        let baseline = match self.terrain_comparison_baseline(id) {
            Some(baseline) => baseline,
            None => self.capture_terrain_editor_baseline(id)?,
        };
        self.publish_terrain_comparison(&baseline, enabled, true)
    }
    fn publish_terrain_comparison(
        &mut self,
        baseline: &TerrainEditorBaseline,
        enabled: bool,
        capture: bool,
    ) -> Result<bool, SessionError> {
        self.check_terrain_baseline(baseline)?;
        let changed = if enabled {
            !self
                .terrain_authoring
                .comparisons
                .get(&baseline.layer)
                .is_some_and(|old| old.document == baseline.document)
        } else {
            self.terrain_authoring
                .comparisons
                .contains_key(&baseline.layer)
        };
        let original = capture.then(|| baseline.clone());
        let comparison = (enabled && changed).then(|| baseline.clone());
        // Prepare the only potentially allocating insertions before admission;
        // the gate moves at most two baselines, never clones whole layer maps.
        if capture {
            self.terrain_authoring.editor_baselines.reserve(1);
        }
        if comparison.is_some() {
            self.terrain_authoring.comparisons.reserve(1);
        }
        #[cfg(test)]
        if let Some(gate) = self.terrain_job_before_publication.take() {
            gate.hold();
        }
        let retired = self.publish_agent_state(|session| {
            let original = original.and_then(|original| {
                session
                    .terrain_authoring
                    .editor_baselines
                    .insert(baseline.layer, original)
            });
            let comparison = if let Some(comparison) = comparison {
                session
                    .terrain_authoring
                    .comparisons
                    .insert(baseline.layer, comparison)
            } else if changed {
                session
                    .terrain_authoring
                    .comparisons
                    .remove(&baseline.layer)
            } else {
                None
            };
            if changed {
                session.terrain_authoring.generation =
                    session.terrain_authoring.generation.wrapping_add(1);
            }
            (comparison, original)
        })?;
        drop(retired);
        if changed {
            // Controller locking, scheduler cleanup and large drops are outside
            // the run permit. The comparison itself is already published.
            self.terrain_model_changed();
        }
        Ok(changed)
    }
    /// Presentation only: do not discard a pending valid Current gesture.
    pub fn end_terrain_comparisons(&mut self) -> bool {
        if self.terrain_authoring.comparisons.is_empty() {
            return false;
        }
        self.terrain_authoring.comparisons.clear();
        self.terrain_authoring.generation = self.terrain_authoring.generation.wrapping_add(1);
        self.terrain_model_changed();
        true
    }
    /// The original `terrain.compare.toggle` captured for layer `id` (the
    /// agent's counterpart of the editor's open-time baseline), when it still
    /// belongs to the layer's sources and grid; `None` otherwise.
    pub(crate) fn terrain_comparison_baseline(&self, id: &str) -> Option<TerrainEditorBaseline> {
        let layer = self.existing_layer(id).ok()?;
        let document = self.terrain_document(id).ok()?;
        self.terrain_authoring
            .editor_baselines
            .get(&layer)
            .filter(|b| b.matches(self, layer, &document))
            .cloned()
    }
    pub fn terrain_comparing_original(&self, id: &str) -> Result<bool, SessionError> {
        let layer = self.existing_layer(id)?;
        Ok(self.terrain_authoring.comparisons.contains_key(&layer))
    }
    pub fn reset_terrain_to_baseline(
        &mut self,
        baseline: &TerrainEditorBaseline,
    ) -> Result<bool, SessionError> {
        self.check_terrain_baseline(baseline)?;
        self.end_terrain_comparisons();
        self.edit_terrain(&baseline.layer.to_string(), |document| {
            document.pipeline = baseline.document.pipeline.clone();
            document.map_scale_denominator = baseline.document.map_scale_denominator;
            validate_editor(document)
        })
    }
    pub fn save_new_terrain_preset(
        &mut self,
        layer: &str,
        name: &str,
    ) -> Result<bool, SessionError> {
        self.terrain_writable()?;
        if self.project.terrain_presets.contains_key(name) {
            return Err(error(
                "a terrain preset with that name already exists; choose Replace explicitly",
            ));
        }
        self.save_terrain_preset(layer, name)
    }
    pub fn replace_terrain_preset(
        &mut self,
        layer: &str,
        name: &str,
        expected_revision: u32,
    ) -> Result<bool, SessionError> {
        self.terrain_writable()?;
        if self
            .project
            .terrain_presets
            .get(name)
            .is_none_or(|p| p.revision != expected_revision)
        {
            return Err(error(
                "terrain preset revision is stale; reload the current preset",
            ));
        }
        self.save_terrain_preset(layer, name)
    }
    pub fn rename_terrain_preset(
        &mut self,
        name: &str,
        expected_revision: u32,
        new_name: &str,
    ) -> Result<bool, SessionError> {
        self.copy_terrain_preset(name, expected_revision, new_name, true)
    }
    pub fn duplicate_terrain_preset(
        &mut self,
        name: &str,
        expected_revision: u32,
        new_name: &str,
    ) -> Result<bool, SessionError> {
        self.copy_terrain_preset(name, expected_revision, new_name, false)
    }
    fn copy_terrain_preset(
        &mut self,
        name: &str,
        expected_revision: u32,
        new_name: &str,
        rename: bool,
    ) -> Result<bool, SessionError> {
        self.terrain_writable()?;
        let original = self
            .project
            .terrain_presets
            .get(name)
            .cloned()
            .ok_or_else(|| error("terrain preset not found"))?;
        if original.revision != expected_revision {
            return Err(error(
                "terrain preset revision is stale; reload the current preset",
            ));
        }
        if name == new_name && rename {
            return Ok(false);
        }
        if self.project.terrain_presets.contains_key(new_name) {
            return Err(error("a terrain preset with that name already exists"));
        }
        let mut replacement = original.clone();
        replacement.id = new_name.into();
        replacement.revision = 1;
        replacement.validate().map_err(diagnostics)?;
        self.history.transaction(
            &mut self.project,
            if rename {
                "Rename terrain preset"
            } else {
                "Duplicate terrain preset"
            },
            |history, project| {
                history.execute(
                    project,
                    Box::new(SetTerrainPreset {
                        name: new_name.into(),
                        expected: None,
                        replacement: Some(replacement),
                    }),
                )?;
                if rename {
                    history.execute(
                        project,
                        Box::new(SetTerrainPreset {
                            name: name.into(),
                            expected: Some(original),
                            replacement: None,
                        }),
                    )?;
                }
                Ok::<_, SessionError>(())
            },
        )?;
        Ok(true)
    }
}

pub fn insert_terrain_pipeline_node(
    mut pipeline: TerrainPipeline,
    node: TerrainNode,
    index: usize,
) -> Result<TerrainPipeline, SessionError> {
    if index > pipeline.nodes.len() || pipeline.nodes.len() >= 4096 {
        return Err(error("invalid node insertion position or node limit"));
    }
    pipeline.nodes.insert(index, node);
    validate_pipeline(pipeline)
}
pub fn reorder_terrain_pipeline(
    mut pipeline: TerrainPipeline,
    order: &[TerrainNodeId],
) -> Result<TerrainPipeline, SessionError> {
    let count = pipeline.nodes.len();
    let mut nodes: BTreeMap<_, _> = pipeline
        .nodes
        .into_iter()
        .map(|node| (node.id, node))
        .collect();
    if nodes.len() != count || nodes.len() != order.len() {
        return Err(error("node order must list every node exactly once"));
    }
    pipeline.nodes = order
        .iter()
        .map(|id| {
            nodes
                .remove(id)
                .ok_or_else(|| error("duplicate or unknown node in order"))
        })
        .collect::<Result<_, _>>()?;
    validate_pipeline(pipeline)
}
pub fn set_terrain_pipeline_output(
    mut pipeline: TerrainPipeline,
    output: TerrainInput,
) -> Result<TerrainPipeline, SessionError> {
    pipeline.output = output;
    validate_pipeline(pipeline)
}
fn validate_pipeline(pipeline: TerrainPipeline) -> Result<TerrainPipeline, SessionError> {
    pipeline.validate().map_err(diagnostics)?;
    if !matches!(pipeline.output, TerrainInput::Node{id} if pipeline.nodes.iter().any(|n| n.id == id && n.operation.output_type() == TerrainValueType::Color))
    {
        return Err(error("the displayed terrain output must be Color"));
    }
    Ok(pipeline)
}
pub fn remove_terrain_pipeline_node(
    mut pipeline: TerrainPipeline,
    id: TerrainNodeId,
    replacement: Option<TerrainInput>,
) -> Result<TerrainPipeline, SessionError> {
    let removed = pipeline
        .nodes
        .iter()
        .find(|node| node.id == id)
        .ok_or_else(|| error("terrain node not found"))?;
    let kind = removed.operation.output_type();
    if let Some(input) = &replacement {
        let replacement_kind = match input {
            TerrainInput::OriginalElevation => TerrainValueType::Elevation,
            TerrainInput::Node { id: other } => pipeline
                .nodes
                .iter()
                .find(|n| n.id == *other && *other != id)
                .ok_or_else(|| error("replacement node not found or is the removed node"))?
                .operation
                .output_type(),
        };
        if replacement_kind != kind {
            return Err(error(
                "replacement input must have the removed node's output type",
            ));
        }
    }
    let target = TerrainInput::Node { id };
    let referenced = pipeline.output == target
        || pipeline.nodes.iter().any(|n| {
            n.id != id
                && (n.bypass.as_ref() == Some(&target)
                    || n.operation
                        .typed_inputs()
                        .iter()
                        .any(|(input, _)| input == &target))
        });
    if referenced && replacement.is_none() {
        return Err(error(
            "node is still referenced; choose an explicit same-type replacement before removing it",
        ));
    }
    pipeline.nodes.retain(|n| n.id != id);
    if let Some(replacement) = replacement {
        // Internal structural conversion traverses typed input records only; no
        // user expression or JSON graph editor is introduced by this adapter.
        let mut value = serde_json::to_value(&pipeline).map_err(|e| error(e.to_string()))?;
        fn replace(
            value: &mut serde_json::Value,
            target: &serde_json::Value,
            replacement: &serde_json::Value,
        ) {
            if value == target {
                *value = replacement.clone();
                return;
            }
            match value {
                serde_json::Value::Array(values) => {
                    for value in values {
                        replace(value, target, replacement);
                    }
                }
                serde_json::Value::Object(values) => {
                    for value in values.values_mut() {
                        replace(value, target, replacement);
                    }
                }
                _ => {}
            }
        }
        replace(
            &mut value,
            &serde_json::to_value(target).map_err(|e| error(e.to_string()))?,
            &serde_json::to_value(replacement).map_err(|e| error(e.to_string()))?,
        );
        pipeline = serde_json::from_value(value).map_err(|e| error(e.to_string()))?;
    }
    validate_pipeline(pipeline)
}

fn require_input(
    pipeline: &TerrainPipeline,
    input: TerrainInput,
    kind: TerrainValueType,
) -> Result<(), SessionError> {
    let actual = match input {
        TerrainInput::OriginalElevation => TerrainValueType::Elevation,
        TerrainInput::Node { id } => pipeline
            .nodes
            .iter()
            .find(|n| n.id == id)
            .ok_or_else(|| error("terrain input node not found"))?
            .operation
            .output_type(),
    };
    if actual != kind {
        return Err(error(format!("choose a {kind:?} input")));
    }
    Ok(())
}
/// Reconnect existing consumers explicitly, without changing ordering or any
/// other branch. The newly appended transform is deliberately excluded.
fn reroute(
    pipeline: &mut TerrainPipeline,
    input: TerrainInput,
    replacement: TerrainInput,
) -> Result<(), SessionError> {
    let target = serde_json::to_value(input).map_err(|e| error(e.to_string()))?;
    let replacement = serde_json::to_value(replacement).map_err(|e| error(e.to_string()))?;
    fn walk(
        value: &mut serde_json::Value,
        target: &serde_json::Value,
        replacement: &serde_json::Value,
    ) {
        if value == target {
            *value = replacement.clone();
            return;
        }
        match value {
            serde_json::Value::Object(map) => {
                for value in map.values_mut() {
                    walk(value, target, replacement)
                }
            }
            serde_json::Value::Array(array) => {
                for value in array {
                    walk(value, target, replacement)
                }
            }
            _ => {}
        }
    }
    let mut value = serde_json::to_value(&*pipeline).map_err(|e| error(e.to_string()))?;
    walk(&mut value, &target, &replacement);
    *pipeline = serde_json::from_value(value).map_err(|e| error(e.to_string()))?;
    Ok(())
}
pub fn compose_terrain_tone(
    mut pipeline: TerrainPipeline,
    shade: TerrainInput,
    kind: &str,
) -> Result<TerrainPipeline, SessionError> {
    require_input(&pipeline, shade, TerrainValueType::ScalarShade)?;
    if !matches!(
        kind,
        "curve_v1" | "levels_v1" | "clamp_shade_v1" | "blur_shade_v1" | "unsharp_shade_v1"
    ) {
        return Err(error("choose a supported tone operation"));
    }
    let node = default_terrain_node(
        kind,
        &[TerrainPortBinding {
            key: "shade".into(),
            input: shade,
        }],
        None,
    )?;
    reroute(&mut pipeline, shade, TerrainInput::Node { id: node.id })?;
    pipeline.nodes.push(node);
    validate_pipeline(pipeline)
}
pub fn compose_terrain_lake_flattening(
    mut pipeline: TerrainPipeline,
    shade: TerrainInput,
    polygon: LayerId,
    filter: Option<String>,
    feather_m: f64,
) -> Result<TerrainPipeline, SessionError> {
    require_input(&pipeline, shade, TerrainValueType::ScalarShade)?;
    let mask = TerrainNode {
        id: TerrainNodeId::new(),
        enabled: true,
        bypass: None,
        operation: TerrainOperation::VectorMaskV1 {
            layer: polygon,
            filter,
        },
    };
    let feather = TerrainNode {
        id: TerrainNodeId::new(),
        enabled: true,
        bypass: None,
        operation: TerrainOperation::FeatherMaskV1 {
            mask: TerrainInput::Node { id: mask.id },
            sigma_m: feather_m,
        },
    };
    let flatten = TerrainNode {
        id: TerrainNodeId::new(),
        enabled: true,
        bypass: Some(shade),
        operation: TerrainOperation::FlattenShadeV1 {
            shade,
            mask: TerrainInput::Node { id: feather.id },
        },
    };
    reroute(&mut pipeline, shade, TerrainInput::Node { id: flatten.id })?;
    pipeline.nodes.extend([mask, feather, flatten]);
    validate_pipeline(pipeline)
}
pub fn compose_terrain_tint(
    mut pipeline: TerrainPipeline,
    shade: TerrainInput,
    elevation: TerrainInput,
    strength: f64,
) -> Result<TerrainPipeline, SessionError> {
    require_input(&pipeline, shade, TerrainValueType::ScalarShade)?;
    require_input(&pipeline, elevation, TerrainValueType::Elevation)?;
    let tint = default_terrain_node(
        "tint_v1",
        &[TerrainPortBinding {
            key: "elevation".into(),
            input: elevation,
        }],
        None,
    )?;
    let modulation = TerrainNode {
        id: TerrainNodeId::new(),
        enabled: true,
        bypass: Some(TerrainInput::Node { id: tint.id }),
        operation: TerrainOperation::ModulateColorV1 {
            color: TerrainInput::Node { id: tint.id },
            shade,
            strength,
        },
    };
    pipeline.output = TerrainInput::Node { id: modulation.id };
    pipeline.nodes.extend([tint, modulation]);
    validate_pipeline(pipeline)
}

impl Session {
    /// Read-only fixed-grid metadata from the exact execution support resolvers.
    /// No viewport, device, source read, SQL or alternate numerical formula.
    pub fn terrain_node_effective_details(
        &self,
        layer: &str,
        node: &TerrainNode,
        map_scale: f64,
    ) -> Result<Vec<String>, SessionError> {
        let document = self.terrain_document(layer)?;
        let resolution = document
            .processing
            .as_ref()
            .ok_or_else(|| error("resolve the processing grid first"))?
            .grid
            .resolution_m;
        let mut details = vec![
            format!("Algorithm: {}", node.operation.algorithm_id()),
            format!("Processing cell: {resolution} metres; cartographic scale 1:{map_scale}"),
        ];
        use carto_terrain::{generalization::*, illumination::*};
        match node.operation{
            TerrainOperation::ScaleBlendShadeV1{scale_anchors,..}=>{let w=scale_blend_weight(map_scale,scale_anchors)?;details.push(format!("Coarse-shade weight: {:.4}; controlled by stored map scale, independent of zoom and DPI.",w));},
            TerrainOperation::BilateralV1{spatial_sigma_m,range_sigma_m,truncate_sigma,..}=>{let s=BilateralSupportV1::resolve(spatial_sigma_m,range_sigma_m,truncate_sigma,resolution)?;details.push(format!("Fixed support radius: {} processing cells",s.radius));},
            TerrainOperation::PeronaMalikV1{diffusion_sigma_m,gradient_threshold,..}=>{let s=DiffusionSupportV1::resolve(diffusion_sigma_m,gradient_threshold,resolution)?;details.push(format!("Fixed diffusion iterations: {}",s.steps));},
            TerrainOperation::GaussianV1{sigma_m,truncate_sigma,..}|TerrainOperation::BlurShadeV1{sigma_m,truncate_sigma,..}|TerrainOperation::UnsharpShadeV1{sigma_m,truncate_sigma,..}=>{let s=carto_terrain::gaussian::GaussianSupportV1::resolve(sigma_m,truncate_sigma,resolution)?;details.push(format!("Fixed support radius: {} processing cells",s.radius_cells()));},
            TerrainOperation::HorizonSkyViewV1{radius_m,preview,final_sampling,..}=>{
                for quality in [TerrainQuality::Preview,TerrainQuality::Final]{let s=HorizonSupportV1::for_quality(radius_m,preview,final_sampling,quality,resolution)?;details.push(format!("{quality:?}: {} directions × {} radial samples; {} donor contributions per output cell",s.sampling().directions,s.radial_count(),s.contributors_per_output()));}
            },
            TerrainOperation::Classic{..}|TerrainOperation::Multidirectional{..}|TerrainOperation::LocalCurvatureLightV1{..}|TerrainOperation::AspectDegreesV1{..}|TerrainOperation::AspectMaskV1{..}=>details.push("Azimuth/aspect bearings are clockwise from processing-grid north; altitude is above the horizon.".into()),
            _=>{}
        }
        Ok(details)
    }
}

/// One node as the terrain editor lists it (`terrain.node.list`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TerrainEditorNodeSummary {
    pub id: String,
    /// The operation key of the catalog (`classic`, `tint_v1`, …).
    pub key: String,
    pub title: String,
    pub algorithm_id: String,
    pub output_type: TerrainValueType,
    pub enabled: bool,
    /// Why a legacy node cannot be edited, if it cannot.
    pub diagnostic: Option<String>,
}

impl Session {
    /// The nodes of layer `id` in authoring order, as the editor lists them.
    /// Read-only rows stay available for a legacy operation with no editable
    /// typed adapter; its original parameters remain in the document.
    pub fn terrain_editor_node_summaries(
        &self,
        id: &str,
    ) -> Result<Vec<TerrainEditorNodeSummary>, SessionError> {
        let document = self.terrain_document(id)?;
        let catalog = terrain_operation_catalog()?;
        document
            .pipeline
            .nodes
            .iter()
            .map(|node| {
                let key = terrain_operation_key(node)?;
                let title = catalog
                    .iter()
                    .find(|entry| entry.key == key)
                    .map_or_else(|| "Unresolved legacy operation".into(), |e| e.title.clone());
                let diagnostic = matches!(
                    node.operation,
                    TerrainOperation::LegacyUnresolved { .. }
                        | TerrainOperation::LegacyUnresolvedPipeline { .. }
                )
                .then(|| {
                    "Legacy parameters are preserved. Resolve the terrain source and choose a \
                     versioned replacement explicitly before editing this graph."
                        .into()
                });
                Ok(TerrainEditorNodeSummary {
                    id: node.id.0.to_string(),
                    key,
                    title,
                    algorithm_id: node.operation.algorithm_id().into(),
                    output_type: node.operation.output_type(),
                    enabled: node.enabled,
                    diagnostic,
                })
            })
            .collect()
    }
}
