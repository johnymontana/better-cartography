//! Where a layer's data came from (#57, CAT-06A): the source record an
//! acquisition stores with the layer it adds, saved in `project.json` and
//! kept through Undo, Save and reopen.
//!
//! The catalog snapshot is stored as the exact JSON of
//! `carto_catalog::SourceSnapshot` (`catalog.schema.json#/$defs/SourceSnapshot`)
//! rather than as that type, because `carto-catalog` depends on this crate.
//! `carto-session` reads it back typed (`Session::layer_source`); a record
//! this build cannot parse is reported there as an error, never dropped.

use serde::{Deserialize, Serialize};

/// Declared parameters of a Build Terrain Surface run. The produced terrain
/// child retains the exact source/grid/pipeline; its contour sibling retains
/// the original-support generation descriptor and feature hash.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TerrainSurfaceRecipe {
    pub source_layer: crate::LayerId,
    pub azimuth_deg: f64,
    pub altitude_deg: f64,
    pub z_factor: f64,
    pub fill_small_voids: bool,
    pub contour_interval_m: f64,
}

impl TerrainSurfaceRecipe {
    pub fn validate(&self) -> Result<(), String> {
        if !(0.0..=360.0).contains(&self.azimuth_deg) {
            return Err("Light azimuth must be between 0 and 360 degrees".into());
        }
        if !(self.altitude_deg > 0. && self.altitude_deg <= 90.) {
            return Err("Light altitude must be above 0 and at most 90 degrees".into());
        }
        if !self.z_factor.is_finite() || self.z_factor <= 0. {
            return Err("Vertical exaggeration must be positive and finite".into());
        }
        if !self.contour_interval_m.is_finite() || self.contour_interval_m <= 0. {
            return Err("Contour interval must be positive and finite".into());
        }
        Ok(())
    }
}

/// A layer's source record. Layers without one (a local file, a tile
/// source, a group) have no `source` field at all.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum LayerSource {
    /// A materialized, independently styled local GeoTIFF.
    RasterPreparationV1 {
        recipe: Box<crate::raster_preparation::RasterPreparation>,
        /// Original catalog evidence retained at adoption, independent of the input layer.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        catalog_snapshot: Option<serde_json::Value>,
    },
    /// Content identity, displayed file name and the exact reviewed choices.
    /// Local paths stay out of provenance and no source is reopened on load.
    LocalFileV1 {
        file: String,
        driver: String,
        sublayer: String,
        sha256: String,
        selection: serde_json::Value,
    },
    /// A group built in Geoprocessing (#760); versioned independently of
    /// the editable child layers and their current visual styles.
    TerrainSurfaceV1 { recipe: TerrainSurfaceRecipe },
    /// Added from the data catalog: what the acquisition delivered.
    Catalog {
        /// `catalog.schema.json#/$defs/SourceSnapshot`, as the job returned it.
        snapshot: serde_json::Value,
    },
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Layer, LayerId, Project};
    use serde_json::json;

    #[test]
    fn surface_lineage_requires_schema_eight_and_removal_restores_the_baseline() {
        let mut project = Project::new("Terrain recipes");
        let baseline = serde_json::to_value(&project).unwrap();
        let schema = serde_json::to_value(crate::schema::project()).unwrap();
        let validator = jsonschema::validator_for(&schema).unwrap();
        assert!(validator.is_valid(&baseline));
        let layer = || {
            let mut group = Layer::group("Relief and contours", vec![]);
            group.source = Some(LayerSource::TerrainSurfaceV1 {
                recipe: TerrainSurfaceRecipe {
                    source_layer: LayerId::new(),
                    azimuth_deg: 315.,
                    altitude_deg: 45.,
                    z_factor: 1.,
                    fill_small_voids: true,
                    contour_interval_m: 10.,
                },
            });
            group
        };
        // The minimum is the maximum required by either feature, independent
        // of edit order. Validate the runtime and published JSON Schema at each
        // history boundary and reject every forged minimum for these contents.
        for visibility_first in [true, false] {
            use crate::command::{AddLayer, History};
            use crate::visibility::{SetVisibilitySettings, VisibilitySettings};
            let mut mixed = Project::new("Survey");
            let mut history = History::new();
            let minimum = |p: &Project, version| {
                let mut json = serde_json::to_value(p).unwrap();
                assert_eq!(p.schema_version, version);
                assert!(validator.is_valid(&json));
                assert_eq!(Project::from_json(&json.to_string()).unwrap(), *p);
                for wrong in [6, 7, 8, 9].into_iter().filter(|n| *n != version) {
                    json["schema_version"] = wrong.into();
                    assert!(!validator.is_valid(&json));
                    assert!(Project::from_json(&json.to_string()).is_err());
                }
            };
            let first_version = if visibility_first { 7 } else { 8 };
            minimum(&mixed, 6);
            for (i, add_visibility) in [visibility_first, !visibility_first]
                .into_iter()
                .enumerate()
            {
                if add_visibility {
                    let declaration = VisibilitySettings::montana_atlas(mixed.document_id);
                    history
                        .execute(
                            &mut mixed,
                            Box::new(SetVisibilitySettings::new(None, declaration)),
                        )
                        .unwrap();
                } else {
                    history
                        .execute(
                            &mut mixed,
                            Box::new(AddLayer {
                                layer: Layer::group("Survey", vec![layer()]),
                                index: None,
                            }),
                        )
                        .unwrap();
                }
                let version = if i == 0 { first_version } else { 8 };
                minimum(&mixed, version);
                // A measurement policy raises either minimum to 9. Its Undo
                // must restore the exact terrain/visibility minimum. A detached
                // capture dropping all terrain groups still needs its policy.
                let mut policy_history = History::new();
                let mut measured = mixed.clone();
                policy_history
                    .execute(
                        &mut measured,
                        Box::new(crate::measurement::SetMeasurementPolicy::new(
                            Default::default(),
                        )),
                    )
                    .unwrap();
                minimum(&measured, 9);
                let mut capture = measured.clone();
                capture.replace_layers(vec![]);
                minimum(&capture, 9);
                policy_history.undo(&mut measured).unwrap();
                minimum(&measured, version);
                policy_history.redo(&mut measured).unwrap();
                minimum(&measured, 9);
                let mut invalid = serde_json::to_value(&measured).unwrap();
                invalid["measurement_policy"] = json!(null);
                assert!(!validator.is_valid(&invalid));
                assert!(Project::from_json(&invalid.to_string()).is_err());
            }
            history.undo(&mut mixed).unwrap();
            minimum(&mixed, first_version);
            history.undo(&mut mixed).unwrap();
            minimum(&mixed, 6);
            history.redo(&mut mixed).unwrap();
            minimum(&mixed, first_version);
            history.redo(&mut mixed).unwrap();
            minimum(&mixed, 8);
            mixed.replace_layers(vec![]);
            minimum(&mixed, 7);
        }
        let first = layer();
        let id = first.id;
        let outer = Layer::group("Insets", vec![first]);
        project.attach(None, 0, outer).unwrap();
        let second = layer();
        let other = second.id;
        project.attach(None, 1, second).unwrap();
        let saved = serde_json::to_value(&project).unwrap();
        assert_eq!(saved["schema_version"], 8);
        assert!(validator.is_valid(&saved));
        assert_eq!(Project::from_json(&saved.to_string()).unwrap(), project);

        for (mut bad, version) in [
            (saved.clone(), 6),
            (baseline.clone(), 8),
            (baseline.clone(), 7),
        ] {
            bad["schema_version"] = version.into();
            assert!(!validator.is_valid(&bad));
            assert!(Project::from_json(&bad.to_string()).is_err());
        }
        // A malformed declaration is never silently discarded by a v8 reader.
        let mut unknown = saved;
        unknown["visibility"] = json!({});
        assert!(!validator.is_valid(&unknown));
        assert!(Project::from_json(&unknown.to_string()).is_err());

        project.detach(other).unwrap();
        assert_eq!(project.schema_version, 8);
        let removed = project.detach(id).unwrap();
        assert_eq!(project.schema_version, 6);
        project.attach(None, 0, removed).unwrap();
        assert_eq!(project.schema_version, 8);
        project.replace_layers(vec![Layer::group("Selected layers only", vec![])]);
        assert_eq!(project.schema_version, 6);
        assert!(project.to_json().is_ok());
    }
}
