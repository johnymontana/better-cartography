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
        Self::from_pipeline(&document.pipeline, grid, quality, &identity)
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
        Self::from_pipeline(pipeline, grid, quality, content_revision.as_bytes())
    }
    fn from_pipeline(
        pipeline: &TerrainPipeline,
        grid: &ProcessingGrid,
        quality: TerrainQuality,
        identity: &[u8],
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
            let inputs = if !node.enabled {
                vec![(
                    node.bypass.ok_or_else(|| invalid("missing bypass"))?,
                    CellInsets::default(),
                )]
            } else {
                match &node.operation {
                    TerrainOperation::Classic { elevation, .. }
                    | TerrainOperation::Multidirectional { elevation, .. }
                    | TerrainOperation::SlopeDegreesV1 { elevation }
                    | TerrainOperation::AspectDegreesV1 { elevation } => {
                        vec![(*elevation, CellInsets::radius(1))]
                    }
                    TerrainOperation::VectorMaskV1 { .. } => vec![],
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
                    TerrainOperation::ShadeToColorV1 { shade } => {
                        vec![(*shade, CellInsets::default())]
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
            steps.push(Step {
                node: node.clone(),
                inputs: dependencies.iter().map(|(input, _)| *input).collect(),
                canonical_cpu: false,
                semantic: semantic_operation(&node.operation)?,
            });
            edges.push(dependencies);
            indices.insert(id, steps.len());
        }
        let output = index(pipeline.output, &indices)?;
        // Hard thresholds must see canonical CPU fields, including all numeric
        // ancestors. Mark only cones used by the actual output, never dead nodes.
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
            if active[i + 1]
                && step.node.enabled
                && matches!(
                    step.node.operation,
                    TerrainOperation::ElevationMaskV1 { .. }
                        | TerrainOperation::SlopeMaskV1 { .. }
                        | TerrainOperation::AspectMaskV1 { .. }
                )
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
                "terrain-node-context-v1",
                grid,
                quality,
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
            serde_json::to_vec(&(pipeline, grid, quality)).map_err(|e| invalid(e.to_string()))?,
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
        required_windows(&self.edges, self.output, window, &self.grid)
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
fn semantic_operation(operation: &TerrainOperation) -> Result<Vec<u8>> {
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
    let mut value = serde_json::to_value(operation).map_err(|e| invalid(e.to_string()))?;
    normalize(&mut value);
    serde_json::to_vec(&value).map_err(|e| invalid(e.to_string()))
}
