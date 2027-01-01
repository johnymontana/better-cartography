//! Reusable immutable terrain, rendered outside the document lock.
use crate::{EngineError, SceneSurfaceRead, TerrainOperationControl};
use carto_session::scene_surface::{PreviewPose, SceneFrame};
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
    pub reserved_bytes: u64,
    pub render_micros: u64,
    /// Uniform step for a single lattice, or the overview step for a mixed view.
    pub spacing_m: f64,
    pub focus_spacing_m: Option<f64>,
    pub backend: String,
    pub warning: Option<String>,
}

#[uniffi::export]
impl SceneSurfaceRead {
    pub fn scene_id(&self) -> String {
        self.grid.scene_id.clone()
    }

    pub fn refinement_window(&self, pose: crate::SavedViewPose) -> Option<crate::SceneReadWindow> {
        self.grid
            .refinement_window(PreviewPose::View(pose.into()))
            .map(|w| crate::SceneReadWindow {
                x: w.x,
                y: w.y,
                width: w.width,
                height: w.height,
            })
    }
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
            width: image.width(),
            height: image.height(),
            triangles: image.triangles(),
            reserved_bytes: image.reserved_bytes,
            render_micros: image.render_micros,
            spacing_m: image.spacing_m,
            focus_spacing_m: image.focus_spacing_m,
            backend: image.backend().into(),
            warning: image.warning().map(str::to_owned),
        }
    }

    /// Both reads refer to the same immutable frame.
    pub fn rgba(self: Arc<Self>) -> ScenePixels {
        ScenePixels(self)
    }
}

/// A return-only byte sequence. UniFFI 0.32 lowers Vec<u8> one byte at a
/// time, even for top-level Data. Write the same wire format in one copy.
pub struct ScenePixels(Arc<ScenePreviewRead>);

impl uniffi::TypeId<crate::UniFfiTag> for ScenePixels {
    const TYPE_ID_META: uniffi::MetadataBuffer =
        <Vec<u8> as uniffi::TypeId<crate::UniFfiTag>>::TYPE_ID_META;
}

fn write_pixels(pixels: &[u8], out: &mut Vec<u8>) {
    let count = i32::try_from(pixels.len()).expect("validated preview is at most 8 MiB");
    out.reserve(pixels.len() + 4);
    out.extend_from_slice(&count.to_be_bytes());
    out.extend_from_slice(pixels);
}

// SAFETY: Same signed big-endian length, payload, ownership and allocator
// as UniFFI Vec<u8>. No pointer into the displayed frame crosses the FFI.
unsafe impl uniffi::Lower<crate::UniFfiTag> for ScenePixels {
    type FfiType = uniffi::RustBuffer;
    fn write(obj: Self, out: &mut Vec<u8>) {
        write_pixels(obj.0.frame.image.rgba(), out);
    }
    fn lower(obj: Self) -> Self::FfiType {
        Self::lower_into_rust_buffer(obj)
    }
}
uniffi::derive_ffi_traits!(impl LowerReturn<crate::UniFfiTag> for ScenePixels);

#[test]
fn preview_bytes_match_the_standard_uniffi_wire_format() {
    for pixels in [
        vec![],
        vec![0, 1, 127, 255],
        (0..=255).cycle().take(1024).collect(),
    ] {
        let mut actual = vec![9];
        let mut expected = actual.clone();
        write_pixels(&pixels, &mut actual);
        <Vec<u8> as uniffi::Lower<crate::UniFfiTag>>::write(pixels, &mut expected);
        assert_eq!(actual, expected);
    }
}
