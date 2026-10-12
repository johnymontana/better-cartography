//! Thin typed authoring adapters. Defaults, parameter access and graph edits are Rust-owned.
use super::pipeline::node_id;
use super::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum TerrainValueTypeSpec {
    Elevation,
    ScalarShade,
    SlopeDegrees,
    AspectDegrees,
    Mask,
    Color,
}
impl From<core::TerrainValueType> for TerrainValueTypeSpec {
    fn from(value: core::TerrainValueType) -> Self {
        match value {
            core::TerrainValueType::Elevation => Self::Elevation,
            core::TerrainValueType::ScalarShade => Self::ScalarShade,
            core::TerrainValueType::SlopeDegrees => Self::SlopeDegrees,
            core::TerrainValueType::AspectDegrees => Self::AspectDegrees,
            core::TerrainValueType::Mask => Self::Mask,
            core::TerrainValueType::Color => Self::Color,
        }
    }
}
#[derive(Debug, Clone, uniffi::Enum)]
pub enum TerrainParameterValueSpec {
    Number { value: f64 },
    Boolean { value: bool },
    Choice { value: String },
    Text { value: String },
    Numbers { values: Vec<f64> },
    Pairs { values: Vec<TerrainPairSpec> },
    Stops { values: Vec<TerrainTintStopSpec> },
}
impl From<TerrainParameterValueSpec> for core::TerrainParameterValue {
    fn from(value: TerrainParameterValueSpec) -> Self {
        match value {
            TerrainParameterValueSpec::Number { value } => Self::Number { value },
            TerrainParameterValueSpec::Boolean { value } => Self::Boolean { value },
            TerrainParameterValueSpec::Choice { value } => Self::Choice { value },
            TerrainParameterValueSpec::Text { value } => Self::Text { value },
            TerrainParameterValueSpec::Numbers { values } => Self::Numbers { values },
            TerrainParameterValueSpec::Pairs { values } => Self::Pairs {
                values: values.into_iter().map(Into::into).collect(),
            },
            TerrainParameterValueSpec::Stops { values } => Self::Stops {
                values: values
                    .into_iter()
                    .map(|s| core::TerrainTintStop {
                        elevation_m: s.elevation_m,
                        srgb: [s.red, s.green, s.blue, s.alpha],
                    })
                    .collect(),
            },
        }
    }
}
impl From<core::TerrainParameterValue> for TerrainParameterValueSpec {
    fn from(value: core::TerrainParameterValue) -> Self {
        match value {
            core::TerrainParameterValue::Number { value } => Self::Number { value },
            core::TerrainParameterValue::Boolean { value } => Self::Boolean { value },
            core::TerrainParameterValue::Choice { value } => Self::Choice { value },
            core::TerrainParameterValue::Text { value } => Self::Text { value },
            core::TerrainParameterValue::Numbers { values } => Self::Numbers { values },
            core::TerrainParameterValue::Pairs { values } => Self::Pairs {
                values: values.into_iter().map(Into::into).collect(),
            },
            core::TerrainParameterValue::Stops { values } => Self::Stops {
                values: values
                    .into_iter()
                    .map(|s| TerrainTintStopSpec {
                        elevation_m: s.elevation_m,
                        red: s.srgb[0],
                        green: s.srgb[1],
                        blue: s.srgb[2],
                        alpha: s.srgb[3],
                    })
                    .collect(),
            },
        }
    }
}
#[derive(Debug, Clone, uniffi::Record)]
pub struct TerrainParameterSpec {
    pub key: String,
    pub title: String,
    pub unit: String,
    pub value: TerrainParameterValueSpec,
    pub minimum: Option<f64>,
    pub maximum: Option<f64>,
    pub minimum_exclusive: bool,
    pub step: f64,
    pub choices: Vec<String>,
}
impl From<core::TerrainParameter> for TerrainParameterSpec {
    fn from(p: core::TerrainParameter) -> Self {
        Self {
            key: p.key,
            title: p.title,
            unit: p.unit,
            value: p.value.into(),
            minimum: p.minimum,
            maximum: p.maximum,
            minimum_exclusive: p.minimum_exclusive,
            step: p.step,
            choices: p.choices,
        }
    }
}
#[derive(Debug, Clone, uniffi::Record)]
pub struct TerrainNodePortSpec {
    pub key: String,
    pub title: String,
    pub value_type: TerrainValueTypeSpec,
    pub optional: bool,
    pub input: Option<TerrainInputSpec>,
}
impl From<core::TerrainNodePort> for TerrainNodePortSpec {
    fn from(p: core::TerrainNodePort) -> Self {
        Self {
            key: p.key,
            title: p.title,
            value_type: p.value_type.into(),
            optional: p.optional,
            input: p.input.map(Into::into),
        }
    }
}
#[derive(Debug, Clone, uniffi::Record)]
pub struct TerrainPortBindingSpec {
    pub key: String,
    pub input: TerrainInputSpec,
}
#[derive(Debug, Clone, uniffi::Record)]
pub struct TerrainCatalogEntrySpec {
    pub key: String,
    pub title: String,
    pub algorithm_id: String,
    pub output_type: TerrainValueTypeSpec,
    pub ports: Vec<TerrainNodePortSpec>,
    pub parameters: Vec<TerrainParameterSpec>,
    pub needs_polygon_layer: bool,
}
impl From<core::TerrainCatalogEntry> for TerrainCatalogEntrySpec {
    fn from(c: core::TerrainCatalogEntry) -> Self {
        Self {
            key: c.key,
            title: c.title,
            algorithm_id: c.algorithm_id,
            output_type: c.output_type.into(),
            ports: c.ports.into_iter().map(Into::into).collect(),
            parameters: c.parameters.into_iter().map(Into::into).collect(),
            needs_polygon_layer: c.needs_polygon_layer,
        }
    }
}
#[derive(uniffi::Object)]
pub struct TerrainEditorBaselineHandle {
    baseline: core::TerrainEditorBaseline,
}
impl TryFrom<core::TerrainPreset> for TerrainPresetSpec {
    type Error = EngineError;
    fn try_from(p: core::TerrainPreset) -> Result<Self, EngineError> {
        Ok(Self {
            version: p.version,
            name: p.id,
            revision: p.revision,
            pipeline: p.pipeline.try_into()?,
            map_scale_denominator: p.map_scale_denominator,
        })
    }
}
#[uniffi::export]
impl Engine {
    pub fn begin_terrain_editor_edit(
        &self,
        baseline: Arc<TerrainEditorBaselineHandle>,
        expected_pipeline: TerrainPipelineSpec,
        expected_map_scale_denominator: f64,
    ) -> Result<Arc<TerrainEditHandle>, EngineError> {
        let pipeline = expected_pipeline.try_into()?;
        let token = self.with(|s| {
            s.begin_terrain_editor_edit(
                &baseline.baseline,
                &pipeline,
                expected_map_scale_denominator,
            )
        })?;
        Ok(Arc::new(TerrainEditHandle { token }))
    }
    pub fn terrain_operation_catalog(&self) -> Result<Vec<TerrainCatalogEntrySpec>, EngineError> {
        Ok(core::terrain_operation_catalog()
            .map_err(failed)?
            .into_iter()
            .map(Into::into)
            .collect())
    }
    pub fn terrain_operation_key(&self, node: TerrainNodeSpec) -> Result<String, EngineError> {
        core::terrain_operation_key(&node.try_into()?).map_err(failed)
    }
    pub fn terrain_node_parameters(
        &self,
        node: TerrainNodeSpec,
    ) -> Result<Vec<TerrainParameterSpec>, EngineError> {
        Ok(core::terrain_node_parameters(&node.try_into()?)
            .map_err(failed)?
            .into_iter()
            .map(Into::into)
            .collect())
    }
    pub fn terrain_node_ports(
        &self,
        node: TerrainNodeSpec,
    ) -> Result<Vec<TerrainNodePortSpec>, EngineError> {
        Ok(core::terrain_node_ports(&node.try_into()?)
            .map_err(failed)?
            .into_iter()
            .map(Into::into)
            .collect())
    }
    pub fn update_terrain_node_parameter(
        &self,
        node: TerrainNodeSpec,
        key: String,
        value: TerrainParameterValueSpec,
    ) -> Result<TerrainNodeSpec, EngineError> {
        core::update_terrain_node_parameter(node.try_into()?, &key, value.into())
            .map_err(failed)?
            .try_into()
    }
    pub fn update_terrain_node_port(
        &self,
        node: TerrainNodeSpec,
        key: String,
        input: Option<TerrainInputSpec>,
    ) -> Result<TerrainNodeSpec, EngineError> {
        core::update_terrain_node_port(
            node.try_into()?,
            &key,
            input.map(TryInto::try_into).transpose()?,
        )
        .map_err(failed)?
        .try_into()
    }
    pub fn default_terrain_node(
        &self,
        key: String,
        bindings: Vec<TerrainPortBindingSpec>,
        polygon_layer: Option<String>,
    ) -> Result<TerrainNodeSpec, EngineError> {
        let bindings = bindings
            .into_iter()
            .map(|binding| {
                Ok(core::TerrainPortBinding {
                    key: binding.key,
                    input: binding.input.try_into()?,
                })
            })
            .collect::<Result<Vec<_>, EngineError>>()?;
        let polygon = polygon_layer
            .map(|s| {
                uuid::Uuid::parse_str(&s)
                    .map(core::MaskLayerId)
                    .map_err(failed)
            })
            .transpose()?;
        core::default_terrain_node(&key, &bindings, polygon)
            .map_err(failed)?
            .try_into()
    }
    pub fn preview_terrain_candidate(
        &self,
        edit: Arc<TerrainEditHandle>,
        pipeline: TerrainPipelineSpec,
        map_scale_denominator: f64,
    ) -> Result<(), EngineError> {
        let pipeline = pipeline.try_into()?;
        self.with(|s| s.preview_terrain_candidate(edit.token, pipeline, map_scale_denominator))
    }
    pub fn preview_terrain_node(
        &self,
        edit: Arc<TerrainEditHandle>,
        node: TerrainNodeSpec,
    ) -> Result<(), EngineError> {
        let node = node.try_into()?;
        self.with(|s| s.preview_terrain_node(edit.token, node))
    }
    pub fn preview_terrain_pipeline(
        &self,
        edit: Arc<TerrainEditHandle>,
        pipeline: TerrainPipelineSpec,
    ) -> Result<(), EngineError> {
        let pipeline = pipeline.try_into()?;
        self.with(|s| s.preview_terrain_pipeline(edit.token, pipeline))
    }
    pub fn terrain_edit_pipeline(
        &self,
        edit: Arc<TerrainEditHandle>,
    ) -> Result<TerrainPipelineSpec, EngineError> {
        self.with(|s| s.terrain_preview(edit.token))?
            .pipeline
            .try_into()
    }
    pub fn terrain_editor_diagnostics(
        &self,
        layer_id: String,
        pipeline: TerrainPipelineSpec,
        map_scale_denominator: f64,
    ) -> Result<Vec<String>, EngineError> {
        let pipeline = pipeline.try_into()?;
        self.with(|s| {
            let mut doc = s.terrain_document(&layer_id)?;
            doc.pipeline = pipeline;
            doc.map_scale_denominator = Some(map_scale_denominator);
            Ok(core::terrain_editor_diagnostics(&doc))
        })
    }
    pub fn insert_terrain_pipeline_node(
        &self,
        pipeline: TerrainPipelineSpec,
        node: TerrainNodeSpec,
        index: u32,
    ) -> Result<TerrainPipelineSpec, EngineError> {
        core::insert_terrain_pipeline_node(pipeline.try_into()?, node.try_into()?, index as usize)
            .map_err(failed)?
            .try_into()
    }
    pub fn remove_terrain_pipeline_node(
        &self,
        pipeline: TerrainPipelineSpec,
        node: String,
        replacement: Option<TerrainInputSpec>,
    ) -> Result<TerrainPipelineSpec, EngineError> {
        core::remove_terrain_pipeline_node(
            pipeline.try_into()?,
            node_id(&node)?,
            replacement.map(TryInto::try_into).transpose()?,
        )
        .map_err(failed)?
        .try_into()
    }
    pub fn reorder_terrain_pipeline(
        &self,
        pipeline: TerrainPipelineSpec,
        order: Vec<String>,
    ) -> Result<TerrainPipelineSpec, EngineError> {
        let order = order
            .iter()
            .map(|id| node_id(id))
            .collect::<Result<Vec<_>, _>>()?;
        core::reorder_terrain_pipeline(pipeline.try_into()?, &order)
            .map_err(failed)?
            .try_into()
    }
    pub fn set_terrain_pipeline_output(
        &self,
        pipeline: TerrainPipelineSpec,
        output: TerrainInputSpec,
    ) -> Result<TerrainPipelineSpec, EngineError> {
        core::set_terrain_pipeline_output(pipeline.try_into()?, output.try_into()?)
            .map_err(failed)?
            .try_into()
    }
    pub fn capture_terrain_editor_baseline(
        &self,
        layer_id: String,
    ) -> Result<Arc<TerrainEditorBaselineHandle>, EngineError> {
        Ok(Arc::new(TerrainEditorBaselineHandle {
            baseline: self.with(|s| s.capture_terrain_editor_baseline(&layer_id))?,
        }))
    }
    pub fn set_terrain_compare_original(
        &self,
        baseline: Arc<TerrainEditorBaselineHandle>,
        enabled: bool,
    ) -> Result<bool, EngineError> {
        self.with(|s| s.set_terrain_compare_original(&baseline.baseline, enabled))
    }
    pub fn reset_terrain_to_baseline(
        &self,
        baseline: Arc<TerrainEditorBaselineHandle>,
    ) -> Result<bool, EngineError> {
        self.with(|s| s.reset_terrain_to_baseline(&baseline.baseline))
    }
    pub fn end_terrain_comparisons(&self) -> Result<bool, EngineError> {
        self.with(|s| Ok(s.end_terrain_comparisons()))
    }
    pub fn terrain_comparing_original(&self, layer_id: String) -> Result<bool, EngineError> {
        self.with(|s| s.terrain_comparing_original(&layer_id))
    }
    pub fn terrain_user_presets(&self) -> Result<Vec<TerrainPresetSpec>, EngineError> {
        self.with(|s| Ok(s.list_terrain_presets()))?
            .into_iter()
            .map(TryInto::try_into)
            .collect()
    }
    pub fn save_new_terrain_preset(
        &self,
        layer_id: String,
        name: String,
    ) -> Result<bool, EngineError> {
        self.with(|s| s.save_new_terrain_preset(&layer_id, &name))
    }
    pub fn replace_terrain_preset(
        &self,
        layer_id: String,
        name: String,
        expected_revision: u32,
    ) -> Result<bool, EngineError> {
        self.with(|s| s.replace_terrain_preset(&layer_id, &name, expected_revision))
    }
    pub fn rename_terrain_preset(
        &self,
        name: String,
        expected_revision: u32,
        new_name: String,
    ) -> Result<bool, EngineError> {
        self.with(|s| s.rename_terrain_preset(&name, expected_revision, &new_name))
    }
    pub fn duplicate_terrain_preset(
        &self,
        name: String,
        expected_revision: u32,
        new_name: String,
    ) -> Result<bool, EngineError> {
        self.with(|s| s.duplicate_terrain_preset(&name, expected_revision, &new_name))
    }
}

#[uniffi::export]
impl Engine {
    pub fn compose_terrain_tone(
        &self,
        pipeline: TerrainPipelineSpec,
        shade: TerrainInputSpec,
        kind: String,
    ) -> Result<TerrainPipelineSpec, EngineError> {
        core::compose_terrain_tone(pipeline.try_into()?, shade.try_into()?, &kind)
            .map_err(failed)?
            .try_into()
    }
    pub fn compose_terrain_lake_flattening(
        &self,
        pipeline: TerrainPipelineSpec,
        shade: TerrainInputSpec,
        polygon_layer: String,
        filter: Option<String>,
        feather_m: f64,
    ) -> Result<TerrainPipelineSpec, EngineError> {
        let polygon = core::MaskLayerId(uuid::Uuid::parse_str(&polygon_layer).map_err(failed)?);
        core::compose_terrain_lake_flattening(
            pipeline.try_into()?,
            shade.try_into()?,
            polygon,
            filter,
            feather_m,
        )
        .map_err(failed)?
        .try_into()
    }
    pub fn compose_terrain_tint(
        &self,
        pipeline: TerrainPipelineSpec,
        shade: TerrainInputSpec,
        elevation: TerrainInputSpec,
        strength: f64,
    ) -> Result<TerrainPipelineSpec, EngineError> {
        core::compose_terrain_tint(
            pipeline.try_into()?,
            shade.try_into()?,
            elevation.try_into()?,
            strength,
        )
        .map_err(failed)?
        .try_into()
    }
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct TerrainEditorNodeSummarySpec {
    pub id: String,
    pub key: String,
    pub title: String,
    pub algorithm_id: String,
    pub output_type: TerrainValueTypeSpec,
    pub enabled: bool,
    pub diagnostic: Option<String>,
}
#[uniffi::export]
impl Engine {
    /// Read-only node rows remain available when a legacy operation has no
    /// editable typed adapter. Original parameters remain in the document.
    pub fn terrain_editor_node_summaries(
        &self,
        layer_id: String,
    ) -> Result<Vec<TerrainEditorNodeSummarySpec>, EngineError> {
        let document = self.with(|s| s.terrain_document(&layer_id))?;
        let catalog = core::terrain_operation_catalog().map_err(failed)?;
        document.pipeline.nodes.iter().map(|node|{
            let key=core::terrain_operation_key(node).map_err(failed)?;
            let title=catalog.iter().find(|entry|entry.key==key).map_or_else(||"Unresolved legacy operation".into(),|entry|entry.title.clone());
            let diagnostic=matches!(node.operation,core::TerrainOperation::LegacyUnresolved{..}|core::TerrainOperation::LegacyUnresolvedPipeline{..}).then(||"Legacy parameters are preserved. Resolve the terrain source and choose a versioned replacement explicitly before editing this graph.".into());
            Ok(TerrainEditorNodeSummarySpec{id:node.id.0.to_string(),key,title,algorithm_id:node.operation.algorithm_id().into(),output_type:node.operation.output_type().into(),enabled:node.enabled,diagnostic})
        }).collect()
    }
}

#[uniffi::export]
impl Engine {
    pub fn terrain_node_effective_details(
        &self,
        layer_id: String,
        node: TerrainNodeSpec,
        map_scale_denominator: f64,
    ) -> Result<Vec<String>, EngineError> {
        let node = node.try_into()?;
        self.with(|s| s.terrain_node_effective_details(&layer_id, &node, map_scale_denominator))
    }
}
