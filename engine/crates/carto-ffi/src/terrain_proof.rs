//! Only a bounded crop crosses the native bridge. Each export captures a
//! separate full-resolution page and publishes from the engine directly.
use crate::{
    DocumentLifecycleControl, Engine, EngineError, TerrainOperationControl,
    print_delivery::verify_owner,
};
use carto_session::terrain_proof as session;
use std::path::Path;
use std::sync::Arc;

#[derive(Clone, Copy, uniffi::Enum)]
pub enum TerrainPngBackground {
    White,
    Transparent,
}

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

impl From<session::TerrainProofUsage> for TerrainProofUsage {
    fn from(r: session::TerrainProofUsage) -> Self {
        Self {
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

#[derive(uniffi::Object)]
pub struct TerrainPageProof {
    inner: session::TerrainPageProof,
}

#[uniffi::export]
impl TerrainPageProof {
    pub fn usage(&self) -> TerrainProofUsage {
        self.inner.usage().into()
    }
}

#[uniffi::export]
impl Engine {
    #[allow(clippy::too_many_arguments)]
    pub fn export_terrain_png(
        &self,
        page_id: String,
        owner: Arc<DocumentLifecycleControl>,
        expected_revision: u64,
        path: String,
        background: TerrainPngBackground,
        final_output: bool,
        replace_existing: bool,
        review_json: Option<String>,
        control: Arc<TerrainOperationControl>,
    ) -> Result<TerrainProofUsage, EngineError> {
        let options = session::TerrainPngOptions {
            draft: !final_output,
            transparent: matches!(background, TerrainPngBackground::Transparent),
            replace: replace_existing,
            review: review_json
                .as_deref()
                .map(session::parse_terrain_png_review)
                .transpose()?,
        };
        let snapshot = self.with(|s| {
            verify_owner(s, &owner)?;
            s.snapshot_terrain_png(
                &page_id,
                expected_revision,
                options,
                control.control.clone(),
            )
        })?;
        let prepared = snapshot.prepare(Path::new(&path))?;
        let issued = self.with(|s| s.finish_terrain_png(prepared))?;
        Ok(issued.publish()?.usage.into())
    }

    #[allow(clippy::too_many_arguments)]
    pub fn export_terrain_svg(
        &self,
        page_id: String,
        owner: Arc<DocumentLifecycleControl>,
        expected_revision: u64,
        path: String,
        background: TerrainPngBackground,
        outline_text: bool,
        final_output: bool,
        replace_existing: bool,
        review_json: Option<String>,
        control: Arc<TerrainOperationControl>,
    ) -> Result<TerrainProofUsage, EngineError> {
        let options = session::TerrainSvgOptions {
            draft: !final_output,
            transparent: matches!(background, TerrainPngBackground::Transparent),
            outline_text,
            replace: replace_existing,
            review: review_json
                .as_deref()
                .map(session::parse_terrain_svg_review)
                .transpose()?,
        };
        let snapshot = self.with(|s| {
            verify_owner(s, &owner)?;
            s.snapshot_terrain_svg(
                &page_id,
                expected_revision,
                options,
                control.control.clone(),
            )
        })?;
        let prepared = snapshot.prepare(Path::new(&path))?;
        let issued = self.with(|s| s.finish_terrain_svg(prepared))?;
        Ok(issued.publish()?.usage.into())
    }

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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terrain_svg_refuses_a_replaced_document_before_touching_the_destination() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("prior.svg");
        std::fs::write(&file, b"<svg/>").unwrap();
        let engine = Engine::new();
        let other = Engine::new();
        let result = engine.export_terrain_svg(
            "unread page".into(),
            other.document_lifecycle_control(),
            engine.revision(),
            file.to_str().unwrap().into(),
            TerrainPngBackground::Transparent,
            true,
            false,
            true,
            None,
            TerrainOperationControl::for_terrain_proof().unwrap(),
        );
        assert!(matches!(result, Err(e) if e.to_string().contains("closed or replaced")));
        assert_eq!(std::fs::read(file).unwrap(), b"<svg/>");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn terrain_png_rejects_a_foreign_owner_stale_revision_and_stop_before_writing() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("prior.png");
        std::fs::write(&file, b"prior image").unwrap();
        let engine = Engine::new();
        let other = Engine::new();
        let revision = engine.revision();
        let run = |owner, revision, control| match engine.export_terrain_png(
            "unread page".into(),
            owner,
            revision,
            file.to_str().unwrap().into(),
            TerrainPngBackground::White,
            false,
            true,
            None,
            control,
        ) {
            Ok(_) => panic!("must refuse before resolving the page"),
            Err(error) => error.to_string(),
        };
        let control = TerrainOperationControl::for_terrain_proof().unwrap();
        let wrong = run(
            other.document_lifecycle_control(),
            revision,
            control.clone(),
        );
        assert!(wrong.contains("closed or replaced"), "{wrong}");
        let owner = engine.document_lifecycle_control();
        let stale = run(owner.clone(), revision + 1, control.clone());
        assert!(stale.to_lowercase().contains("revision"), "{stale}");
        control.cancel();
        let stopped = run(owner, revision, control);
        assert!(stopped.to_lowercase().contains("cancel"), "{stopped}");
        assert_eq!(engine.revision(), revision);
        assert_eq!(std::fs::read(file).unwrap(), b"prior image");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }
}
