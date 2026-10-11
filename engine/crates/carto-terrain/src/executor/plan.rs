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
}
#[derive(Debug, Clone)]
pub struct CompiledTerrainPlan {
    pub(crate) grid: ProcessingGrid,
    pub(crate) steps: Vec<Step>,
    pub(crate) edges: Vec<Vec<(usize, CellInsets)>>,
    pub(crate) output: usize,
    pub(crate) identity: [u8; 32],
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
        let identity = document
            .cache_key_material(
                GridWindow {
                    x: 0,
                    y: 0,
                    width: 1,
                    height: 1,
                },
                quality,
                "executor-shading-v1-r2",
            )
            .map_err(|e| invalid(format!("{e:?}")))?;
        Self::from_pipeline(&document.pipeline, grid, quality, identity.as_bytes())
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
            });
            edges.push(dependencies);
            indices.insert(id, steps.len());
        }
        let output = index(pipeline.output, &indices)?;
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
            quality,
        })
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
