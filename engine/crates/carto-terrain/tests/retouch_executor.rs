//! External artwork revisions must invalidate only their consuming descendants.
use carto_core::{Crs, terrain::*};
use carto_terrain::{
    BudgetedTerrainTile, ElevationProvider, TerrainReadControl, TerrainReadError,
    executor::{ActualBackend, Backend, CompiledTerrainPlan, TerrainExecutor},
    masks::NoVectorMasks,
    retouch::{PreparedStroke, RetouchField, RetouchWork, TerrainRetouchProvider},
};

fn grid() -> ProcessingGrid {
    ProcessingGrid {
        crs: Crs::Epsg { code: 2056 },
        origin: [2_600_000., 1_200_000.],
        resolution_m: 1.,
        width: 16,
        height: 16,
    }
}
struct Surface {
    grid: ProcessingGrid,
    forbid_read: bool,
}
impl ElevationProvider for Surface {
    fn grid(&self) -> &ProcessingGrid {
        &self.grid
    }
    fn read(
        &mut self,
        window: GridWindow,
        control: &TerrainReadControl,
    ) -> Result<BudgetedTerrainTile, TerrainReadError> {
        assert!(
            !self.forbid_read,
            "painted masks have no elevation dependency"
        );
        let count = window.checked_cells().unwrap();
        let memory = control.reserve_bytes(count as u64 * 6)?;
        BudgetedTerrainTile::new(
            TerrainTile {
                window,
                values: TerrainValues::Elevation(vec![0.; count]),
                valid: vec![true; count],
                filled: vec![false; count],
            },
            memory,
        )
    }
}
struct Artwork {
    grid: ProcessingGrid,
    id: TerrainRetouchId,
    kind: TerrainRetouchKind,
    revision: u8,
    strength: f64,
    reads: usize,
}
impl TerrainRetouchProvider for Artwork {
    fn validate_grid(&self, grid: &ProcessingGrid) -> Result<(), TerrainReadError> {
        assert_eq!(grid, &self.grid);
        Ok(())
    }
    fn revision(&self, id: TerrainRetouchId) -> Option<[u8; 32]> {
        (id == self.id).then_some([self.revision; 32])
    }
    fn read(
        &mut self,
        id: TerrainRetouchId,
        window: GridWindow,
        control: &TerrainReadControl,
    ) -> Result<RetouchField, TerrainReadError> {
        assert_eq!(id, self.id);
        self.reads += 1;
        let stroke = PreparedStroke::new(
            &TerrainStrokeV1 {
                version: RETOUCH_VERSION,
                mode: if self.kind == TerrainRetouchKind::Shade {
                    TerrainBrushMode::Lighten
                } else {
                    TerrainBrushMode::PaintMask
                },
                brush: TerrainBrushV1 {
                    radius_m: 100.,
                    hardness: 1.,
                    strength: self.strength,
                },
                points: vec![TerrainEditPoint {
                    x: 8 * RETOUCH_SUBPIXELS,
                    y: 8 * RETOUCH_SUBPIXELS,
                }],
            },
            &self.grid,
            control,
        )?;
        let mut field = RetouchField::new(&self.grid, self.kind, window, control)?;
        field.apply(&stroke, &mut RetouchWork::new(1_000_000), control)?;
        Ok(field)
    }
}
fn node(operation: TerrainOperation) -> TerrainNode {
    TerrainNode {
        id: TerrainNodeId::new(),
        enabled: true,
        bypass: None,
        operation,
    }
}
fn reference(node: &TerrainNode) -> TerrainInput {
    TerrainInput::Node { id: node.id }
}

#[test]
fn changed_artwork_reuses_physical_shade_and_recomputes_only_its_descendants() {
    let control = TerrainReadControl::new(8 << 20).unwrap();
    let mut surface = Surface {
        grid: grid(),
        forbid_read: false,
    };
    let mut artwork = Artwork {
        grid: grid(),
        id: TerrainRetouchId::new(),
        kind: TerrainRetouchKind::Shade,
        revision: 1,
        strength: 0.5,
        reads: 0,
    };
    let shade = node(TerrainOperation::Classic {
        elevation: TerrainInput::OriginalElevation,
        algorithm: ClassicAlgorithm::HornLambertV1,
        azimuth_deg: 315.,
        altitude_deg: 30.,
        z_factor: 1.,
    });
    let retouched = node(TerrainOperation::RetouchShadeV1 {
        shade: reference(&shade),
        edits: artwork.id,
    });
    let color = node(TerrainOperation::ShadeToColorV1 {
        shade: reference(&retouched),
    });
    let pipeline = TerrainPipeline {
        version: PIPELINE_VERSION,
        output: reference(&color),
        nodes: vec![shade, retouched, color],
    };
    let plan =
        CompiledTerrainPlan::procedural(&pipeline, &surface.grid, TerrainQuality::Final, "flat-v1")
            .unwrap();
    let mut executor = TerrainExecutor::new(Backend::Cpu, 4 << 20);
    let window = GridWindow {
        x: 4,
        y: 4,
        width: 4,
        height: 4,
    };
    let first = executor
        .execute_window_with_resources(
            &plan,
            &mut surface,
            &mut NoVectorMasks,
            &mut artwork,
            window,
            &control,
        )
        .unwrap();
    let TerrainValues::Color(first_values) = &first.tile.values else {
        panic!("color output")
    };
    assert!(
        first_values
            .iter()
            .all(|v| (v[0] - 0.75).abs() < 1e-6 && v[3] == 1.)
    );
    drop(first);
    artwork.strength = 1.;
    artwork.revision = 2;
    let second = executor
        .execute_window_with_resources(
            &plan,
            &mut surface,
            &mut NoVectorMasks,
            &mut artwork,
            window,
            &control,
        )
        .unwrap();
    assert_eq!(second.stats.nodes[0].backend, ActualBackend::Cache);
    assert_eq!(second.stats.nodes[1].backend, ActualBackend::Cpu);
    assert_eq!(second.stats.nodes[2].backend, ActualBackend::Cpu);
    let TerrainValues::Color(values) = &second.tile.values else {
        panic!("color output")
    };
    assert!(values.iter().all(|v| *v == [1.; 4]));
    drop(second);
    let repeated = executor
        .execute_window_with_resources(
            &plan,
            &mut surface,
            &mut NoVectorMasks,
            &mut artwork,
            window,
            &control,
        )
        .unwrap();
    assert!(
        repeated
            .stats
            .nodes
            .iter()
            .all(|node| node.backend == ActualBackend::Cache)
    );
    assert_eq!(artwork.reads, 2);
    drop(repeated);
    executor.clear_cache();
    assert_eq!(control.used_bytes(), 0);
}

#[test]
fn painted_mask_only_graph_never_reads_elevation_and_keeps_exact_zero_valid() {
    let control = TerrainReadControl::new(2 << 20).unwrap();
    let mut surface = Surface {
        grid: grid(),
        forbid_read: true,
    };
    let mut artwork = Artwork {
        grid: grid(),
        id: TerrainRetouchId::new(),
        kind: TerrainRetouchKind::Mask,
        revision: 1,
        strength: 0.,
        reads: 0,
    };
    let mask = node(TerrainOperation::PaintedMaskV1 { edits: artwork.id });
    let pipeline = TerrainPipeline {
        version: 1,
        output: reference(&mask),
        nodes: vec![mask],
    };
    let plan = CompiledTerrainPlan::procedural(
        &pipeline,
        &surface.grid,
        TerrainQuality::Final,
        "unused-elevation",
    )
    .unwrap();
    let mut executor = TerrainExecutor::new(Backend::Cpu, 0);
    let result = executor
        .execute_window_with_resources(
            &plan,
            &mut surface,
            &mut NoVectorMasks,
            &mut artwork,
            GridWindow {
                x: 0,
                y: 0,
                width: 16,
                height: 16,
            },
            &control,
        )
        .unwrap();
    assert_eq!(result.tile.values, TerrainValues::Mask(vec![0.; 256]));
    assert!(result.tile.valid.iter().all(|v| *v));
    assert!(result.tile.filled.iter().all(|v| !*v));
    assert_eq!(artwork.reads, 1);
}
