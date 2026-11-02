use super::*;
use carto_core::geographic_fork::{LOCAL_ID, PARENTS, SOURCE_KEYS};
use carto_data::{
    derived_result::geographic::Attributes,
    geographic_edit::{GeographicEdit, VertexPath},
};

fn request(s: &Session, action: GeographicAction) -> GeographicRequest {
    GeographicRequest {
        operation_id: Uuid::new_v4(),
        expected_revision: s.revision(),
        action,
    }
}
fn stage(s: &Session, r: GeographicRequest) -> ReviewedGeographicEdit {
    let BeginGeographicEdit::New(work) = s.begin_geographic_edit(r).unwrap() else {
        panic!("new edit expected")
    };
    work.prepare().unwrap()
}
fn apply(s: &mut Session, action: GeographicAction) -> ForkReview {
    let staged = stage(s, request(s, action));
    let review = staged.review.clone();
    s.commit_geographic_edit(staged, &review.digest).unwrap();
    review
}
#[test]
fn local_geographic_children_keep_lineage_and_original_through_reopen() {
    let dir = tempfile::tempdir().unwrap();
    let original = dir.path().join("routes.geojson");
    let bytes = r#"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{"key":"0007","name":"Supply route","height":null},"geometry":{"type":"LineString","coordinates":[[-114,48],[-113.9,48.1],[-113.7,48.15]]}}]}"#;
    std::fs::write(&original, bytes).unwrap();
    let mut s = Session::new("Supply routes");
    let source = s
        .import_vector(&original, Some("Acquired routes"))
        .unwrap()
        .id
        .parse()
        .unwrap();
    let initial = apply(
        &mut s,
        GeographicAction::Fork {
            source,
            source_key: "key".into(),
            name: "Edited routes".into(),
        },
    );
    let layer = initial.fork.layer_id;
    let feature: String = s
        .database()
        .unwrap()
        .conn()
        .query_row(
            &format!("SELECT {LOCAL_ID} FROM {}", initial.fork.current_table()),
            [],
            |r| r.get(0),
        )
        .unwrap();
    let edit = |action| GeographicAction::Edit {
        layer,
        edit: action,
    };
    let moved = apply(
        &mut s,
        edit(FeatureEdit::Geometry {
            feature: feature.clone(),
            edit: GeographicEdit::MoveVertex {
                path: VertexPath::default(),
                vertex: 1,
                xy: [-113.8, 48.2],
            },
        }),
    );
    let split = apply(
        &mut s,
        edit(FeatureEdit::Geometry {
            feature: feature.clone(),
            edit: GeographicEdit::SplitLine { vertex: 1 },
        }),
    );
    assert_eq!(split.affected.len(), 2);
    assert_ne!(split.affected[0], split.affected[1]);
    assert_eq!(moved.fork.base_sha256, split.fork.base_sha256);
    assert_ne!(moved.fork.local_sha256, split.fork.local_sha256);
    let inspect = |s: &Session, f: &GeographicFork| {
        let conn = s.database().unwrap().conn();
        let sql = format!(
            "SELECT {LOCAL_ID},{PARENTS},{SOURCE_KEYS},name,system.main.ST_AsText({}) FROM {} ORDER BY {LOCAL_ID}",
            carto_data::quote_ident(&f.geometry_column),
            f.current_table()
        );
        conn.prepare(&sql)
            .unwrap()
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                ))
            })
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap()
    };
    let before_save = inspect(&s, &split.fork);
    for (i, row) in before_save.iter().enumerate() {
        assert_eq!(row.0, split.affected[i]);
        assert_eq!(
            serde_json::from_str::<Vec<String>>(&row.1).unwrap(),
            [feature.as_str()]
        );
        assert_eq!(row.2, r#"["0007"]"#);
        assert_eq!(row.3, "Supply route");
        assert!(row.4.contains("-113.8 48.2"));
    }
    s.undo().unwrap();
    assert_eq!(s.project.geographic_forks[&layer], moved.fork);
    s.redo().unwrap();
    assert_eq!(s.project.geographic_forks[&layer], split.fork);
    let change = edit(FeatureEdit::Attributes {
        feature: split.affected[0].clone(),
        values: Attributes::from([("name".into(), Some("West approach".into()))]),
    });
    let staged = stage(&s, request(&s, change.clone()));
    let digest = staged.review.digest.clone();
    s.set_layer_locked(&layer.to_string(), true).unwrap();
    assert!(s.commit_geographic_edit(staged, &digest).is_err());
    assert!(s.begin_geographic_edit(request(&s, change)).is_err());
    s.set_layer_locked(&layer.to_string(), false).unwrap();
    assert!(
        s.set_column(&layer.to_string(), "name", "'wrong layer'")
            .is_err()
    );
    let row_count: i64 = s
        .database()
        .unwrap()
        .conn()
        .query_row(
            &format!("SELECT count(*) FROM {}", split.fork.base_table()),
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(row_count, 1);
    let path = dir.path().join("Regional routes.bcarto");
    s.save_package(&path).unwrap();
    assert_eq!(std::fs::read_to_string(&original).unwrap(), bytes);
    let reopened = Session::open_package(&path).unwrap();
    assert_eq!(reopened.project.schema_version, 28);
    assert_eq!(
        inspect(&reopened, &reopened.project.geographic_forks[&layer]),
        before_save
    );
}

#[test]
fn conflicting_refresh_retains_all_three_versions_and_applies_only_explicit_choices() {
    use carto_data::derived_result::geographic::{
        GeographicPage, GeographicQuery, GeographicVersion,
    };
    let dir = tempfile::tempdir().unwrap();
    let source_file = dir.path().join("lookouts.geojson");
    let original = r#"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{"site_id":"0007","name":"Original lookout"},"geometry":{"type":"Point","coordinates":[-114,48]}}]}"#;
    std::fs::write(&source_file, original).unwrap();
    let mut s = Session::new("Lookout refresh");
    let source = s
        .import_vector(&source_file, None)
        .unwrap()
        .id
        .parse()
        .unwrap();
    let fork = apply(
        &mut s,
        GeographicAction::Fork {
            source,
            source_key: "site_id".into(),
            name: "Field corrections".into(),
        },
    )
    .fork;
    let layer = fork.layer_id;
    let inspect = |s: &Session, query| {
        s.snapshot_geographic_inspection(layer)
            .unwrap()
            .read(query, &TerrainReadControl::new(128 << 20).unwrap())
            .unwrap()
            .1
    };
    let GeographicPage::Ids { ids, .. } = inspect(
        &s,
        GeographicQuery::Features {
            version: GeographicVersion::Local,
            after: None,
            source_key: Some("0007".into()),
        },
    ) else {
        panic!()
    };
    assert_eq!(ids.len(), 1);
    let id = &ids[0];
    apply(
        &mut s,
        GeographicAction::Edit {
            layer,
            edit: FeatureEdit::Attributes {
                feature: id.clone(),
                values: Attributes::from([("name".into(), Some("Local name".into()))]),
            },
        },
    );
    s.set_column(&source.to_string(), "name", "'Incoming name'")
        .unwrap();
    let captured = apply(&mut s, GeographicAction::CompareSource { layer });
    let pending = captured.fork.incoming.as_ref().unwrap();
    assert_eq!(
        (
            pending.source_added,
            pending.source_removed,
            pending.source_changed,
            pending.conflicts
        ),
        (0, 0, 1, 1)
    );
    let path = dir.path().join("Disputed lookout.bcarto");
    s.save_package(&path).unwrap();
    let mut s = Session::open_package(&path).unwrap();
    let field = |s: &Session, v, k: &str| {
        let GeographicPage::Record { feature: Some(row) } = inspect(
            s,
            GeographicQuery::Feature {
                version: v,
                id: k.into(),
            },
        ) else {
            panic!()
        };
        assert_eq!(row.source_keys, ["0007"]);
        assert!(row.geometry_wkt.unwrap().contains("-114"));
        row.attributes["name"].clone().unwrap()
    };
    let GeographicPage::Ids {
        ids: conflicts,
        next,
    } = inspect(&s, GeographicQuery::Conflicts { after: None })
    else {
        panic!()
    };
    assert_eq!(conflicts, ["0007"]);
    assert!(next.is_none());
    assert_eq!(
        field(&s, GeographicVersion::Base, "0007"),
        "Original lookout"
    );
    assert_eq!(
        field(&s, GeographicVersion::Incoming, "0007"),
        "Incoming name"
    );
    assert_eq!(field(&s, GeographicVersion::Local, id), "Local name");
    let resolve = |choices| GeographicAction::ResolveSource { layer, choices };
    let BeginGeographicEdit::New(work) = s
        .begin_geographic_edit(request(&s, resolve(BTreeMap::new())))
        .unwrap()
    else {
        panic!()
    };
    assert!(work.prepare().is_err());
    apply(
        &mut s,
        resolve(BTreeMap::from([(
            "0007".into(),
            ResolveGeography::KeepLocal,
        )])),
    );
    assert_eq!(field(&s, GeographicVersion::Base, "0007"), "Incoming name");
    assert_eq!(field(&s, GeographicVersion::Local, id), "Local name");
    s.undo().unwrap();
    assert_eq!(
        field(&s, GeographicVersion::Incoming, "0007"),
        "Incoming name"
    );
    apply(
        &mut s,
        resolve(BTreeMap::from([(
            "0007".into(),
            ResolveGeography::UseIncoming,
        )])),
    );
    assert_eq!(field(&s, GeographicVersion::Local, id), "Incoming name");
    assert_eq!(std::fs::read_to_string(source_file).unwrap(), original);
}

#[test]
fn geographic_capabilities_publish_only_the_reviewed_local_change() {
    use crate::{InvokeRequest, Outcome};
    use serde_json::{Value, json};
    fn call(s: &mut Session, id: &str, arguments: Value) -> Outcome {
        let request = InvokeRequest::new(id, arguments);
        let result = s.invoke(request.clone());
        if let Outcome::NeedsApproval { approval_id, .. } = result {
            s.grant_approval(&approval_id).unwrap();
            s.invoke(InvokeRequest {
                approval_id: Some(approval_id),
                ..request
            })
        } else {
            result
        }
    }
    fn success(out: Outcome) -> Value {
        match out {
            Outcome::Success { result, .. } => result,
            other => panic!("{}", other.to_json()),
        }
    }
    let temp = tempfile::tempdir().unwrap();
    let src = temp.path().join("poipoints.geojson");
    std::fs::write(&src,r#"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{"site_id":"0007","status":"unknown"},"geometry":{"type":"Point","coordinates":[-114,48]}}]}"#).unwrap();
    let mut s = Session::new("Survey points");
    let source = s.import_vector(&src, None).unwrap().id.parse().unwrap();
    let r = request(
        &s,
        GeographicAction::Fork {
            source,
            source_key: "site_id".into(),
            name: "Field work".into(),
        },
    );
    let before = s.revision();
    let preview = success(call(
        &mut s,
        "data.geographic.preview",
        json!({"request":r}),
    ));
    assert_eq!(before, s.revision());
    assert!(s.project.geographic_forks.is_empty());
    let args = json!({"request":r,"preview_digest":preview["review"]["digest"]});
    assert!(!matches!(
        call(
            &mut s,
            "data.geographic.apply",
            json!({"request":r,"preview_digest":"wrong"})
        ),
        Outcome::Success { .. }
    ));
    let saved = success(call(&mut s, "data.geographic.apply", args.clone()));
    assert_eq!(saved["layer"], json!(r.operation_id));
    let revision = s.revision();
    assert_eq!(success(call(&mut s, "data.geographic.apply", args)), saved);
    assert_eq!(revision, s.revision());
    assert_eq!(
        success(call(&mut s, "data.geographic.list", json!({})))[0]["source_id"],
        json!(source)
    );
    let page = success(call(
        &mut s,
        "data.geographic.get",
        json!({"layer":r.operation_id, "query":{"kind":"features","version":"local","source_key":"0007"}}),
    ));
    assert_eq!(page["page"]["ids"].as_array().unwrap().len(), 1);
    let layer = LayerId(r.operation_id);
    let created = apply(
        &mut s,
        GeographicAction::Edit {
            layer,
            edit: FeatureEdit::Create {
                wkt: "POINT (-113.7 48.1)".into(),
                attributes: Attributes::from([
                    ("site_id".into(), Some("0012".into())),
                    ("status".into(), None),
                ]),
            },
        },
    );
    let row = success(call(
        &mut s,
        "data.geographic.get",
        json!({"layer":layer,"query":{"kind":"feature","version":"local","id":created.affected[0]}}),
    ));
    assert_eq!(row["page"]["feature"]["attributes"]["site_id"], "0012");
    assert_eq!(row["page"]["feature"]["source_keys"], json!([]));
    assert!(row["page"]["feature"]["attributes"]["status"].is_null());
    s.undo().unwrap();
    let missing = success(call(
        &mut s,
        "data.geographic.get",
        json!({"layer":layer,"query":{"kind":"feature","version":"local","id":created.affected[0]}}),
    ));
    assert!(missing["page"]["feature"].is_null());
}

#[test]
fn merged_polygons_require_attribute_decisions_and_retain_hole_and_parent_ids_offline() {
    use carto_data::derived_result::geographic::{
        GeographicPage, GeographicQuery, GeographicVersion,
    };
    let temp = tempfile::tempdir().unwrap();
    let src = temp.path().join("districts.geojson");
    let original = r#"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{"key":"west","staff":3},"geometry":{"type":"Polygon","coordinates":[[[0,0],[2,0],[2,2],[0,2],[0,0]]]}},{"type":"Feature","properties":{"key":"east","staff":4},"geometry":{"type":"Polygon","coordinates":[[[2,0],[4,0],[4,2],[2,2],[2,0]]]}}]}"#;
    std::fs::write(&src, original).unwrap();
    let mut s = Session::new("Districts");
    let source = s.import_vector(&src, None).unwrap().id.parse().unwrap();
    let f = apply(
        &mut s,
        GeographicAction::Fork {
            source,
            source_key: "key".into(),
            name: "Survey districts".into(),
        },
    )
    .fork;
    let layer = f.layer_id;
    let read = |s: &Session, q| {
        s.snapshot_geographic_inspection(layer)
            .unwrap()
            .read(q, &TerrainReadControl::new(128 << 20).unwrap())
            .unwrap()
            .1
    };
    let id = |name: &str| {
        let GeographicPage::Ids { ids, .. } = read(
            &s,
            GeographicQuery::Features {
                version: GeographicVersion::Local,
                after: None,
                source_key: Some(name.into()),
            },
        ) else {
            panic!()
        };
        ids[0].clone()
    };
    let (a, b) = (id("west"), id("east"));
    let merge = |resolutions| GeographicAction::Edit {
        layer,
        edit: FeatureEdit::MergePolygons {
            first: a.clone(),
            second: b.clone(),
            resolutions,
        },
    };
    let BeginGeographicEdit::New(work) = s
        .begin_geographic_edit(request(&s, merge(Attributes::new())))
        .unwrap()
    else {
        panic!()
    };
    let unchanged = s.revision();
    assert!(work.prepare().is_err());
    assert_eq!(unchanged, s.revision());
    let merged = apply(
        &mut s,
        merge(Attributes::from([
            ("key".into(), Some("central".into())),
            ("staff".into(), Some("7".into())),
        ])),
    );
    let merged_id = merged.affected[0].clone();
    let last = apply(
        &mut s,
        GeographicAction::Edit {
            layer,
            edit: FeatureEdit::Geometry {
                feature: merged_id.clone(),
                edit: GeographicEdit::AddRing {
                    part: None,
                    line_wkt: "LINESTRING (0.5 0.5, 0.5 1, 1 1, 1 0.5, 0.5 0.5)".into(),
                },
            },
        },
    );
    assert_eq!(last.affected, [merged_id.as_str()]);
    let saved = temp.path().join("Local districts.bcarto");
    s.save_package(&saved).unwrap();
    let s = Session::open_package(&saved).unwrap();
    let GeographicPage::Record { feature: Some(row) } = read(
        &s,
        GeographicQuery::Feature {
            version: GeographicVersion::Local,
            id: merged_id,
        },
    ) else {
        panic!()
    };
    assert_eq!(row.parents, [a, b]);
    assert_eq!(row.source_keys, ["east", "west"]);
    assert_eq!(row.attributes["staff"].as_deref(), Some("7"));
    assert!(row.geometry_wkt.unwrap().contains("0.5"));
    assert_eq!(std::fs::read_to_string(src).unwrap(), original);
}

#[test]
fn lookout_evidence_requires_explicit_source_reconciliation_and_retains_both_originals() {
    use carto_core::lookout_evidence::{EvidenceReason, LookoutRecord};
    use carto_data::derived_result::geographic::{
        CorrectLookoutLocation, GeographicPage, GeographicQuery, LookoutFilter, LookoutUpdate,
    };
    use serde_json::json;
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("field-points.geojson");
    let bytes = r#"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{"key":"0007","name":"QA lookout"},"geometry":{"type":"Point","coordinates":[-114,48]}}]}"#;
    std::fs::write(&src, bytes).unwrap();
    let mut s = Session::new("Field evidence");
    let source = s.import_vector(&src, None).unwrap().id.parse().unwrap();
    let fork = apply(
        &mut s,
        GeographicAction::Fork {
            source,
            source_key: "key".into(),
            name: "QA field points".into(),
        },
    )
    .fork;
    let layer = fork.layer_id;
    let read = |s: &Session, query| {
        s.snapshot_geographic_inspection(layer)
            .unwrap()
            .read(query, &TerrainReadControl::new(128 << 20).unwrap())
            .unwrap()
            .1
    };
    let queue = |s: &Session, filter| {
        let GeographicPage::Ids { ids, .. } = read(
            s,
            GeographicQuery::LookoutQueue {
                filter,
                after: None,
            },
        ) else {
            panic!("expected queue")
        };
        ids
    };
    let id = queue(&s, LookoutFilter::MissingEvidence).pop().unwrap();
    let record: LookoutRecord = serde_json::from_value(json!({
        "site_id":"site-0007","duplicate_candidate_of":"site-0008",
        "citations":{"field-log":{"citation":"QA field log, sheet 7","confidence":"documented"}},
        "structures":{"cab-a":{"status":"replaced","citation_id":"field-log"}},
        "episodes":{"observation-one":{"structure_id":"cab-a","status":"staffed",
            "observed_on":{"year":1966,"qualifier":"reported"},"continuous":false,"citation_id":"field-log"}},
        "heights":{"cab-platform":{"structure_id":"cab-a","value":null,"unit":"unknown",
            "reference":"ground_to_platform","citation_id":"field-log"}}
    })).unwrap();
    let reason = |text: &str| EvidenceReason {
        reason: text.into(),
        citation_id: "field-log".into(),
    };
    let edit = |record, correction, reconcile_source| GeographicAction::CurateLookout {
        layer,
        update: Box::new(LookoutUpdate {
            feature_id: id.clone(),
            record,
            correction,
            reconcile_source,
        }),
    };
    let with_evidence = apply(&mut s, edit(record.clone(), None, None)).fork;
    assert_eq!(with_evidence.local_sha256, fork.local_sha256);
    assert_eq!(queue(&s, LookoutFilter::DuplicateCandidate), [id.as_str()]);
    assert_eq!(queue(&s, LookoutFilter::MissingEvidence), [id.as_str()]);
    s.set_column(&source.to_string(), "name", "'Renamed incoming record'")
        .unwrap();
    let comparison = apply(&mut s, GeographicAction::CompareSource { layer });
    assert_eq!(comparison.fork.incoming.unwrap().conflicts, 1);
    let GeographicPage::Ids { ids, .. } = read(&s, GeographicQuery::Conflicts { after: None })
    else {
        panic!()
    };
    assert_eq!(ids, ["0007"]);
    apply(
        &mut s,
        GeographicAction::ResolveSource {
            layer,
            choices: BTreeMap::from([("0007".into(), ResolveGeography::KeepLocal)]),
        },
    );
    assert_eq!(queue(&s, LookoutFilter::SourceChanged), [id.as_str()]);
    let mut revised = record.clone();
    let height = revised.heights.get_mut("cab-platform").unwrap();
    height.value = Some("31.50".into());
    height.unit = carto_core::terrain::VerticalUnit::InternationalFeet;
    let correction = CorrectLookoutLocation {
        source_xy: [-114.005, 48.01],
        evidence: reason("Field control point from QA log"),
    };
    let BeginGeographicEdit::New(work) = s
        .begin_geographic_edit(request(
            &s,
            edit(revised.clone(), Some(correction.clone()), None),
        ))
        .unwrap()
    else {
        panic!()
    };
    assert!(work.prepare().is_err());
    let reviewed = apply(
        &mut s,
        edit(
            revised.clone(),
            Some(correction),
            Some(reason(
                "Verified the original and incoming site IDs against the QA log",
            )),
        ),
    );
    assert!(queue(&s, LookoutFilter::SourceChanged).is_empty());
    assert!(queue(&s, LookoutFilter::MissingEvidence).is_empty());
    let bound = &reviewed.fork.lookout_records[&id];
    assert_eq!(
        bound.corrections[0].previous_geometry_wkt,
        "POINT (-114 48)"
    );
    assert_eq!(bound.reconciliations.len(), 1);
    assert_eq!(
        bound.reconciliations[0].previous_generation,
        fork.base_generation
    );
    s.undo().unwrap();
    assert_eq!(
        s.project.geographic_forks[&layer].lookout_records[&id].record,
        record
    );
    s.redo().unwrap();
    let saved = dir.path().join("Reconciled field points.bcarto");
    s.save_package(&saved).unwrap();
    let s = Session::open_package(&saved).unwrap();
    assert_eq!(s.project.schema_version, 31);
    assert_eq!(
        s.project.geographic_forks[&layer].lookout_records[&id],
        *bound
    );
    let GeographicPage::LookoutDetail {
        feature: Some(point),
        evidence: Some(evidence),
        ..
    } = read(&s, GeographicQuery::Lookout { id: id.clone() })
    else {
        panic!()
    };
    assert_eq!(
        point.geometry_wkt.as_deref(),
        Some("POINT (-114.005 48.01)")
    );
    assert_eq!(evidence.record, revised);
    for (generation, label) in [
        (fork.base_generation, "QA lookout"),
        (bound.original_generation, "Renamed incoming record"),
    ] {
        let GeographicPage::Record {
            feature: Some(original),
        } = read(
            &s,
            GeographicQuery::LookoutOriginal {
                id: id.clone(),
                source_key: "0007".into(),
                generation,
            },
        )
        else {
            panic!()
        };
        assert_eq!(original.geometry_wkt.as_deref(), Some("POINT (-114 48)"));
        assert_eq!(original.attributes["name"].as_deref(), Some(label));
    }
    assert_eq!(std::fs::read_to_string(src).unwrap(), bytes);
}

#[test]
fn geographic_numeric_attributes_refuse_silent_rounding() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("tower-heights.geojson");
    std::fs::write(&src,r#"{"type":"Feature","properties":{"key":"0007","height":10},"geometry":{"type":"Point","coordinates":[-113,48]}}"#).unwrap();
    let mut s = Session::new("Tower heights");
    let source = s.import_vector(&src, None).unwrap().id.parse().unwrap();
    let fork = apply(
        &mut s,
        GeographicAction::Fork {
            source,
            source_key: "key".into(),
            name: "Local heights".into(),
        },
    )
    .fork;
    let feature: String = s
        .database()
        .unwrap()
        .conn()
        .query_row(
            &format!("SELECT {LOCAL_ID} FROM {}", fork.current_table()),
            [],
            |row| row.get(0),
        )
        .unwrap();
    let edit = |text: &str| GeographicAction::Edit {
        layer: fork.layer_id,
        edit: FeatureEdit::Attributes {
            feature: feature.clone(),
            values: Attributes::from([("height".into(), Some(text.into()))]),
        },
    };
    let before = s.revision();
    let BeginGeographicEdit::New(work) =
        s.begin_geographic_edit(request(&s, edit("1.75"))).unwrap()
    else {
        panic!()
    };
    let error = work
        .prepare()
        .err()
        .expect("lossy integer conversion must refuse preview");
    assert!(error.to_string().contains("would be stored as 2"));
    assert_eq!(s.revision(), before);
    let accepted = apply(&mut s, edit("12.00"));
    let height: i32 = s
        .database()
        .unwrap()
        .conn()
        .query_row(
            &format!("SELECT height FROM {}", accepted.fork.current_table()),
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(height, 12);
}

#[test]
fn saved_scenario_retains_checked_reasons_and_tracks_evidence_edits() {
    use crate::observer_cohorts::ScenarioRequest;
    use carto_core::lookout_evidence::LookoutRecord;
    use carto_core::visibility::cohorts::*;
    use carto_data::derived_result::geographic::{
        GeographicPage, GeographicQuery, GeographicVersion, LookoutUpdate,
    };
    use serde_json::json;
    let keep = std::env::var_os("CARTO_KEEP_SCENARIO_FIXTURE");
    let dir = match &keep {
        Some(root) => tempfile::Builder::new()
            .prefix("cohort-993-")
            .tempdir_in(root)
            .unwrap(),
        None => tempfile::tempdir().unwrap(),
    };
    let file = dir.path().join("qa-sites.geojson");
    std::fs::write(&file,r#"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{"key":"0007","name":"Bald Mountain"},"geometry":{"type":"Point","coordinates":[-114,48]}},{"type":"Feature","properties":{"key":"0008","name":"Bald Mountain"},"geometry":{"type":"Point","coordinates":[-113,47]}}]}"#).unwrap();
    let mut s = Session::new("Documented seasons");
    let original = s.import_vector(&file, None).unwrap().id.parse().unwrap();
    let source = apply(
        &mut s,
        GeographicAction::Fork {
            source: original,
            source_key: "key".into(),
            name: "Curated points".into(),
        },
    )
    .fork
    .layer_id;
    let control = || TerrainReadControl::new(128 << 20).unwrap();
    let (_, page) = s
        .snapshot_geographic_inspection(source)
        .unwrap()
        .read(
            GeographicQuery::Features {
                version: GeographicVersion::Local,
                after: None,
                source_key: Some("0007".into()),
            },
            &control(),
        )
        .unwrap();
    let GeographicPage::Ids { ids, .. } = page else {
        panic!()
    };
    let feature = ids[0].clone();
    let mut record:LookoutRecord=serde_json::from_value(json!({"site_id":"site-7","citations":{"log":{"citation":"QA season roster, page 1","confidence":"documented"}},
        "structures":{"tower":{"status":"replaced","citation_id":"log"}},"episodes":{"summer":{"structure_id":"tower","status":"staffed","observed_on":{"year":1966,"qualifier":"reported"},"continuous":false,"citation_id":"log"}},"heights":{}})).unwrap();
    let curate = |record| GeographicAction::CurateLookout {
        layer: source,
        update: Box::new(LookoutUpdate {
            feature_id: feature.clone(),
            record,
            correction: None,
            reconcile_source: None,
        }),
    };
    apply(&mut s, curate(record.clone()));
    let defaults = s.visibility_settings().settings;
    s.set_visibility_settings(
        crate::VisibilityAssumptions {
            observer_height_m: None,
            target_height_m: defaults.target_height_m,
            max_distance_m: defaults.max_distance_m,
            curvature_coefficient: defaults.curvature_coefficient,
        },
        s.revision(),
    )
    .unwrap();
    let day = |month, day| CalendarDay {
        year: 1966,
        month,
        day,
    };
    let req = ScenarioRequest {
        operation_id: Uuid::new_v4(),
        expected_revision: s.revision(),
        scenario_id: "historical".into(),
        definition: CohortDefinition {
            source_fork: source,
            purpose: "Documented regional season, incomplete coverage".into(),
            question: CohortQuestion::OperatingDuring {
                start: day(1, 1),
                end: day(12, 31),
            },
            unknown: UnknownMembership::KeepUncertain,
            selected_features: None,
        },
    };
    let refused = s
        .begin_observer_scenario(req.clone(), control())
        .unwrap()
        .prepare()
        .unwrap();
    assert!(s.commit_observer_scenario(refused, "different").is_err());
    assert_eq!(s.revision(), req.expected_revision);
    let work = s
        .begin_observer_scenario(req.clone(), control())
        .unwrap()
        .prepare()
        .unwrap();
    let digest = work.review.digest.clone();
    assert_eq!(
        (
            work.review.receipt.included,
            work.review.receipt.excluded,
            work.review.receipt.uncertain
        ),
        (1, 0, 1)
    );
    let layer = s.commit_observer_scenario(work, &digest).unwrap();
    assert!(s.project.layer(layer).is_some());
    let read = |s: &Session| {
        s.capture_observer_scenario("historical".into())
            .unwrap()
            .read(None, &control())
            .unwrap()
    };
    let accepted = read(&s);
    assert!(accepted.current);
    assert_eq!(accepted.page.rows.len(), 2);
    let row = accepted
        .page
        .rows
        .iter()
        .find(|r| r.site_id == "site-7")
        .unwrap();
    assert_eq!(row.decision.membership, Membership::Included);
    assert_eq!(
        row.decision.episode_ids.iter().next().map(String::as_str),
        Some("summer")
    );
    s.undo().unwrap();
    assert!(s.capture_observer_scenario("historical".into()).is_err());
    s.redo().unwrap();
    assert!(read(&s).current);
    // Removing either live participant archives the original decision rows. Undo
    // restores the pin that numerical analysis uses.
    for removed in [source, layer] {
        s.remove_layer(&removed.to_string()).unwrap();
        let archived = read(&s);
        assert!(!archived.current);
        assert_eq!(archived.receipt, accepted.receipt);
        let scenario = s
            .project
            .visibility
            .as_ref()
            .unwrap()
            .scenarios
            .iter()
            .find(|x| x.id == "historical")
            .unwrap();
        assert!(scenario.membership.is_none());
        s.undo().unwrap();
        assert!(read(&s).current);
    }
    let mut invalid = s.project.clone();
    let saved = invalid
        .visibility
        .as_ref()
        .unwrap()
        .scenarios
        .iter()
        .find(|x| x.id == "historical")
        .unwrap()
        .clone();
    let mut duplicate = saved.clone();
    duplicate.id = "aliased".into();
    invalid
        .visibility
        .as_mut()
        .unwrap()
        .scenarios
        .push(duplicate);
    assert!(invalid.to_json().is_err());
    let mut unrelated = carto_core::Layer::group("Unrelated", vec![]);
    unrelated.id = layer;
    let mut invalid = s.project.clone();
    *invalid.layer_mut(layer).unwrap() = unrelated;
    assert!(invalid.to_json().is_err());
    let mut forged = accepted.receipt.clone();
    forged.included += 1;
    assert!(
        carto_data::derived_result::geographic::cohort::read_saved(
            s.database().unwrap().try_clone().unwrap(),
            &forged,
            None,
            &control(),
        )
        .is_err()
    );
    s.set_layer_visibility(&source.to_string(), false).unwrap();
    assert!(read(&s).current);
    record.citations.get_mut("log").unwrap().reviewer_note =
        Some("QA checked the cited page".into());
    apply(&mut s, curate(record));
    let stale = read(&s);
    assert!(!stale.current);
    assert_eq!(accepted.receipt.snapshot, stale.receipt.snapshot);
    s.undo().unwrap();
    assert!(read(&s).current);
    let dest = dir.path().join("Regional cohort.bcarto");
    s.save_package(&dest).unwrap();
    let reopened = Session::open_package(&dest).unwrap();
    let restored = read(&reopened);
    assert_eq!(reopened.project.schema_version, 33);
    assert_eq!(restored.receipt, accepted.receipt);
    assert_eq!(restored.page.rows.len(), 2);
    assert!(restored.current);
    if keep.is_some() {
        eprintln!(
            "Saved observer QA fixture at {}",
            dir.keep().join("Regional cohort.bcarto").display()
        );
    }
}
