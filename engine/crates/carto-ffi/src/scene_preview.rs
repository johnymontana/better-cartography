//! Reusable immutable terrain, rendered outside the document lock.
use crate::{EngineError, SceneSurfaceRead, TerrainOperationControl};
use carto_session::scene_surface::{PREVIEW_HEIGHT, PREVIEW_WIDTH, PreviewPose, SceneFrame};
use std::sync::Arc;

#[derive(uniffi::Object)]
pub struct ScenePreviewRead {
    pub(crate) frame: SceneFrame,
}

#[derive(uniffi::Record, Debug, Clone)]
pub struct ScenePreviewImage {
    pub width: u32,
    pub height: u32,
    pub triangles: u32,
    pub backend: String,
    pub warning: Option<String>,
    pub rgba: Vec<u8>,
}

#[uniffi::export]
impl SceneSurfaceRead {
    pub fn preview(
        &self,
        tilted: bool,
        control: Arc<TerrainOperationControl>,
    ) -> Result<Arc<ScenePreviewRead>, EngineError> {
        let pose = if tilted {
            PreviewPose::Tilted
        } else {
            PreviewPose::Overhead
        };
        let frame = self.grid.preview(pose, &control.control)?;
        Ok(Arc::new(ScenePreviewRead { frame }))
    }
}

#[uniffi::export]
impl ScenePreviewRead {
    pub fn image(&self) -> ScenePreviewImage {
        let image = &self.frame.image;
        ScenePreviewImage {
            width: PREVIEW_WIDTH,
            height: PREVIEW_HEIGHT,
            triangles: image.triangles(),
            backend: image.backend().into(),
            warning: image.warning().map(str::to_owned),
            rgba: image.rgba().to_vec(),
        }
    }
}
