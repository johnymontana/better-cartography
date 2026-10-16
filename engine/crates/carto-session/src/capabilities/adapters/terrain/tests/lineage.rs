use super::*;
use crate::derived_terrain::{DerivedTerrainVector, MAX_TERRAIN_LINEAGE_BYTES};
use carto_core::{Crs, Layer, LayerKind, TileUrl, VectorSource, VectorStyle};

pub(super) fn generate_contours(s: &mut Session, source: &str) -> String {
    result(call(
        s,
        "terrain.contours.run",
        json!({"source_layer_id":source,"interval_m":20.,"name":"Contours"}),
    ))["layer"]["id"]
        .as_str()
        .unwrap()
        .to_owned()
}
pub(super) fn stored<'a>(s: &'a Session, id: &str) -> &'a DerivedTerrainVector {
    let LayerKind::Vector {
        source: VectorSource::Table {
            derived: Some(derived),
            ..
        },
        ..
    } = &s.project.layer(id.parse().unwrap()).unwrap().kind
    else {
        panic!("actual generated layer")
    };
    derived
}
fn stored_mut<'a>(s: &'a mut Session, id: &str) -> &'a mut DerivedTerrainVector {
    let LayerKind::Vector {
        source: VectorSource::Table {
            derived: Some(derived),
            ..
        },
        ..
    } = &mut s.project.layer_mut(id.parse().unwrap()).unwrap().kind
    else {
        panic!("actual generated layer")
    };
    derived
}

#[test]
fn terrain_vector_lineage_matches_stored_contours_and_classes() {
    let (_dir, mut s, terrain) = terrain_session();
    for (row, arguments, product) in [
        (
            "terrain.contours.run",
            json!({"source_layer_id":terrain,"interval_m":20.,"name":"Contours"}),
            "contours",
        ),
        (
            "terrain.classes.run",
            json!({"source_layer_id":terrain,"kind":"slope","boundaries":[0.,5.,90.],"name":"Slope"}),
            "class_polygons",
        ),
        (
            "terrain.classes.run",
            json!({"source_layer_id":terrain,"kind":"aspect","boundaries":[0.,90.,180.,270.],"name":"Aspect"}),
            "class_polygons",
        ),
    ] {
        let generated = result(call(&mut s, row, arguments));
        let id = generated["layer"]["id"].as_str().unwrap();
        let expected = stored(&s, id).clone();
        assert_eq!(expected.input.source_layer.to_string(), terrain);
        assert_eq!(generated["feature_count"], expected.feature_count);
        assert_eq!(expected.fingerprint.len(), 64);
        assert_eq!(expected.content_revision.len(), 64);
        let descriptor_bytes = serde_json::to_vec(&expected).unwrap().len();
        eprintln!(
            "actual {:?} lineage descriptor: {descriptor_bytes} encoded native JSON bytes",
            expected.product
        );
        assert!(
            descriptor_bytes <= MAX_TERRAIN_LINEAGE_BYTES,
            "normal generated {product} descriptor ({descriptor_bytes} bytes) must fit native admission"
        );
        assert!(
            std::ptr::eq(
                s.terrain_vector_lineage(id).unwrap().unwrap(),
                stored(&s, id)
            ),
            "getter borrows admitted stored metadata"
        );
        let reply = json!({"lineage":expected});
        assert_eq!(reply["lineage"]["product"]["product"], product);
        s.take_change_events();
        let before = s.project_json().unwrap();
        let jobs = s.jobs().list();
        let undo = s.undo_label().map(str::to_owned);
        assert_inspect_matches(
            &mut s,
            "terrain.vector_lineage.get",
            json!({"layer_id":id}),
            reply,
        );
        let control = s.begin_agent_run(&s.document_id().to_string()).unwrap();
        let controlled = s.invoke_agent_controlled(
            &control,
            InvokeRequest::new("terrain.vector_lineage.get", json!({"layer_id":id})),
        );
        assert_eq!(result(controlled), json!({"lineage":expected}));
        conformance::assert_reads_every_argument(
            &mut s,
            "terrain.vector_lineage.get",
            json!({"layer_id":id}),
        );
        assert_eq!(s.project_json().unwrap(), before);
        assert_eq!(s.undo_label(), undo.as_deref());
        assert_eq!(s.jobs().list(), jobs);
    }
}

#[test]
fn terrain_vector_lineage_is_metadata_only_and_checks_targets() {
    let (dir, mut s, terrain) = terrain_session();
    let generated = generate_contours(&mut s, &terrain);
    assert!(
        matches!(call(&mut s, "terrain.vector_lineage.get", json!({"layer_id":terrain})), Outcome::Denied { reason_code, .. } if reason_code == "prerequisite.vector_layer")
    );
    s.remove_layer(&terrain).unwrap();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    // Stored broken/remote references remain evidence; inspection neither tries
    // to repair them nor checks readiness, even after the source layer is gone.
    stored_mut(&mut s, &generated).input.sources[0].location = TerrainLocation::Https {
        url: format!("https://{}/missing.tif", listener.local_addr().unwrap()),
    };
    std::fs::remove_file(dir.path().join("dem.tif")).unwrap();
    s.db = None;
    s.terrain_assets = crate::TerrainAssetStore::default();
    s.set_assets(Vec::new()).unwrap();
    let expected = json!({"lineage":stored(&s, &generated)});
    for source in [
        VectorSource::Table {
            table: "absent".into(),
            geometry_column: "geom".into(),
            crs: Crs::WEB_MERCATOR,
            derived: None,
        },
        VectorSource::File {
            path: dir.path().join("absent.geojson"),
            layer: None,
            crs: None,
        },
        VectorSource::Tiles {
            url: TileUrl::Xyz(format!(
                "https://{}/{{z}}/{{x}}/{{y}}.pbf",
                listener.local_addr().unwrap()
            )),
            source_layer: "water".into(),
            min_zoom: 0,
            max_zoom: 0,
            attribution: None,
            table: "absent_tile_cache".into(),
        },
    ] {
        let layer = Layer::vector("Ordinary", source, VectorStyle::default());
        let id = layer.id.to_string();
        s.project.layers.push(layer);
        assert_eq!(
            result(call(
                &mut s,
                "terrain.vector_lineage.get",
                json!({"layer_id":id})
            )),
            json!({"lineage":null})
        );
    }
    let unknown = carto_core::LayerId::new().to_string();
    assert_eq!(
        problems(&call(
            &mut s,
            "terrain.vector_lineage.get",
            json!({"layer_id":unknown})
        )),
        [("/layer_id".into(), "missing_target".into())]
    );
    s.set_layer_locked(&generated, true).unwrap();
    let before = s.project_json().unwrap();
    let revision = s.revision();
    let jobs = s.jobs().list();
    let undo = s.undo_label().map(str::to_owned);
    let redo = s.redo_label().map(str::to_owned);
    s.take_change_events();
    assert_inspect_matches(
        &mut s,
        "terrain.vector_lineage.get",
        json!({"layer_id":generated}),
        expected,
    );
    assert_eq!(s.project_json().unwrap(), before);
    assert_eq!(s.revision(), revision);
    assert_eq!(s.jobs().list(), jobs);
    assert_eq!(s.undo_label(), undo.as_deref());
    assert_eq!(s.redo_label(), redo.as_deref());
    assert!(s.db.is_none());
    assert_eq!(
        listener.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
}

#[test]
fn terrain_vector_lineage_counts_encoded_bytes_before_copying() {
    let (_dir, mut s, terrain) = terrain_session();
    let generated = generate_contours(&mut s, &terrain);
    s.db = None;
    // Escaped and multibyte text ensures this is encoded JSON byte admission,
    // not scalar count or a bound checked only after creating an owning Value.
    stored_mut(&mut s, &generated).input.sources[0]
        .provenance
        .dataset = "é\"\\\n".repeat(8);
    let initial = serde_json::to_vec(stored(&s, &generated)).unwrap().len();
    assert!(initial < MAX_TERRAIN_LINEAGE_BYTES);
    stored_mut(&mut s, &generated).input.sources[0]
        .provenance
        .dataset
        .push_str(&"x".repeat(MAX_TERRAIN_LINEAGE_BYTES - initial));
    assert_eq!(
        serde_json::to_vec(stored(&s, &generated)).unwrap().len(),
        MAX_TERRAIN_LINEAGE_BYTES
    );
    let outcome = call(
        &mut s,
        "terrain.vector_lineage.get",
        json!({"layer_id":generated}),
    );
    let value = result(outcome);
    assert_eq!(
        serde_json::to_vec(&value["lineage"]).unwrap().len(),
        MAX_TERRAIN_LINEAGE_BYTES
    );
    assert_eq!(value, json!({"lineage":stored(&s, &generated)}));
    stored_mut(&mut s, &generated).input.sources[0]
        .provenance
        .dataset
        .push('x');
    assert_eq!(
        serde_json::to_vec(stored(&s, &generated)).unwrap().len(),
        MAX_TERRAIN_LINEAGE_BYTES + 1,
        "first native encoded byte beyond admission"
    );
    let before = s.project_json().unwrap();
    let revision = s.revision();
    let jobs = s.jobs().list();
    let undo = s.undo_label().map(str::to_owned);
    s.take_change_events();
    let refused = call(
        &mut s,
        "terrain.vector_lineage.get",
        json!({"layer_id":generated}),
    );
    assert_eq!(
        problems(&refused),
        [("/layer_id".into(), "result_limit".into())]
    );
    let Outcome::ValidationError { errors } = refused else {
        unreachable!()
    };
    assert!(errors[0].message.contains("no partial lineage") && errors[0].message.len() < 256);
    assert_eq!(s.project_json().unwrap(), before);
    assert_eq!(s.revision(), revision);
    assert_eq!(s.jobs().list(), jobs);
    assert_eq!(s.undo_label(), undo.as_deref());
    assert!(s.take_change_events().is_empty());
    assert!(s.db.is_none());
}

#[test]
fn terrain_vector_lineage_refuses_unsigned_precision_loss_at_any_depth() {
    fn set_matching_file_bytes(value: &mut Value, path: &str, bytes: u64) {
        match value {
            Value::Object(fields) => {
                if fields.get("path").and_then(Value::as_str) == Some(path)
                    && fields.contains_key("bytes")
                {
                    fields.insert("bytes".into(), json!(bytes));
                }
                for child in fields.values_mut() {
                    set_matching_file_bytes(child, path, bytes);
                }
            }
            Value::Array(values) => {
                for child in values {
                    set_matching_file_bytes(child, path, bytes);
                }
            }
            _ => {}
        }
    }
    let (dir, mut s, terrain) = terrain_session();
    let generated = generate_contours(&mut s, &terrain);
    s.remove_layer(&terrain).unwrap();
    std::fs::remove_file(dir.path().join("dem.tif")).unwrap();
    s.db = None;
    let mut baseline = serde_json::to_value(stored(&s, &generated)).unwrap();
    // A historical remote identity remains metadata: never acquire its source.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    baseline["input"]["sources"][0]["location"] = json!({
        "type":"https", "url":format!("https://{}/missing.tif", listener.local_addr().unwrap())
    });
    baseline["input"]["sources"][0]["revision"] = json!({
        "type":"remote", "etag":"historical", "content_length":1, "last_modified":null
    });
    for pointer in [
        "/feature_count",
        "/input/managed_files/0/bytes",
        "/input/preprocessing/resampling/parameters/max_contributors",
        "/input/sources/0/revision/content_length",
    ] {
        for (number, precision_refusal) in [
            (i64::MAX as u64, false),
            (i64::MAX as u64 + 1, true),
            (u64::MAX, true),
        ] {
            let mut descriptor = baseline.clone();
            *descriptor
                .pointer_mut(pointer)
                .expect("actual stored field") = json!(number);
            if pointer == "/input/managed_files/0/bytes" {
                // Preserve actual inventory/reference consistency, rather than
                // rely on an otherwise invalid stored descriptor for this case.
                let path = descriptor["input"]["managed_files"][0]["path"]
                    .as_str()
                    .unwrap()
                    .to_owned();
                set_matching_file_bytes(&mut descriptor, &path, number);
            }
            assert!(serde_json::to_vec(&descriptor).unwrap().len() < MAX_TERRAIN_LINEAGE_BYTES);
            let recorded: DerivedTerrainVector =
                serde_json::from_value(descriptor.clone()).unwrap();
            recorded.validate().unwrap();
            *stored_mut(&mut s, &generated) = recorded;
            let before = s.project_json().unwrap();
            let revision = s.revision();
            let jobs = s.jobs().list();
            let undo = s.undo_label().map(str::to_owned);
            let redo = s.redo_label().map(str::to_owned);
            s.take_change_events();
            let outcome = call(
                &mut s,
                "terrain.vector_lineage.get",
                json!({"layer_id":generated}),
            );
            if precision_refusal {
                assert_eq!(
                    problems(&outcome),
                    [("/layer_id".into(), "numeric_precision".into())]
                );
                let Outcome::ValidationError { errors } = outcome else {
                    unreachable!()
                };
                assert!(
                    errors[0].message.contains("no partial or rounded lineage")
                        && errors[0].message.len() < 256
                );
            } else {
                let value = result(outcome);
                assert_eq!(value, json!({"lineage":descriptor}));
                assert_eq!(
                    value["lineage"].pointer(pointer).unwrap().as_u64(),
                    Some(number)
                );
            }
            assert_eq!(s.project_json().unwrap(), before);
            assert_eq!(s.revision(), revision);
            assert_eq!(s.jobs().list(), jobs);
            assert_eq!(s.undo_label(), undo.as_deref());
            assert_eq!(s.redo_label(), redo.as_deref());
            assert!(s.take_change_events().is_empty());
            assert!(s.db.is_none());
        }
    }
    // Byte admission stays first, even when the descriptor also contains a
    // number that cannot be faithfully delivered by the existing carrier.
    stored_mut(&mut s, &generated).input.sources[0]
        .provenance
        .dataset = "x".repeat(MAX_TERRAIN_LINEAGE_BYTES);
    assert_eq!(
        problems(&call(
            &mut s,
            "terrain.vector_lineage.get",
            json!({"layer_id":generated})
        )),
        [("/layer_id".into(), "result_limit".into())]
    );
    assert_eq!(
        listener.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
}

#[test]
fn terrain_vector_lineage_refuses_negative_zero_without_changing_recorded_identity() {
    let (dir, mut s, terrain) = terrain_session();
    let generated = generate_contours(&mut s, &terrain);
    let baseline = serde_json::to_value(stored(&s, &generated)).unwrap();
    s.remove_layer(&terrain).unwrap();
    std::fs::remove_file(dir.path().join("dem.tif")).unwrap();
    s.db = None;
    s.terrain_assets = crate::TerrainAssetStore::default();
    for pointer in [
        "/product/settings/base",
        "/input/sources/0/band/offset",
        "/input/sources/0/geo_transform/2",
    ] {
        let mut fingerprints = Vec::new();
        for native in [0.0_f64, -0.0_f64] {
            let mut descriptor = baseline.clone();
            *descriptor.pointer_mut(pointer).expect("native f64 field") = json!(native);
            assert_eq!(
                descriptor
                    .pointer(pointer)
                    .unwrap()
                    .as_f64()
                    .unwrap()
                    .to_bits(),
                native.to_bits()
            );
            let mut recorded: DerivedTerrainVector = serde_json::from_value(descriptor).unwrap();
            recorded.validate().unwrap();
            let crate::derived_terrain::DerivedTerrainProduct::Contours(settings) =
                &recorded.product
            else {
                unreachable!()
            };
            // Use the actual shared generation identity, which includes f64
            // spellings: changing -0.0 to integer 0 changes this fingerprint.
            let fingerprint = carto_data::derived_vector::contour_fingerprint(
                &recorded.input,
                recorded.aoi,
                settings,
            )
            .unwrap();
            fingerprints.push(fingerprint.clone());
            recorded.fingerprint = fingerprint;
            *stored_mut(&mut s, &generated) = recorded;
            let encoded = serde_json::to_string(stored(&s, &generated)).unwrap();
            assert!(encoded.len() < MAX_TERRAIN_LINEAGE_BYTES);
            assert_eq!(
                serde_json::from_str::<Value>(&encoded)
                    .unwrap()
                    .pointer(pointer)
                    .unwrap()
                    .as_f64()
                    .unwrap()
                    .to_bits(),
                native.to_bits()
            );
            let before = s.project_json().unwrap();
            let revision = s.revision();
            let jobs = s.jobs().list();
            let undo = s.undo_label().map(str::to_owned);
            let redo = s.redo_label().map(str::to_owned);
            s.take_change_events();
            let outcome = call(
                &mut s,
                "terrain.vector_lineage.get",
                json!({"layer_id":generated}),
            );
            if native.is_sign_negative() {
                assert_eq!(
                    problems(&outcome),
                    [("/layer_id".into(), "numeric_precision".into())]
                );
                let Outcome::ValidationError { errors } = outcome else {
                    unreachable!()
                };
                assert!(
                    errors[0].message.contains("native negative zero")
                        && errors[0].message.len() < 256
                );
            } else {
                let value = result(outcome);
                assert_eq!(value, json!({"lineage":stored(&s, &generated)}));
                assert_eq!(
                    value["lineage"]
                        .pointer(pointer)
                        .unwrap()
                        .as_f64()
                        .unwrap()
                        .to_bits(),
                    0.0_f64.to_bits()
                );
            }
            assert_eq!(s.project_json().unwrap(), before);
            assert_eq!(s.revision(), revision);
            assert_eq!(s.jobs().list(), jobs);
            assert_eq!(s.undo_label(), undo.as_deref());
            assert_eq!(s.redo_label(), redo.as_deref());
            assert!(s.take_change_events().is_empty());
            assert!(s.db.is_none());
        }
        assert_ne!(
            fingerprints[0], fingerprints[1],
            "zero sign is part of the native generation identity"
        );
    }
    // The byte guard precedes owning numeric inspection for negative zero too.
    stored_mut(&mut s, &generated).input.sources[0]
        .provenance
        .dataset = "x".repeat(MAX_TERRAIN_LINEAGE_BYTES);
    assert_eq!(
        problems(&call(
            &mut s,
            "terrain.vector_lineage.get",
            json!({"layer_id":generated})
        )),
        [("/layer_id".into(), "result_limit".into())]
    );
}
