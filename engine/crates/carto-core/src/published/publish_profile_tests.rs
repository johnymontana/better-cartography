use super::command::{RemovePublishProfile, SetPublishProfile};
use super::profile::{PublishProfile, PublishQuality, PublishSheet};
use crate::command::{Command, History};
use crate::{Bbox, Crs, LayerId, PageId, Project, package};
use serde_json::json;
use uuid::Uuid;

fn profile(name: &str) -> PublishProfile {
    let view = PublishSheet::view(Bbox::new(-111., 43., -110., 44.), Crs::WGS84);
    serde_json::from_value(json!({
        "id": Uuid::new_v4(),
        "name": name,
        "destination": {"reader_map":{"sheets":[view]}}
    }))
    .unwrap()
}

#[test]
fn publish_profile_commands_retain_identity_order_and_minimum_reader_on_undo_redo() {
    let mut project = Project::new("Field atlas");
    project.set_measurement_policy(Some(Default::default()));
    let previous_reader = project.schema_version;
    let mut history = History::new();
    let first = profile("Field");
    let second = profile("Students");
    for p in [&first, &second] {
        history
            .execute(&mut project, Box::new(SetPublishProfile::new(p.clone())))
            .unwrap();
        assert_eq!(project.schema_version, 40);
    }
    let mut renamed = first.clone();
    renamed.name = "Trip".into();
    history
        .execute(
            &mut project,
            Box::new(SetPublishProfile::new(renamed.clone())),
        )
        .unwrap();
    assert_eq!(project.publish_profiles, [renamed.clone(), second.clone()]);
    history.undo(&mut project).unwrap();
    assert_eq!(project.publish_profiles, [first.clone(), second.clone()]);
    history.redo(&mut project).unwrap();

    for id in [first.id, second.id] {
        history
            .execute(&mut project, Box::new(RemovePublishProfile::new(id)))
            .unwrap();
    }
    assert_eq!(project.schema_version, previous_reader);
    assert!(!project.to_json().unwrap().contains("publish_profiles"));
    history.undo(&mut project).unwrap();
    history.undo(&mut project).unwrap();
    assert_eq!(project.publish_profiles, [renamed, second]);
    assert_eq!(project.schema_version, 40);
    history.redo(&mut project).unwrap();
    history.redo(&mut project).unwrap();
    assert_eq!(project.schema_version, previous_reader);
}

#[test]
fn publish_profile_package_round_trip_keeps_settings_and_unresolved_references() {
    let mut project = Project::new("Field atlas");
    let layer = LayerId::new();
    let profile: PublishProfile = serde_json::from_value(json!({
        "id": Uuid::new_v4(),
        "name": "Field",
        "destination":{"reader_map":{
            "quality":"lossless",
            "sheets":[
                {"kind":"view","width_pt":490.5,"height_pt":730,
                 "extent":project.view.extent,"crs":project.crs},
                {"kind":"page","page_id": PageId::new()}
            ],
            "groups":[{"name":"Water","layers":[layer]}],
            "picks":[{"layer_id":layer,"title_field":"name","fields":["kind"],"label_field":"short"}],
            "position":false,"credits":["River survey"],"onward_sharing":"ask_author",
            "return_hint":"Send the field notes to the group."
        }}
    })).unwrap();
    let settings = profile.settings();
    assert_eq!(settings.density, 12);
    assert_eq!(settings.quality, PublishQuality::Lossless);
    assert!(settings.groups[0].default_on);
    SetPublishProfile::new(profile).apply(&mut project).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Atlas.bcarto");
    assert_eq!(package::save(&project, &path).unwrap().schema_version, 40);
    assert_eq!(package::load(&path).unwrap(), project);
    assert!(
        package::inspect_unknown_keys(project.to_json().unwrap().as_bytes())
            .unwrap()
            .is_empty()
    );
}

#[test]
fn publish_profile_gates_match_project_schema_and_reject_reserved_versions() {
    let mut project = Project::new("Field");
    let schema = jsonschema::validator_for(&crate::schema::project().to_value()).unwrap();
    let legacy = serde_json::to_value(&project).unwrap();
    assert!(schema.is_valid(&legacy));
    assert!(legacy.get("publish_profiles").is_none());
    let rejected = |value: &serde_json::Value| {
        assert!(!schema.is_valid(value), "{value}");
        assert!(Project::from_json(&value.to_string()).is_err(), "{value}");
    };
    let mut invalid = legacy.clone();
    invalid["publish_profiles"] = json!([]);
    rejected(&invalid);
    let mut invalid = legacy;
    invalid["schema_version"] = json!(40);
    rejected(&invalid);

    SetPublishProfile::new(profile("Field"))
        .apply(&mut project)
        .unwrap();
    let wire = serde_json::to_value(&project).unwrap();
    assert!(schema.is_valid(&wire));
    for version in 32..40 {
        let mut invalid = wire.clone();
        invalid["schema_version"] = json!(version);
        rejected(&invalid);
        if version > 32 {
            assert!(!crate::project::supported_schema_version(version));
        }
    }
    for (pointer, bad) in [
        ("/publish_profiles", json!([])),
        (
            "/publish_profiles/0/destination/reader_map/density",
            json!(11),
        ),
        (
            "/publish_profiles/0/destination/reader_map/sheets",
            json!([]),
        ),
    ] {
        let mut invalid = wire.clone();
        *invalid.pointer_mut(pointer).unwrap() = bad;
        rejected(&invalid);
    }
    for (object, key) in [
        ("/publish_profiles/0", "id"),
        ("/publish_profiles/0", "destination"),
        ("/publish_profiles/0/destination/reader_map", "sheets"),
        (
            "/publish_profiles/0/destination/reader_map/sheets/0",
            "extent",
        ),
        ("/publish_profiles/0/destination/reader_map/sheets/0", "crs"),
    ] {
        let mut invalid = wire.clone();
        invalid
            .pointer_mut(object)
            .unwrap()
            .as_object_mut()
            .unwrap()
            .remove(key);
        rejected(&invalid);
    }
}

#[test]
fn publish_profile_invalid_saved_bounds_or_crs_are_never_taken_from_the_live_view() {
    let mut project = Project::new("Field");
    SetPublishProfile::new(profile("Field"))
        .apply(&mut project)
        .unwrap();
    let wire = serde_json::to_value(&project).unwrap();
    for (field, bad) in [
        ("extent", json!(Bbox::new(-110., 43., -110., 44.))),
        ("extent", json!(Bbox::new(-111., 44., -110., 43.))),
        ("crs", json!(Crs::Epsg { code: 0 })),
        (
            "crs",
            json!(Crs::Proj {
                definition: "  ".into()
            }),
        ),
        (
            "crs",
            json!(Crs::Proj {
                definition: "EPSG:4326\0extra".into()
            }),
        ),
    ] {
        let mut invalid = wire.clone();
        invalid["publish_profiles"][0]["destination"]["reader_map"]["sheets"][0][field] = bad;
        assert!(
            Project::from_json(&invalid.to_string()).is_err(),
            "{invalid}"
        );
    }
}

#[test]
fn publish_profile_invalid_changes_are_atomic() {
    let mut project = Project::new("Field");
    let first = profile("Field");
    SetPublishProfile::new(first.clone())
        .apply(&mut project)
        .unwrap();
    let original = project.clone();
    let mut history = History::new();
    let mut bad_id = profile("Trip");
    bad_id.id = Uuid::nil();
    for p in [bad_id, profile("Field"), profile(" ")] {
        assert!(
            history
                .execute(&mut project, Box::new(SetPublishProfile::new(p)))
                .is_err()
        );
    }
    assert!(
        history
            .execute(
                &mut project,
                Box::new(RemovePublishProfile::new(Uuid::new_v4()))
            )
            .is_err()
    );
    assert_eq!(project, original);
    assert!(!history.can_undo());
    project.publish_profiles.push(PublishProfile {
        name: "Trip".into(),
        ..first
    });
    assert!(project.to_json().is_err());
}
