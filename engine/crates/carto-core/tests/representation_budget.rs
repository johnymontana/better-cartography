//! A changed-source edit remains charged while it is held. Reconciling that
//! same path reuses its allowance and Undo restores the full held conflict.
use carto_core::command::{Command, SetFeatureOverride};
use carto_core::feature_override::{
    FeatureOverrideConflict, FeatureOverrideConflictReason, FeatureScope, GeometryOverride,
    MAX_LAYER_REPRESENTATION_VERTICES, MAX_REPRESENTATION_VERTICES, SourcePath,
};
use carto_core::{Crs, FeatureOverride, Layer, Project, VectorSource, VectorStyle};

#[test]
fn active_and_held_nodes_share_one_layer_budget() {
    let mut layer = Layer::vector(
        "Survey",
        VectorSource::Table {
            table: "survey".into(),
            geometry_column: "geom".into(),
            crs: Crs::WGS84,
            derived: None,
        },
        VectorStyle::default(),
    );
    let id = layer.id;
    let edited = FeatureOverride {
        geometry: Some(GeometryOverride {
            base_hash: "a".repeat(64),
            crs: Crs::WGS84,
            path: SourcePath::MultiPoint(vec![[10., 50.]; MAX_REPRESENTATION_VERTICES]),
        }),
        ..Default::default()
    };
    let paths = MAX_LAYER_REPRESENTATION_VERTICES / MAX_REPRESENTATION_VERTICES;
    for i in 1..paths {
        layer
            .feature_overrides
            .set(FeatureScope::Layer, &i.to_string(), Some(edited.clone()));
    }
    layer
        .feature_overrides
        .push_conflict(FeatureOverrideConflict {
            scope: FeatureScope::Layer,
            key: "0".into(),
            reason: FeatureOverrideConflictReason::GeometryChanged,
            from_release: "survey-1".into(),
            feature_override: edited.clone(),
            kept: false,
        });
    layer.feature_overrides.validate_for(&layer.kind).unwrap();
    let before = layer.feature_overrides.clone();
    let mut project = Project::new("Representation budget");
    project.layers.push(layer);
    let mut extra = SetFeatureOverride::new(
        id,
        FeatureScope::Layer,
        paths.to_string(),
        Some(edited.clone()),
        None,
    );
    assert!(
        extra
            .apply(&mut project)
            .unwrap_err()
            .to_string()
            .contains("vertices")
    );
    assert_eq!(project.layer(id).unwrap().feature_overrides, before);

    let mut reconcile = SetFeatureOverride::new(id, FeatureScope::Layer, "0", Some(edited), None)
        .reconcile_geometry();
    reconcile.apply(&mut project).unwrap();
    assert!(
        project
            .layer(id)
            .unwrap()
            .feature_overrides
            .conflicts
            .is_empty()
    );
    reconcile.revert(&mut project).unwrap();
    assert_eq!(project.layer(id).unwrap().feature_overrides, before);
}
