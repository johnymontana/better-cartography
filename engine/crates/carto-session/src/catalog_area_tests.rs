//! Route corridor, selected polygon and typed bounds (#778): frozen at plan
//! time with their shape, bound to the layer revision they were read at,
//! and refused or blocked with the remedy. Offline; no request is made.

use carto_catalog::{AreaRule, FeatureBinding};

use super::*;
use crate::{AcquisitionPlan, Blocker, PlanRequest};

/// A river (a line, rowid 0), a lake (a polygon, rowid 1) and a town (a
/// point, rowid 2) near Jackson, WY, as one GeoJSON layer.
const TETONS: &str = r#"{"type":"FeatureCollection","features":[
  {"type":"Feature","properties":{"name":"Snake"},"geometry":{"type":"LineString","coordinates":
    [[-110.75,43.40],[-110.72,43.45],[-110.70,43.50]]}},
  {"type":"Feature","properties":{"name":"Lake"},"geometry":{"type":"Polygon","coordinates":
    [[[-110.80,43.55],[-110.70,43.55],[-110.70,43.62],[-110.80,43.62],[-110.80,43.55]]]}},
  {"type":"Feature","properties":{"name":"Jackson"},"geometry":{"type":"Point","coordinates":
    [-110.76,43.48]}}
]}"#;

/// A Web Mercator session with the Tetons layer; its id.
fn session() -> Option<(Session, String, tempfile::TempDir)> {
    if carto_data::Database::open_in_memory().is_err() {
        eprintln!("skipped: spatial extension unavailable");
        return None;
    }
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("tetons.geojson");
    std::fs::write(&path, TETONS).unwrap();
    let mut s = Session::new("Tetons");
    s.set_crs("EPSG:3857").unwrap();
    let id = s.import_vector(&path, None).unwrap().id.to_string();
    Some((s, id, dir))
}

fn request(area: AreaKind) -> PlanRequest {
    PlanRequest {
        dataset_id: "overture.places".into(),
        area,
        clip: true,
        area_rule: AreaRule::Intersect,
        layer_name: None,
        credential: Default::default(),
        zoom: None,
        service_options: None,
        ogc_imagery: None,
    }
}

fn plan(s: &Session, area: AreaKind) -> Result<AcquisitionPlan, SessionError> {
    s.catalog_plan(request(area))
}

fn corridor(layer: &str, feature_id: i64, distance_m: f64) -> AreaKind {
    AreaKind::RouteCorridor {
        line: Vec::new(),
        distance_m,
        feature: Some(FeatureBinding {
            layer_id: layer.into(),
            feature_id,
            layer_revision: None,
        }),
    }
}

fn refused_at(result: Result<AcquisitionPlan, SessionError>) -> (String, String) {
    match result {
        Err(SessionError::Validation(problems)) => {
            (problems[0].path.clone(), problems[0].code.clone())
        }
        other => panic!("expected a validation error: {other:?}"),
    }
}

fn area_reason(p: &AcquisitionPlan) -> String {
    p.blockers
        .iter()
        .find_map(|b| match b {
            Blocker::AreaUnsupported { reason } => Some(reason.clone()),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no area blocker: {:?}", p.blockers))
}

/// A corridor of a river at 500 m: frozen with the line read from the
/// feature, the layer's revision, the buffer as footprint and its envelope
/// as bounds; outlined in the map CRS; planning twice gives one id.
#[test]
fn route_corridor_is_frozen_with_its_buffer() {
    let Some((s, layer, _dir)) = session() else {
        return;
    };
    let revision = s.revision();
    let p = plan(&s, corridor(&layer, 0, 500.0)).unwrap();
    assert_eq!(s.revision(), revision, "planning commits nothing");
    assert!(p.acquirable, "{:?}", p.blockers);
    assert!(p.is_consistent());
    let AreaKind::RouteCorridor {
        line,
        distance_m,
        feature,
    } = &p.area.kind
    else {
        panic!("{:?}", p.area.kind)
    };
    assert_eq!(*distance_m, 500.0);
    assert_eq!(line.len(), 3);
    assert!((line[0][0] + 110.75).abs() < 1e-9 && (line[2][1] - 43.50).abs() < 1e-9);
    let feature = feature.as_ref().unwrap();
    assert_eq!(
        feature.layer_revision,
        Some(s.layer_revision(&layer).unwrap())
    );
    // The envelope: the line grown by about 500 m (0.0045° of latitude).
    let b = p.area.bounds;
    assert!((b.south - (43.40 - 0.0045)).abs() < 2e-4, "{b:?}");
    assert!((b.north - (43.50 + 0.0045)).abs() < 2e-4, "{b:?}");
    assert_eq!(p.area.crs, "EPSG:4326");
    assert_eq!(p.area.axis_order, "lon_lat");
    assert_eq!(p.area.source_crs, "EPSG:3857");
    assert_eq!(p.area.frozen_at_revision, revision);
    let footprint = p.area.footprint.as_ref().unwrap();
    assert!(footprint.wkt.starts_with("POLYGON"), "{}", footprint.wkt);
    // About 2 · 500 m · 12 km of river, plus the round ends.
    assert!(
        footprint.area_km2 > 11.0 && footprint.area_km2 < 14.0,
        "{}",
        footprint.area_km2
    );
    assert_eq!(
        p.estimates.area_km2.as_ref().unwrap().value,
        Some(footprint.area_km2)
    );
    let outline = p.area_outline.as_ref().unwrap();
    assert_eq!(outline.crs, "EPSG:3857");
    assert_eq!(outline.rings.len(), 1);
    assert!(outline.extent.min_x < -12_300_000.0, "{:?}", outline.extent);
    // The map-CRS envelope the area was read as holds the outline.
    let (e, o) = (p.area.source_extent, outline.extent);
    assert!(
        e.min_x <= o.min_x + 1.0
            && e.min_y <= o.min_y + 1.0
            && e.max_x >= o.max_x - 1.0
            && e.max_y >= o.max_y - 1.0,
        "{e:?} {o:?}"
    );
    let again = plan(&s, corridor(&layer, 0, 500.0)).unwrap();
    assert_eq!(again.plan_id, p.plan_id, "the same corridor, the same id");
    // A typed line plans the same shape (the frozen kind has no feature).
    let typed = plan(
        &s,
        AreaKind::RouteCorridor {
            line: line.clone(),
            distance_m: 500.0,
            feature: None,
        },
    )
    .unwrap();
    assert_eq!(typed.area.footprint, p.area.footprint);
    assert_ne!(typed.plan_id, p.plan_id, "the binding is part of the id");
    // The current revision may be given; a past one is stale.
    let current = AreaKind::RouteCorridor {
        line: Vec::new(),
        distance_m: 500.0,
        feature: Some(feature.clone()),
    };
    assert_eq!(plan(&s, current).unwrap().plan_id, p.plan_id);
}

/// The distance changes the footprint, the requested area and the plan id.
#[test]
fn corridor_estimate_changes_with_distance() {
    let Some((s, layer, _dir)) = session() else {
        return;
    };
    let p500 = plan(&s, corridor(&layer, 0, 500.0)).unwrap();
    let p1000 = plan(&s, corridor(&layer, 0, 1000.0)).unwrap();
    let km2 = |p: &AcquisitionPlan| p.estimates.area_km2.as_ref().unwrap().value.unwrap();
    assert!(
        km2(&p1000) > 1.9 * km2(&p500),
        "{} {}",
        km2(&p1000),
        km2(&p500)
    );
    assert_ne!(p500.plan_id, p1000.plan_id);
    assert!(p1000.area.bounds.contains(&p500.area.bounds));
    // area_rule clip is part of the id too.
    let mut cut = request(corridor(&layer, 0, 500.0));
    cut.area_rule = AreaRule::Clip;
    let cut = s.catalog_plan(cut).unwrap();
    assert_eq!(cut.area_rule, AreaRule::Clip);
    assert_ne!(cut.plan_id, p500.plan_id);
    assert!(cut.is_consistent());
}

/// A lake: frozen with its own shape, bound to the layer revision; an edit
/// of the layer makes a plan bound to the old revision stale.
#[test]
fn selected_polygon_is_bound_to_its_revision() {
    let Some((mut s, layer, _dir)) = session() else {
        return;
    };
    let binding = FeatureBinding {
        layer_id: layer.clone(),
        feature_id: 1,
        layer_revision: None,
    };
    let p = plan(
        &s,
        AreaKind::SelectedPolygon {
            feature: binding.clone(),
        },
    )
    .unwrap();
    assert!(p.acquirable, "{:?}", p.blockers);
    let AreaKind::SelectedPolygon { feature } = &p.area.kind else {
        panic!()
    };
    let revision = s.layer_revision(&layer).unwrap();
    assert_eq!(feature.layer_revision, Some(revision));
    let b = p.area.bounds;
    assert!(
        (b.west + 110.80).abs() < 1e-9 && (b.north - 43.62).abs() < 1e-9,
        "{b:?}"
    );
    let km2 = p.area.footprint.as_ref().unwrap().area_km2;
    // 0.1° × 0.07° at 43.6° N: about 8.06 km × 7.78 km.
    assert!((km2 - 62.7).abs() < 1.0, "{km2}");
    assert!(p.area_outline.is_some());
    // Edit the layer: the binding to the old revision is stale.
    s.rename_layer(&layer, "Renamed").unwrap();
    assert_ne!(s.layer_revision(&layer).unwrap(), revision);
    let stale = AreaKind::SelectedPolygon {
        feature: feature.clone(),
    };
    assert_eq!(
        refused_at(plan(&s, stale)),
        (
            "/area/feature/layer_revision".to_string(),
            "stale".to_string()
        )
    );
    // Without a revision it is read again, at the new one.
    let fresh = plan(&s, AreaKind::SelectedPolygon { feature: binding }).unwrap();
    assert_ne!(fresh.plan_id, p.plan_id);
}

/// Typed bounds are frozen as given, read in the map CRS; across 180° they
/// block with the remedy, and beyond the projection they block too.
#[test]
fn typed_bounds_across_the_antimeridian_block_with_remedy() {
    let Some((s, _layer, _dir)) = session() else {
        return;
    };
    let jackson = GeographicBounds {
        west: -110.9,
        south: 43.4,
        east: -110.6,
        north: 43.6,
    };
    let p = plan(&s, AreaKind::TypedBounds { bounds: jackson }).unwrap();
    assert!(p.acquirable, "{:?}", p.blockers);
    assert_eq!(p.area.bounds, jackson);
    assert!(p.area.footprint.is_none() && p.area_outline.is_none());
    assert!(p.estimates.area_km2.as_ref().unwrap().value.unwrap() > 500.0);
    let fiji = GeographicBounds {
        west: 170.0,
        south: -20.0,
        east: -170.0,
        north: -10.0,
    };
    let p = plan(&s, AreaKind::TypedBounds { bounds: fiji }).unwrap();
    assert!(!p.acquirable);
    assert!(p.is_consistent());
    let reason = area_reason(&p);
    assert!(
        reason.contains("180°") && reason.contains("plan 170…180 and -180…-170 as two areas"),
        "{reason}"
    );
    assert!(p.estimates.area_km2.as_ref().unwrap().value.is_none());
    assert!(p.estimates.features.value.is_none());
    // The kind keeps what was typed.
    assert_eq!(p.area.kind, AreaKind::TypedBounds { bounds: fiji });
    // Web Mercator cannot show the pole.
    let polar = GeographicBounds {
        west: -10.0,
        south: 80.0,
        east: 10.0,
        north: 90.0,
    };
    let p = plan(&s, AreaKind::TypedBounds { bounds: polar }).unwrap();
    assert!(area_reason(&p).contains("edge of the map projection"));
    // A corridor whose line jumps across 180° is blocked the same way.
    let p = plan(
        &s,
        AreaKind::RouteCorridor {
            line: vec![[179.5, -17.0], [-179.5, -17.2]],
            distance_m: 500.0,
            feature: None,
        },
    )
    .unwrap();
    assert!(area_reason(&p).contains("antimeridian"));
    // Outside a bounded dataset's coverage: blocked with the remedy.
    let southern_ocean = GeographicBounds {
        west: 150.0,
        south: -60.0,
        east: 160.0,
        north: -55.0,
    };
    let mut lakes = request(AreaKind::TypedBounds {
        bounds: southern_ocean,
    });
    lakes.dataset_id = "natural-earth.ne_110m_lakes".into();
    let p = s.catalog_plan(lakes).unwrap();
    assert!(
        area_reason(&p).contains("choose an area inside it or another dataset"),
        "{:?}",
        p.blockers
    );
}

/// What cannot be an area is refused at its path.
#[test]
fn area_choices_refuse_invalid_input() {
    let Some((s, layer, _dir)) = session() else {
        return;
    };
    let at = |path: &str, code: &str| (path.to_string(), code.to_string());
    let bounds = |west, south, east, north| AreaKind::TypedBounds {
        bounds: GeographicBounds {
            west,
            south,
            east,
            north,
        },
    };
    for bad in [
        bounds(f64::NAN, 1.0, 2.0, 3.0),
        bounds(1.0, 3.0, 2.0, 1.0),
        bounds(1.0, -95.0, 2.0, 3.0),
        bounds(-200.0, 1.0, 2.0, 3.0),
        bounds(5.0, 1.0, 5.0, 3.0),
    ] {
        assert_eq!(refused_at(plan(&s, bad)), at("/area/bounds", "range"));
    }
    for distance in [0.0, 0.5, 100_001.0, f64::INFINITY] {
        assert_eq!(
            refused_at(plan(&s, corridor(&layer, 0, distance))),
            at("/area/distance_m", "range")
        );
    }
    let line = |line: Vec<[f64; 2]>| AreaKind::RouteCorridor {
        line,
        distance_m: 500.0,
        feature: None,
    };
    for bad in [
        vec![[1.0, 2.0]],
        vec![[1.0, 2.0], [181.0, 2.0]],
        vec![[1.0, 2.0], [1.0, f64::NAN]],
        Vec::new(),
    ] {
        assert_eq!(refused_at(plan(&s, line(bad))), at("/area/line", "range"));
    }
    let both = AreaKind::RouteCorridor {
        line: vec![[1.0, 2.0], [1.1, 2.1]],
        distance_m: 500.0,
        feature: Some(FeatureBinding {
            layer_id: layer.clone(),
            feature_id: 0,
            layer_revision: None,
        }),
    };
    assert_eq!(refused_at(plan(&s, both)), at("/area", "conflict"));
    // A missing layer or row; a polygon for a corridor, a point for either.
    assert_eq!(
        refused_at(plan(&s, corridor("not-a-layer", 0, 500.0))),
        at("/area/feature", "missing_target")
    );
    assert_eq!(
        refused_at(plan(&s, corridor(&layer, 99, 500.0))),
        at("/area/feature", "missing_target")
    );
    assert_eq!(
        refused_at(plan(&s, corridor(&layer, 1, 500.0))),
        at("/area/feature", "type")
    );
    let polygon = |id| AreaKind::SelectedPolygon {
        feature: FeatureBinding {
            layer_id: layer.clone(),
            feature_id: id,
            layer_revision: None,
        },
    };
    assert_eq!(
        refused_at(plan(&s, polygon(0))),
        at("/area/feature", "type")
    );
    assert_eq!(
        refused_at(plan(&s, polygon(2))),
        at("/area/feature", "type")
    );
    // Cutting a raster is refused by the catalog.
    let mut raster = request(AreaKind::TypedBounds {
        bounds: GeographicBounds {
            west: -110.9,
            south: 43.4,
            east: -110.8,
            north: 43.5,
        },
    });
    raster.dataset_id = "aws.terrain-tiles".into();
    raster.area_rule = AreaRule::Clip;
    assert!(matches!(
        s.catalog_plan(raster),
        Err(SessionError::Other(m)) if m.contains("cropped to the area's envelope")
    ));
    // A search with an area choice estimates for it, like a plan.
    let page = s
        .catalog_search(crate::CatalogSearchRequest {
            filters: Default::default(),
            cursor: None,
            text: "places".into(),
            area: Some(corridor(&layer, 0, 500.0)),
            limit: 5,
            offset: 0,
        })
        .unwrap();
    assert!(!page.hits.is_empty());
}

/// A plan's size stays bounded: a feature line over MAX_LINE_VERTICES is
/// blocked without carrying its vertices, and an outline is thinned to
/// about MAX_OUTLINE_POINTS.
#[test]
fn long_lines_keep_plans_bounded() {
    if carto_data::Database::open_in_memory().is_err() {
        eprintln!("skipped: spatial extension unavailable");
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let wiggle = |n: usize| -> Vec<[f64; 2]> {
        (0..n)
            .map(|i| {
                let x = -110.9 + 0.3 * i as f64 / n as f64;
                [x, 43.4 + if i % 2 == 0 { 0.0 } else { 0.001 }]
            })
            .collect()
    };
    let long = wiggle(MAX_LINE_VERTICES + 1);
    let geojson = serde_json::json!({"type":"FeatureCollection","features":[
        {"type":"Feature","properties":{},"geometry":{"type":"LineString","coordinates":long}}]});
    let path = dir.path().join("long.geojson");
    std::fs::write(&path, geojson.to_string()).unwrap();
    let mut s = Session::new("Long");
    s.set_crs("EPSG:3857").unwrap();
    let layer = s.import_vector(&path, None).unwrap().id.to_string();
    let p = plan(&s, corridor(&layer, 0, 500.0)).unwrap();
    assert!(!p.acquirable);
    assert!(
        area_reason(&p).contains("more than 10000"),
        "{}",
        area_reason(&p)
    );
    let AreaKind::RouteCorridor { line, feature, .. } = &p.area.kind else {
        panic!("{:?}", p.area.kind)
    };
    assert!(line.is_empty(), "a blocked plan does not carry the line");
    assert!(feature.is_some(), "the binding still names the feature");
    assert!(serde_json::to_string(&p).unwrap().len() < 16 * 1024);
    // A typed line within the limit: the outline is thinned for drawing.
    let p = plan(
        &s,
        AreaKind::RouteCorridor {
            line: wiggle(4_000),
            distance_m: 50.0,
            feature: None,
        },
    )
    .unwrap();
    assert!(p.acquirable, "{:?}", p.blockers);
    let outline = p.area_outline.as_ref().unwrap();
    let points: usize = outline.rings.iter().map(Vec::len).sum();
    assert!(
        points <= MAX_OUTLINE_POINTS + 4 * outline.rings.len(),
        "{points}"
    );
    for ring in &outline.rings {
        assert_eq!(ring.first(), ring.last(), "a thinned ring stays closed");
    }
}

#[test]
fn thin_rings_keeps_short_rings_and_closes_long_ones() {
    let square = vec![[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 0.0]];
    assert_eq!(thin_rings(vec![square.clone()], 10), vec![square.clone()]);
    let circle: Vec<[f64; 2]> = (0..=1000)
        .map(|i| {
            let t = std::f64::consts::TAU * f64::from(i) / 1000.0;
            [t.cos(), t.sin()]
        })
        .collect();
    let thinned = thin_rings(vec![circle.clone(), square.clone()], 100);
    assert!(thinned[0].len() <= 102, "{}", thinned[0].len());
    assert_eq!(thinned[0].first(), circle.first());
    assert_eq!(thinned[0].last(), circle.last());
    assert_eq!(thinned[1], square);
}
