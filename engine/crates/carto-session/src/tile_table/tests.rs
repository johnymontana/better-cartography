//! #273 on deterministic fixtures: a loopback FaultServer serving MVT
//! tiles with two source layers, cached through the cache's own fetch path
//! (`Database::fetch_tile_within`), and saved packages. No real provider.

use carto_data::tiles::{TileBudget, TileCoord, TileStored, XyzFetcher, test_tiles};
use carto_testkit::catalog::server::{Fault, FaultServer, Resource};
use serde_json::json;

use super::*;
use crate::{TileUrl, VectorTileSpec};

pub(super) fn coord(z: u8, x: u32, y: u32) -> TileCoord {
    TileCoord::new(z, x, y).unwrap()
}

/// Tile `c`'s MVT in `version`: two `water` features (one with an MVT id)
/// and one `roads` feature, each named after its tile and version.
pub(super) fn tile_bytes(c: TileCoord, version: &str) -> Vec<u8> {
    let tag = format!("{}/{}/{} {version}", c.z, c.x, c.y);
    let base = 100 * u64::from(c.z) + 10 * u64::from(c.x) + u64::from(c.y);
    test_tiles::mvt_with(&[
        (
            "water",
            &[
                (
                    Some(base),
                    "POLYGON ((0 0,4096 0,4096 4096,0 4096,0 0))",
                    json!({"name": format!("lake {tag}"), "class": "lake", "area": base}),
                ),
                (
                    None,
                    "POLYGON ((1024 1024,2048 1024,2048 2048,1024 2048,1024 1024))",
                    json!({"name": format!("pond {tag}"), "class": "pond"}),
                ),
            ],
        ),
        (
            "roads",
            &[(
                Some(9000 + base),
                "LINESTRING (0 2048,4096 2048)",
                json!({"name": format!("road {tag}"), "secret": "roads only"}),
            )],
        ),
    ])
}

pub(super) fn serve(server: &FaultServer, c: TileCoord, version: &str) {
    server.script(
        &format!("/{}/{}/{}.pbf", c.z, c.x, c.y),
        vec![Fault::Ok(Resource::new(
            tile_bytes(c, version),
            &format!("\"{version}\""),
            "application/x-protobuf",
        ))],
    );
}

pub(super) fn spec(template: &str, source_layer: &str) -> VectorTileSpec {
    VectorTileSpec {
        name: source_layer.into(),
        url: TileUrl::Xyz(template.into()),
        source_layer: source_layer.into(),
        min_zoom: 0,
        max_zoom: 14,
        attribution: None,
    }
}

/// A Web Mercator world map with a `water` and a `roads` layer of one tile
/// set: they share a cache table.
pub(super) struct Fixture {
    pub(super) server: FaultServer,
    pub(super) session: Session,
    pub(super) water: String,
    roads: String,
    pub(super) table: String,
    template: String,
}

impl Fixture {
    pub(super) fn new() -> Option<Fixture> {
        if carto_data::Database::open_in_memory().is_err() {
            eprintln!("skipped: spatial extension unavailable");
            return None;
        }
        let server = FaultServer::start();
        let template = server.url("/{z}/{x}/{y}.pbf");
        let mut session = Session::new("Tiles");
        session.set_crs("EPSG:3857").unwrap();
        session.set_view_extent(coord(0, 0, 0).bounds()).unwrap();
        let water = session
            .add_vector_tile_layer(spec(&template, "water"))
            .unwrap()
            .id;
        let roads = session
            .add_vector_tile_layer(spec(&template, "roads"))
            .unwrap()
            .id;
        let table = TileUrl::Xyz(template.clone()).table_name();
        Some(Fixture {
            server,
            session,
            water,
            roads,
            table,
            template,
        })
    }

    /// Cache tile `c` through the cache's fetch path within `max_rows`.
    pub(super) fn fetch(&self, c: TileCoord, max_rows: usize) -> TileStored {
        let keep = Vec::new;
        let fetcher = XyzFetcher::new(&self.template).unwrap();
        let stored = self
            .session
            .db
            .as_ref()
            .unwrap()
            .fetch_tile_within(
                &self.table,
                c,
                &fetcher,
                &TileBudget {
                    max_rows,
                    keep: &keep,
                },
            )
            .unwrap();
        // `fetched_at` has microsecond resolution: the next tile stored is
        // later than this one, which is what a refetch is told apart by.
        std::thread::sleep(std::time::Duration::from_millis(2));
        stored
    }

    pub(super) fn zoom(&self, layer: &str, zoom: u8) -> TileTableScope {
        self.session
            .tile_table_scope(layer, &TileScopeRequest::Zoom { zoom, bbox: None })
            .unwrap()
    }

    pub(super) fn page(&self, layer: &str, snapshot: &str) -> Result<TileTablePage, SessionError> {
        self.session.query_tile_table(layer, &query(snapshot))
    }
}

fn query(snapshot: &str) -> TileTableQuery {
    TileTableQuery {
        snapshot_id: snapshot.into(),
        offset: 0,
        limit: 1000,
        sort: None,
        filter: None,
    }
}

fn names(page: &TileTablePage) -> Vec<String> {
    page.rows
        .iter()
        .map(|r| r.properties["name"].as_str().unwrap().to_string())
        .collect()
}

pub(super) fn stale(result: Result<TileTablePage, SessionError>) -> String {
    match result {
        Err(SessionError::Validation(problems)) => {
            assert_eq!(problems.len(), 1);
            assert_eq!(problems[0].path, "/snapshot_id");
            assert_eq!(problems[0].code, "stale");
            problems[0].message.clone()
        }
        other => panic!("not stale: {other:?}"),
    }
}

pub(super) const BIG: usize = 1_000_000;

/// Two source layers and two zooms in one shared table: each snapshot reads
/// its own source layer, zoom and range only; another layer's snapshot is
/// stale with the reason; a fid of another source layer or zoom never
/// resolves current; a filter cannot read the cache table.
#[test]
fn shared_layers_and_zooms_never_reveal_other_rows() {
    let Some(f) = Fixture::new() else { return };
    let tiles = [coord(1, 0, 0), coord(1, 1, 0), coord(2, 0, 0)];
    for c in tiles {
        serve(&f.server, c, "t1");
        f.fetch(c, BIG);
    }
    // Two of zoom 1's four tiles and one 404 (genuinely empty).
    f.fetch(coord(1, 0, 1), BIG);
    let revision = f.session.revision();
    let water = f.zoom(&f.water, 1);
    assert_eq!(water.scope, "zoom");
    assert_eq!(water.source.source_layer, "water");
    assert_eq!(
        water.tiles,
        TileScopeCounts {
            in_scope: 4,
            cached: 3,
            empty: 1,
            pinned: 0,
            missing: 1
        }
    );
    assert_eq!(water.rows, 4);
    assert!(!water.complete);
    assert!(water.read_only && !water.materialize.available);
    assert_eq!(water.source_ids, "recorded");
    assert_eq!(water.distinct_source_ids, Some(2));
    assert!(
        water
            .coverage_note
            .starts_with("3 of 4 tiles of this range cached at zoom 1"),
        "{}",
        water.coverage_note
    );
    assert!(water.coverage_note.contains("not the whole source"));
    assert_eq!(
        water
            .columns
            .iter()
            .map(|c| c.key.as_str())
            .collect::<Vec<_>>(),
        ["area", "class", "name"],
        "no roads key leaks"
    );
    assert_eq!(
        water.available_zooms,
        [
            CachedZoom { zoom: 1, tiles: 3 },
            CachedZoom { zoom: 2, tiles: 1 }
        ]
    );
    let page = f.page(&f.water, &water.snapshot_id).unwrap();
    let mut shown = names(&page);
    shown.sort();
    assert_eq!(
        shown,
        [
            "lake 1/0/0 t1",
            "lake 1/1/0 t1",
            "pond 1/0/0 t1",
            "pond 1/1/0 t1"
        ]
    );
    let order: Vec<(u8, u32, u32, i64)> = page
        .rows
        .iter()
        .map(|r| (r.key.z, r.key.x, r.key.y, r.feature_id))
        .collect();
    let mut sorted = order.clone();
    sorted.sort();
    assert_eq!(order, sorted, "(z, x, y, fid) order");
    assert_eq!((page.total, page.scope_rows, page.newer_tiles), (4, 4, 0));
    let lake_fid = carto_data::tiles::feature_id(coord(1, 0, 0), "water", 0);
    let row = page.rows.iter().find(|r| r.feature_id == lake_fid).unwrap();
    assert_eq!(row.key.fid, lake_fid);
    assert_eq!(row.properties["name"], "lake 1/0/0 t1");
    assert_eq!((row.key.z, row.key.x, row.key.y), (1, 0, 0));
    assert_eq!(row.key.source_layer, "water");
    assert_eq!(row.source_id.as_deref(), Some("100"));
    let pond_fid = carto_data::tiles::feature_id(coord(1, 0, 0), "water", 1);
    let pond = page.rows.iter().find(|r| r.feature_id == pond_fid).unwrap();
    assert_eq!(pond.source_id, None, "no MVT id");

    // The roads layer: same table, its own rows.
    let roads = f.zoom(&f.roads, 1);
    let roads_page = f.page(&f.roads, &roads.snapshot_id).unwrap();
    assert_eq!(names(&roads_page), ["road 1/0/0 t1", "road 1/1/0 t1"]);
    // Zoom 2 of the water layer: its one tile.
    let z2 = f.zoom(&f.water, 2);
    let z2_page = f.page(&f.water, &z2.snapshot_id).unwrap();
    let mut deep_names = names(&z2_page);
    deep_names.sort();
    assert_eq!(deep_names, ["lake 2/0/0 t1", "pond 2/0/0 t1"]);

    // The roads snapshot on the water layer: stale, naming the other layer.
    let reason = stale(f.page(&f.water, &roads.snapshot_id));
    assert!(
        reason.contains("“roads”") && reason.contains("not of “water”"),
        "{reason}"
    );
    // A filter reading the cache table (the roads rows) is refused.
    let oracle = format!(
        "(SELECT count(*) FROM \"{}\" WHERE source_layer = 'roads') > 0",
        f.table
    );
    let objection = f
        .session
        .check_tile_table_filter(&f.water, &water.snapshot_id, &oracle)
        .unwrap()
        .unwrap();
    assert!(
        objection.contains("only read the layer's own tables"),
        "{objection}"
    );
    assert!(
        f.session
            .query_tile_table(
                &f.water,
                &TileTableQuery {
                    filter: Some(oracle),
                    ..query(&water.snapshot_id)
                }
            )
            .is_err()
    );
    let filtered = f
        .session
        .query_tile_table(
            &f.water,
            &TileTableQuery {
                filter: Some("properties->>'class' = 'lake'".into()),
                sort: Some(SortSpec {
                    column: "area".into(),
                    descending: true,
                }),
                ..query(&water.snapshot_id)
            },
        )
        .unwrap();
    assert_eq!(names(&filtered), ["lake 1/1/0 t1", "lake 1/0/0 t1"]);
    assert_eq!((filtered.total, filtered.scope_rows), (2, 4));

    // Selections: a road's fid and a zoom 2 fid never resolve current on
    // the water snapshot; a water fid does, with its key.
    let road = roads_page.rows[0].feature_id;
    let deep = z2_page.rows[0].feature_id;
    let lake = lake_fid;
    let r = f
        .session
        .resolve_tile_features(&f.water, &water.snapshot_id, &[lake, road, deep, lake])
        .unwrap();
    assert_eq!(r.current, [lake]);
    assert_eq!(r.stale, [road, deep]);
    assert!(r.features[1].key.is_none());
    assert!(
        r.features[1]
            .reason
            .as_deref()
            .unwrap()
            .contains("source layer “water”"),
        "{:?}",
        r.features[1]
    );
    let outside = r.features[2].reason.as_deref().unwrap();
    assert!(outside.contains("outside this snapshot"), "{outside}");
    assert!(
        r.action
            .as_deref()
            .unwrap()
            .starts_with("2 of 3 selected features")
    );
    let extent = r.extent.unwrap();
    let tile = coord(1, 0, 0).bounds();
    assert!((extent.min_x - tile.min_x).abs() < 1.0 && (extent.max_y - tile.max_y).abs() < 1.0);
    // Inspection changes nothing.
    assert_eq!(f.session.revision(), revision);
}

/// An eviction after the snapshot makes it stale (never another page), and
/// the evicted tile's fids stale with the reason; the other tile's fids
/// stay current.
#[test]
fn eviction_makes_the_snapshot_stale() {
    let Some(f) = Fixture::new() else { return };
    for c in [coord(1, 0, 0), coord(1, 1, 0), coord(1, 0, 1)] {
        serve(&f.server, c, "t1");
    }
    f.fetch(coord(1, 0, 0), BIG);
    f.fetch(coord(1, 1, 0), BIG);
    let before = f.zoom(&f.water, 1);
    let page = f.page(&f.water, &before.snapshot_id).unwrap();
    let (gone, kept) = (page.rows[0].feature_id, page.rows[2].feature_id);
    // Six rows of budget: storing a third tile evicts the oldest (1/0/0).
    let stored = f.fetch(coord(1, 0, 1), 6);
    assert_eq!(stored.evicted, [coord(1, 0, 0)]);
    let reason = stale(f.page(&f.water, &before.snapshot_id));
    assert!(reason.contains("evicted"), "{reason}");
    let r = f
        .session
        .resolve_tile_features(&f.water, &before.snapshot_id, &[gone, kept])
        .unwrap();
    assert_eq!(
        (r.current.as_slice(), r.stale.as_slice()),
        (&[kept][..], &[gone][..])
    );
    assert!(
        r.features[0]
            .reason
            .as_deref()
            .unwrap()
            .contains("not in the cache any more"),
        "{:?}",
        r.features[0]
    );
    // Refresh: the cache as it is now.
    let after = f.zoom(&f.water, 1);
    assert_ne!(after.snapshot_id, before.snapshot_id);
    assert_eq!(after.tiles.cached, 2);
    assert!(f.page(&f.water, &after.snapshot_id).is_ok());
}

/// A tile evicted and fetched again with new content (ETag t2) keeps its
/// fids but makes them stale for the old snapshot, whose pages are refused;
/// the old snapshot's other features stay current.
#[test]
fn refetched_content_makes_its_fids_stale() {
    let Some(f) = Fixture::new() else { return };
    for c in [coord(1, 0, 0), coord(1, 1, 0), coord(1, 0, 1)] {
        serve(&f.server, c, "t1");
    }
    f.fetch(coord(1, 0, 0), BIG);
    f.fetch(coord(1, 1, 0), BIG);
    let old = f.zoom(&f.water, 1);
    let page = f.page(&f.water, &old.snapshot_id).unwrap();
    let (changed, kept) = (page.rows[0].feature_id, page.rows[2].feature_id);
    assert_eq!(f.fetch(coord(1, 0, 1), 6).evicted, [coord(1, 0, 0)]);
    serve(&f.server, coord(1, 0, 0), "t2");
    assert_eq!(f.fetch(coord(1, 0, 0), 6).evicted, [coord(1, 1, 0)]);
    // Now 1/0/0 (t2) and 1/0/1 are cached; 1/1/0 went.
    let reason = stale(f.page(&f.water, &old.snapshot_id));
    assert!(reason.contains("fetched again"), "{reason}");
    let r = f
        .session
        .resolve_tile_features(&f.water, &old.snapshot_id, &[changed, kept])
        .unwrap();
    assert_eq!(r.stale, [changed, kept]);
    let refetched = r.features[0].reason.as_deref().unwrap();
    assert!(refetched.contains("1/0/0 was fetched again"), "{refetched}");
    assert_eq!(
        r.features[0].key.as_ref().map(|k| (k.z, k.x, k.y)),
        Some((1, 0, 0)),
        "the fid is the same, its tile is newer"
    );
    let new = f.zoom(&f.water, 1);
    let page = f.page(&f.water, &new.snapshot_id).unwrap();
    assert!(names(&page).contains(&"lake 1/0/0 t2".to_string()));
    assert!(
        !names(&page)
            .iter()
            .any(|n| n.ends_with("t1") && n.contains("1/0/0"))
    );
    let r = f
        .session
        .resolve_tile_features(&f.water, &new.snapshot_id, &[changed])
        .unwrap();
    assert_eq!(r.current, [changed], "current again for the new snapshot");
}

/// A tile that arrives after the snapshot changes no page: the rows are the
/// snapshot's, and `newer_tiles` says one is waiting. A style or name edit
/// leaves the snapshot valid.
#[test]
fn new_tiles_and_style_edits_leave_the_page_alone() {
    let Some(mut f) = Fixture::new() else { return };
    for c in [coord(1, 0, 0), coord(1, 1, 0)] {
        serve(&f.server, c, "t1");
    }
    f.fetch(coord(1, 0, 0), BIG);
    let snapshot = f.zoom(&f.water, 1);
    let before = f.page(&f.water, &snapshot.snapshot_id).unwrap();
    f.fetch(coord(1, 1, 0), BIG);
    let after = f.page(&f.water, &snapshot.snapshot_id).unwrap();
    assert_eq!(after.rows, before.rows);
    assert_eq!((after.total, after.newer_tiles), (2, 1));
    // The page counts the snapshot's own tiles, not the newer one.
    assert_eq!((after.zoom, after.snapshot_tiles), (1, 1));
    assert_eq!(
        after.columns, snapshot.columns,
        "the columns are the snapshot's"
    );
    assert_eq!(after.scope_rows, snapshot.rows);
    let style = carto_core::VectorStyle::from_json(
        r##"{"rules":[{"name":"all","symbol":{"layers":[{"type":"fill","color":"#cfe3f3"}]}}]}"##,
    )
    .unwrap();
    assert!(f.session.set_style(&f.water, style).unwrap());
    assert!(f.session.rename_layer(&f.water, "Lakes").unwrap());
    let edited = f.page(&f.water, &snapshot.snapshot_id).unwrap();
    assert_eq!(edited.rows, before.rows);
}

/// The view scope is the newest canvas frame's tiles (here all cached, so
/// nothing is fetched); before a frame it is refused with the remedy.
/// Zoom to selection is one Undo step; with only stale features it leaves
/// the view and the history alone.
#[test]
fn view_scope_and_zoom_to_selection() {
    let Some(mut f) = Fixture::new() else { return };
    let error = f
        .session
        .tile_table_scope(&f.water, &TileScopeRequest::View)
        .unwrap_err()
        .to_string();
    assert!(
        error.contains(NO_CANVAS_VIEW) && error.contains("pass scope zoom"),
        "{error}"
    );
    for (x, y) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
        serve(&f.server, coord(1, x, y), "t1");
        f.fetch(coord(1, x, y), BIG);
    }
    let requests = f.server.requests().len();
    let view = carto_render::Viewport::fit(coord(0, 0, 0).bounds(), 1024, 1024);
    f.session
        .scene
        .frame_with_optional_database(
            f.session.db.as_ref(),
            &f.session.project,
            view,
            carto_render::FrameKind::Settled,
        )
        .unwrap();
    f.session.wait_for_scene();
    let scope = f
        .session
        .tile_table_scope(&f.water, &TileScopeRequest::View)
        .unwrap();
    assert_eq!(scope.scope, "view");
    assert_eq!(
        (scope.zoom, scope.tiles.in_scope, scope.tiles.cached),
        (1, 4, 4)
    );
    assert!(scope.complete, "{scope:?}");
    assert!(scope.view.as_ref().unwrap().complete());
    assert!(
        scope
            .coverage_note
            .starts_with("4 of 4 tiles of the view cached at zoom 1"),
        "{}",
        scope.coverage_note
    );
    assert_eq!(f.server.requests().len(), requests, "nothing fetched");
    let page = f.page(&f.water, &scope.snapshot_id).unwrap();
    let pond = page
        .rows
        .iter()
        .find(|r| r.properties["name"] == "pond 1/1/1 t1")
        .unwrap()
        .feature_id;
    let initial = f.session.project.view.extent;
    let revision = f.session.revision();
    let zoomed = f
        .session
        .zoom_to_tile_features(&f.water, &scope.snapshot_id, &[pond])
        .unwrap();
    assert!(zoomed.zoomed);
    assert_eq!(f.session.revision(), revision + 1, "one step");
    assert_eq!(
        f.session.undo_label(),
        Some("Change view"),
        "the view's own Undo step"
    );
    let framed = f.session.project.view.extent;
    let tile = coord(1, 1, 1).bounds();
    assert!(
        framed.min_x > tile.min_x && framed.max_x < tile.max_x,
        "{framed:?}"
    );
    f.session.undo().unwrap();
    assert_eq!(f.session.project.view.extent, initial);
    let none = f
        .session
        .zoom_to_tile_features(&f.water, &scope.snapshot_id, &[42])
        .unwrap();
    assert!(!none.zoomed);
    assert_eq!(none.stale, [42]);
    assert_eq!(f.session.project.view.extent, initial);
    assert_eq!(f.session.revision(), revision + 2, "the undo only");
}

/// The columns of `table` as `pragma_table_info` lists them.
fn schema(db: &carto_data::Database, table: &str) -> Vec<(String, String)> {
    let mut statement = db
        .conn()
        .prepare("SELECT name, type FROM pragma_table_info(?)")
        .unwrap();
    statement
        .query_map([table], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

/// Save, drop the server, reopen: the same snapshot browses the same page,
/// nothing is requested, and no schema changes.
#[test]
fn reopened_packages_browse_offline_without_ddl() {
    let Some(f) = Fixture::new() else { return };
    for c in [coord(1, 0, 0), coord(1, 1, 1)] {
        serve(&f.server, c, "t1");
        f.fetch(c, BIG);
    }
    let scope = f.zoom(&f.water, 1);
    let page = f.page(&f.water, &scope.snapshot_id).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let package = dir.path().join("tiles.bcarto");
    let mut session = f.session;
    session.save_package(&package).unwrap();
    let requests = f.server.requests().len();
    drop(f.server);
    let reopened = Session::open_package(&package).unwrap();
    let db = reopened.db.as_ref().unwrap();
    let fetched = format!("{}_fetched", f.table);
    let before = (schema(db, &f.table), schema(db, &fetched));
    let again = reopened
        .tile_table_scope(
            &f.water,
            &TileScopeRequest::Zoom {
                zoom: 1,
                bbox: None,
            },
        )
        .unwrap();
    assert_eq!(again.snapshot_id, scope.snapshot_id, "the same snapshot");
    assert_eq!(again.as_of, scope.as_of);
    let reread = reopened
        .query_tile_table(&f.water, &query(&scope.snapshot_id))
        .unwrap();
    assert_eq!(reread, page);
    let r = reopened
        .resolve_tile_features(&f.water, &scope.snapshot_id, &[page.rows[0].feature_id])
        .unwrap();
    assert_eq!(r.current.len(), 1);
    assert_eq!((schema(db, &f.table), schema(db, &fetched)), before);
    assert_eq!(requests, 2, "only the two fetches");
}

/// A package cached before #273 (no `source_id`, `source_ids` or `pinned`
/// column) browses as it is: source ids are not recorded, and nothing
/// migrates its schema.
#[test]
fn pre_273_caches_browse_without_migrating() {
    let Some(f) = Fixture::new() else { return };
    let db = f.session.db.as_ref().unwrap();
    let t = format!("\"{}\"", f.table);
    let fetched = format!("\"{}_fetched\"", f.table);
    let index = format!("\"{}_geom_idx\"", f.table);
    db.conn()
        .execute_batch(&format!(
            "DROP TABLE {fetched}; DROP INDEX {index}; DROP TABLE {t};
             CREATE TABLE {t} (z INTEGER, x INTEGER, y INTEGER, source_layer VARCHAR, fid BIGINT, geom GEOMETRY('EPSG:3857'), properties JSON);
             CREATE INDEX {index} ON {t} USING RTREE (geom);
             CREATE TABLE {fetched} (z INTEGER, x INTEGER, y INTEGER, fetched_at TIMESTAMP, status SMALLINT, PRIMARY KEY (z, x, y));
             ALTER TABLE {fetched} ADD COLUMN geometry_version UTINYINT DEFAULT 0;
             INSERT INTO {t} VALUES (0, 0, 0, 'water', 11, ST_Point(0, 0)::GEOMETRY('EPSG:3857'), '{{\"class\":\"ocean\"}}'),
                                    (0, 0, 0, 'roads', 12, ST_Point(1, 1)::GEOMETRY('EPSG:3857'), '{{\"class\":\"primary\"}}');
             INSERT INTO {fetched} VALUES (0, 0, 0, current_timestamp, 200, 1);"
        ))
        .unwrap();
    let before = (
        schema(db, &f.table),
        schema(db, &format!("{}_fetched", f.table)),
    );
    let scope = f.zoom(&f.water, 0);
    assert_eq!(scope.source_ids, "not_recorded");
    assert_eq!(scope.distinct_source_ids, None);
    assert_eq!((scope.rows, scope.tiles.pinned), (1, 0));
    let page = f.page(&f.water, &scope.snapshot_id).unwrap();
    assert_eq!(page.rows.len(), 1);
    assert_eq!(
        (page.rows[0].feature_id, page.rows[0].source_id.as_deref()),
        (11, None)
    );
    assert_eq!(page.rows[0].properties, json!({"class": "ocean"}));
    let r = f
        .session
        .resolve_tile_features(&f.water, &scope.snapshot_id, &[11, 12])
        .unwrap();
    assert_eq!(
        (r.current.as_slice(), r.stale.as_slice()),
        (&[11][..], &[12][..])
    );
    assert_eq!(
        (
            schema(db, &f.table),
            schema(db, &format!("{}_fetched", f.table))
        ),
        before,
        "no DDL"
    );
}

/// The imported-table operations keep refusing tile layers (their feature
/// ids are rowids, a tile page's are fids), with the message the joins test
/// pins; a malformed snapshot id is `format`, a non-tile layer the
/// session's message, and a scope over the tile budget names the count.
#[test]
fn imported_table_paths_still_refuse_tile_layers() {
    let Some(mut f) = Fixture::new() else { return };
    let refused = f
        .session
        .query_table(&f.water, &crate::TableQuery::default())
        .unwrap_err()
        .to_string();
    assert!(
        refused.contains("require imported vector data"),
        "{refused}"
    );
    assert!(refused.contains("tile.table.query"), "{refused}");
    assert!(f.session.features_extent(&f.water, &[0]).is_err());
    assert!(f.session.zoom_to_features(&f.water, &[0]).is_err());
    assert!(f.session.check_table_filter(&f.water, "true").is_err());
    // Label overrides of a tile layer were keyed by the drawn `fid` before
    // #273 (the scene's `feature_id_column`), the same id a tile page has:
    // unchanged, and not loosened here.
    assert!(f.session.label_overrides(&f.water).unwrap().is_empty());
    let plan = f.session.catalog_plan(crate::PlanRequest {
        dataset_id: "overture.places".into(),
        area: carto_catalog::AreaKind::SelectedPolygon {
            feature: carto_catalog::FeatureBinding {
                layer_id: f.water.clone(),
                feature_id: 0,
                layer_revision: None,
            },
        },
        clip: true,
        area_rule: carto_catalog::AreaRule::Intersect,
        layer_name: None,
        credential: Default::default(),
        zoom: None,
        service_options: None,
        ogc_imagery: None,
    });
    match plan {
        Err(SessionError::Validation(p)) => {
            assert_eq!(
                (p[0].path.as_str(), p[0].code.as_str()),
                ("/area/feature", "type")
            );
        }
        other => panic!("a tile feature bound an area: {other:?}"),
    }
    match f.page(&f.water, "tts1:nope") {
        Err(SessionError::Validation(p)) => assert_eq!(p[0].code, "format"),
        other => panic!("{other:?}"),
    }
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("p.geojson");
    std::fs::write(
        &path,
        r#"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{},"geometry":{"type":"Point","coordinates":[0,0]}}]}"#,
    )
    .unwrap();
    let point = f.session.import_vector(&path, None).unwrap().id;
    let error = f
        .session
        .tile_table_scope(
            &point,
            &TileScopeRequest::Zoom {
                zoom: 0,
                bbox: None,
            },
        )
        .unwrap_err()
        .to_string();
    assert!(error.ends_with("is not a vector tile layer"), "{error}");
    // 257 cached (empty) tiles at zoom 5 are over the budget; a bbox narrows it.
    let db = f.session.db.as_ref().unwrap();
    db.conn()
        .execute_batch(&format!(
            "INSERT INTO \"{}_fetched\" (z, x, y, fetched_at, status) \
             SELECT 5, i % 32, i // 32, current_timestamp, 404 FROM range(257) t(i)",
            f.table
        ))
        .unwrap();
    match f.session.tile_table_scope(
        &f.water,
        &TileScopeRequest::Zoom {
            zoom: 5,
            bbox: None,
        },
    ) {
        Err(SessionError::Validation(p)) => {
            assert!(
                p[0].message.contains("257 cached tiles") && p[0].message.contains("pass a bbox")
            )
        }
        other => panic!("{other:?}"),
    }
    let corner = coord(5, 0, 0).bounds();
    let narrowed = f
        .session
        .tile_table_scope(
            &f.water,
            &TileScopeRequest::Zoom {
                zoom: 5,
                bbox: Some(corner.padded(-0.1)),
            },
        )
        .unwrap();
    assert_eq!((narrowed.tiles.in_scope, narrowed.tiles.cached), (1, 1));
}
