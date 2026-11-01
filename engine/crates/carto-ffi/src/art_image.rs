//! Placed images on pages through the FFI (#874), as JSON text: each string
//! is the `carto_session` type serialized exactly (`schemas/art.schema.json`),
//! as `carto art add image --json` and `carto art get --json` print it.

use carto_session::{ImagePatch, ImageSpec, SessionError};

use crate::{Engine, EngineError};

fn failed(e: serde_json::Error) -> EngineError {
    EngineError::from(SessionError::from(e))
}

#[uniffi::export]
impl Engine {
    /// Put the PNG, JPEG or TIFF at an `ImageSpec` JSON object's `path` on
    /// a page, as one undo step; its `ArtRecord` as JSON. The file's bytes
    /// become a package asset, or reuse one with identical bytes; that is
    /// not undone. A file that is not a placeable image is refused with
    /// nothing added.
    pub fn art_add_image(&self, page_id: String, spec_json: String) -> Result<String, EngineError> {
        let spec: ImageSpec = serde_json::from_str(&spec_json).map_err(failed)?;
        let record = self.with(|s| s.add_image(&page_id, spec))?;
        serde_json::to_string(&record).map_err(failed)
    }

    /// One placed image's `ImageRecord` as JSON: its record and its
    /// `image` details (asset, sha256, pixel size, crop, page size,
    /// effective ppi, profile name, source file name).
    pub fn art_image_get(&self, art_id: String) -> Result<String, EngineError> {
        let image = self.with(|s| s.image_get(&art_id))?;
        serde_json::to_string(&image).map_err(failed)
    }

    /// Crop an image from an `ImagePatch` JSON object (`crop_px`, and
    /// `keep_scale`, true when absent), as one undo step; `false` when
    /// nothing changes. Refused for a locked node, a node that is not an
    /// image, and a crop outside the pixels, with nothing changed.
    pub fn art_image_set(&self, art_id: String, patch_json: String) -> Result<bool, EngineError> {
        let patch: ImagePatch = serde_json::from_str(&patch_json).map_err(failed)?;
        self.with(|s| s.set_image_crop(&art_id, patch))
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use crate::Engine;

    #[test]
    fn images_round_trip_engine_json_and_undo_exactly() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("q.png");
        std::fs::write(
            &path,
            carto_data::placed_image::test_images::quadrants("PNG", 8, 4, &[]),
        )
        .unwrap();
        let engine = Engine::new();
        let page: Value = serde_json::from_str(
            &engine
                .page_add(json!({"size_pt": [595.0, 842.0]}).to_string())
                .unwrap(),
        )
        .unwrap();
        let page_id = page["id"].as_str().unwrap().to_string();
        let spec = json!({"path": path, "at_pt": [56.0, 56.0], "width_pt": 80.0});
        let record: Value = serde_json::from_str(
            &engine
                .art_add_image(page_id.clone(), spec.to_string())
                .unwrap(),
        )
        .unwrap();
        let art = record["node"]["id"].as_str().unwrap().to_string();
        assert_eq!(record["node"]["kind"]["type"], "image");
        let image: Value =
            serde_json::from_str(&engine.art_image_get(art.clone()).unwrap()).unwrap();
        assert_eq!(image["node"], record["node"]);
        assert_eq!(image["image"]["asset"], "q.png");
        assert_eq!(image["image"]["size_pt"], json!([80.0, 40.0]));
        let before = engine.art_get(art.clone()).unwrap();
        assert!(
            engine
                .art_image_set(art.clone(), json!({"crop_px": [4, 0, 4, 4]}).to_string())
                .unwrap()
        );
        assert_ne!(engine.art_get(art.clone()).unwrap(), before);
        engine.undo().unwrap();
        assert_eq!(engine.art_get(art.clone()).unwrap(), before);
        // Bad crops, unknown fields and malformed JSON are errors, not
        // panics or changes.
        assert!(
            engine
                .art_image_set(art.clone(), json!({"crop_px": [4, 0, 5, 4]}).to_string())
                .is_err()
        );
        assert!(engine.art_image_set(art.clone(), "{".into()).is_err());
        assert!(
            engine
                .art_add_image(page_id, json!({"path": path, "zoom": 2}).to_string())
                .is_err()
        );
        assert_eq!(engine.art_get(art).unwrap(), before);
    }
}
