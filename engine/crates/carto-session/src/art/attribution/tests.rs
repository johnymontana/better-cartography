//! #884's acceptance on the session, with synthetic layers (D-3): catalog
//! source records are built from the bundled catalog's own plans, so the
//! licences and credits are the descriptors' and no test makes a request.

use std::path::Path;

use carto_catalog::{
    Area, AreaKind, Catalog, Completeness, CredentialRef, GeographicBounds, PlanRequest,
    SourceSnapshot,
};
use carto_core::art::{ArtId, FontSpec, MAX_ART_EXTENT_PT, PageSize};
use carto_core::{Bbox, LayerSource};

use super::*;
use crate::{FrameSpec, PageSpec, RectSpec};

const OVERTURE_OSM: &str = "© OpenStreetMap contributors, Overture Maps Foundation";
const NATURAL_EARTH: &str = "Made with Natural Earth";

/// A source record for `dataset_id` as an acquisition would store it: the
/// bundled descriptor's release, licence and credit.
pub(crate) fn snapshot(dataset_id: &str) -> SourceSnapshot {
    let bounds = GeographicBounds {
        west: 9.0,
        south: 49.0,
        east: 11.0,
        north: 51.0,
    };
    let area = Area::freeze(
        AreaKind::MapExtent,
        bounds,
        "EPSG:4326",
        Bbox::new(9.0, 49.0, 11.0, 51.0),
        1,
    )
    .unwrap();
    let plan = Catalog::bundled()
        .plan(
            &PlanRequest {
                area_rule: Default::default(),
                dataset_id: dataset_id.into(),
                area: AreaKind::MapExtent,
                clip: true,
                layer_name: None,
                credential: CredentialRef::None,
                zoom: None,
                service_options: None,
                ogc_imagery: None,
            },
            area,
        )
        .unwrap();
    SourceSnapshot {
        firms: None,
        class_legend: None,
        survey: None,
        overture: None,
        lookout: None,
        dataset_id: plan.dataset_id.clone(),
        provider_id: plan.provider_id.clone(),
        release: plan.release.clone(),
        plan_id: plan.plan_id.clone(),
        requested_area: plan.area.clone(),
        delivered_area: None,
        requested_detail: None,
        delivered_detail: None,
        delivered_count: None,
        completeness: Completeness::Complete,
        resolved_assets: Vec::new(),
        transformations: Vec::new(),
        feature_key: None,
        licence: plan.licence.clone(),
        attribution: plan.attribution.clone(),
        retrieved_on: "2026-10-30".into(),
        credential: CredentialRef::None,
        imagery: None,
        ogc_imagery: None,
    }
}

/// A one-square GeoJSON in `dir`.
fn square(dir: &Path, name: &str) -> std::path::PathBuf {
    let path = dir.join(format!("{name}.geojson"));
    std::fs::write(
        &path,
        r#"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{"n":1},
        "geometry":{"type":"Polygon","coordinates":[[[9,49],[11,49],[11,51],[9,51],[9,49]]]}}]}"#,
    )
    .unwrap();
    path
}

/// A lon/lat map with an A4 page holding one map frame over the data at
/// 1 : 5 000 000: (session, temp dir, page, frame).
pub(crate) fn session() -> (Session, tempfile::TempDir, String, String) {
    let dir = tempfile::tempdir().unwrap();
    let mut s = Session::new("Credits");
    s.set_crs("EPSG:4326").unwrap();
    let page = s
        .add_page(PageSpec {
            name: Some("Sheet".into()),
            size_pt: PageSize::A4.size_pt(false),
            margins_pt: None,
            bleed_pt: None,
            index: None,
        })
        .unwrap()
        .id
        .to_string();
    let frame = add_frame(&mut s, &page, "Main", 5_000_000.0);
    (s, dir, page, frame)
}

pub(crate) fn add_frame(s: &mut Session, page: &str, name: &str, scale: f64) -> String {
    s.add_frame(
        page,
        FrameSpec {
            name: Some(name.into()),
            at_pt: Some([40.0, 40.0]),
            size_pt: Some([400.0, 300.0]),
            center: Some([10.0, 50.0]),
            scale_denominator: Some(scale),
            rotation_deg: None,
            clip: None,
            fill: None,
            stroke: None,
            stroke_width_pt: None,
            index: None,
        },
    )
    .unwrap()
    .node
    .id
    .to_string()
}

/// Import a square as layer `name` and give it `dataset_id`'s source
/// record, as an acquisition stores it; its id.
pub(crate) fn catalog_layer(s: &mut Session, dir: &Path, name: &str, dataset_id: &str) -> String {
    let id = s.import_vector(&square(dir, name), Some(name)).unwrap().id;
    let record = serde_json::to_value(snapshot(dataset_id)).unwrap();
    s.project.layer_mut(id.parse().unwrap()).unwrap().source =
        Some(LayerSource::Catalog { snapshot: record });
    id
}

pub(crate) fn spec() -> AttributionSpec {
    AttributionSpec {
        name: Some("Credits".into()),
        at_pt: [40.0, 800.0],
        scope: None,
        font: FontSpec::new("Helvetica", 7.0),
        align: None,
        tracking_pt: None,
        separator: None,
        prefix: None,
        suffix: None,
        fill: None,
        index: None,
    }
}

fn credits(s: &Session, art: &str) -> Vec<String> {
    match s.art_get(art).unwrap().node.kind {
        ArtKind::Attribution { credits, .. } => credits,
        other => panic!("{other:?}"),
    }
}

fn content(s: &Session) -> serde_json::Value {
    crate::revision::content_json(&s.project_json().unwrap())
}

fn codes(diagnostics: &[AttributionDiagnostic]) -> Vec<AttributionCode> {
    diagnostics.iter().map(|d| d.code).collect()
}

#[test]
fn controlled_attribution_binds_a_real_source_and_reports_a_change() {
    use crate::{InvokeRequest, Outcome};
    let (mut s, dir, page, frame) = session();
    let layer = catalog_layer(&mut s, dir.path(), "Roads", "overture.transportation");
    let document = s.document_id().to_string();
    let preview = s
        .begin_agent_run_scoped(&document, Some(vec!["page.attribution.get".into()]), true)
        .unwrap();
    let full = s.begin_agent_run(&document).unwrap();
    let add = InvokeRequest::new(
        "page.attribution.add",
        serde_json::json!({
            "page_id":page,"at_pt":[224,810],"scope":{"type":"frame","id":frame},
            "font":{"family":"Helvetica","size_pt":7.5}
        }),
    );
    let revision = s.revision();
    assert!(matches!(
        s.invoke_agent_controlled(&preview, add.clone()),
        Outcome::Unavailable { .. }
    ));
    assert_eq!(s.revision(), revision);
    assert!(s.invoke_agent_controlled(&full, add.clone()).is_ok());
    let items = s.art_list(Some(&page)).unwrap();
    let id = items.last().unwrap().node.id.to_string();
    assert_eq!(credits(&s, &id), [OVERTURE_OSM]);
    let block = s.attribution_get(&id).unwrap();
    assert_eq!(codes(&block.diagnostics), [AttributionCode::Restricted]);
    assert!(!block.stale);
    s.set_layer_visibility(&layer, false).unwrap();
    assert!(s.attribution_get(&id).unwrap().stale);
    assert_eq!(credits(&s, &id), [OVERTURE_OSM]);
    full.stop();
    assert!(matches!(
        s.invoke_agent_controlled(&full, add),
        Outcome::Cancelled { .. }
    ));
    s.undo().unwrap();
    s.undo().unwrap();
    assert_eq!(s.art_list(Some(&page)).unwrap().len(), 1);
}

/// #884's first acceptance: three Overture layers that share a credit give
/// one line; adding Natural Earth and regenerating gives a second, as one
/// undo step that keeps the block's font, position and prefix.
#[test]
fn three_overture_layers_give_one_line_and_natural_earth_adds_one_on_regeneration() {
    let (mut s, dir, page, _) = session();
    catalog_layer(&mut s, dir.path(), "Roads", "overture.transportation");
    catalog_layer(&mut s, dir.path(), "Buildings", "overture.buildings");
    // A second transportation layer: the same dataset twice is one credit.
    catalog_layer(&mut s, dir.path(), "Paths", "overture.transportation");
    let added = s
        .add_attribution(
            &page,
            AttributionSpec {
                prefix: Some("Sources: ".into()),
                ..spec()
            },
        )
        .unwrap();
    assert_eq!(s.undo_label(), Some("Add attribution “Credits”"));
    let art = added.node.id.to_string();
    assert_eq!(credits(&s, &art), [OVERTURE_OSM]);
    // Its record's box is its glyphs', as a text's is (alignment and hit
    // tests use it), not only its anchor.
    let [x0, _, x1, _] = added.bounds_pt;
    assert!(x1 > x0 + 50.0, "{:?}", added.bounds_pt);
    let record = s.attribution_get(&art).unwrap();
    assert!(!record.stale);
    assert_eq!(record.sources.len(), 3, "{:?}", record.sources);
    assert_eq!(
        record
            .layout
            .as_ref()
            .unwrap()
            .lines
            .iter()
            .map(|l| &l.text)
            .collect::<Vec<_>>(),
        [&format!("Sources: {OVERTURE_OSM}")]
    );
    // ODbL share-alike is reported for each layer that carries it: each is
    // a target preflight (#893) can point at.
    assert_eq!(codes(&record.diagnostics), [AttributionCode::Restricted; 3]);
    let restricted: Vec<_> = record
        .diagnostics
        .iter()
        .map(|d| d.dataset_id.as_deref().unwrap())
        .collect();
    assert_eq!(
        restricted,
        [
            "overture.transportation",
            "overture.buildings",
            "overture.transportation"
        ]
    );
    assert!(record.diagnostics[0].message.contains("Share-alike"));

    catalog_layer(
        &mut s,
        dir.path(),
        "Countries",
        "natural-earth.ne_110m_admin_0_countries",
    );
    assert!(s.attribution_get(&art).unwrap().stale);
    assert_eq!(credits(&s, &art), [OVERTURE_OSM], "not until regenerated");
    let before = s.art_get(&art).unwrap().node;
    let revision = s.revision();
    let regenerated = s.regenerate_attribution(&art).unwrap();
    assert!(regenerated.changed);
    assert_eq!(regenerated.before, [OVERTURE_OSM]);
    assert_eq!(regenerated.after, [OVERTURE_OSM, NATURAL_EARTH]);
    assert_eq!(s.revision(), revision + 1, "one step");
    assert_eq!(s.undo_label(), Some("Edit “Credits”"));
    let after = s.art_get(&art).unwrap().node;
    assert_eq!(
        (after.transform, &after.appearance, &after.name),
        (before.transform, &before.appearance, &before.name)
    );
    let ArtKind::Attribution {
        text_style, prefix, ..
    } = &after.kind
    else {
        unreachable!()
    };
    assert_eq!(text_style.font, FontSpec::new("Helvetica", 7.0));
    assert_eq!(prefix, "Sources: ");
    let record = s.attribution_get(&art).unwrap();
    assert!(!record.stale);
    let lines: Vec<&str> = record
        .layout
        .as_ref()
        .unwrap()
        .lines
        .iter()
        .map(|l| l.text.as_str())
        .collect();
    assert_eq!(
        lines,
        [format!("Sources: {OVERTURE_OSM}").as_str(), NATURAL_EARTH]
    );
    // Current credits: unchanged and no step.
    let again = s.regenerate_attribution(&art).unwrap();
    assert!(!again.changed && again.before == again.after);
    assert_eq!(s.revision(), revision + 1);
    s.undo().unwrap();
    assert_eq!(credits(&s, &art), [OVERTURE_OSM]);
    s.redo().unwrap();
    assert_eq!(credits(&s, &art), [OVERTURE_OSM, NATURAL_EARTH]);
}

/// Overture Places is credited "© Overture Maps Foundation" alone: a
/// distinct obligation from the OSM-derived themes', kept as its own line.
#[test]
fn a_different_credit_text_is_a_separate_line_never_merged() {
    let (mut s, dir, page, _) = session();
    catalog_layer(&mut s, dir.path(), "Roads", "overture.transportation");
    catalog_layer(&mut s, dir.path(), "Places", "overture.places");
    let art = s
        .add_attribution(&page, spec())
        .unwrap()
        .node
        .id
        .to_string();
    assert_eq!(
        credits(&s, &art),
        [OVERTURE_OSM, "© Overture Maps Foundation"]
    );
}

/// Only what a frame draws counts: a hidden layer, a layer in a hidden
/// group and a layer outside its scale range at the frame's scale are not
/// credited.
#[test]
fn hidden_and_out_of_range_layers_are_not_credited() {
    let (mut s, dir, page, _) = session();
    let roads = catalog_layer(&mut s, dir.path(), "Roads", "overture.transportation");
    let countries = catalog_layer(
        &mut s,
        dir.path(),
        "Countries",
        "natural-earth.ne_110m_admin_0_countries",
    );
    let places = catalog_layer(&mut s, dir.path(), "Places", "overture.places");
    let art = s
        .add_attribution(&page, spec())
        .unwrap()
        .node
        .id
        .to_string();
    assert_eq!(credits(&s, &art).len(), 3);

    s.set_layer_visibility(&roads, false).unwrap();
    // Shown only closer in than 1 : 1 000 000; the frame is at 1 : 5 000 000.
    s.set_layer_scale_range(&places, None, Some(1_000_000.0))
        .unwrap();
    let record = s.attribution_get(&art).unwrap();
    assert!(record.stale);
    assert_eq!(record.current, [NATURAL_EARTH]);
    assert!(
        record
            .sources
            .iter()
            .all(|source| source.layer_id == countries)
    );
    // Its restriction is not reported either: the page does not show it.
    assert!(record.diagnostics.is_empty(), "{:?}", record.diagnostics);
    assert_eq!(
        s.regenerate_attribution(&art).unwrap().after,
        [NATURAL_EARTH]
    );
    // Inside its range it counts again.
    s.set_layer_scale_range(&places, None, Some(10_000_000.0))
        .unwrap();
    assert_eq!(
        s.attribution_get(&art).unwrap().current,
        [NATURAL_EARTH, "© Overture Maps Foundation"]
    );
    // A hidden group hides what is in it.
    let group = s.group_layers(&[&countries, &places], "Base").unwrap().id;
    s.set_layer_visibility(&group, false).unwrap();
    assert!(s.attribution_get(&art).unwrap().current.is_empty());
}

/// A frame's scale is the one its scene is built at (#850): a fit extent's
/// resolved scale, in the frame's own CRS. A layer shown only closer in
/// than 1 : 1 000 000 is not credited at the frame's fixed 1 : 5 000 000
/// and is once the frame, in Web Mercator, fits a 20 km box; judged in
/// the project's degrees, that box would be read as 20 000 degrees wide.
#[test]
fn a_frame_in_its_own_crs_fitting_an_extent_credits_at_its_resolved_scale() {
    let (mut s, dir, page, frame) = session();
    let places = catalog_layer(&mut s, dir.path(), "Places", "overture.places");
    s.set_layer_scale_range(&places, None, Some(1_000_000.0))
        .unwrap();
    let art = s
        .add_attribution(&page, spec())
        .unwrap()
        .node
        .id
        .to_string();
    assert!(credits(&s, &art).is_empty());
    // 10° E, 50° N in EPSG:3857, ± 10 km.
    let (x, y) = (1_113_194.9, 6_446_275.8);
    assert!(
        s.set_frame(
            &frame,
            crate::FramePatch {
                crs: Some(Some("EPSG:3857".into())),
                fit_extent: Some(Some([
                    x - 10_000.0,
                    y - 10_000.0,
                    x + 10_000.0,
                    y + 10_000.0
                ])),
                ..crate::FramePatch::default()
            },
        )
        .unwrap()
    );
    let record = s.attribution_get(&art).unwrap();
    assert!(record.stale);
    assert_eq!(record.current, ["© Overture Maps Foundation"]);
    // Back to the project CRS at a fixed 1 : 5 000 000: not shown again.
    s.set_frame(
        &frame,
        crate::FramePatch {
            crs: Some(None),
            center: Some([10.0, 50.0]),
            scale_denominator: Some(5_000_000.0),
            ..crate::FramePatch::default()
        },
    )
    .unwrap();
    assert!(s.attribution_get(&art).unwrap().current.is_empty());
}

/// A frame's layer overrides (#859) decide what it draws, so what it
/// credits: a layer hidden in the frame only is not credited, one shown in
/// it only is. A frame inside a group (#855) counts while the group is
/// visible, and a frame scope finds it there.
#[test]
fn frame_overrides_and_grouped_frames_are_credited_as_they_draw() {
    use carto_core::art::FrameLayerOverride;
    let (mut s, dir, page, frame) = session();
    let roads = catalog_layer(&mut s, dir.path(), "Roads", "overture.transportation");
    let countries = catalog_layer(
        &mut s,
        dir.path(),
        "Countries",
        "natural-earth.ne_110m_admin_0_countries",
    );
    let art = s
        .add_attribution(&page, spec())
        .unwrap()
        .node
        .id
        .to_string();
    assert_eq!(credits(&s, &art), [OVERTURE_OSM, NATURAL_EARTH]);
    let hide = |visible| {
        Some(FrameLayerOverride {
            visible: Some(visible),
            labels: None,
        })
    };
    s.set_frame_override(&frame, &roads, hide(false)).unwrap();
    assert_eq!(s.attribution_get(&art).unwrap().current, [NATURAL_EARTH]);
    // Hidden everywhere but shown in the frame: credited.
    s.set_layer_visibility(&countries, false).unwrap();
    s.set_frame_override(&frame, &countries, hide(true))
        .unwrap();
    assert_eq!(s.attribution_get(&art).unwrap().current, [NATURAL_EARTH]);
    s.set_frame_override(&frame, &roads, None).unwrap();
    assert_eq!(
        s.attribution_get(&art).unwrap().current,
        [OVERTURE_OSM, NATURAL_EARTH]
    );

    // Grouped, the frame still counts; a hidden group hides it.
    let group = s
        .art_group(std::slice::from_ref(&frame), Some("Maps"))
        .unwrap()
        .node
        .id
        .to_string();
    assert_eq!(s.attribution_get(&art).unwrap().current.len(), 2);
    let frame_id: ArtId = frame.parse().unwrap();
    assert!(
        s.set_attribution(
            &art,
            AttributionPatch {
                scope: Some(AttributionScope::Frame { id: frame_id }),
                ..AttributionPatch::default()
            },
        )
        .unwrap()
    );
    let record = s.attribution_get(&art).unwrap();
    assert_eq!(record.current.len(), 2, "the grouped frame is found");
    assert!(
        record
            .diagnostics
            .iter()
            .all(|d| d.code != AttributionCode::FrameMissing)
    );
    s.set_attribution(
        &art,
        AttributionPatch {
            scope: Some(AttributionScope::Page),
            ..AttributionPatch::default()
        },
    )
    .unwrap();
    s.set_art(
        &group,
        ArtPatch {
            visible: Some(false),
            ..ArtPatch::default()
        },
    )
    .unwrap();
    assert!(s.attribution_get(&art).unwrap().current.is_empty());
}

/// A page scope credits every visible frame; a frame scope its frame only.
/// A hidden frame is not on the printed page and is not credited; a frame
/// scope whose frame is removed lists nothing and says why.
#[test]
fn frame_scope_credits_its_frame_and_page_scope_every_visible_frame() {
    let (mut s, dir, page, main) = session();
    // An inset at 1 : 50 000 shows the detail layer; the main frame at
    // 1 : 5 000 000 does not.
    let inset = add_frame(&mut s, &page, "Inset", 50_000.0);
    let detail = catalog_layer(&mut s, dir.path(), "Places", "overture.places");
    s.set_layer_scale_range(&detail, None, Some(100_000.0))
        .unwrap();
    catalog_layer(
        &mut s,
        dir.path(),
        "Countries",
        "natural-earth.ne_110m_admin_0_countries",
    );
    let whole = s
        .add_attribution(&page, spec())
        .unwrap()
        .node
        .id
        .to_string();
    let only_main = s
        .add_attribution(
            &page,
            AttributionSpec {
                name: Some("Main credits".into()),
                scope: Some(AttributionScope::Frame {
                    id: main.parse().unwrap(),
                }),
                ..spec()
            },
        )
        .unwrap()
        .node
        .id
        .to_string();
    // Frames in page order, each frame's layers in drawing order: the main
    // frame draws Natural Earth only, the inset Places too.
    assert_eq!(
        credits(&s, &whole),
        [NATURAL_EARTH, "© Overture Maps Foundation"]
    );
    assert_eq!(credits(&s, &only_main), [NATURAL_EARTH]);
    // Scoped to the inset, in one step that regenerates.
    let revision = s.revision();
    assert!(
        s.set_attribution(
            &only_main,
            AttributionPatch {
                scope: Some(AttributionScope::Frame {
                    id: inset.parse().unwrap()
                }),
                ..AttributionPatch::default()
            },
        )
        .unwrap()
    );
    assert_eq!(s.revision(), revision + 1);
    assert_eq!(
        credits(&s, &only_main),
        ["© Overture Maps Foundation", NATURAL_EARTH]
    );
    s.undo().unwrap();
    assert_eq!(credits(&s, &only_main), [NATURAL_EARTH]);
    // A hidden frame is not credited by the page scope.
    s.set_art(
        &inset,
        ArtPatch {
            visible: Some(false),
            ..ArtPatch::default()
        },
    )
    .unwrap();
    assert_eq!(s.attribution_get(&whole).unwrap().current, [NATURAL_EARTH]);
    // The scoped frame removed: no credits, and a diagnostic.
    s.remove_art(&[main.as_str()]).unwrap();
    let record = s.attribution_get(&only_main).unwrap();
    assert!(record.current.is_empty() && record.stale);
    assert_eq!(codes(&record.diagnostics), [AttributionCode::FrameMissing]);
    let regenerated = s.regenerate_attribution(&only_main).unwrap();
    assert!(regenerated.after.is_empty());
    assert_eq!(
        codes(&regenerated.diagnostics),
        [AttributionCode::FrameMissing]
    );
    // An empty block draws nothing and is still valid.
    assert!(s.attribution_get(&only_main).unwrap().layout.is_none());
    // A page without frames credits nothing.
    let bare = s
        .add_page(PageSpec {
            name: None,
            size_pt: [200.0, 200.0],
            margins_pt: None,
            bleed_pt: None,
            index: None,
        })
        .unwrap()
        .id
        .to_string();
    let none = s
        .add_attribution(&bare, spec())
        .unwrap()
        .node
        .id
        .to_string();
    assert!(credits(&s, &none).is_empty());
}

/// Contours derived from terrain carry their sources' provenance in their
/// own lineage: they credit the DEM while the terrain layer is hidden; the
/// terrain layer, shown, credits it once.
#[test]
fn derived_contours_credit_their_terrain_source_while_the_terrain_layer_is_hidden() {
    use crate::derived_terrain::{ContourSettings, ContourSpec};
    use crate::terrain::test_support::{gradient_geotiff, import_spec, read_control};
    const DEM: &str = "U.S. Geological Survey, 3D Elevation Program";
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("dem.tif");
    gradient_geotiff(&path);
    let mut s = Session::new("Terrain credits");
    s.set_crs("EPSG:2056").unwrap();
    let mut import = import_spec(&path);
    import.sources[0].provenance.attribution = DEM.into();
    let prepared = s
        .snapshot_terrain_import(import, read_control())
        .unwrap()
        .prepare()
        .unwrap();
    let terrain = s.commit_terrain_import(prepared, "Relief").unwrap().id;
    let contours = s
        .snapshot_contours(
            ContourSpec {
                source: terrain.parse().unwrap(),
                aoi: None,
                settings: ContourSettings {
                    interval: 50.,
                    ..ContourSettings::default()
                },
                parent: None,
                replace: None,
            },
            carto_terrain::TerrainReadControl::new(256 * 1024 * 1024).unwrap(),
        )
        .unwrap()
        .prepare()
        .unwrap();
    let contours = s.commit_contours(contours, "Contours").unwrap().id;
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
    s.add_frame(
        &page,
        FrameSpec {
            name: None,
            at_pt: Some([40.0, 40.0]),
            size_pt: Some([300.0, 300.0]),
            center: Some([2_600_080.0, 1_199_920.0]),
            scale_denominator: Some(1_000.0),
            rotation_deg: None,
            clip: None,
            fill: None,
            stroke: None,
            stroke_width_pt: None,
            index: None,
        },
    )
    .unwrap();
    let art = s
        .add_attribution(&page, spec())
        .unwrap()
        .node
        .id
        .to_string();
    assert_eq!(credits(&s, &art), [DEM], "shown once for both layers");
    s.set_layer_visibility(&terrain, false).unwrap();
    let record = s.attribution_get(&art).unwrap();
    assert!(!record.stale);
    assert_eq!(record.current, [DEM]);
    let [source] = record.sources.as_slice() else {
        panic!("{:?}", record.sources)
    };
    assert_eq!(source.layer_id, contours);
    assert_eq!(source.origin, CreditOrigin::DerivedTerrain);
    // Both hidden: nothing to credit.
    s.set_layer_visibility(&contours, false).unwrap();
    assert!(s.attribution_get(&art).unwrap().current.is_empty());
}

/// Both the document reader and the two consumers of saved credits use the
/// same release-bound GNIS receipt. No 10.9 MB fetch is needed to test edits
/// to the 82 retained source lines and their acquisition metadata.
#[test]
fn conflicting_gnis_receipts_refuse_reopen_and_cannot_supply_page_or_source_credits() {
    use carto_catalog::lookout;
    use serde_json::json;
    let (mut s, dir, page, _) = session();
    let id = catalog_layer(&mut s, dir.path(), "GNIS", lookout::DATASET);
    let mut receipt = snapshot(lookout::DATASET);
    receipt.feature_key = s.catalog_describe(lookout::DATASET).unwrap().feature_key;
    receipt.resolved_assets = serde_json::from_value(json!([{
        "location":lookout::URL, "bytes":lookout::SOURCE_BYTES, "sha256":lookout::SOURCE_HASH
    }]))
    .unwrap();
    receipt.lookout = Some(lookout::LookoutDelivery {
        parser_version: 1,
        source_sha256: lookout::SOURCE_HASH.into(),
        extract_sha256: lookout::EXTRACT_HASH.into(),
        retrieved_at_unix_s: 1793404800,
        extract: lookout::bundled_extract().clone(),
    });
    s.project.layer_mut(id.parse().unwrap()).unwrap().source = Some(LayerSource::Catalog {
        snapshot: serde_json::to_value(&receipt).unwrap(),
    });
    let art = s
        .add_attribution(&page, spec())
        .unwrap()
        .node
        .id
        .to_string();
    let package = dir.path().join("retained.bcarto");
    s.save_package(&package).unwrap();
    let reopened = Session::open_package(&package).unwrap();
    assert_eq!(
        reopened
            .catalog_lookout_inventory(Some(&id))
            .unwrap()
            .accepted_rows,
        82
    );
    assert_eq!(
        reopened.list_layer_sources().credits,
        [lookout::ATTRIBUTION]
    );
    assert_eq!(
        reopened.attribution_get(&art).unwrap().current,
        [lookout::ATTRIBUTION]
    );
    let file = package.join("project.json");
    carto_testkit::unstamp_fixture(&package);
    let original: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    for (pointer, forged) in [
        ("/licence/status", json!("check")),
        ("/licence/url", json!("https://example.invalid/rights")),
        ("/licence/attribution", json!("Forged credit")),
        ("/attribution", json!("Forged credit")),
        ("/release/pinned", json!(false)),
        ("/release/id", json!("unknown")),
        (
            "/resolved_assets/0/location",
            json!("http://127.0.0.1:5000/montana.txt"),
        ),
        ("/resolved_assets/0/sha256", json!("00")),
        ("/dataset_id", json!("ffla.montana-lookouts")),
        ("/provider_id", json!("ffla")),
        ("/lookout/extract/rows/0/text", json!("changed")),
        ("/lookout", serde_json::Value::Null),
    ] {
        let mut forged_project = original.clone();
        let source = &mut forged_project["layers"][0]["provenance"]["snapshot"];
        *source.pointer_mut(pointer).unwrap() = forged;
        s.project.layer_mut(id.parse().unwrap()).unwrap().source = Some(LayerSource::Catalog {
            snapshot: source.clone(),
        });
        let sources = s.list_layer_sources();
        assert!(
            sources.credits.is_empty() && sources.unreadable.len() == 1,
            "{pointer}"
        );
        let page_credits = s.attribution_get(&art).unwrap();
        assert!(
            page_credits.current.is_empty()
                && codes(&page_credits.diagnostics).contains(&AttributionCode::UnreadableSource),
            "{pointer}"
        );
        assert!(s.catalog_lookout_inventory(Some(&id)).is_err(), "{pointer}");
        let text = forged_project.to_string();
        std::fs::write(&file, &text).unwrap();
        let error = Session::open_package(&package)
            .err()
            .expect(pointer)
            .to_string();
        assert!(error.contains("GNIS"), "{pointer}: {error}");
        let mut empty = Session::new("Unchanged");
        let before = empty.project_json().unwrap();
        assert!(empty.load_project_json(&text).is_err(), "{pointer}");
        assert_eq!(empty.project_json().unwrap(), before);
    }
}

#[test]
fn storage_permission_is_not_a_print_restriction_and_never_masks_one() {
    use carto_catalog::STORAGE_PERMITTED_BY_USER as STORAGE;
    let (mut s, dir, page, _) = session();
    let id = catalog_layer(&mut s, dir.path(), "Places", "overture.places");
    let art = s
        .add_attribution(&page, spec())
        .unwrap()
        .node
        .id
        .to_string();
    for restrictions in [
        vec![STORAGE],
        vec!["share alike", STORAGE, "non-commercial"],
    ] {
        let layer = s.project.layer_mut(id.parse().unwrap()).unwrap();
        let Some(LayerSource::Catalog { snapshot }) = &mut layer.source else {
            unreachable!()
        };
        snapshot["licence"]["restrictions"] = serde_json::json!(restrictions);
        let record = s.attribution_get(&art).unwrap();
        assert_eq!(record.current, ["© Overture Maps Foundation"]);
        if restrictions.len() == 1 {
            assert!(record.diagnostics.is_empty(), "{:?}", record.diagnostics);
        } else {
            assert_eq!(codes(&record.diagnostics), [AttributionCode::Restricted]);
            let message = &record.diagnostics[0].message;
            assert!(
                message.ends_with("share alike; non-commercial"),
                "{message}"
            );
            assert!(!message.contains(STORAGE));
        }
    }
}

/// Licences not reviewed or varying, a record this build cannot read and a
/// required credit without text are each reported, never dropped.
#[test]
fn unknown_licences_unreadable_records_and_missing_credits_are_diagnostics() {
    let (mut s, dir, page, _) = session();
    let check = catalog_layer(&mut s, dir.path(), "Land cover", "overture.land_cover");
    let varies = catalog_layer(&mut s, dir.path(), "Landsat", "stac.landsat-c2-l2-4f81f7d4");
    // Preserve the earlier unresolved terms on this saved edition.
    {
        let Some(LayerSource::Catalog { snapshot }) =
            &mut s.project.layer_mut(varies.parse().unwrap()).unwrap().source
        else {
            unreachable!()
        };
        snapshot["licence"]["status"] = serde_json::json!("varies");
        snapshot["licence"]["attribution"] = serde_json::Value::Null;
        snapshot["attribution"] = serde_json::Value::Null;
    }
    let unreadable = catalog_layer(&mut s, dir.path(), "Future", "overture.places");
    s.project
        .layer_mut(unreadable.parse().unwrap())
        .unwrap()
        .source = Some(LayerSource::Catalog {
        snapshot: serde_json::json!({"dataset_id": "x", "from_the_future": true}),
    });
    let uncredited = catalog_layer(&mut s, dir.path(), "Places", "overture.places");
    {
        let layer = s.project.layer_mut(uncredited.parse().unwrap()).unwrap();
        let Some(LayerSource::Catalog { snapshot }) = &mut layer.source else {
            unreachable!()
        };
        snapshot["attribution"] = serde_json::Value::Null;
        snapshot["licence"]["attribution"] = serde_json::Value::Null;
    }
    let art = s
        .add_attribution(&page, spec())
        .unwrap()
        .node
        .id
        .to_string();
    let record = s.attribution_get(&art).unwrap();
    assert!(record.current.is_empty(), "{:?}", record.current);
    let found: Vec<(AttributionCode, &str)> = record
        .diagnostics
        .iter()
        .map(|d| (d.code, d.layer_id.as_deref().unwrap()))
        .collect();
    assert_eq!(
        found,
        [
            (AttributionCode::MissingCredit, check.as_str()),
            (AttributionCode::LicenceCheck, check.as_str()),
            // Landsat's descriptor does not require a credit: no
            // missing_credit, only its varying licence.
            (AttributionCode::LicenceVaries, varies.as_str()),
            (AttributionCode::UnreadableSource, unreadable.as_str()),
            (AttributionCode::MissingCredit, uncredited.as_str()),
            // Removing credit text must not hide the separate Places
            // redistribution obligations in the reviewed release.
            (AttributionCode::Restricted, uncredited.as_str()),
        ]
    );
    let notice = record.diagnostics.last().unwrap();
    assert_eq!(notice.dataset_id.as_deref(), Some("overture.places"));
    assert!(notice.message.contains("Foursquare NOTICE"));
    for d in &record.diagnostics {
        assert!(d.layer_name.is_some() && !d.message.is_empty(), "{d:?}");
    }
    assert_eq!(
        record.diagnostics[0].dataset_id.as_deref(),
        Some("overture.land_cover")
    );
    assert!(record.diagnostics[3].dataset_id.is_none(), "unreadable");
    // Regeneration reports the same.
    assert_eq!(
        s.regenerate_attribution(&art).unwrap().diagnostics,
        record.diagnostics
    );
}

/// The block, its regeneration and its edits survive save and reopen byte
/// for byte, and undo puts back exactly what was there.
#[test]
fn a_block_survives_save_reopen_undo_and_redo_byte_for_byte() {
    let (mut s, dir, page, _) = session();
    catalog_layer(&mut s, dir.path(), "Roads", "overture.transportation");
    let empty = content(&s);
    let art = s
        .add_attribution(
            &page,
            AttributionSpec {
                prefix: Some("Données : ".into()),
                suffix: Some(" — 2026".into()),
                separator: Some(" · ".into()),
                ..spec()
            },
        )
        .unwrap()
        .node
        .id
        .to_string();
    let added = content(&s);
    s.undo().unwrap();
    assert_eq!(content(&s), empty);
    s.redo().unwrap();
    assert_eq!(content(&s), added);
    catalog_layer(
        &mut s,
        dir.path(),
        "Countries",
        "natural-earth.ne_110m_admin_0_countries",
    );
    s.regenerate_attribution(&art).unwrap();
    assert!(
        s.set_attribution(
            &art,
            AttributionPatch {
                font: Some(FontPatch {
                    size_pt: Some(8.0),
                    ..FontPatch::default()
                }),
                align: Some(TextAlign::Right),
                ..AttributionPatch::default()
            },
        )
        .unwrap()
    );
    let package = dir.path().join("credits.bcarto");
    s.save_package(&package).unwrap();
    let raw = std::fs::read_to_string(package.join("project.json")).unwrap();
    assert!(raw.contains("\"type\": \"attribution\"") || raw.contains("\"type\":\"attribution\""));
    let reopened = Session::open_package(&package).unwrap();
    assert_eq!(content(&reopened), content(&s));
    assert_eq!(reopened.art_get(&art).unwrap(), s.art_get(&art).unwrap());
    let text = reopened.attribution_get(&art).unwrap();
    assert!(!text.stale);
    assert_eq!(
        text.layout.as_ref().unwrap().lines[0].text,
        format!("Données : {OVERTURE_OSM} · {NATURAL_EARTH} — 2026")
    );
}

/// Bad values fail at their argument and change nothing; another kind and
/// a locked block are refused.
#[test]
fn bad_blocks_and_edits_are_refused_without_a_change() {
    let (mut s, _dir, page, frame) = session();
    let art = s
        .add_attribution(&page, spec())
        .unwrap()
        .node
        .id
        .to_string();
    let rect = s
        .add_rect(
            &page,
            RectSpec {
                name: None,
                at_pt: [0.0, 0.0],
                size_pt: [10.0, 10.0],
                corner_pt: None,
                fill: None,
                stroke: None,
                stroke_width_pt: None,
                index: None,
            },
        )
        .unwrap()
        .node
        .id
        .to_string();
    let before = content(&s);
    let revision = s.revision();
    let path_of = |e: SessionError| match e {
        SessionError::Validation(p) => p[0].path.clone(),
        other => panic!("{other:?}"),
    };
    let bad_add = |s: &mut Session, edit: &dyn Fn(&mut AttributionSpec)| {
        let mut spec = spec();
        edit(&mut spec);
        path_of(s.add_attribution(&page, spec).unwrap_err())
    };
    assert_eq!(
        bad_add(&mut s, &|a| a.separator = Some(String::new())),
        "/separator"
    );
    assert_eq!(
        bad_add(&mut s, &|a| a.prefix = Some("\u{1b}".into())),
        "/prefix"
    );
    assert_eq!(
        bad_add(&mut s, &|a| a.suffix = Some("x".repeat(2000))),
        "/suffix"
    );
    assert_eq!(bad_add(&mut s, &|a| a.font.size_pt = 0.0), "/font/size_pt");
    assert_eq!(bad_add(&mut s, &|a| a.at_pt = [1e300, 0.0]), "/at_pt");
    assert_eq!(
        bad_add(&mut s, &|a| a.scope =
            Some(AttributionScope::Frame { id: ArtId::new() })),
        "/scope"
    );
    assert_eq!(
        bad_add(&mut s, &|a| a.scope = Some(AttributionScope::Frame {
            id: rect.parse().unwrap()
        })),
        "/scope"
    );
    assert_eq!(path_of(s.attribution_get(&rect).unwrap_err()), "/art_id");
    assert_eq!(path_of(s.attribution_get(&frame).unwrap_err()), "/art_id");
    assert_eq!(
        path_of(s.regenerate_attribution(&rect).unwrap_err()),
        "/art_id"
    );
    assert_eq!(
        path_of(
            s.set_attribution(
                &art,
                AttributionPatch {
                    tracking_pt: Some(f64::NAN),
                    ..AttributionPatch::default()
                }
            )
            .unwrap_err()
        ),
        "/tracking_pt"
    );
    // A block's own fields on a rectangle, and content or geometry on a
    // block, through art.node.set's patch.
    assert_eq!(
        path_of(
            s.set_art(
                &rect,
                ArtPatch {
                    prefix: Some("x".into()),
                    ..ArtPatch::default()
                }
            )
            .unwrap_err()
        ),
        "/prefix"
    );
    // A block's credits are never typed in, and its own fields are
    // page.attribution.set's, even through art.node.set's patch.
    for (patch, path) in [
        (
            ArtPatch {
                credits: Some(vec!["© Me".into()]),
                ..ArtPatch::default()
            },
            "/credits",
        ),
        (
            ArtPatch {
                prefix: Some("x".into()),
                ..ArtPatch::default()
            },
            "/prefix",
        ),
    ] {
        assert_eq!(path_of(s.set_art(&art, patch).unwrap_err()), path);
    }
    for patch in [
        ArtPatch {
            content: Some("x".into()),
            ..ArtPatch::default()
        },
        ArtPatch {
            size_pt: Some([1.0, 1.0]),
            ..ArtPatch::default()
        },
        ArtPatch {
            stroke: Some(Some(carto_core::Color::BLACK.into())),
            ..ArtPatch::default()
        },
    ] {
        assert!(s.set_art(&art, patch).is_err());
    }
    assert!(
        !s.set_attribution(&art, AttributionPatch::default())
            .unwrap()
    );
    assert_eq!(content(&s), before, "nothing changed");
    assert_eq!(s.revision(), revision);
    s.set_art_locked(&art, true).unwrap();
    assert!(matches!(
        s.regenerate_attribution(&art),
        Err(SessionError::Locked(_))
    ));
    assert!(matches!(
        s.set_attribution(
            &art,
            AttributionPatch {
                prefix: Some("x".into()),
                ..AttributionPatch::default()
            }
        ),
        Err(SessionError::Locked(_))
    ));
}

/// A block in a moved and scaled group (#855) is laid out and reach-checked
/// where the page draws it: its layout's page bounds are its record's, and
/// a font change that takes the glyphs past the extent bound only at the
/// group's placement is refused.
#[test]
fn a_grouped_block_is_laid_out_and_checked_at_its_page_placement() {
    let (mut s, dir, page, _frame) = session();
    catalog_layer(
        &mut s,
        dir.path(),
        "Countries",
        "natural-earth.ne_110m_admin_0_countries",
    );
    let art = s
        .add_attribution(&page, spec())
        .unwrap()
        .node
        .id
        .to_string();
    let group = s
        .art_group(std::slice::from_ref(&art), Some("Furniture"))
        .unwrap()
        .node
        .id
        .to_string();
    let place = |s: &mut Session, transform: [f64; 6]| {
        s.set_art(
            &group,
            ArtPatch {
                transform: Some(transform),
                ..ArtPatch::default()
            },
        )
        .unwrap();
    };
    place(&mut s, [2.0, 0.0, 0.0, 2.0, 150.0, -900.0]);
    let got = s.attribution_get(&art).unwrap();
    let layout = got.layout.expect("the block has a credit");
    assert_eq!(layout.page_bounds_pt, Some(got.record.bounds_pt));
    let [x0, y0, ..] = got.record.bounds_pt;
    // The local anchor (40, 800) is at (230, 700) on the page.
    assert!(
        (x0 - 230.0).abs() < 1.0 && y0 < 700.0,
        "{:?}",
        got.record.bounds_pt
    );

    // Near the extent bound, a larger size reaches past it on the page
    // though the block's own transform keeps it far inside.
    place(&mut s, [1.0, 0.0, 0.0, 1.0, MAX_ART_EXTENT_PT - 600.0, 0.0]);
    let before = content(&s);
    let refused = s
        .set_attribution(
            &art,
            AttributionPatch {
                font: Some(FontPatch {
                    size_pt: Some(120.0),
                    ..FontPatch::default()
                }),
                ..AttributionPatch::default()
            },
        )
        .unwrap_err();
    match refused {
        SessionError::Validation(p) => assert_eq!(p[0].path, "/font/size_pt"),
        other => panic!("{other:?}"),
    }
    assert_eq!(content(&s), before, "nothing changed");
}

/// A frame scope credits its frame while it is shown: hidden, or in a
/// hidden group, it draws nothing on the page, so the block lists nothing
/// and says why, and shown again it is credited.
#[test]
fn a_frame_scope_whose_frame_is_hidden_lists_nothing_and_says_so() {
    let (mut s, dir, page, frame) = session();
    catalog_layer(
        &mut s,
        dir.path(),
        "Countries",
        "natural-earth.ne_110m_admin_0_countries",
    );
    let art = s
        .add_attribution(
            &page,
            AttributionSpec {
                scope: Some(AttributionScope::Frame {
                    id: frame.parse().unwrap(),
                }),
                ..spec()
            },
        )
        .unwrap()
        .node
        .id
        .to_string();
    assert_eq!(credits(&s, &art), [NATURAL_EARTH]);
    let show = |s: &mut Session, id: &str, visible: bool| {
        s.set_art(
            id,
            ArtPatch {
                visible: Some(visible),
                ..ArtPatch::default()
            },
        )
        .unwrap();
    };
    show(&mut s, &frame, false);
    let record = s.attribution_get(&art).unwrap();
    assert!(record.current.is_empty() && record.stale);
    assert_eq!(codes(&record.diagnostics), [AttributionCode::FrameHidden]);
    let regenerated = s.regenerate_attribution(&art).unwrap();
    assert!(regenerated.changed && regenerated.after.is_empty());
    assert_eq!(
        codes(&regenerated.diagnostics),
        [AttributionCode::FrameHidden]
    );
    // Shown again, but in a hidden group: still hidden.
    show(&mut s, &frame, true);
    let group = s
        .art_group(std::slice::from_ref(&frame), Some("Maps"))
        .unwrap()
        .node
        .id
        .to_string();
    show(&mut s, &group, false);
    assert_eq!(
        codes(&s.attribution_get(&art).unwrap().diagnostics),
        [AttributionCode::FrameHidden]
    );
    show(&mut s, &group, true);
    let record = s.attribution_get(&art).unwrap();
    assert_eq!(record.current, [NATURAL_EARTH]);
    assert!(record.diagnostics.is_empty());
}

/// A block in a clipping group (#879) never clips: only a rectangle or a
/// path does, so making it the clip is refused with nothing changed. Clipped
/// by a rectangle, it is still credited and regenerated as one undo step,
/// and the page draws its credits as text inside the clip.
#[test]
fn a_block_in_a_clipping_group_is_credited_and_drawn_inside_the_clip_but_never_clips() {
    use crate::{JobRequest, PageExportFormat, PageExportOptions, Started};

    let (mut s, dir, page, _frame) = session();
    catalog_layer(&mut s, dir.path(), "Roads", "overture.transportation");
    let art = s
        .add_attribution(&page, spec())
        .unwrap()
        .node
        .id
        .to_string();
    let rect = s
        .add_rect(
            &page,
            RectSpec {
                name: Some("Panel".into()),
                at_pt: [20.0, 760.0],
                size_pt: [520.0, 80.0],
                corner_pt: None,
                fill: None,
                stroke: None,
                stroke_width_pt: None,
                index: None,
            },
        )
        .unwrap()
        .node
        .id
        .to_string();
    let group = s
        .art_group(&[art.clone(), rect.clone()], Some("Credits panel"))
        .unwrap()
        .node
        .id
        .to_string();

    // The block cannot be the clip.
    let before = content(&s);
    let label = s.undo_label().map(str::to_owned);
    match s.art_clip_make(&group, Some(&art)).unwrap_err() {
        SessionError::Validation(p) => {
            assert_eq!(p[0].path, "/by");
            assert!(
                p[0].message.contains("only a rectangle or a path clips"),
                "{p:?}"
            );
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(content(&s), before, "nothing changed");
    assert_eq!(s.undo_label().map(str::to_owned), label, "no undo step");

    // Clipped by the rectangle, the block is still credited.
    s.art_clip_make(&group, Some(&rect)).unwrap();
    let got = s.attribution_get(&art).unwrap();
    assert_eq!(got.record.node.id.to_string(), art);
    assert_eq!(got.current, [OVERTURE_OSM]);
    assert!(!got.stale && got.layout.is_some());
    catalog_layer(
        &mut s,
        dir.path(),
        "Countries",
        "natural-earth.ne_110m_admin_0_countries",
    );
    let regenerated = s.regenerate_attribution(&art).unwrap();
    assert!(regenerated.changed);
    assert_eq!(credits(&s, &art), [OVERTURE_OSM, NATURAL_EARTH]);
    assert_eq!(s.undo_label(), Some("Edit “Credits”"));
    s.undo().unwrap();
    assert_eq!(credits(&s, &art), [OVERTURE_OSM]);
    s.redo().unwrap();
    assert_eq!(credits(&s, &art), [OVERTURE_OSM, NATURAL_EARTH]);

    // The page draws the credits as text inside the clip.
    let out = tempfile::tempdir().unwrap();
    let svg = out.path().join("clipped.svg");
    let options = PageExportOptions {
        format: PageExportFormat::Svg,
        ..PageExportOptions::default()
    };
    match s
        .export_page(&page, &svg, &options, JobRequest::default(), &mut |_| true)
        .unwrap()
    {
        Started::New(_) => {}
        Started::Existing(record) => panic!("existing {record:?}"),
    }
    let text = std::fs::read_to_string(&svg).unwrap();
    let doc = roxmltree::Document::parse(&text).unwrap();
    let credited: Vec<_> = doc
        .descendants()
        .filter(|n| n.has_tag_name("text"))
        .filter(|n| {
            let t: String = n.descendants().filter_map(|d| d.text()).collect();
            t.contains(OVERTURE_OSM) && t.contains(NATURAL_EARTH)
        })
        .collect();
    assert_eq!(credited.len(), 1, "{text}");
    assert!(
        credited[0]
            .ancestors()
            .any(|a| a.attribute("clip-path").is_some()),
        "the credits draw inside the clip: {text}"
    );
}

/// A block clipped by a rectangle that cuts it in half is hit where it
/// shows: within the clipping group (the canvas's isolation mode), and
/// through a plain group nested in it, on its glyphs inside the clip and
/// nowhere outside it.
#[test]
fn a_block_in_a_clipping_group_is_hit_inside_the_clip_only() {
    let (mut s, dir, page, _frame) = session();
    catalog_layer(&mut s, dir.path(), "Roads", "overture.transportation");
    let art = s
        .add_attribution(&page, spec())
        .unwrap()
        .node
        .id
        .to_string();
    let b = s
        .attribution_get(&art)
        .unwrap()
        .layout
        .and_then(|l| l.page_bounds_pt)
        .expect("the credits are drawn");
    let mid_x = (b[0] + b[2]) / 2.0;
    let mid_y = (b[1] + b[3]) / 2.0;
    let inside = [(b[0] + mid_x) / 2.0, mid_y];
    let outside = [(mid_x + b[2]) / 2.0, mid_y];
    let rect_spec = |name: &str| RectSpec {
        name: Some(name.into()),
        at_pt: [b[0] - 20.0, b[1] - 20.0],
        size_pt: [mid_x - (b[0] - 20.0), (b[3] - b[1]) + 40.0],
        corner_pt: None,
        fill: None,
        stroke: None,
        stroke_width_pt: None,
        index: None,
    };
    let rect = s
        .add_rect(&page, rect_spec("Half"))
        .unwrap()
        .node
        .id
        .to_string();
    let group = s
        .art_group(&[art.clone(), rect.clone()], Some("Credits panel"))
        .unwrap()
        .node
        .id
        .to_string();
    s.art_clip_make(&group, Some(&rect)).unwrap();
    let scoped = |s: &Session, p, within: &str| -> Vec<String> {
        s.art_hit_scoped(&page, p, 0.0, Some(within), false)
            .unwrap()
            .hits
            .iter()
            .map(|h| h.art_id.to_string())
            .collect()
    };
    assert_eq!(scoped(&s, inside, &group), [art.as_str()]);
    assert!(scoped(&s, outside, &group).is_empty());
    // On the page, the clipping group is hit where the block shows.
    let top = |s: &Session, p| -> Vec<String> {
        s.art_hit(&page, p, 0.0)
            .unwrap()
            .hits
            .iter()
            .map(|h| h.art_id.to_string())
            .collect()
    };
    assert_eq!(top(&s, inside), [group.as_str()]);
    assert!(top(&s, outside).is_empty());

    // Through a plain group nested in the clipping group.
    s.art_clip_release(&group).unwrap();
    s.art_ungroup(&group).unwrap();
    let inner = s
        .art_group(std::slice::from_ref(&art), Some("Credits"))
        .unwrap()
        .node
        .id
        .to_string();
    let outer = s
        .art_group(&[inner.clone(), rect.clone()], Some("Credits panel"))
        .unwrap()
        .node
        .id
        .to_string();
    s.art_clip_make(&outer, Some(&rect)).unwrap();
    assert_eq!(scoped(&s, inside, &outer), [inner.as_str()]);
    assert!(scoped(&s, outside, &outer).is_empty());
    assert_eq!(scoped(&s, inside, &inner), [art.as_str()]);
}

/// A source's credit text holding a control character a block cannot
/// draw (a TileJSON's or a connection's attribution is not checked where it
/// is read) is skipped with a diagnostic naming its layer: adding and
/// regenerating the block still work and list the other credits.
#[test]
fn a_credit_with_a_control_character_is_skipped_and_named() {
    let (mut s, dir, page, _) = session();
    catalog_layer(
        &mut s,
        dir.path(),
        "Countries",
        "natural-earth.ne_110m_admin_0_countries",
    );
    let art = s
        .add_attribution(&page, spec())
        .unwrap()
        .node
        .id
        .to_string();
    assert!(s.attribution_get(&art).unwrap().diagnostics.is_empty());
    let bad = catalog_layer(
        &mut s,
        dir.path(),
        "Bell",
        "natural-earth.ne_110m_admin_0_countries",
    );
    {
        let layer = s.project.layer_mut(bad.parse().unwrap()).unwrap();
        let Some(LayerSource::Catalog { snapshot }) = &mut layer.source else {
            unreachable!()
        };
        snapshot["attribution"] = "Ring \u{7} the bell".into();
    }
    let check = |d: &[AttributionDiagnostic]| {
        assert_eq!(codes(d), [AttributionCode::UnusableCredit]);
        assert_eq!(d[0].layer_id.as_deref(), Some(bad.as_str()));
        assert_eq!(d[0].layer_name.as_deref(), Some("Bell"));
        assert!(d[0].message.contains("U+0007"), "{}", d[0].message);
    };
    let regenerated = s.regenerate_attribution(&art).unwrap();
    assert!(!regenerated.changed);
    assert_eq!(regenerated.after, [NATURAL_EARTH]);
    check(&regenerated.diagnostics);
    let record = s.attribution_get(&art).unwrap();
    assert_eq!(record.current, [NATURAL_EARTH]);
    assert!(!record.stale);
    check(&record.diagnostics);
    // A new block on the page is added rather than refused.
    let second = s
        .add_attribution(&page, spec())
        .unwrap()
        .node
        .id
        .to_string();
    assert_eq!(credits(&s, &second), [NATURAL_EARTH]);
}
