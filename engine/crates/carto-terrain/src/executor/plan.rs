use super::{Result, invalid};
use carto_core::{Crs, terrain::*};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

/// Support is declared per input edge, in processing-grid cells. Ground-unit
/// kernels must convert their support at the fixed grid resolution before planning.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CellInsets {
    pub left: u32,
    pub right: u32,
    pub top: u32,
    pub bottom: u32,
}
impl CellInsets {
    pub const fn radius(radius: u32) -> Self {
        Self {
            left: radius,
            right: radius,
            top: radius,
            bottom: radius,
        }
    }
    pub fn expand(self, w: GridWindow, grid: &ProcessingGrid) -> Result<GridWindow> {
        w.checked_cells()
            .ok_or_else(|| invalid("invalid support window"))?;
        let x =
            w.x.checked_sub(self.left.into())
                .ok_or_else(|| invalid("support overflow"))?
                .max(0);
        let y =
            w.y.checked_sub(self.top.into())
                .ok_or_else(|| invalid("support overflow"))?
                .max(0);
        let right =
            w.x.checked_add(w.width.into())
                .and_then(|v| v.checked_add(self.right.into()))
                .ok_or_else(|| invalid("support overflow"))?
                .min(grid.width as i64);
        let bottom =
            w.y.checked_add(w.height.into())
                .and_then(|v| v.checked_add(self.bottom.into()))
                .ok_or_else(|| invalid("support overflow"))?
                .min(grid.height as i64);
        rectangle(x, y, right, bottom)
    }
}
fn rectangle(x: i64, y: i64, right: i64, bottom: i64) -> Result<GridWindow> {
    let w = GridWindow {
        x,
        y,
        width: u32::try_from(right - x).map_err(|_| invalid("support width overflow"))?,
        height: u32::try_from(bottom - y).map_err(|_| invalid("support height overflow"))?,
    };
    w.checked_cells()
        .ok_or_else(|| invalid("invalid support window"))?;
    Ok(w)
}
fn union(a: GridWindow, b: GridWindow) -> Result<GridWindow> {
    rectangle(
        a.x.min(b.x),
        a.y.min(b.y),
        (a.x + a.width as i64).max(b.x + b.width as i64),
        (a.y + a.height as i64).max(b.y + b.height as i64),
    )
}
/// Generic DAG support propagation. Indices are topological; source is index 0.
/// This is also the seam later neighborhood algorithms use, without redefining
/// their math in the executor. Every edge may have a different support.
pub fn required_windows(
    edges: &[Vec<(usize, CellInsets)>],
    output: usize,
    window: GridWindow,
    grid: &ProcessingGrid,
) -> Result<Vec<Option<GridWindow>>> {
    grid.validate().map_err(|e| invalid(e.to_string()))?;
    window
        .checked_cells()
        .ok_or_else(|| invalid("invalid support window"))?;
    if output >= edges.len()
        || window.x < 0
        || window.y < 0
        || window.x as u64 + window.width as u64 > grid.width
        || window.y as u64 + window.height as u64 > grid.height
    {
        return Err(invalid("output window is outside the processing grid"));
    }
    for (i, inputs) in edges.iter().enumerate() {
        if inputs.iter().any(|(input, _)| *input >= i) {
            return Err(invalid("support graph must be topological and acyclic"));
        }
    }
    let mut needed = vec![None; edges.len()];
    needed[output] = Some(window);
    for i in (0..edges.len()).rev() {
        if let Some(w) = needed[i] {
            for &(input, support) in &edges[i] {
                let expanded = support.expand(w, grid)?;
                needed[input] = Some(match needed[input] {
                    Some(old) => union(old, expanded)?,
                    None => expanded,
                });
            }
        }
    }
    Ok(needed)
}

#[derive(Debug, Clone)]
pub(crate) struct Step {
    pub node: TerrainNode,
    /// Executable parameters resolved from durable semantics (for example map scale).
    pub operation: TerrainOperation,
    pub inputs: Vec<usize>,
    pub canonical_cpu: bool,
    semantic: Vec<u8>,
}
#[derive(Debug, Clone)]
pub struct CompiledTerrainPlan {
    pub(crate) grid: ProcessingGrid,
    pub(crate) steps: Vec<Step>,
    pub(crate) edges: Vec<Vec<(usize, CellInsets)>>,
    pub(crate) output: usize,
    pub(crate) identity: [u8; 32],
    context_identity: [u8; 32],
    pub(crate) elevation_identity: [u8; 32],
    pub(crate) quality: TerrainQuality,
}
impl CompiledTerrainPlan {
    pub fn compile(
        document: &TerrainDocument,
        quality: TerrainQuality,
        inspect_crs: impl Fn(&Crs) -> std::result::Result<TerrainCrsFacts, String>,
    ) -> Result<Self> {
        document
            .validate_for_execution(0.0, inspect_crs)
            .map_err(|e| invalid(format!("{e:?}")))?;
        let grid = &document
            .processing
            .as_ref()
            .ok_or_else(|| invalid("missing processing grid"))?
            .grid;
        // Source identity deliberately excludes graph nodes, presets, display
        // state and map scale. Each numeric consumer adds only its own semantics.
        let identity = serde_json::to_vec(&(
            "elevation-source-v1",
            document.version,
            &document.sources,
            &document.preprocessing,
        ))
        .map_err(|e| invalid(e.to_string()))?;
        let mut plan = Self::from_pipeline(
            &document.pipeline,
            grid,
            quality,
            &identity,
            document.map_scale_denominator,
        )?;
        // The public plan identity describes the entire prepared document,
        // including authoring intent such as map scale. It is deliberately
        // separate from the selective numeric identities used by the node LRU.
        let full_identity = document
            .cache_key_material(
                GridWindow {
                    x: 0,
                    y: 0,
                    width: 1,
                    height: 1,
                },
                quality,
                "executor-generalization-v1-r1",
            )
            .map_err(|e| invalid(format!("{e:?}")))?;
        let mut hash = Sha256::new();
        hash.update(full_identity.as_bytes());
        hash.update(super::compiled_kernel_identity());
        plan.identity = hash.finalize().into();
        Ok(plan)
    }
    /// Runtime-only procedural/test providers have no durable source document.
    /// Their caller supplies an immutable content revision, never a view generation.
    /// Native/file consumers must use `compile`, which validates source preparation.
    pub fn procedural(
        pipeline: &TerrainPipeline,
        grid: &ProcessingGrid,
        quality: TerrainQuality,
        content_revision: &str,
    ) -> Result<Self> {
        if content_revision.trim().is_empty() {
            return Err(invalid("procedural source needs a content revision"));
        }
        Self::from_pipeline(pipeline, grid, quality, content_revision.as_bytes(), None)
    }
    /// Explicit cartographic scale for runtime-only providers. This is never
    /// inferred from cell resolution, viewport zoom or export DPI.
    pub fn procedural_with_scale(
        pipeline: &TerrainPipeline,
        grid: &ProcessingGrid,
        quality: TerrainQuality,
        content_revision: &str,
        map_scale_denominator: f64,
    ) -> Result<Self> {
        if content_revision.trim().is_empty()
            || !map_scale_denominator.is_finite()
            || map_scale_denominator <= 0.0
        {
            return Err(invalid(
                "procedural source needs a revision and positive finite map scale",
            ));
        }
        Self::from_pipeline(
            pipeline,
            grid,
            quality,
            content_revision.as_bytes(),
            Some(map_scale_denominator),
        )
    }
    fn from_pipeline(
        pipeline: &TerrainPipeline,
        grid: &ProcessingGrid,
        quality: TerrainQuality,
        identity: &[u8],
        map_scale: Option<f64>,
    ) -> Result<Self> {
        let validated = pipeline.validate().map_err(|e| invalid(format!("{e:?}")))?;
        grid.validate().map_err(|e| invalid(e.to_string()))?;
        let mut indices = BTreeMap::new();
        let mut steps = Vec::new();
        let mut edges = vec![vec![]];
        for id in validated.order {
            let node = pipeline
                .nodes
                .iter()
                .find(|n| n.id == id)
                .expect("validated node");
            let operation = if node.enabled {
                crate::generalization::resolved_scale_operation(&node.operation, map_scale)?
            } else {
                node.operation.clone()
            };
            let inputs = if !node.enabled {
                vec![(
                    node.bypass.ok_or_else(|| invalid("missing bypass"))?,
                    CellInsets::default(),
                )]
            } else {
                match &operation {
                    TerrainOperation::GaussianV1 {
                        elevation,
                        sigma_m,
                        truncate_sigma,
                    } => {
                        let support = crate::gaussian::GaussianSupportV1::resolve(
                            *sigma_m,
                            *truncate_sigma,
                            grid.resolution_m,
                        )?;
                        vec![(*elevation, CellInsets::radius(support.radius_cells()))]
                    }
                    TerrainOperation::BilateralV1 {
                        elevation,
                        spatial_sigma_m,
                        range_sigma_m,
                        truncate_sigma,
                    } => {
                        let support = crate::generalization::BilateralSupportV1::resolve(
                            *spatial_sigma_m,
                            *range_sigma_m,
                            *truncate_sigma,
                            grid.resolution_m,
                        )?;
                        vec![(*elevation, CellInsets::radius(support.radius))]
                    }
                    TerrainOperation::PeronaMalikV1 {
                        elevation,
                        diffusion_sigma_m,
                        gradient_threshold,
                    } => {
                        let support = crate::generalization::DiffusionSupportV1::resolve(
                            *diffusion_sigma_m,
                            *gradient_threshold,
                            grid.resolution_m,
                        )?;
                        vec![(*elevation, CellInsets::radius(support.steps))]
                    }
                    TerrainOperation::Classic { elevation, .. }
                    | TerrainOperation::Multidirectional { elevation, .. }
                    | TerrainOperation::SlopeDegreesV1 { elevation }
                    | TerrainOperation::AspectDegreesV1 { elevation } => {
                        vec![(*elevation, CellInsets::radius(1))]
                    }
                    TerrainOperation::LocalCurvatureLightV1 { elevation, .. } => {
                        let support = crate::illumination::LocalLightSupportV1::resolve(
                            super::illumination_cpu::local_parameters(&operation)?,
                            grid.resolution_m,
                        )?;
                        vec![(*elevation, CellInsets::radius(support.radius_cells()))]
                    }
                    TerrainOperation::HorizonSkyViewV1 {
                        elevation,
                        radius_m,
                        preview,
                        final_sampling,
                    } => {
                        let support = crate::illumination::HorizonSupportV1::for_quality(
                            *radius_m,
                            *preview,
                            *final_sampling,
                            quality,
                            grid.resolution_m,
                        )?;
                        let [left, right, top, bottom] = support.insets();
                        vec![(
                            *elevation,
                            CellInsets {
                                left,
                                right,
                                top,
                                bottom,
                            },
                        )]
                    }
                    TerrainOperation::VectorMaskV1 { .. }
                    | TerrainOperation::PaintedMaskV1 { .. } => vec![],
                    TerrainOperation::FeatherMaskV1 { mask, sigma_m } => vec![(
                        *mask,
                        CellInsets::radius(crate::masks::feather_radius(
                            *sigma_m,
                            grid.resolution_m,
                        )?),
                    )],
                    TerrainOperation::ElevationMaskV1 { .. }
                    | TerrainOperation::SlopeMaskV1 { .. }
                    | TerrainOperation::AspectMaskV1 { .. }
                    | TerrainOperation::InvertMaskV1 { .. }
                    | TerrainOperation::CombineMaskV1 { .. }
                    | TerrainOperation::FlattenShadeV1 { .. } => node
                        .operation
                        .typed_inputs()
                        .into_iter()
                        .map(|(i, _)| (i, CellInsets::default()))
                        .collect(),
                    TerrainOperation::ShadeToColorV1 { shade }
                    | TerrainOperation::RetouchShadeV1 { shade, .. } => {
                        vec![(*shade, CellInsets::default())]
                    }
                    TerrainOperation::TintV1 { elevation, .. } => {
                        vec![(*elevation, CellInsets::default())]
                    }
                    // Both branches remain live even when strength is zero.
                    TerrainOperation::ModulateColorV1 { color, shade, .. } => vec![
                        (*color, CellInsets::default()),
                        (*shade, CellInsets::default()),
                    ],
                    TerrainOperation::CurveV1 { shade, .. }
                    | TerrainOperation::LevelsV1 { shade, .. }
                    | TerrainOperation::ClampShadeV1 { shade, .. } => {
                        vec![(*shade, CellInsets::default())]
                    }
                    TerrainOperation::AerialPerspectiveV1 {
                        shade, elevation, ..
                    } => {
                        vec![
                            (*shade, CellInsets::default()),
                            (*elevation, CellInsets::default()),
                        ]
                    }
                    TerrainOperation::BlurShadeV1 {
                        shade,
                        sigma_m,
                        truncate_sigma,
                    }
                    | TerrainOperation::UnsharpShadeV1 {
                        shade,
                        sigma_m,
                        truncate_sigma,
                        ..
                    } => {
                        let support = crate::gaussian::GaussianSupportV1::resolve(
                            *sigma_m,
                            *truncate_sigma,
                            grid.resolution_m,
                        )?;
                        vec![(*shade, CellInsets::radius(support.radius_cells()))]
                    }
                    TerrainOperation::BlendV1 {
                        bottom, top, mask, ..
                    } => {
                        let mut inputs = vec![
                            (*bottom, CellInsets::default()),
                            (*top, CellInsets::default()),
                        ];
                        if let Some(mask) = mask {
                            inputs.push((*mask, CellInsets::default()));
                        }
                        inputs
                    }
                    // Zero weights remain typed/validated graph references, but are
                    // neither scheduled nor mask/provenance dependencies.
                    TerrainOperation::CombineShadeV1 { inputs } => inputs
                        .iter()
                        .filter(|input| input.weight > 0.0)
                        .map(|input| (input.input, CellInsets::default()))
                        .collect(),
                    _ => {
                        return Err(invalid(format!(
                            "algorithm {} is not implemented by this executor",
                            node.operation.algorithm_id()
                        )));
                    }
                }
            };
            let dependencies = inputs
                .into_iter()
                .map(|(input, support)| Ok((index(input, &indices)?, support)))
                .collect::<Result<Vec<_>>>()?;
            // Numeric cache identity uses the resolved weights, not only the
            // durable scale anchors. Upstream branches stay scale-independent.
            let semantic = semantic_operation(&operation, quality)?;
            steps.push(Step {
                node: node.clone(),
                operation,
                inputs: dependencies.iter().map(|(input, _)| *input).collect(),
                canonical_cpu: false,
                semantic,
            });
            edges.push(dependencies);
            indices.insert(id, steps.len());
        }
        let output = index(pipeline.output, &indices)?;
        // Hard thresholds and sensitive transfers require canonical ancestors.
        // A sensitive transfer can amplify ordinary same-input CPU/Metal
        // roundoff into a visible difference. In the regression plane, Classic
        // differed by one ULP, but gamma=10 amplified it to 0.1686 versus zero.
        // Mark active numeric ancestors, not the transfer itself: its native
        // kernel can still consume canonical f32 inputs. Propagation naturally
        // marks a transfer when another sensitive transfer consumes its output.
        let mut active = vec![false; steps.len() + 1];
        active[output] = true;
        for i in (1..=steps.len()).rev() {
            if active[i] {
                for &input in &steps[i - 1].inputs {
                    active[input] = true;
                }
            }
        }
        let mut canonical = vec![false; steps.len() + 1];
        for (i, step) in steps.iter().enumerate() {
            let variable_alpha_normal = matches!(
                step.operation,
                TerrainOperation::BlendV1 { mode: TerrainBlend::Normal, opacity, .. } if opacity > 0.0
            ) && step
                .inputs
                .iter()
                .any(|&input| !direct_opaque_color(input, &steps));
            if active[i + 1]
                && step.node.enabled
                && (needs_canonical_inputs(&step.operation) || variable_alpha_normal)
            {
                for &input in &step.inputs {
                    canonical[input] = true;
                }
            }
        }
        for i in (1..=steps.len()).rev() {
            if canonical[i] {
                for &input in &steps[i - 1].inputs {
                    canonical[input] = true;
                }
            }
        }
        for (i, step) in steps.iter_mut().enumerate() {
            step.canonical_cpu = canonical[i + 1] && step.node.enabled;
        }
        let context_identity: [u8; 32] = Sha256::digest(
            serde_json::to_vec(&(
                "terrain-node-context-v2",
                grid,
                super::compiled_kernel_identity(),
            ))
            .map_err(|e| invalid(e.to_string()))?,
        )
        .into();
        let mut source = Sha256::new();
        source.update(context_identity);
        source.update(identity);
        let elevation_identity = source.finalize().into();
        let mut hash = Sha256::new();
        hash.update(identity);
        hash.update(super::compiled_kernel_identity());
        hash.update(
            serde_json::to_vec(&(pipeline, grid, quality, map_scale))
                .map_err(|e| invalid(e.to_string()))?,
        );
        Ok(Self {
            grid: grid.clone(),
            steps,
            edges,
            output,
            identity: hash.finalize().into(),
            context_identity,
            elevation_identity,
            quality,
        })
    }
    pub(crate) fn node_identity(
        &self,
        index: usize,
        inputs: &[[u8; 32]],
        external: Option<[u8; 32]>,
        producer: &str,
    ) -> [u8; 32] {
        let step = &self.steps[index - 1];
        if !step.node.enabled {
            return inputs[step.inputs[0]];
        }
        let mut hash = Sha256::new();
        hash.update(self.context_identity);
        hash.update(&step.semantic);
        hash.update(producer.as_bytes());
        for &input in &step.inputs {
            hash.update(inputs[input]);
        }
        if let Some(revision) = external {
            hash.update(revision);
        }
        hash.finalize().into()
    }
    pub fn requires_canonical_cpu_preparation(&self) -> bool {
        self.steps.iter().any(|s| s.canonical_cpu)
    }
    pub fn grid(&self) -> &ProcessingGrid {
        &self.grid
    }
    pub fn quality(&self) -> TerrainQuality {
        self.quality
    }
    pub fn required_windows(&self, window: GridWindow) -> Result<Vec<Option<GridWindow>>> {
        let needed = required_windows(&self.edges, self.output, window, &self.grid)?;
        // Validate wide work counts before any elevation provider I/O. Resource
        // pressure never changes the requested radius or quality schedule.
        for (step, window) in self.steps.iter().zip(needed.iter().skip(1)) {
            let Some(window) = window else { continue };
            if !step.node.enabled {
                continue;
            }
            let contributors = match &step.operation {
                TerrainOperation::LocalCurvatureLightV1 { .. } => {
                    crate::illumination::LocalLightSupportV1::resolve(
                        super::illumination_cpu::local_parameters(&step.operation)?,
                        self.grid.resolution_m,
                    )?
                    .contributors_per_output()
                }
                TerrainOperation::HorizonSkyViewV1 {
                    radius_m,
                    preview,
                    final_sampling,
                    ..
                } => crate::illumination::HorizonSupportV1::for_quality(
                    *radius_m,
                    *preview,
                    *final_sampling,
                    self.quality,
                    self.grid.resolution_m,
                )?
                .contributors_per_output(),
                _ => continue,
            };
            let cells = window
                .checked_cells()
                .ok_or_else(|| invalid("invalid illumination work window"))?;
            contributors
                .checked_mul(cells as u64)
                .ok_or_else(|| invalid("illumination work count overflow"))?;
        }
        Ok(needed)
    }
    pub fn identity(&self) -> [u8; 32] {
        self.identity
    }
}
fn index(input: TerrainInput, indices: &BTreeMap<TerrainNodeId, usize>) -> Result<usize> {
    match input {
        TerrainInput::OriginalElevation => Ok(0),
        TerrainInput::Node { id } => indices
            .get(&id)
            .copied()
            .ok_or_else(|| invalid("invalid graph order")),
    }
}

// Remove only typed wiring identities; ordered dependency digests replace them.
// String SQL predicates and all numeric/versioned operation parameters remain.
fn semantic_operation(operation: &TerrainOperation, quality: TerrainQuality) -> Result<Vec<u8>> {
    fn normalize(value: &mut serde_json::Value) {
        if value
            .get("input")
            .and_then(serde_json::Value::as_str)
            .is_some_and(|s| matches!(s, "node" | "original_elevation"))
        {
            *value = serde_json::json!({"input":"semantic_dependency"});
            return;
        }
        match value {
            serde_json::Value::Object(map) => {
                for v in map.values_mut() {
                    normalize(v);
                }
            }
            serde_json::Value::Array(items) => {
                for v in items {
                    normalize(v);
                }
            }
            _ => {}
        }
    }
    let resolved = super::illumination_cpu::resolved_operation(operation, quality);
    let operation = resolved.as_ref();
    let mut value = serde_json::to_value(operation).map_err(|e| invalid(e.to_string()))?;
    normalize(&mut value);
    serde_json::to_vec(&value).map_err(|e| invalid(e.to_string()))
}

/// Conservative parameter-only gain bound, independent of view/sample values.
/// Keep ancestor marking separate from numeric dispatch so other hard-threshold
/// operations can reuse it. This does not approximate a versioned equation.
fn needs_canonical_inputs(operation: &TerrainOperation) -> bool {
    match operation {
        // A physical-field metre tolerance does not bound color error at an
        // arbitrary ramp interval or step. Original elevation is already
        // canonical; computed ancestors require CPU preparation.
        TerrainOperation::TintV1 { .. } => true,
        // Color and shade errors may be correlated through a shared ancestor.
        // The joint channel gain can reach 1+strength, so prepare both branches
        // canonically before modulation instead of widening the 1e-4 gate.
        TerrainOperation::ModulateColorV1 { strength, .. } => *strength > 0.0,
        TerrainOperation::ElevationMaskV1 { .. }
        | TerrainOperation::SlopeMaskV1 { .. }
        | TerrainOperation::AspectMaskV1 { .. } => true,
        TerrainOperation::HorizonSkyViewV1 { .. } => true,
        TerrainOperation::LocalCurvatureLightV1 {
            strength,
            max_turn_deg,
            ..
        } => *strength != 0.0 && *max_turn_deg != 0.0,
        TerrainOperation::LevelsV1 {
            input_range,
            gamma,
            output_range,
            ..
        } => {
            let span = output_range[1] - output_range[0];
            span > 0.0 && (*gamma > 1.0 || span / (input_range[1] - input_range[0]) / gamma > 1.0)
        }
        TerrainOperation::CurveV1 { points, .. } => points
            .windows(2)
            .any(|p| (p[1][1] - p[0][1]).abs() / (p[1][0] - p[0][0]) > 1.0),
        TerrainOperation::UnsharpShadeV1 { amount, .. } => *amount > 0.0,
        TerrainOperation::AerialPerspectiveV1 {
            range_m, strength, ..
        } => *strength / (range_m[1] - range_m[0]) > 1.0,
        // Shared ancestors matter: Screen(x,x) has derivative2(1-x),
        // Multiply(x,x) has derivative2x, and Overlay can double a channel.
        TerrainOperation::BlendV1 {
            mode,
            mask,
            opacity,
            ..
        } => *opacity > 0.0 && (*mode != TerrainBlend::Normal || mask.is_some()),
        _ => false,
    }
}

// A deliberately narrow alpha proof: each valid ShadeToColor output has alpha
// exactly1. With no mask, Normal blending these two inputs is a convex RGB
// combination (or one valid input scaled by <=1). Do not infer opacity for
// future tint nodes or nested blends; use canonical preparation instead.
fn direct_opaque_color(mut index: usize, steps: &[Step]) -> bool {
    while index > 0 {
        let step = &steps[index - 1];
        if step.node.enabled {
            return matches!(step.operation, TerrainOperation::ShadeToColorV1 { .. });
        }
        index = step.inputs[0];
    }
    false
}

#[cfg(test)]
mod precision_tests {
    use super::*;
    fn reference(id: u8) -> TerrainInput {
        TerrainInput::Node { id: node_id(id) }
    }
    fn node_id(id: u8) -> TerrainNodeId {
        TerrainNodeId(format!("00000000-0000-0000-0000-{id:012}").parse().unwrap())
    }
    fn levels(shade: TerrainInput, gamma: f64) -> TerrainOperation {
        TerrainOperation::LevelsV1 {
            shade,
            input_range: [0., 1.],
            gamma,
            output_range: [0., 1.],
        }
    }
    #[test]
    fn sensitive_transfer_gain_is_parameter_only_and_conservative() {
        let shade = TerrainInput::OriginalElevation;
        assert!(!needs_canonical_inputs(&levels(shade, 1.)));
        assert!(needs_canonical_inputs(&levels(shade, 10.)));
        assert!(needs_canonical_inputs(&levels(shade, 0.5)));
        assert!(!needs_canonical_inputs(&TerrainOperation::LevelsV1 {
            shade,
            input_range: [0., 1.],
            gamma: 10.,
            output_range: [0.4, 0.4]
        }));
        assert!(!needs_canonical_inputs(&TerrainOperation::CurveV1 {
            shade,
            points: vec![[0., 0.2], [0.5, 0.4], [1., 0.1]]
        }));
        assert!(needs_canonical_inputs(&TerrainOperation::CurveV1 {
            shade,
            points: vec![[0., 0.], [0.1, 1.], [1., 0.]]
        }));
        for strength in [0., 0.5, 1.] {
            assert_eq!(
                needs_canonical_inputs(&TerrainOperation::ModulateColorV1 {
                    color: shade,
                    shade,
                    strength,
                }),
                strength > 0.0
            );
        }
        for mode in [
            TerrainBlend::Normal,
            TerrainBlend::Multiply,
            TerrainBlend::Screen,
            TerrainBlend::Overlay,
        ] {
            for opacity in [0., 0.5, 1.] {
                assert_eq!(
                    needs_canonical_inputs(&TerrainOperation::BlendV1 {
                        bottom: shade,
                        top: shade,
                        mask: None,
                        mode,
                        opacity
                    }),
                    opacity > 0.0 && mode != TerrainBlend::Normal
                );
            }
        }
        assert!(needs_canonical_inputs(&TerrainOperation::BlendV1 {
            bottom: shade,
            top: shade,
            mask: Some(shade),
            mode: TerrainBlend::Normal,
            opacity: 1.
        }));
        for (amount, expected) in [(0., false), (0.1, true)] {
            assert_eq!(
                needs_canonical_inputs(&TerrainOperation::UnsharpShadeV1 {
                    shade,
                    sigma_m: 1.,
                    truncate_sigma: 3.,
                    amount
                }),
                expected
            );
        }
        for (range_m, expected) in [([0., 1000.], false), ([0., 0.1], true)] {
            assert_eq!(
                needs_canonical_inputs(&TerrainOperation::AerialPerspectiveV1 {
                    shade,
                    elevation: TerrainInput::OriginalElevation,
                    range_m,
                    strength: 0.5,
                    brightness: 1.
                }),
                expected
            );
        }
    }
    #[test]
    fn canonical_transfer_cone_excludes_dead_nodes_and_propagates_through_bypasses() {
        let grid = ProcessingGrid {
            crs: Crs::Epsg { code: 2056 },
            origin: [0., 3.],
            resolution_m: 1.,
            width: 3,
            height: 3,
        };
        let mut pipeline = TerrainPipeline {
            version: 1,
            nodes: vec![
                TerrainNode {
                    id: node_id(1),
                    enabled: true,
                    bypass: None,
                    operation: TerrainOperation::Classic {
                        elevation: TerrainInput::OriginalElevation,
                        algorithm: ClassicAlgorithm::HornLambertV1,
                        azimuth_deg: 315.,
                        altitude_deg: 45.,
                        z_factor: 1.,
                    },
                },
                TerrainNode {
                    id: node_id(2),
                    enabled: true,
                    bypass: None,
                    operation: levels(reference(1), 10.),
                },
                TerrainNode {
                    id: node_id(3),
                    enabled: true,
                    bypass: None,
                    operation: levels(reference(2), 10.),
                },
            ],
            output: reference(1),
        };
        let compile = |pipeline: &TerrainPipeline| {
            CompiledTerrainPlan::procedural(
                pipeline,
                &grid,
                TerrainQuality::Final,
                "canonical-cone",
            )
            .unwrap()
        };
        assert!(!compile(&pipeline).requires_canonical_cpu_preparation());
        pipeline.output = reference(2);
        assert_eq!(
            compile(&pipeline)
                .steps
                .iter()
                .map(|s| s.canonical_cpu)
                .collect::<Vec<_>>(),
            [true, false, false]
        );
        pipeline.output = reference(3);
        assert_eq!(
            compile(&pipeline)
                .steps
                .iter()
                .map(|s| s.canonical_cpu)
                .collect::<Vec<_>>(),
            [true, true, false]
        );
        pipeline.nodes[1].enabled = false;
        pipeline.nodes[1].bypass = Some(reference(1));
        assert_eq!(
            compile(&pipeline)
                .steps
                .iter()
                .map(|s| s.canonical_cpu)
                .collect::<Vec<_>>(),
            [true, false, false]
        );
        pipeline.nodes[2].operation = levels(reference(2), 1.);
        assert!(!compile(&pipeline).requires_canonical_cpu_preparation());
    }
    #[test]
    fn normal_blend_only_admits_proven_opaque_predecessors_without_canonical_inputs() {
        let grid = ProcessingGrid {
            crs: Crs::Epsg { code: 2056 },
            origin: [0., 3.],
            resolution_m: 1.,
            width: 3,
            height: 3,
        };
        let mut pipeline = TerrainPipeline {
            version: 1,
            nodes: vec![
                TerrainNode {
                    id: node_id(1),
                    enabled: true,
                    bypass: None,
                    operation: TerrainOperation::Classic {
                        elevation: TerrainInput::OriginalElevation,
                        algorithm: ClassicAlgorithm::HornLambertV1,
                        azimuth_deg: 315.,
                        altitude_deg: 45.,
                        z_factor: 1.,
                    },
                },
                TerrainNode {
                    id: node_id(2),
                    enabled: true,
                    bypass: None,
                    operation: TerrainOperation::ShadeToColorV1 {
                        shade: reference(1),
                    },
                },
                TerrainNode {
                    id: node_id(3),
                    enabled: false,
                    bypass: Some(reference(2)),
                    operation: TerrainOperation::ShadeToColorV1 {
                        shade: reference(1),
                    },
                },
                TerrainNode {
                    id: node_id(4),
                    enabled: true,
                    bypass: None,
                    operation: TerrainOperation::BlendV1 {
                        bottom: reference(2),
                        top: reference(3),
                        mask: None,
                        mode: TerrainBlend::Normal,
                        opacity: 0.5,
                    },
                },
            ],
            output: reference(4),
        };
        let compile = |pipeline: &TerrainPipeline| {
            CompiledTerrainPlan::procedural(pipeline, &grid, TerrainQuality::Final, "opaque-proof")
                .unwrap()
        };
        assert!(!compile(&pipeline).requires_canonical_cpu_preparation());
        for mode in [
            TerrainBlend::Multiply,
            TerrainBlend::Screen,
            TerrainBlend::Overlay,
        ] {
            let TerrainOperation::BlendV1 { mode: stored, .. } = &mut pipeline.nodes[3].operation
            else {
                panic!()
            };
            *stored = mode;
            assert!(compile(&pipeline).requires_canonical_cpu_preparation());
        }
        let TerrainOperation::BlendV1 { mode, .. } = &mut pipeline.nodes[3].operation else {
            panic!()
        };
        *mode = TerrainBlend::Normal;
        pipeline.nodes.push(TerrainNode {
            id: node_id(5),
            enabled: true,
            bypass: None,
            operation: TerrainOperation::BlendV1 {
                bottom: reference(4),
                top: reference(2),
                mask: None,
                mode: TerrainBlend::Normal,
                opacity: 0.5,
            },
        });
        pipeline.output = reference(5);
        assert!(compile(&pipeline).requires_canonical_cpu_preparation());
    }
}
