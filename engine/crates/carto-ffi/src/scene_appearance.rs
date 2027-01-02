//! Typed view state and undoable appearance edits. Pixels travel with the
//! geographic surface, never as a separate, potentially stale snapshot.
use crate::{Engine, EngineError, SceneSurfaceRead};

/// North-first, matching the inspected sample grid. Colors are straight
/// RGBA8. The mask is linear coverage from 0 (land) to 255 (water).
#[derive(Debug, Clone, uniffi::Record)]
pub struct SceneTexturePasses {
    pub width: u32,
    pub height: u32,
    pub color_space: String,
    pub land_albedo_rgba: Vec<u8>,
    pub albedo_rgba: Vec<u8>,
    pub shaded_rgba: Vec<u8>,
    pub water_mask: Vec<u8>,
    pub water_fingerprint: Option<String>,
    pub warnings: Vec<String>,
}

#[uniffi::export]
impl SceneSurfaceRead {
    pub fn appearance_textures(&self) -> Option<SceneTexturePasses> {
        self.grid.textures.as_ref().map(|value| SceneTexturePasses {
            width: self.grid.width,
            height: self.grid.height,
            color_space: value.color_space.clone(),
            land_albedo_rgba: value.land_albedo_rgba.clone(),
            albedo_rgba: value.albedo_rgba.clone(),
            shaded_rgba: value.shaded_rgba.clone(),
            water_mask: value.water_mask.clone(),
            water_fingerprint: value.water_fingerprint.clone(),
            warnings: value.warnings.clone(),
        })
    }
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct SceneMaskSource {
    pub layer_id: String,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct SceneAppearanceInfo {
    pub revision: u64,
    pub palette: String,
    pub shaded: bool,
    pub water_layer_id: Option<String>,
    pub water_visible: bool,
    pub candidates: Vec<SceneMaskSource>,
    pub warnings: Vec<String>,
}

#[uniffi::export]
impl Engine {
    pub fn scene_appearance(&self, scene_id: String) -> Result<SceneAppearanceInfo, EngineError> {
        self.with(|session| {
            let info = session.scene_appearance(&scene_id)?;
            Ok(SceneAppearanceInfo {
                revision: info.revision,
                palette: info.palette,
                shaded: info.shaded,
                water_layer_id: info.water_layer_id,
                water_visible: info.water_visible,
                candidates: info
                    .candidates
                    .into_iter()
                    .map(|l| SceneMaskSource {
                        layer_id: l.layer_id,
                        name: l.name,
                    })
                    .collect(),
                warnings: info.warnings,
            })
        })
    }

    pub fn set_scene_appearance(
        &self,
        scene_id: String,
        palette: String,
        shaded: bool,
        water_layer_id: Option<String>,
        water_visible: bool,
        expected_revision: u64,
    ) -> Result<bool, EngineError> {
        self.with(|session| {
            session.set_scene_appearance(
                &scene_id,
                &palette,
                shaded,
                water_layer_id.as_deref(),
                water_visible,
                expected_revision,
            )
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn unknown_scene_cannot_receive_an_appearance() {
        let engine = Engine::new();
        let rev = engine.terrain_scenes().unwrap().revision;
        let id = uuid::Uuid::new_v4().to_string();
        assert!(engine.scene_appearance(id.clone()).is_err());
        assert!(
            engine
                .set_scene_appearance(id, "linked".into(), true, None, false, rev)
                .is_err()
        );
        assert_eq!(engine.terrain_scenes().unwrap().revision, rev);
    }
}
