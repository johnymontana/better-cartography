//! Versioned starter settings shared by CLI/native clients. These are editable
//! cartographic starting points, not claims of official Swiss map reproduction
//! or human acceptance. Presets never contain sources, processing grids or DPI.
use super::*;

const GENERALIZATION_V1: [&str; 6] = [
    include_str!("presets/classic-25000-v1.json"),
    include_str!("presets/classic-100000-v1.json"),
    include_str!("presets/classic-500000-v1.json"),
    include_str!("presets/swiss-25000-v1.json"),
    include_str!("presets/swiss-100000-v1.json"),
    include_str!("presets/swiss-500000-v1.json"),
];

/// Frozen initial settings. Any changed algorithm/parameter defaults receive a
/// new preset identity/revision; existing documents remain self-contained.
pub fn builtin_generalization_presets() -> Result<Vec<TerrainPreset>, SessionError> {
    GENERALIZATION_V1
        .into_iter()
        .map(|json| {
            let preset: TerrainPreset = serde_json::from_str(json)
                .map_err(|e| error(format!("invalid built-in terrain preset: {e}")))?;
            preset.validate().map_err(diagnostics)?;
            Ok(preset)
        })
        .collect()
}
impl Session {
    /// Uses the same single undoable pipeline/settings command as user presets.
    /// The built-in library does not overwrite the user's project preset list.
    pub fn apply_builtin_terrain_preset(
        &mut self,
        layer: &str,
        name: &str,
    ) -> Result<bool, SessionError> {
        let preset = builtin_terrain_preset(name)?;
        self.apply_terrain_preset(layer, &preset)
    }
}

/// The built-in preset `name` of [`builtin_terrain_presets`].
pub(crate) fn builtin_terrain_preset(name: &str) -> Result<TerrainPreset, SessionError> {
    builtin_terrain_presets()?
        .into_iter()
        .find(|p| p.id == name)
        .ok_or_else(|| error("built-in terrain preset not found"))
}

/// Full frozen starter catalog, including the independent sky-view composition.
pub fn builtin_terrain_presets() -> Result<Vec<TerrainPreset>, SessionError> {
    let mut presets = builtin_generalization_presets()?;
    let sky: TerrainPreset = serde_json::from_str(include_str!(
        "presets/multidirectional-sky-view-25000-v1.json"
    ))
    .map_err(|e| error(e.to_string()))?;
    sky.validate().map_err(diagnostics)?;
    presets.push(sky);
    Ok(presets)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn versioned_generalization_presets_keep_ground_parameters_across_scales() {
        let presets = builtin_generalization_presets().unwrap();
        assert_eq!(presets.len(), 6);
        assert_eq!(presets, builtin_generalization_presets().unwrap());
        for family in presets.chunks_exact(3) {
            for (preset, scale) in family.iter().zip([25_000.0, 100_000.0, 500_000.0]) {
                assert_eq!(preset.version, PRESET_VERSION);
                assert_eq!(preset.revision, 1);
                assert_eq!(preset.map_scale_denominator, scale);
                assert_eq!(preset.pipeline, family[0].pipeline);
                let encoded = serde_json::to_string(preset).unwrap();
                assert_eq!(
                    serde_json::from_str::<TerrainPreset>(&encoded).unwrap(),
                    *preset
                );
                let scale_nodes: Vec<_> = preset
                    .pipeline
                    .nodes
                    .iter()
                    .filter_map(|node| match node.operation {
                        TerrainOperation::ScaleBlendShadeV1 { scale_anchors, .. } => {
                            Some(scale_anchors)
                        }
                        _ => None,
                    })
                    .collect();
                assert_eq!(scale_nodes, vec![[25_000.0, 500_000.0]]);
            }
        }
        assert!(matches!(
            presets[0].pipeline.nodes[0].operation,
            TerrainOperation::GaussianV1 {
                sigma_m: 15.0,
                truncate_sigma: 3.0,
                ..
            }
        ));
        assert!(matches!(
            presets[3].pipeline.nodes[0].operation,
            TerrainOperation::BilateralV1 {
                spatial_sigma_m: 15.0,
                range_sigma_m: 30.0,
                truncate_sigma: 3.0,
                ..
            }
        ));
        assert!(matches!(
            presets[3].pipeline.nodes[1].operation,
            TerrainOperation::PeronaMalikV1 {
                diffusion_sigma_m: 60.0,
                gradient_threshold: 0.8,
                ..
            }
        ));
    }
}
