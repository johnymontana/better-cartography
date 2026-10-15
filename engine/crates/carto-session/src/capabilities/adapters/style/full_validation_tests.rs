//! #613: full documents, patches, native JSON and steps share validation.

use serde_json::{Value, json};

use super::tests::{COMPLEX_STYLE, invoke, problems, raster_session, session_with_complex_styles};
use crate::changeset::{ChangeSetError, ChangeSetSpec, ChangeStep};
use crate::{Outcome, SessionError};

fn spec(operation_id: &str, operation: &str, arguments: Value) -> ChangeSetSpec {
    ChangeSetSpec {
        operation_id: operation_id.into(),
        label: "Validate style".into(),
        expected_revision: None,
        reads: vec![],
        steps: vec![ChangeStep {
            operation: operation.into(),
            arguments,
        }],
    }
}

#[test]
fn full_documents_refuse_unknown_fields_at_the_same_leaf_as_patches_and_native_json() {
    let (mut s, _dir, id, _) = session_with_complex_styles();
    let before = s.project_json().unwrap();
    let revision = s.revision();
    let undo_label = s.undo_label().map(str::to_owned);
    let original: Value = serde_json::from_str(COMPLEX_STYLE).unwrap();
    for (index, (parent, key, value)) in [
        ("", "colour", json!("#ff0000")),
        ("/rules/0", "spacing", json!(4)),
        ("/rules/0/symbol", "opacity", json!(0.5)),
        ("/rules/0/symbol/layers/0", "width", json!(2)),
        ("/rules/0/symbol/layers/0", "colour", json!("#ff0000")),
        ("/rules/0/symbol/layers/0/color", "sqll", json!("pop")),
        ("/rules/1/symbol/layers/0/gradient", "angle", json!(45)),
        ("/rules/1/symbol/layers/0/gradient/kind", "radius", json!(2)),
        (
            "/rules/1/symbol/layers/0/gradient/stops/0",
            "opacity",
            json!(0.5),
        ),
        ("/rules/2/symbol/layers/0/stroke", "type", json!("stroke")),
        ("/rules/2/symbol/layers/1/halo", "colour", json!("#ffffff")),
    ]
    .into_iter()
    .enumerate()
    {
        let pointer = format!("{parent}/{key}");
        let mut document = original.clone();
        document
            .pointer_mut(parent)
            .unwrap()
            .as_object_mut()
            .unwrap()
            .insert(key.into(), value.clone());
        let expected = vec![(format!("/style{pointer}"), "unknown_field".into())];
        let args = json!({"layer_id": id, "style": document});
        let full = invoke(&mut s, "layer.style.set", args.clone());
        assert_eq!(problems(&full), expected, "{pointer}: {}", full.to_json());
        let patch = invoke(
            &mut s,
            "layer.style.set_patch",
            json!({"layer_id": id, "patch": [{"op": "add", "path": pointer, "value": value}]}),
        );
        assert_eq!(problems(&patch), expected, "{pointer}: {}", patch.to_json());
        let native = s.set_style_json(&id, &document.to_string()).unwrap_err();
        let SessionError::Validation(native) = native else {
            panic!("{pointer}: {native}");
        };
        assert_eq!(
            native
                .into_iter()
                .map(|p| (p.path, p.code))
                .collect::<Vec<_>>(),
            expected,
            "{pointer}: native JSON"
        );
        let error = s
            .begin_change_set(spec(&format!("closed-{index}"), "layer.style.set", args))
            .unwrap_err();
        let ChangeSetError::Invalid(errors) = error else {
            panic!("{pointer}: {error}");
        };
        assert_eq!(
            errors
                .into_iter()
                .map(|p| (p.path, p.code))
                .collect::<Vec<_>>(),
            vec![(
                format!("/steps/0/arguments/style{pointer}"),
                "unknown_field".into()
            )]
        );
        assert_eq!(
            s.project_json().unwrap(),
            before,
            "{pointer}: nothing changed"
        );
        assert_eq!(s.revision(), revision);
        assert_eq!(s.undo_label(), undo_label.as_deref());
        assert!(s.take_change_events().is_empty());
        assert!(s.change_sets().is_empty());
    }
}

#[test]
fn full_document_validation_preserves_existing_styles_and_every_preset() {
    let (mut s, _dir, id, _) = session_with_complex_styles();
    let original: Value = serde_json::from_str(&s.style_json(&id).unwrap()).unwrap();
    let start = s.revision();
    assert_eq!(
        invoke(
            &mut s,
            "layer.style.set",
            json!({"layer_id": id, "style": original})
        ),
        Outcome::Unchanged { revision: start }
    );
    assert!(!s.set_style_json(&id, &original.to_string()).unwrap());
    for preset in carto_core::library::presets() {
        let style = carto_core::library::fit_preset(preset, &["name"]);
        let document = serde_json::to_value(&style).unwrap();
        let outcome = invoke(
            &mut s,
            "layer.style.set",
            json!({"layer_id": id, "style": document}),
        );
        assert!(
            matches!(outcome, Outcome::Success { .. } | Outcome::Unchanged { .. }),
            "{}: {}",
            preset.id,
            outcome.to_json()
        );
        assert_eq!(s.style(&id).unwrap(), style);
        assert!(!s.set_style_json(&id, &document.to_string()).unwrap());
    }
}

#[test]
fn full_document_target_and_lock_checks_precede_closed_schema_checks() {
    let (mut s, _dir, id, locked) = session_with_complex_styles();
    let document = json!({"rules": [], "colour": "#ff0000"});
    assert!(matches!(
        s.set_style_json(&locked, &document.to_string()),
        Err(SessionError::Locked(_))
    ));
    assert!(matches!(
        s.set_style_json(
            "f9f5a389-53b0-4cbf-b495-a5d5f81377bb",
            &document.to_string()
        ),
        Err(SessionError::LayerNotFound(_))
    ));
    assert!(matches!(
        s.set_style_json(&id, "not json"),
        Err(SessionError::Style(_))
    ));
    assert!(matches!(
        s.set_style_json(&locked, "not json"),
        Err(SessionError::Locked(_))
    ));
}

#[test]
fn vector_full_style_step_on_raster_has_the_direct_prerequisite_refusal_without_metadata_io() {
    let dir = tempfile::tempdir().unwrap();
    let (mut s, id) = raster_session(dir.path());
    // A vector-only operation must not read the raster's metadata even when
    // its file went away. That is style.raster.set's surface, not this one's.
    std::fs::remove_file(dir.path().join("dem.tif")).unwrap();
    let before = s.project_json().unwrap();
    let revision = s.revision();
    let args = json!({"layer_id": id, "style": {"rules": []}});
    let direct = invoke(&mut s, "layer.style.set", args.clone());
    assert_eq!(
        direct,
        Outcome::Denied {
            diagnostic: None,
            reason_code: "prerequisite.vector_layer".into(),
            scope: "layer.style.set".into()
        }
    );
    let error = s
        .begin_change_set(spec("vector-on-raster", "layer.style.set", args.clone()))
        .unwrap_err();
    assert!(
        matches!(
            error,
            ChangeSetError::Session(SessionError::NotVectorLayer(_))
        ),
        "{error}"
    );
    let step = invoke(
        &mut s,
        "agent.changeset.begin",
        json!({"operation_id": "raster-step", "label": "Style", "steps": [{"operation": "layer.style.set", "arguments": args}]}),
    );
    assert_eq!(
        step,
        Outcome::Denied {
            diagnostic: None,
            reason_code: "prerequisite.vector_layer".into(),
            scope: "agent.changeset.begin".into()
        }
    );
    assert_eq!(s.project_json().unwrap(), before);
    assert_eq!(s.revision(), revision);
    assert!(s.take_change_events().is_empty() && s.change_sets().is_empty());
}

#[test]
fn raster_styles_keep_band_metadata_validation_on_direct_native_and_step_routes() {
    let dir = tempfile::tempdir().unwrap();
    let (mut s, id) = raster_session(dir.path());
    let before = s.project_json().unwrap();
    let revision = s.revision();
    let document = json!({"bands": {"type": "single_band", "band": 2}});
    let args = json!({"layer_id": id, "style": document});
    let direct = invoke(&mut s, "style.raster.set", args.clone());
    assert_eq!(problems(&direct), vec![("/style".into(), "range".into())]);
    let native = s.set_style_json(&id, &document.to_string()).unwrap_err();
    assert!(
        native
            .to_string()
            .contains("band 2 does not exist: the raster has 1"),
        "{native}"
    );
    let error = s
        .begin_change_set(spec("raster-band", "style.raster.set", args))
        .unwrap_err();
    let ChangeSetError::Invalid(errors) = error else {
        panic!("{error}")
    };
    assert_eq!(
        errors
            .iter()
            .map(|p| (p.path.as_str(), p.code.as_str()))
            .collect::<Vec<_>>(),
        [("/steps/0/arguments/style", "range")]
    );
    assert!(
        errors[0]
            .message
            .contains("band 2 does not exist: the raster has 1")
    );
    assert_eq!(s.project_json().unwrap(), before);
    assert_eq!(s.revision(), revision);
    assert!(s.take_change_events().is_empty() && s.change_sets().is_empty());
}
