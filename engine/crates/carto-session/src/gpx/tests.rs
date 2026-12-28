use super::*;
use crate::capabilities::conformance::{
    assert_inspect_matches, assert_reads_every_argument, invoke_approved,
};
use crate::local::{LocalSelection, LocalStop};
use crate::{InvokeRequest, Outcome};
use carto_data::local::gpx::{GpxKind, GpxPolicy};
use serde_json::json;

fn input() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../testdata/m5.5/visitor.gpx")
}
fn mapping() -> GpxMapping {
    GpxMapping {
        kind: GpxKind::Track,
        order: Some("gpx_order".into()),
        name: Some("name".into()),
        vertices: Some("gpx_vertices".into()),
        elevation: None,
        time: None,
        row_ids: None,
        z_metres: false,
        extensions: GpxPolicy::Reject,
    }
}
fn import() -> (Session, LayerId) {
    let mut s = Session::new("GPX round-trip");
    let report = s.inspect_local(&input()).unwrap();
    let layer = report.layers.iter().find(|l| l.name == "Tracks").unwrap();
    let pick:LocalSelection=serde_json::from_value(json!({
        "version":1,"digest":report.digest,"layers":[{
            "index":layer.index,"accept_warnings":true,
            "fields":layer.fields.iter().map(|f|json!({"name":f.name,"policy":f.suggested})).collect::<Vec<_>>()
        }]
    })).unwrap();
    let import = s
        .capture_local(&input(), pick)
        .unwrap()
        .prepare(LocalStop::default())
        .unwrap();
    let id = s.publish_local(import).unwrap().id.parse().unwrap();
    s.take_change_events();
    (s, id)
}

#[test]
fn gpx_tracks_round_trip_and_reopen() {
    let (mut s, id) = import();
    s.undo().unwrap();
    assert!(s.list_layers().is_empty());
    s.redo().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let package = dir.path().join("Trip.carto");
    s.save_package(&package).unwrap();
    let mut s = Session::open_package(&package).unwrap();
    let layer = s.project().layer(id).unwrap();
    let Some(LayerSource::LocalFileV1 { selection, .. }) = &layer.source else {
        panic!("missing provenance")
    };
    assert!(selection["gpx"]["vertical_datum"].is_null());
    let archive = selection["gpx"]["original_table"].as_str().unwrap();
    let db = s.database().unwrap();
    let original: Vec<u8> = db
        .conn()
        .query_row(
            &format!(
                "SELECT original_xml FROM {}",
                carto_data::quote_ident(archive)
            ),
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(original, std::fs::read(input()).unwrap());
    assert_eq!(db.list_tables().unwrap().len(), 1);
    let ready = s.prepare_gpx(id, mapping()).unwrap();
    let report = ready.report();
    assert_eq!(
        (
            report.features,
            report.segments,
            report.positions,
            report.elevations,
            report.timestamps
        ),
        (1, 2, 5, 4, 5)
    );
    let review = report.review.clone();
    let output = dir.path().join("Tracks.gpx");
    assert!(s.publish_gpx(ready, &review, &output).unwrap());
    let xml = std::fs::read_to_string(&output).unwrap();
    let parsed = roxmltree::Document::parse(&xml).unwrap();
    let segments = parsed
        .descendants()
        .filter(|n| n.has_tag_name("trkseg"))
        .map(|seg| {
            seg.children()
                .filter(|pt| pt.has_tag_name("trkpt"))
                .map(|pt| {
                    assert_eq!(pt.attribute("lat"), Some("0"));
                    (
                        pt.attribute("lon").unwrap(),
                        pt.children()
                            .find(|n| n.has_tag_name("ele"))
                            .and_then(|n| n.text()),
                    )
                })
                .collect::<Vec<_>>()
        })
        .collect::<Vec<_>>();
    assert_eq!(
        segments,
        [
            vec![("0", Some("100")), ("0.001", Some("110")), ("0.002", None)],
            vec![("1", Some("80")), ("1.001", Some("75"))]
        ]
    );
    let report = s.inspect_local(&output).unwrap();
    assert_eq!(
        report.layers[0].geometry.as_deref(),
        Some("MultiLineString")
    );
    assert_eq!(report.layers[1].rows, 5);
}

#[test]
fn gpx_stale_cancelled_and_existing_destinations() {
    let (mut s, id) = import();
    let dir = tempfile::tempdir().unwrap();
    let output = dir.path().join("tracks.gpx");
    let stop = Arc::new(AtomicBool::new(false));
    let ready = s
        .capture_gpx(id, mapping())
        .unwrap()
        .prepare(stop.clone())
        .unwrap();
    let review = ready.report().review.clone();
    stop.store(true, Ordering::Release);
    assert!(s.publish_gpx(ready, &review, &output).is_err());
    let mut changed = mapping();
    changed.vertices = None;
    let ready = s.prepare_gpx(id, changed).unwrap();
    assert!(s.publish_gpx(ready, &review, &output).is_err());
    let ready = s.prepare_gpx(id, mapping()).unwrap();
    s.undo().unwrap();
    assert!(s.publish_gpx(ready, &review, &output).is_err());
    assert!(!output.exists());
    s.redo().unwrap();
    std::fs::write(&output, "previous").unwrap();
    for path in [
        output.clone(),
        dir.path().join("missing/tracks.gpx"),
        dir.path().join("bad.xml"),
    ] {
        let ready = s.prepare_gpx(id, mapping()).unwrap();
        let review = ready.report().review.clone();
        assert!(s.publish_gpx(ready, &review, &path).is_err());
    }
    assert_eq!(std::fs::read_to_string(&output).unwrap(), "previous");
}

#[test]
fn gpx_export_through_the_registry() {
    let (mut s, id) = import();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("agent.gpx");
    let request = json!({"layer_id":id,"mapping":mapping()});
    let prepared = s.prepare_gpx(id, mapping()).unwrap();
    assert_inspect_matches(
        &mut s,
        "data.gpx.describe",
        request.clone(),
        json!(prepared.report()),
    );
    assert_reads_every_argument(&mut s, "data.gpx.describe", request);
    let mut args =
        json!({"layer_id":id,"mapping":mapping(),"review":prepared.report().review,"path":path});
    let request = InvokeRequest::new("data.gpx.export", args.clone());
    assert!(matches!(
        s.invoke(request.clone()),
        Outcome::NeedsApproval { .. }
    ));
    assert!(!path.exists());
    let before = s.revision();
    let outcome = invoke_approved(&mut s, request);
    let Outcome::Success {
        result, revision, ..
    } = &outcome
    else {
        panic!("{}", outcome.to_json())
    };
    assert_eq!(*revision, before);
    assert_eq!(s.revision(), before);
    assert_eq!(result, &json!(true));
    assert_eq!(std::fs::read(&path).unwrap(), prepared.xml);
    args["path"] = json!(dir.path().join("checked.gpx"));
    assert_reads_every_argument(&mut s, "data.gpx.export", args);
}
