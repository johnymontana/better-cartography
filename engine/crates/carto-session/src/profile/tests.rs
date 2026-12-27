use super::*;
use crate::capabilities::conformance::{
    assert_inspect_matches, assert_reads_every_argument, invoke_approved,
};
use crate::{InvokeRequest, Outcome, PageExportFormat, PageExportOptions, PageSpec};
use carto_core::{
    art::ArtKind, command::ArtPatch, raster_preparation::RasterSampling, terrain::VerticalUnit,
};
use carto_data::raster::{crs_wkt, write_float32_geotiff};
use serde_json::{Value, json};
use std::path::Path;

fn request(s: &mut Session, page: PageId, dir: &Path) -> ProfileRequest {
    let vector = dir.join("trail.geojson");
    std::fs::write(&vector,r#"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{"code":"walk"},"geometry":{"type":"MultiLineString","coordinates":[[[0,0],[0.002,0],[0.004,0]],[[0.010,0],[0.012,0]]]}}]}"#).unwrap();
    let route = s.import_vector(&vector, None).unwrap().id.parse().unwrap();
    let path = dir.join("heights.tif");
    let row = [
        10., 15., -9999., 13., 10., 12., 14., 16., 18., 19., 20., 30., 25.,
    ];
    write_float32_geotiff(
        &path,
        13,
        2,
        [-0.0005, 0.001, 0., 0.0005, 0., -0.001],
        &crs_wkt("EPSG:4326").unwrap(),
        &[row, row].concat(),
        -9999.,
    )
    .unwrap();
    let dem = s.import_raster(&path, None).unwrap().id.parse().unwrap();
    s.take_change_events();
    ProfileRequest {
        page,
        at_pt: Some([25., 25.]),
        target: None,
        source: ProfileSource {
            route,
            key_column: "code".into(),
            key: "walk".into(),
            dem,
            band: 1,
            interpolation: RasterSampling::Nearest,
            interval_m: 6_378_137. * 0.001_f64.to_radians(),
            missing_unit: Some(VerticalUnit::Metres),
        },
        chart: ProfileChart {
            title: "Summit trail".into(),
            size_pt: [360., 180.],
            units: ProfileUnits::Metric,
            show_totals: true,
            show_fill: true,
            stroke_rgb: [20, 50, 54],
            fill_rgb: [185, 225, 201],
            stroke_pt: 1.5,
        },
    }
}

pub(crate) fn context_args(s: &mut Session, page: PageId, dir: &Path, operation: &str) -> Value {
    let request = request(s, page, dir);
    if operation == "art.route_profile.preview" {
        return json!({"request":request});
    }
    let report = s.profile_preview(request).unwrap();
    if operation == "art.route_profile.apply" {
        return json!({"report":report});
    }
    let id = s.profile_apply(report).unwrap();
    if operation == "art.route_profile.describe" {
        json!({"art_id":id})
    } else {
        json!({"art_id":id,"revision":s.revision()})
    }
}

fn fixture() -> (Session, ProfileRequest, tempfile::TempDir) {
    let mut s = Session::new("Route");
    let dir = tempfile::tempdir().unwrap();
    let page = s
        .add_page(PageSpec {
            name: None,
            size_pt: [595., 842.],
            margins_pt: None,
            bleed_pt: None,
            index: None,
        })
        .unwrap()
        .id;
    let request = request(&mut s, page, dir.path());
    (s, request, dir)
}

#[test]
fn linked_profile_preserves_gaps_edits_and_history() {
    let (mut s, request, dir) = fixture();
    let page = request.page;
    for layer in [request.source.route, request.source.dem] {
        s.set_layer_locked(&layer.to_string(), true).unwrap();
        assert!(s.capture_profile(request.clone()).is_err());
        s.undo().unwrap();
    }
    let revision = s.revision();
    let stop = Arc::new(AtomicBool::new(false));
    let prepared = s
        .capture_profile(request.clone())
        .unwrap()
        .prepare(stop.clone())
        .unwrap();
    stop.store(true, Ordering::Release);
    assert!(s.insert_profile(prepared).is_err());
    let report = s.profile_preview(request).unwrap();
    assert_eq!(s.revision(), revision);
    assert_eq!(
        (
            report.metrics.segments,
            report.metrics.missing,
            report.metrics.ascent_m
        ),
        (2, 1, Some(15.))
    );
    let id = s.profile_apply(report.clone()).unwrap();
    assert!(s.profile_apply(report.clone()).is_err());
    s.undo().unwrap();
    assert!(s.project().art(id).is_none());
    s.redo().unwrap();
    let ArtKind::Group { children, .. } = &s.project().art(id).unwrap().kind else {
        panic!()
    };
    let ArtKind::Path { subpaths, .. } = &children[1].kind else {
        panic!()
    };
    assert_eq!(subpaths.len(), 3);
    let trace = children[1].id;
    let title = children[3].id;
    s.set_art(
        &trace.to_string(),
        ArtPatch {
            stroke_width_pt: Some(3.),
            ..Default::default()
        },
    )
    .unwrap();
    let appearance = s.project().art(trace).unwrap().appearance.clone();
    let package = dir.path().join("Walk.carto");
    s.save_package(&package).unwrap();
    let mut s = Session::open_package(&package).unwrap();
    let status = s.profile_describe(id).unwrap();
    assert!(!status.manual_edits);
    assert_eq!(status.metrics, report.metrics);
    let mut resize = status.request;
    resize.chart.size_pt = [420., 220.];
    resize.chart.units = ProfileUnits::Imperial;
    let review = s.profile_preview(resize.clone()).unwrap();
    assert_eq!(review.metrics, report.metrics);
    assert_eq!(s.profile_apply(review).unwrap(), id);
    assert_eq!(s.project().art(trace).unwrap().appearance, appearance);
    for (filename, format, dpi) in [
        ("walk.svg", PageExportFormat::Svg, 72.),
        ("walk.pdf", PageExportFormat::Pdf, 300.),
    ] {
        let dest = dir.path().join(filename);
        s.export_page(
            &page.to_string(),
            &dest,
            &PageExportOptions {
                format,
                dpi,
                ..Default::default()
            },
            crate::JobRequest::default(),
            &mut |_| true,
        )
        .unwrap();
        let data = std::fs::read(dest).unwrap();
        if format == PageExportFormat::Svg {
            let text = std::str::from_utf8(&data).unwrap();
            assert!(text.contains("<path") && text.contains("Summit trail") && text.contains("ft"));
        } else {
            assert!(data.starts_with(b"%PDF-"));
        }
        assert_eq!(s.profile_describe(id).unwrap().metrics, report.metrics);
    }
    resize.source.interval_m *= 2.;
    let review = s.profile_preview(resize.clone()).unwrap();
    assert_eq!(review.previous.as_ref(), Some(&report.metrics));
    assert!(review.source_changed);
    assert_ne!(review.metrics.ascent_m, report.metrics.ascent_m);
    s.set_art_locked(&id.to_string(), true).unwrap();
    assert!(s.profile_apply(review).is_err());
    assert!(s.detach_profile(id, s.revision()).is_err());
    s.undo().unwrap();

    // Replace a referenced DEM without changing the document revision.
    // Neither the staged native draft nor the typed review may be reused.
    let stale = s
        .capture_profile(resize.clone())
        .unwrap()
        .prepare(Arc::default())
        .unwrap();
    let old = stale.report().clone();
    let fresh = dir.path().join("fresh.tif");
    write_float32_geotiff(
        &fresh,
        13,
        2,
        [-0.0005, 0.001, 0., 0.0005, 0., -0.001],
        &crs_wkt("EPSG:4326").unwrap(),
        &[72.; 26],
        -9999.,
    )
    .unwrap();
    std::fs::rename(fresh, dir.path().join("heights.tif")).unwrap();
    assert!(s.insert_profile(stale).is_err());
    assert!(s.profile_apply(old).is_err());
    let new = s.profile_preview(resize.clone()).unwrap();
    assert!(new.source_changed);
    assert_ne!(new.lineage.raster_sha256, report.lineage.raster_sha256);
    assert_eq!((new.metrics.ascent_m, new.metrics.min_m), (Some(0.), 72.));
    assert_eq!(s.profile_apply(new).unwrap(), id);
    assert_eq!(s.project().art(trace).unwrap().appearance, appearance);
    s.undo().unwrap();
    assert_eq!(s.profile_describe(id).unwrap().metrics, report.metrics);
    s.set_art(
        &title.to_string(),
        ArtPatch {
            content: Some("Retain my title".into()),
            ..Default::default()
        },
    )
    .unwrap();
    assert!(s.profile_describe(id).unwrap().manual_edits);
    assert!(s.profile_preview(resize).is_err());
    s.detach_profile(id, s.revision()).unwrap();
    assert!(s.profile_describe(id).is_err());
    assert!(s.project().art(title).is_some());
    s.undo().unwrap();
    assert!(s.profile_describe(id).unwrap().manual_edits);
}

#[test]
fn route_profile_operations_through_registry() {
    let (mut s, request, _dir) = fixture();
    let report = s.profile_preview(request.clone()).unwrap();
    let args = json!({"request":request});
    assert_inspect_matches(
        &mut s,
        "art.route_profile.preview",
        args.clone(),
        json!(report),
    );
    assert_reads_every_argument(&mut s, "art.route_profile.preview", args);
    let outcome = invoke_approved(
        &mut s,
        InvokeRequest::new("art.route_profile.apply", json!({"report":report})),
    );
    let Outcome::Success { result, .. } = outcome else {
        panic!("{}", outcome.to_json())
    };
    let id: ArtId = serde_json::from_value(result).unwrap();
    let saved = s.profile_describe(id).unwrap();
    s.take_change_events();
    assert_inspect_matches(
        &mut s,
        "art.route_profile.describe",
        json!({"art_id":id}),
        json!(saved),
    );
    let args = json!({"art_id":id,"revision":saved.revision});
    let outcome = invoke_approved(
        &mut s,
        InvokeRequest::new("art.route_profile.remove_binding", args),
    );
    assert!(
        matches!(outcome, Outcome::Success { .. }),
        "{}",
        outcome.to_json()
    );
    s.undo().unwrap();
    assert!(s.profile_describe(id).is_ok());
}
