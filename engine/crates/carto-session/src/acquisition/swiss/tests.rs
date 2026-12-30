use super::*;
use crate::{AcquisitionOptions, JobRequest};
use carto_testkit::catalog::server::{FaultServer, Resource};
use serde_json::{Map, Value, json};

thread_local! {static FIXTURE: std::cell::RefCell<Option<String>> = const {std::cell::RefCell::new(None)};}

/// Production identities and href checks remain unchanged. Only the
/// final HTTP transport in this test binary can target a loopback server.
pub(super) fn route(url: &str) -> String {
    FIXTURE.with_borrow(|host| match host {
        Some(host) => format!("{host}{}", url.strip_prefix(swiss::HOST).unwrap()),
        None => url.into(),
    })
}
fn place() -> AreaKind {
    AreaKind::Place {
        name: "Matterhorn".into(),
        provider: "manual".into(),
        bounds: swiss::ALPS,
    }
}

#[test]
fn swiss_native_seam_sampling_and_no_substitution() {
    let s = Session::new("Alps");
    let _guard = carto_data::http::NetworkDenied::enter();
    let half = Choice::default();
    let g = grid(swiss::ALPS, half).unwrap();
    let cells = cells(&g);
    assert_eq!(cells.len(), 2);
    assert!(g.lonlat.contains(&swiss::ALPS));
    let (left, x, y) = window(&g, cells[0]);
    let (right, x2, y2) = window(&g, cells[1]);
    assert_eq!((x, y, y2, x2), (0, 0, 0, left.width));
    assert_eq!(left.width + right.width, g.width);
    assert_eq!(right.origin[0] + g.resolution / 2., 2617000.25);
    let plan = s
        .catalog_plan(Session::swiss_recipe(place(), half))
        .unwrap();
    let coarser = s
        .catalog_plan(Session::swiss_recipe(
            place(),
            Choice {
                spacing: swiss::Spacing::Two,
                ..half
            },
        ))
        .unwrap();
    assert!(plan.acquirable && coarser.acquirable);
    assert_ne!(plan.plan_id, coarser.plan_id);
    let transfer = plan.transfer.as_ref().unwrap();
    assert_eq!(transfer.unit, carto_catalog::TransferUnit::CogWindow);
    assert_eq!(
        transfer.checkpoint_budget.as_ref().unwrap().buffer_bytes,
        crate::catalog_service::CAPABILITIES_LIMIT as u64
    );
    let gap = s
        .catalog_plan(Session::swiss_recipe(
            place(),
            Choice { year: 2022, ..half },
        ))
        .unwrap();
    assert!(!gap.acquirable);
    let outside = Session::swiss_recipe(
        AreaKind::Place {
            name: "Outside".into(),
            provider: "manual".into(),
            bounds: GeographicBounds {
                west: 1.,
                south: 1.,
                east: 2.,
                north: 2.,
            },
        },
        half,
    );
    assert!(!s.catalog_plan(outside.clone()).unwrap().acquirable);
    assert!(s.prepare_swiss_search(outside).is_err());
    assert!(s.job_list().is_empty());
}

fn serve(server: &FaultServer, choice: Choice) -> String {
    let dir = tempfile::tempdir().unwrap();
    let g = grid(swiss::ALPS, choice).unwrap();
    let mut items: Vec<Map<String, Value>> = serde_json::from_str(swiss::ALPS_METADATA).unwrap();
    let tiles = swiss::select(&cells(&g), choice, &items, false)
        .unwrap()
        .tiles;
    // A tiny deterministic, synthetic raster per 1 km cell. Only the
    // two seam control samples are from production (29 December 2026).
    for tile in tiles {
        let b = source_box(tile.cell);
        let west = tile.cell.east == 2616;
        let mut v = vec![if west { 4400. } else { 4410. }; 500 * 500];
        v[152 * 500 + if west { 499 } else { 0 }] = if west { 4470.1973 } else { 4469.394 };
        let path = dir.path().join(tile.file(choice.spacing));
        carto_data::write_float32_geotiff(
            &path,
            500,
            500,
            [b.min_x, 2., 0., b.max_y, 0., -2.],
            &carto_data::crs_wkt(LV95).unwrap(),
            &v,
            NODATA,
        )
        .unwrap();
        let bytes = std::fs::read(path).unwrap();
        let checksum = format!("1220{}", crate::catalog_service::sha256_hex(&bytes));
        let item = items
            .iter_mut()
            .find(|i| i["id"] == tile.cell.item(choice.year))
            .unwrap();
        item.get_mut("assets").unwrap()[tile.file(choice.spacing)]["file:checksum"] =
            checksum.into();
        server.set_resource(
            tile.url(choice.spacing).strip_prefix(swiss::HOST).unwrap(),
            Resource::new(bytes, &format!("\"{}\"", tile.cell.east), "image/tiff"),
        );
    }
    let set = |p: &str, item: Value| {
        server.set_resource(
            p,
            Resource::new(
                serde_json::to_vec(&item).unwrap(),
                "\"meta\"",
                "application/json",
            ),
        )
    };
    let root = "/api/stac/v1";
    set(
        &format!("{root}/"),
        json!({"stac_version":"1.0.0","conformsTo":["https://api.stacspec.org/v1.0.0/item-search"]}),
    );
    set(
        &format!("{root}/collections/{}", swiss::COLLECTION),
        json!({"stac_version":"1.0.0","id":swiss::COLLECTION,"license":"proprietary"}),
    );
    let b = g.lonlat;
    let search = format!(
        "{root}/search?collections={}&bbox={},{},{},{}&limit=100",
        swiss::COLLECTION,
        b.west,
        b.south,
        b.east,
        b.north
    );
    set(
        &search,
        json!({"features":items[..3],"numberMatched":4,"links":[{"rel":"next","href":"?cursor=2"}]}),
    );
    set(
        &format!("{root}/search?cursor=2"),
        json!({"features":items[3..],"links":[]}),
    );
    search
}

#[test]
fn swiss_pages_verified_cogs_one_layer_offline_and_refresh_keeps_edits() {
    let server = FaultServer::start();
    let choice = Choice {
        spacing: swiss::Spacing::Two,
        ..Default::default()
    };
    let search = serve(&server, choice);
    FIXTURE.set(Some(server.base_url()));
    let mut s = Session::new("Alps");
    s.set_crs(LV95).unwrap();
    let review = |s: &Session, request: PlanRequest| {
        let search = s.prepare_swiss_search(request).unwrap();
        let answer = search.run(&AtomicBool::new(false)).unwrap();
        s.finish_swiss_search(search.area(), answer).unwrap()
    };
    let req = Session::swiss_recipe(place(), choice);
    let plan = review(&s, req);
    assert!(plan.acquirable);
    let add = |s: &mut Session, plan| {
        s.run_acquisition(plan, JobRequest::default(), AcquisitionOptions::default())
            .unwrap()
            .into_new()
            .unwrap()
    };
    let added = add(&mut s, plan);
    assert_eq!(server.requests_for(&search).len(), 2);
    assert_eq!(added.snapshot.resolved_assets.len(), 2);
    assert!(added.snapshot.resolved_assets.iter().all(|asset| {
        asset
            .item
            .as_ref()
            .is_some_and(|item| item.published.is_none())
    }));
    assert_eq!(added.snapshot.survey.as_ref().unwrap().choice, choice);
    assert!(
        added
            .snapshot
            .attribution
            .as_deref()
            .unwrap()
            .contains("swisstopo")
    );
    assert_eq!(added.snapshot.completeness, Completeness::Complete);
    let id = &added.layer.id;
    let (doc, values, (width, _)) = super::super::terrain_tiles_tests::heights(&s, id);
    let g = doc.processing.unwrap().grid;
    assert_eq!(g.crs, carto_core::Crs::Epsg { code: 2056 });
    let i =
        ((g.origin[1] - 1091695.) / 2.) as usize * width + ((2617001. - g.origin[0]) / 2.) as usize;
    assert!((values[i - 1] - 4470.1973).abs() < 0.001 && (values[i] - 4469.394).abs() < 0.001);
    s.rename_layer(id, "My edited ridge").unwrap();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("alps.bcarto");
    s.save_package(&path).unwrap();
    drop(s);
    let mut s = {
        let _denied = carto_data::http::NetworkDenied::enter();
        let mut s = Session::open_package(&path).unwrap();
        assert_eq!(
            s.layer_source(id).unwrap().unwrap().snapshot,
            added.snapshot
        );
        assert_eq!(super::super::terrain_tiles_tests::heights(&s, id).1, values);
        assert!(s.database().is_none());
        check_swiss_page_export(&mut s, &dir.path().join("alps.svg"));
        s
    };
    let refresh = review(&s, s.swiss_refresh_request(id).unwrap());
    let next = add(&mut s, refresh);
    assert_ne!(&next.layer.id, id);
    assert_eq!(next.snapshot.survey, added.snapshot.survey);
    assert!(
        s.list_layers()
            .iter()
            .any(|l| &l.id == id && l.name == "My edited ridge")
    );
    s.undo().unwrap();
    assert_eq!(s.list_layers().len(), 1);
    FIXTURE.set(None);
}

fn check_swiss_page_export(s: &mut Session, path: &std::path::Path) {
    use crate::{PageExportFormat, PageExportOptions, PageSize, PageSpec};

    let page = s
        .add_page(PageSpec {
            name: None,
            size_pt: PageSize::A4.size_pt(false),
            margins_pt: None,
            bleed_pt: None,
            index: None,
        })
        .unwrap()
        .id
        .to_string();
    // Centre the LV95 frame on the two adjacent samples checked above.
    let frame = serde_json::from_value(json!({
        "at_pt": [40, 40], "size_pt": [96, 96],
        "center": [2617000, 1091695], "scale_denominator": 1000
    }))
    .unwrap();
    s.add_frame(&page, frame).unwrap();
    let options = PageExportOptions {
        format: PageExportFormat::Svg,
        ..Default::default()
    };
    let export =
        |s: &Session| s.export_page(&page, path, &options, JobRequest::default(), &mut |_| true);
    let Err(SessionError::Validation(problems)) = export(s) else {
        panic!("printing a Swiss survey without visible credit must be refused");
    };
    assert!(problems.iter().any(|p| p.code == "catalog_use_restricted"));
    assert!(!path.exists());

    s.add_attribution(&page, crate::art::attribution_tests::spec())
        .unwrap();
    export(s).unwrap().into_new().unwrap();
    let svg = std::fs::read_to_string(path).unwrap();
    let doc = roxmltree::Document::parse(&svg).unwrap();
    assert!(doc.descendants().any(|n| n.has_tag_name("image")));
    let pilot = carto_catalog::regional::source(swiss::ID).unwrap();
    assert!(
        doc.descendants()
            .filter(|n| n.has_tag_name("text"))
            .any(|n| {
                n.descendants()
                    .filter(|d| d.is_text())
                    .filter_map(|d| d.text())
                    .collect::<String>()
                    == pilot.credit
            })
    );
}
