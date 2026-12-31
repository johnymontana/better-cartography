//! Draft proof pixels come from an immutable, revision-bound plate in
//! carto-session. Only the encoded crop crosses the native bridge.
use crate::{Engine, EngineError, TerrainOperationControl};
use carto_session::terrain_proof as session;
use std::sync::Arc;

#[derive(Clone, uniffi::Record)]
pub struct TerrainProofUsage {
    pub width: u32,
    pub height: u32,
    pub dpi: u32,
    pub tile_side: u32,
    pub tiles: u32,
    pub frames: u32,
    pub peak_memory_bytes: u64,
    pub disk_bytes: u64,
    pub revision: u64,
    pub warnings: Vec<String>,
}

#[derive(uniffi::Object)]
pub struct TerrainPageProof {
    inner: session::TerrainPageProof,
}

#[uniffi::export]
impl TerrainPageProof {
    pub fn usage(&self) -> TerrainProofUsage {
        let r = self.inner.usage();
        TerrainProofUsage {
            width: r.width,
            height: r.height,
            dpi: r.dpi,
            tile_side: r.tile_side,
            tiles: r.tiles,
            frames: r.frames,
            peak_memory_bytes: r.peak_memory_bytes,
            disk_bytes: r.disk_bytes,
            revision: r.revision,
            warnings: r.warnings,
        }
    }
}

#[uniffi::export]
impl Engine {
    pub fn prepare_terrain_proof(
        &self,
        page_id: String,
        expected_revision: u64,
        dpi: u32,
        tile_side: u32,
        control: Arc<TerrainOperationControl>,
    ) -> Result<Arc<TerrainPageProof>, EngineError> {
        let snapshot = self.with(|s| {
            s.snapshot_terrain_proof(
                &page_id,
                expected_revision,
                dpi,
                tile_side,
                control.control.clone(),
            )
        })?;
        let prepared = snapshot.prepare()?;
        let inner = self.with(|s| s.finish_terrain_proof(prepared))?;
        Ok(Arc::new(TerrainPageProof { inner }))
    }

    #[allow(clippy::too_many_arguments)]
    pub fn read_terrain_proof(
        &self,
        proof: Arc<TerrainPageProof>,
        x: u32,
        y: u32,
        width: u32,
        height: u32,
        output_width: u32,
        output_height: u32,
    ) -> Result<Vec<u8>, EngineError> {
        self.with(|s| proof.inner.verify(s))?;
        let png = proof
            .inner
            .read_png([x, y, width, height], [output_width, output_height])?;
        self.with(|s| proof.inner.verify(s))?;
        Ok(png)
    }
}
