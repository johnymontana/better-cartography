use super::*;
use crate::command::History;
use crate::{Project, package};

#[test]
fn reading_the_reference_template_is_stable_and_preserves_unknowns() {
    let project = Project::new("Empty");
    let first = VisibilitySettings::montana_atlas(project.document_id);
    assert_eq!(
        first,
        VisibilitySettings::montana_atlas(project.document_id)
    );
    assert_eq!(first.observer_height_m, None);
    assert_eq!(first.vertical_reference, VerticalReference::Unknown);
    assert!(first.executed_library_version.is_none());
    assert!(
        first
            .scenarios
            .iter()
            .all(|scenario| scenario.membership.is_none())
    );
    assert!(
        first
            .regions
            .iter()
            .all(|region| region.elevation.is_none() && region.grid.is_none())
    );
    assert_eq!(
        first
            .regions
            .iter()
            .map(|region| region.resolution_m)
            .collect::<Vec<_>>(),
        [30.0, 10.0, 10.0, 10.0, 10.0]
    );
    assert_eq!(first.poster_mm, [594.0, 420.0]);
    assert_eq!(
        first.sensitivity_distances_m,
        [20_000.0, 30_000.0, 50_000.0]
    );
    let encoded = project.to_json().unwrap();
    assert!(
        serde_json::from_str::<serde_json::Value>(&encoded)
            .unwrap()
            .get("visibility")
            .is_none()
    );
    assert!(Project::from_json(&encoded).unwrap().visibility.is_none());
    assert_eq!(project.revision, 0);
}

#[test]
fn one_setting_edit_round_trips_through_package_undo_and_redo() {
    let mut project = Project::new("Atlas");
    let mut history = History::new();
    let settings = VisibilitySettings::montana_atlas(project.document_id);
    history
        .execute(
            &mut project,
            Box::new(SetVisibilitySettings::new(None, settings.clone())),
        )
        .unwrap();
    let mut edited = settings.clone();
    edited.revision += 1;
    edited.observer_height_m = Some(0.0);
    edited.target_height_m = 12.25;
    history
        .execute(
            &mut project,
            Box::new(SetVisibilitySettings::new(
                Some(settings.clone()),
                edited.clone(),
            )),
        )
        .unwrap();
    let dir = tempfile::tempdir().unwrap();
    package::save(&project, dir.path()).unwrap();
    assert_eq!(package::load(dir.path()).unwrap(), project);
    history.undo(&mut project).unwrap();
    assert_eq!(project.visibility.as_ref(), Some(&settings));
    history.undo(&mut project).unwrap();
    assert!(project.visibility.is_none());
    history.redo(&mut project).unwrap();
    history.redo(&mut project).unwrap();
    assert_eq!(project.visibility, Some(edited));
}

#[test]
fn bad_crs_units_versions_and_physical_values_do_not_create_history() {
    let mut project = Project::new("Invalid");
    let mut history = History::new();
    let good = VisibilitySettings::montana_atlas(project.document_id);
    type Invalid = (&'static str, fn(&mut VisibilitySettings));
    let bad: &[Invalid] = &[
        ("version", |v| v.version = 2),
        ("processing_crs", |v| v.processing_crs = Crs::WGS84),
        ("processing_crs", |v| {
            v.processing_crs = Crs::Epsg { code: 999999 }
        }),
        ("horizontal_unit", |v| {
            v.horizontal_unit = VerticalUnit::InternationalFeet
        }),
        ("vertical_unit", |v| v.vertical_unit = VerticalUnit::Unknown),
        ("observer_height_m", |v| {
            v.observer_height_m = Some(f64::NAN)
        }),
        ("target_height_m", |v| v.target_height_m = -1.0),
        ("max_distance_m", |v| v.max_distance_m = f64::INFINITY),
        ("curvature_coefficient", |v| {
            v.curvature_coefficient = f64::NAN
        }),
        ("regions", |v| v.regions[0].name = v.regions[1].name.clone()),
        ("scenarios", |v| {
            v.scenarios[0].membership = Some(VisibilitySnapshot {
                layer_id: LayerId::new(),
                sha256: "mutable URL".into(),
            })
        }),
        ("executed_library_version", |v| {
            v.executed_library_version = Some("not executed".into())
        }),
    ];
    for (field, change) in bad {
        let mut v = good.clone();
        change(&mut v);
        assert_eq!(v.validate().unwrap_err().field, *field);
        let command = Box::new(SetVisibilitySettings::new(None, v));
        assert!(history.execute(&mut project, command).is_err());
        assert!(project.visibility.is_none());
        assert_eq!(project.revision, 0);
        assert!(!history.can_undo());
    }
}

#[test]
fn unsupported_or_invalid_stored_settings_fail_at_the_project_boundary() {
    let mut project = Project::new("Persisted");
    let mut settings = VisibilitySettings::montana_atlas(project.document_id);
    project.set_visibility(Some(settings.clone()));
    let mut encoded = serde_json::to_value(&project).unwrap();
    encoded["visibility"]["version"] = 99.into();
    assert!(
        Project::from_json(&encoded.to_string())
            .unwrap_err()
            .to_string()
            .contains("visibility.version")
    );
    settings.max_distance_m = f64::NAN;
    project.set_visibility(Some(settings));
    assert!(project.to_json().is_err());
}

#[test]
fn a_stale_declaration_cannot_replace_a_newer_edit() {
    let mut project = Project::new("Guard");
    let mut history = History::new();
    let settings = VisibilitySettings::montana_atlas(project.document_id);
    history
        .execute(
            &mut project,
            Box::new(SetVisibilitySettings::new(None, settings.clone())),
        )
        .unwrap();
    let mut stale = settings.clone();
    stale.target_height_m = 40.0;
    assert!(
        history
            .execute(
                &mut project,
                Box::new(SetVisibilitySettings::new(None, stale.clone()))
            )
            .is_err()
    );
    assert!(
        history
            .execute(
                &mut project,
                Box::new(SetVisibilitySettings::new(Some(settings.clone()), stale))
            )
            .is_err()
    );
    assert_eq!(project.visibility, Some(settings));
    assert_eq!(project.revision, 1);
}

#[test]
fn prepared_grid_estimates_count_payloads_and_cover_partial_preview_edges() {
    let mut settings = VisibilitySettings::montana_atlas(DocumentId::new());
    let region = &mut settings.regions[0];
    let limits = &mut settings.limits;
    assert_eq!(region.planning_estimate(31.0, limits), None);
    region.grid = Some(ProcessingGrid {
        crs: settings.processing_crs.clone(),
        origin: [500_000.0, 200_000.0],
        resolution_m: region.resolution_m,
        width: 10,
        height: 9,
    });
    // A 31 m radius needs two 30 m cells either side of the observer.
    limits.max_working_bytes = 25 * 14;
    limits.max_staging_bytes = 90 * 31 + 24;
    let Some(VisibilityEstimate::Estimated {
        final_grid,
        preview_grid,
    }) = region.planning_estimate(31.0, limits)
    else {
        panic!("bounded dimensions have an estimate");
    };
    assert_eq!(final_grid.observer_window, [5, 5]);
    assert_eq!(final_grid.working_payload_bytes, 350);
    assert_eq!(final_grid.staging_payload_bytes, 2815);
    assert!(!final_grid.exceeds_working_limit);
    assert!(final_grid.exceeds_staging_limit);
    assert_eq!((preview_grid.width, preview_grid.height), (3, 3));
    assert_eq!(preview_grid.observer_window, [3, 3]);
    assert_eq!(preview_grid.working_payload_bytes, 126);
    assert_eq!(preview_grid.staging_payload_bytes, 288);
    assert!(!preview_grid.exceeds_staging_limit);
}

#[test]
fn huge_valid_grid_returns_unrepresentable_instead_of_wrapping_byte_estimates() {
    let mut settings = VisibilitySettings::montana_atlas(DocumentId::new());
    settings.regions[0].grid = Some(ProcessingGrid {
        crs: settings.processing_crs.clone(),
        origin: [0.0, 0.0],
        resolution_m: 30.0,
        width: 1 << 31,
        height: 1 << 30,
    });
    settings.validate().unwrap();
    assert_eq!(
        settings.regions[0].planning_estimate(f64::MAX, &settings.limits),
        Some(VisibilityEstimate::Unrepresentable)
    );
}

#[test]
fn visibility_documents_require_a_reader_that_can_preserve_them() {
    let mut project = Project::new("Version gate");
    let dir = tempfile::tempdir().unwrap();
    let schema = jsonschema::validator_for(&crate::schema::project().to_value()).unwrap();
    let mut history = History::new();
    assert_eq!(
        package::save(&project, dir.path()).unwrap().schema_version,
        6
    );
    let legacy = serde_json::to_value(&project).unwrap();
    assert!(schema.is_valid(&legacy));
    let read = Project::from_json(&legacy.to_string()).unwrap();
    assert_eq!(read, project);
    let cmd =
        SetVisibilitySettings::new(None, VisibilitySettings::montana_atlas(project.document_id));
    history.execute(&mut project, Box::new(cmd)).unwrap();
    assert_eq!(
        package::save(&project, dir.path()).unwrap().schema_version,
        7
    );
    let saved = serde_json::to_value(&project).unwrap();
    assert_eq!(saved["schema_version"], 7);
    assert!(schema.is_valid(&saved));
    assert_eq!(package::load(dir.path()).unwrap(), project);

    let mut disguised = saved.clone();
    disguised["schema_version"] = 6.into();
    assert!(!schema.is_valid(&disguised));
    assert!(Project::from_json(&disguised.to_string()).is_err());
    let mut incomplete = saved;
    incomplete.as_object_mut().unwrap().remove("visibility");
    assert!(!schema.is_valid(&incomplete));
    assert!(Project::from_json(&incomplete.to_string()).is_err());

    history.undo(&mut project).unwrap();
    assert_eq!(
        package::save(&project, dir.path()).unwrap().schema_version,
        6
    );
    let undone = serde_json::to_value(&project).unwrap();
    assert_eq!(undone["schema_version"], 6);
    assert!(undone.get("visibility").is_none());
}
