use super::*;

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../testdata/osm")
        .join(name)
}

fn file(name: &str) -> (PathBuf, String) {
    let p = fixture(name);
    let facts = inspect(std::slice::from_ref(&p)).unwrap();
    (p, facts[0].sha256.clone())
}

#[test]
fn osm_overlap_versions_and_cross_border_roles() {
    let dir = tempfile::tempdir().unwrap();
    let one = file("border-v1.osm.pbf");
    let two = file("border-v2.osm.pbf");
    let out = dir.path().join("lines.geojson");
    let stats = extract(
        &[one.clone(), two, one],
        "trails",
        &out,
        MAX_SCRATCH,
        &|| false,
    )
    .unwrap();
    assert_eq!(
        stats,
        Statistics {
            features: 2,
            duplicates: 15,
            version_conflicts: 1,
            dropped: 1,
            invalid_ways: 1,
            incomplete_relations: 1,
            missing_members: 1
        }
    );
    let data: Value = serde_json::from_slice(&std::fs::read(out).unwrap()).unwrap();
    let record = &data["features"][0]["properties"];
    assert_eq!(record["osm_key"], "relation/10");
    assert_eq!(record["osm_version"], 3);
    assert_eq!(record["incomplete"], true);
    let overpass: Value =
        serde_json::from_slice(&std::fs::read(fixture("overpass.json")).unwrap()).unwrap();
    let tags = serde_json::from_value(overpass["elements"][0]["tags"].clone()).unwrap();
    assert_eq!(record["style_role"], role(&tags, "trails").unwrap());
    assert_ne!(record["osm_version"], overpass["elements"][0]["version"]);
    let way = &data["features"][1]["properties"];
    assert_eq!(way["osm_key"], "way/10");
    assert_eq!(way["osm_version"], 2);
    assert_eq!(way["version_conflict"], true);
    assert!(way["tags_json"].as_str().unwrap().contains("Border path"));
}

#[test]
fn osm_streets_and_waterways_are_distinct() {
    for (preset, style) in [("streets", "street"), ("water", "waterway")] {
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("lines.geojson");
        assert_eq!(
            extract(
                &[file("border-v1.osm.pbf")],
                preset,
                &out,
                MAX_SCRATCH,
                &|| false
            )
            .unwrap()
            .features,
            1
        );
        let data: Value = serde_json::from_slice(&std::fs::read(out).unwrap()).unwrap();
        assert_eq!(data["features"][0]["properties"]["style_role"], style);
    }
}

#[test]
fn osm_refuses_truncation_size_limits_cancellation_and_changed_digest() {
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("lines.geojson");
    let src = file("border-v1.osm.pbf");
    let bytes = std::fs::read(&src.0).unwrap();
    let broken = dir.path().join("truncated.pbf");
    for data in [&bytes[..bytes.len() - 1], &[0, 1, 0, 0]] {
        std::fs::write(&broken, data).unwrap();
        assert!(
            extract(
                &[(broken.clone(), src.1.clone())],
                "trails",
                &out,
                MAX_SCRATCH,
                &|| false
            )
            .is_err()
        );
    }
    let files = std::slice::from_ref(&src);
    assert_eq!(extract(files, "trails", &out, 32, &|| false), Err(LIMIT));
    let calls = std::cell::Cell::new(0);
    assert_eq!(
        extract(files, "trails", &out, MAX_SCRATCH, &|| {
            calls.set(calls.get() + 1);
            calls.get() > 3
        }),
        Err(STOP)
    );
    assert!(
        extract(
            &[(src.0, String::new())],
            "water",
            &out,
            MAX_SCRATCH,
            &|| false
        )
        .is_err()
    );
    assert!(!out.exists());
}

#[test]
fn osm_overlap_rejects_role_drift_and_missing_role_indices() {
    let dir = tempfile::tempdir().unwrap();
    let original = file("border-v1.osm.pbf");
    let mut bytes = std::fs::read(&original.0).unwrap();
    // Packed role indices precede the relation's two member ID deltas.
    let start = bytes
        .windows(6)
        .position(|w| w == [66, 2, 0, 0, 74, 3])
        .unwrap()
        + 2;
    let alternate = dir.path().join("different.pbf");
    for index in [5, 120] {
        bytes[start] = index;
        std::fs::write(&alternate, &bytes).unwrap();
        let sha = inspect(std::slice::from_ref(&alternate)).unwrap()[0]
            .sha256
            .clone();
        let result = extract(
            &[original.clone(), (alternate.clone(), sha)],
            "trails",
            &dir.path().join("lines.geojson"),
            MAX_SCRATCH,
            &|| false,
        );
        let message = result.unwrap_err();
        if index == 5 {
            assert!(message.contains("disagree"));
        } else {
            assert_eq!(message, INVALID);
        }
    }
}
