use super::*;
use crate::art::attribution_tests::{catalog_layer, session, spec};
use carto_core::{LayerKind, RasterSource, RasterStyle, published::profile::PublishDestination};
use serde_json::json;

#[test]
fn publish_profile_edits_undo_and_redo() {
    let mut s = Session::new("Map");
    let base = s.project().schema_version;
    let mut field = s.set_publish_profile_json(r#"{"name":"Field"}"#).unwrap();
    assert_eq!(s.project().schema_version, 40);
    let revision = s.revision();
    s.set_publish_profile(field.clone()).unwrap();
    assert!(s.set_publish_profile_json(r#"{"name":"Field"}"#).is_err());
    assert_eq!(s.revision(), revision);
    field.name = "Rivers".into();
    s.set_publish_profile(field.clone()).unwrap();
    s.undo().unwrap();
    assert_eq!(s.publish_profiles()[0].name, "Field");
    s.redo().unwrap();
    assert_eq!(s.publish_profiles(), &[field.clone()]);
    s.remove_publish_profile(&field.id.to_string()).unwrap();
    assert_eq!(s.project().schema_version, base);
    s.undo().unwrap();
    assert_eq!(s.publish_profiles(), &[field]);
    s.redo().unwrap();
    assert!(s.publish_profiles().is_empty());
}

#[test]
fn publish_profile_check_tracks_finding_changes() {
    let mut s = Session::new("Map");
    let mut profile = s.set_publish_profile_json(r#"{"name":"Field"}"#).unwrap();
    let first = s.check_publish("Field").unwrap();
    assert!(!first.blocked && first.requires_acceptance);
    assert_eq!(first.minimum_reader, "1.0");
    assert!(!first.reader_released);
    assert_eq!(first.estimates.len(), 8);
    let revision = s.revision();
    assert_eq!(
        s.check_publish(&profile.id.to_string())
            .unwrap()
            .review_digest,
        first.review_digest
    );
    assert_eq!(revision, s.revision());
    let PublishDestination::ReaderMap(settings) = &mut profile.destination;
    settings.return_hint = "Return to the office".into();
    settings.position = false;
    settings.credits = vec!["X".repeat(500)];
    s.set_publish_profile(profile).unwrap();
    let second = s.check_publish("Field").unwrap();
    assert!(second.blocked);
    assert_ne!(first.review_digest, second.review_digest);
    for code in ["return_hint", "position_disabled", "credit_overflow"] {
        assert!(second.findings.iter().any(|f| f.code == code), "{code}");
    }
}

#[test]
fn publish_profile_printing_text_and_service_pixels_have_distinct_rights() {
    let (mut s, dir, _, _) = session();
    let id = catalog_layer(&mut s, dir.path(), "Roads", "overture.transportation");
    let credit = s
        .layer_source(&id)
        .unwrap()
        .unwrap()
        .attribution_text
        .unwrap();
    let restricted = |s: &Session, name: &str| {
        s.check_publish(name)
            .unwrap()
            .findings
            .into_iter()
            .any(|f| {
                f.kind == FindingKind::Blocked
                    && f.code == "catalog_use_restricted"
                    && f.subject.contains("Roads")
            })
    };
    s.set_publish_profile_json(r#"{"name":"No credit"}"#)
        .unwrap();
    assert!(restricted(&s, "No credit"));
    let mut input = json!({"name":"Printed","destination":{"reader_map":{"credits":[credit]}}});
    s.set_publish_profile_json(&input.to_string()).unwrap();
    assert!(!s.check_publish("Printed").unwrap().blocked);
    input["name"] = "Attributes".into();
    input["destination"]["reader_map"]["picks"] =
        json!([{"layer_id":id,"title_field":"n","fields":["n"]}]);
    s.set_publish_profile_json(&input.to_string()).unwrap();
    assert!(restricted(&s, "Attributes"));
    s.project.layer_mut(id.parse().unwrap()).unwrap().kind = LayerKind::Raster {
        source: RasterSource::Xyz {
            url: "https://example.invalid/{z}/{x}/{y}".into(),
            min_zoom: 0,
            max_zoom: 10,
            tile_size: 256,
            subdomains: vec![],
            attribution: None,
        },
        style: RasterStyle::default(),
    };
    assert!(restricted(&s, "Printed"));
    s.project.layer_mut(id.parse().unwrap()).unwrap().source = None;
    assert!(restricted(&s, "Printed"));
    let LayerKind::Raster { source, .. } =
        &mut s.project.layer_mut(id.parse().unwrap()).unwrap().kind
    else {
        unreachable!()
    };
    *source = RasterSource::Pmtiles {
        path_or_url: "own.pmtiles".into(),
        attribution: None,
    };
    assert!(!restricted(&s, "Printed"));
    s.project.layer_mut(id.parse().unwrap()).unwrap().kind = LayerKind::Raster {
        source: RasterSource::Pmtiles {
            path_or_url: "https://example.invalid/tiles.pmtiles".into(),
            attribution: None,
        },
        style: RasterStyle::default(),
    };
    assert!(restricted(&s, "Printed"));
    s.set_layer_visibility(&id, false).unwrap();
    assert!(!restricted(&s, "No credit"));
}

#[test]
fn publish_profile_page_credits_must_be_on_the_selected_page() {
    let (mut s, dir, page, _) = session();
    let id = catalog_layer(&mut s, dir.path(), "Roads", "overture.transportation");
    let credit = s
        .layer_source(&id)
        .unwrap()
        .unwrap()
        .attribution_text
        .unwrap();
    let input = json!({"name":"Page","destination":{"reader_map":{"credits":[credit],"sheets":[{"kind":"page","page_id":page}]}}});
    s.set_publish_profile_json(&input.to_string()).unwrap();
    assert!(s.check_publish("Page").unwrap().blocked);
    let block = s.add_attribution(&page, spec()).unwrap().node.id;
    assert!(!s.check_publish("Page").unwrap().blocked);
    s.project.art_mut(block).unwrap().visible = false;
    assert!(s.check_publish("Page").unwrap().blocked);
}

#[test]
fn publish_profile_refuses_an_unknown_field_or_an_oversize_sheet() {
    let (mut s, dir, _, _) = session();
    let id = catalog_layer(
        &mut s,
        dir.path(),
        "Countries",
        "natural-earth.ne_110m_admin_0_countries",
    );
    let profile = json!({"name":"View","destination":{"reader_map":{
        "picks":[{"layer_id":id,"title_field":"missing"}],
        "sheets":[{"kind":"view","width_pt":10000.0,"height_pt":10000.0}]
    }}});
    s.set_publish_profile_json(&profile.to_string()).unwrap();
    let report = s.check_publish("View").unwrap();
    for code in ["pick_field", "level_limit"] {
        assert!(
            report
                .findings
                .iter()
                .any(|f| f.code == code && f.kind == FindingKind::Blocked),
            "{code}"
        );
    }
}

#[test]
fn publish_profile_checks_each_saved_extent_after_zoom_and_blocks_crs_changes() {
    use carto_core::{Bbox, Crs};
    let (mut s, dir, _, _) = session();
    let id = catalog_layer(&mut s, dir.path(), "Roads", "overture.transportation");
    s.project.layer_mut(id.parse().unwrap()).unwrap().min_scale = Some(100_000.);
    let wide = Bbox::new(-1., -1., 1., 1.);
    let narrow = Bbox::new(-0.001, -0.001, 0.001, 0.001);
    s.project.view.extent = wide;
    let mut profile = s.set_publish_profile_json(r#"{"name":"Field"}"#).unwrap();
    assert_eq!(
        profile.settings().sheets,
        [PublishSheet::view(wide, Crs::WGS84)]
    );
    s.project.view.extent = narrow;
    assert!(s.check_publish("Field").unwrap().blocked);
    let PublishDestination::ReaderMap(settings) = &mut profile.destination;
    settings.sheets.push(PublishSheet::view(narrow, Crs::WGS84));
    s.set_publish_profile_json(&serde_json::to_string(&profile).unwrap())
        .unwrap();
    let check = s.check_publish("Field").unwrap();
    for (sheet, code) in [(1, "catalog_use_restricted"), (2, "layer_hidden")] {
        assert!(
            check
                .findings
                .iter()
                .any(|f| f.code == code && f.subject == format!("Sheet {sheet} · Roads"))
        );
    }
    let mut incomplete = serde_json::to_value(&profile).unwrap();
    incomplete["destination"]["reader_map"]["sheets"][0]
        .as_object_mut()
        .unwrap()
        .remove("extent");
    assert!(s.set_publish_profile_json(&incomplete.to_string()).is_err());
    assert_eq!(s.publish_profiles(), &[profile]);
    s.project.crs = Crs::WEB_MERCATOR;
    let check = s.check_publish("Field").unwrap();
    assert!(check.blocked);
    assert_eq!(
        check
            .findings
            .iter()
            .filter(|f| f.code == "view_crs_changed")
            .count(),
        2
    );
}

#[test]
fn publish_profile_reports_the_finest_density_that_fits_each_sheet() {
    let mut s = Session::new("Large");
    let profile = json!({"name":"View","destination":{"reader_map":{"sheets":[
        {"kind":"view","width_pt":3000,"height_pt":3000},
        {"kind":"view","width_pt":10000,"height_pt":10000}
    ]}}});
    s.set_publish_profile_json(&profile.to_string()).unwrap();
    let check = s.check_publish("View").unwrap();
    let mut blocked = check.findings.iter().filter(|f| f.code == "level_limit");
    assert!(
        blocked
            .next()
            .unwrap()
            .message
            .contains("9 pixels per point")
    );
    assert!(
        blocked
            .next()
            .unwrap()
            .message
            .contains("No available density")
    );
}
