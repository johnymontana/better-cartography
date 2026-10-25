//! Tile basemaps, vector tiles and PMTiles: #505.

use super::prelude::*;

pub(super) const ROWS: &[Capability] = &[
    Capability {
        id: "tile.xyz.add",
        version: 1,
        domain: Domain::Tile,
        kind: Kind::Action,
        summary: "Add an XYZ/TMS raster basemap at the bottom; its tiles are fetched for the view drawn (File > Add Tile Layer…).",
        arguments: &[
            arg(
                "url",
                ValueType::Url,
                Unit::None,
                "Template with {z}/{x}/{y} (and {s}).",
            ),
            opt("name", ValueType::String, Unit::None, "Layer name."),
            opt(
                "min_zoom",
                ValueType::Integer,
                Unit::ZoomLevel,
                "Lowest zoom the source has.",
            ),
            opt(
                "max_zoom",
                ValueType::Integer,
                Unit::ZoomLevel,
                "Highest zoom the source has.",
            ),
            opt(
                "tile_size",
                ValueType::Integer,
                Unit::Pixels,
                "Tile size; 256 by default.",
            ),
            opt(
                "subdomains",
                ValueType::Array {
                    of: &ValueType::String,
                },
                Unit::None,
                "Values of {s}.",
            ),
            opt(
                "attribution",
                ValueType::String,
                Unit::None,
                "Attribution text.",
            ),
        ],
        result: OBJECT_SUMMARY,
        availability: Availability::Implemented,
        effect: Effect::Download,
        prerequisites: &[Prerequisite::OpenDocument, Prerequisite::Network],
        cancellable: false,
        undoable: true,
        owner: "#505",
        tests: &[
            "tile_source_records_forward_validation_attribution_and_undo",
            "basemap_inserts_below_data_undoes_and_reopens_without_changing_extent",
            "tile_xyz_add_matches_session_without_fetching",
        ],
        bindings: Bindings {
            session: &["Session.add_tile_layer", "Session.add_tile_layer_job"],
            ffi: &["Engine.add_tile_layer"],
            cli: &["add"],
            native: &["MapDocument.addTileLayer", "TileLayerSheet"],
        },
    },
    Capability {
        id: "tile.mvt.add",
        version: 1,
        domain: Domain::Tile,
        kind: Kind::Action,
        summary: "Add one named source layer of an MVT vector tile template above raster basemaps.",
        arguments: &[
            arg(
                "url",
                ValueType::Url,
                Unit::None,
                "MVT template with {z}/{x}/{y}.",
            ),
            arg(
                "source_layer",
                ValueType::String,
                Unit::None,
                "The MVT layer to draw.",
            ),
            opt("name", ValueType::String, Unit::None, "Layer name."),
            opt(
                "min_zoom",
                ValueType::Integer,
                Unit::ZoomLevel,
                "Lowest zoom the source has.",
            ),
            opt(
                "max_zoom",
                ValueType::Integer,
                Unit::ZoomLevel,
                "Highest zoom the source has.",
            ),
            opt(
                "attribution",
                ValueType::String,
                Unit::None,
                "Attribution text.",
            ),
        ],
        result: OBJECT_SUMMARY,
        availability: Availability::Implemented,
        effect: Effect::Download,
        prerequisites: &[Prerequisite::OpenDocument, Prerequisite::Network],
        cancellable: false,
        undoable: true,
        owner: "#505",
        tests: &[
            "vector_tiles_add_render_cache_describe_undo_and_reopen",
            "tile_mvt_add_matches_session_without_fetching",
        ],
        bindings: Bindings {
            session: &[
                "Session.add_vector_tile_layer",
                "Session.add_vector_tile_layer_job",
            ],
            ffi: &["Engine.add_vector_tile_layer"],
            cli: &["add"],
            native: &["TileLayerSheet"],
        },
    },
    Capability {
        id: "tile.pmtiles.import",
        version: 1,
        domain: Domain::Tile,
        kind: Kind::Action,
        summary: "Add a local or remote PMTiles v3 archive: one source layer, all of them as a group, or a raster archive.",
        arguments: &[
            arg(
                "path_or_url",
                ValueType::String,
                Unit::None,
                "A local path or an http(s):// URL.",
            ),
            opt(
                "source_layer",
                ValueType::String,
                Unit::None,
                "One vector source layer.",
            ),
            opt(
                "all_layers",
                ValueType::Boolean,
                Unit::None,
                "Add every vector source layer as one group.",
            ),
            opt("name", ValueType::String, Unit::None, "Layer name."),
            opt(
                "min_zoom",
                ValueType::Integer,
                Unit::ZoomLevel,
                "Lowest zoom the source has.",
            ),
            opt(
                "max_zoom",
                ValueType::Integer,
                Unit::ZoomLevel,
                "Highest zoom the source has.",
            ),
            opt(
                "attribution",
                ValueType::String,
                Unit::None,
                "Attribution text.",
            ),
        ],
        result: OBJECT_SUMMARY,
        availability: Availability::Implemented,
        effect: Effect::Download,
        prerequisites: &[Prerequisite::OpenDocument],
        cancellable: false,
        undoable: true,
        owner: "#505",
        tests: &[
            "pmtiles_raster_dispatch_and_vector_order_preserve_the_view",
            "pmtiles_metadata_validation_group_undo_render_and_offline_reopen",
            "tile_pmtiles_import_matches_session_and_retries_by_key",
            "tile_pmtiles_import_retry_reads_nothing_again",
        ],
        bindings: Bindings {
            session: &[
                "Session.add_pmtiles",
                "prepare_pmtiles",
                "Session.add_prepared_pmtiles",
                "Session.add_prepared_pmtiles_job",
            ],
            ffi: &[
                "Engine.add_pmtiles",
                "Engine.prepare_pmtiles_import",
                "Engine.add_prepared_pmtiles",
            ],
            cli: &["add"],
            native: &["TileLayerSheet"],
        },
    },
    Capability {
        id: "tile.pmtiles.describe",
        version: 1,
        domain: Domain::Tile,
        kind: Kind::Inspect,
        summary: "A PMTiles archive's header and declared vector layers, without changing a document.",
        arguments: &[arg(
            "path_or_url",
            ValueType::String,
            Unit::None,
            "A local path; a remote archive is read by tile.pmtiles.import, which asks first.",
        )],
        result: ValueType::Object {
            doc: "PmtilesInfo: tile type, zooms, bounds, vector layers.",
        },
        availability: Availability::Implemented,
        effect: Effect::Inspect,
        prerequisites: &[],
        cancellable: false,
        undoable: false,
        owner: "#505",
        tests: &[
            "tile_pmtiles_describe_matches_tiles_info",
            "tile_pmtiles_describe_refuses_remote_archives_without_fetching",
        ],
        bindings: Bindings {
            session: &["tiles_info"],
            ffi: &["Engine.tiles_info"],
            cli: &["tiles info"],
            native: &["TileLayerSheet"],
        },
    },
    Capability {
        id: "tile.pmtiles_url.describe",
        version: 1,
        domain: Domain::Tile,
        kind: Kind::Inspect,
        summary: "Inspect a remote PMTiles v3 archive (http(s) URL): header and declared vector layers, without changing a document; contacts the network, so it asks first (policy.download). Runs inline without a job.",
        arguments: &[arg(
            "url",
            ValueType::Url,
            Unit::None,
            "An http(s):// URL of a PMTiles v3 archive.",
        )],
        result: ValueType::Object {
            doc: "PmtilesInfo: tile type, zooms, bounds, vector layers.",
        },
        availability: Availability::Implemented,
        effect: Effect::Inspect,
        prerequisites: &[Prerequisite::Network],
        cancellable: false,
        undoable: false,
        owner: "#616",
        tests: &[
            "tile_pmtiles_url_describe_matches_tiles_info_after_approval",
            "tile_pmtiles_url_describe_unapproved_calls_make_no_request",
        ],
        bindings: Bindings {
            session: &["tiles_info"],
            ffi: &["Engine.tiles_info"],
            cli: &["tiles info"],
            native: &["TileLayerSheet"],
        },
    },
    Capability {
        id: "tile.status.describe",
        version: 1,
        domain: Domain::Tile,
        kind: Kind::Inspect,
        summary: "A vector tile layer's completeness (#272): of the tiles the last canvas frame asked for, how many are cached, genuinely empty, pending and failed (with reasons and retry time), and the cache table's totals. Reads only; contacts no server.",
        arguments: &[LAYER],
        result: ValueType::Object {
            doc: "TileLayerStatus: layer_id, layer_name, source {kind (xyz|pmtiles), location (no user information, query or fragment), source_layer, table, geometry_version}, view ({zoom, requested, cached, empty, pending, failed[] {z, x, y, reason, retry_after_ms}} or null), view_reason (why view is null), cache {tiles, empty_tiles, rows, pinned_tiles}.",
        },
        availability: Availability::Implemented,
        effect: Effect::Inspect,
        prerequisites: &[Prerequisite::OpenDocument, Prerequisite::VectorLayer],
        cancellable: false,
        undoable: false,
        owner: "#272",
        tests: &[
            "tile_status_describe_matches_session",
            "tile_status_reports_cached_pending_and_failed",
            "tile_status_ffi_round_trips_engine_json",
            "tiles_status_cli_prints_counts",
        ],
        bindings: Bindings {
            session: &["Session.tile_layer_status"],
            ffi: &["Engine.tile_layer_status"],
            cli: &["tiles status"],
            native: &[],
        },
    },
    Capability {
        id: "tile.table.describe",
        version: 1,
        domain: Domain::Tile,
        kind: Kind::Inspect,
        summary: "Snapshot a vector tile layer's cached attributes (#273): its source layer's rows in the tiles of the last canvas view (scope view) or of one zoom, optionally inside a bbox (scope zoom), as cached now. Reports the snapshot id, coverage (tiles in scope, cached, empty, pinned, missing), rows in those cached tiles only (never a whole-source count), property columns with their JSON types, whether source ids were recorded, and that cache rows are read-only with no materialize action. Reads only; contacts no server.",
        arguments: &[
            LAYER,
            opt(
                "scope",
                ValueType::Enum {
                    values: &["view", "zoom"],
                },
                Unit::None,
                "view (the last canvas frame's tiles; the default) or zoom.",
            ),
            opt(
                "zoom",
                ValueType::Integer,
                Unit::ZoomLevel,
                "The fetched zoom to browse; required for scope zoom.",
            ),
            opt(
                "bbox",
                ValueType::Json {
                    schema: "project.schema.json#/$defs/Bbox",
                },
                Unit::MapUnits,
                "Scope zoom only: the tiles at that zoom inside this rectangle of the map.",
            ),
        ],
        result: ValueType::Object {
            doc: "TileTableScope: snapshot_id (opaque), layer_id, layer_name, source {kind, location, source_layer, table, geometry_version}, scope (view|zoom), zoom, tile_range {x0, x1, y0, y1}, as_of (RFC 3339 or null), tiles {in_scope, cached, empty, pinned, missing}, rows, source_ids (recorded|partial|not_recorded), distinct_source_ids, view (tile.status.describe's) or null, view_reason, complete, coverage_note, lifetime_note, columns [{key, types, present}], columns_truncated, read_only (true), read_only_reason, materialize {available: false, reason}, available_zooms [{zoom, tiles}].",
        },
        availability: Availability::Implemented,
        effect: Effect::Inspect,
        prerequisites: &[Prerequisite::OpenDocument, Prerequisite::VectorLayer],
        cancellable: false,
        undoable: false,
        owner: "#273",
        tests: &[
            "tile_table_rows_match_session_and_refuse_stale_snapshots",
            "shared_layers_and_zooms_never_reveal_other_rows",
            "pre_273_caches_browse_without_migrating",
            "tile_table_ffi_round_trips_engine_json",
            "tiles_table_cli_prints_scope_rows_and_footer",
        ],
        bindings: Bindings {
            session: &["Session.tile_table_scope"],
            ffi: &["Engine.tile_table_scope"],
            cli: &["tiles table"],
            native: &["AttributeTableModel", "TileTableBanner"],
        },
    },
    Capability {
        id: "tile.table.query",
        version: 1,
        domain: Domain::Tile,
        kind: Kind::Inspect,
        summary: "One page of a tile table snapshot (#273): fids (feature_id), tile keys, source ids and original JSON properties of the snapshot's rows, sorted by a property key and filtered with SQL on fid, z, x, y, source_id and properties. Tiles cached after the snapshot never change a page; a tile evicted or fetched again makes it stale (validation_error at /snapshot_id, code stale), never other rows. Reads only.",
        arguments: &[
            LAYER,
            arg(
                "snapshot_id",
                ValueType::String,
                Unit::None,
                "As tile.table.describe returns it.",
            ),
            opt(
                "limit",
                ValueType::Integer,
                Unit::None,
                "Rows, 1 to 1000; 20 by default.",
            ),
            opt("offset", ValueType::Integer, Unit::None, "Rows to skip."),
            opt(
                "sort",
                ValueType::String,
                Unit::None,
                "A property key (numbers, then strings, then booleans, missing last); KEY:desc sorts descending.",
            ),
            opt(
                "filter",
                ValueType::Sql,
                Unit::None,
                "A condition on the snapshot's rows, written as style SQL (properties->>'class' = 'ocean').",
            ),
        ],
        result: ValueType::Object {
            doc: "TileTablePage: snapshot_id, columns [{key, types, present}], rows [{feature_id (the cache fid), key {z, x, y, source_layer, fid}, source_id (decimal string or null), properties}], total (matching the filter), scope_rows, zoom and snapshot_tiles (the snapshot's own zoom and cached tiles, which scope_rows are rows of), newer_tiles (cached after the snapshot).",
        },
        availability: Availability::Implemented,
        effect: Effect::Inspect,
        prerequisites: &[Prerequisite::OpenDocument, Prerequisite::VectorLayer],
        cancellable: false,
        undoable: false,
        owner: "#273",
        tests: &[
            "tile_table_rows_match_session_and_refuse_stale_snapshots",
            "eviction_makes_the_snapshot_stale",
            "new_tiles_and_style_edits_leave_the_page_alone",
            "reopened_packages_browse_offline_without_ddl",
            "filters_cannot_read_outside_the_scope",
            "mixed_and_sparse_sorts_page_without_overlap",
            "tile_table_ffi_round_trips_engine_json",
            "tiles_table_cli_prints_scope_rows_and_footer",
        ],
        bindings: Bindings {
            session: &["Session.query_tile_table"],
            ffi: &["Engine.query_tile_table"],
            cli: &["tiles table"],
            native: &["AttributeTableModel"],
        },
    },
    Capability {
        id: "tile.filter.check",
        version: 1,
        domain: Domain::Tile,
        kind: Kind::Inspect,
        summary: "Check a tile table filter without running it (#273): null when DuckDB accepts it on the snapshot's rows, else its objection (a filter reading the cache table or anything but the snapshot's rows included).",
        arguments: &[
            LAYER,
            arg(
                "snapshot_id",
                ValueType::String,
                Unit::None,
                "As tile.table.describe returns it.",
            ),
            arg("filter", ValueType::Sql, Unit::None, "The condition."),
        ],
        result: ValueType::String,
        availability: Availability::Implemented,
        effect: Effect::Inspect,
        prerequisites: &[Prerequisite::OpenDocument, Prerequisite::VectorLayer],
        cancellable: false,
        undoable: false,
        owner: "#273",
        tests: &[
            "tile_table_rows_match_session_and_refuse_stale_snapshots",
            "shared_layers_and_zooms_never_reveal_other_rows",
        ],
        bindings: Bindings {
            session: &["Session.check_tile_table_filter"],
            ffi: &["Engine.check_tile_table_filter"],
            cli: &[],
            native: &["AttributeTableModel"],
        },
    },
    Capability {
        id: "tile.selection.check",
        version: 1,
        domain: Domain::Tile,
        kind: Kind::Inspect,
        summary: "Reconcile selected tile features (fids, as tile.table.query gives them) with a snapshot (#273): each is current when its tile is in the snapshot and still cached as it was, else stale with the reason (evicted, fetched again, outside the snapshot, another source layer); never another feature. extent frames the current ones. Reads only.",
        arguments: &[
            LAYER,
            arg(
                "snapshot_id",
                ValueType::String,
                Unit::None,
                "As tile.table.describe returns it.",
            ),
            arg(
                "feature_ids",
                ValueType::Array {
                    of: &ValueType::FeatureId,
                },
                Unit::None,
                "Cache fids, as tile.table.query reports them (at most 1000).",
            ),
        ],
        result: ValueType::Object {
            doc: "TileSelectionResolution: snapshot_id, features [{feature_id, status (current|stale), key or null, reason or null}], current [fid], stale [fid], extent (map CRS, current only) or null, action or null, zoomed (false).",
        },
        availability: Availability::Implemented,
        effect: Effect::Inspect,
        prerequisites: &[Prerequisite::OpenDocument, Prerequisite::VectorLayer],
        cancellable: false,
        undoable: false,
        owner: "#273",
        tests: &[
            "tile_table_rows_match_session_and_refuse_stale_snapshots",
            "refetched_content_makes_its_fids_stale",
            "eviction_makes_the_snapshot_stale",
            "tiles_select_cli_prints_current_and_stale",
        ],
        bindings: Bindings {
            session: &["Session.resolve_tile_features"],
            ffi: &["Engine.resolve_tile_features"],
            cli: &["tiles select"],
            native: &["AttributeTableModel"],
        },
    },
    Capability {
        id: "tile.selection.set_view",
        version: 1,
        domain: Domain::Tile,
        kind: Kind::Action,
        summary: "Frame a snapshot's current selected tile features, padded 5 %, as one Undo step (#273); stale features are left out, and with none current the view is unchanged (zoomed false).",
        arguments: &[
            LAYER,
            arg(
                "snapshot_id",
                ValueType::String,
                Unit::None,
                "As tile.table.describe returns it.",
            ),
            arg(
                "feature_ids",
                ValueType::Array {
                    of: &ValueType::FeatureId,
                },
                Unit::None,
                "Cache fids, as tile.table.query reports them (at most 1000).",
            ),
        ],
        result: ValueType::Object {
            doc: "TileSelectionResolution, zoomed true when the view was framed.",
        },
        availability: Availability::Implemented,
        effect: Effect::ReversibleEdit,
        prerequisites: &[Prerequisite::OpenDocument, Prerequisite::VectorLayer],
        cancellable: false,
        undoable: true,
        owner: "#273",
        tests: &[
            "tile_selection_zoom_matches_session_and_undoes",
            "view_scope_and_zoom_to_selection",
        ],
        bindings: Bindings {
            session: &["Session.zoom_to_tile_features"],
            ffi: &["Engine.zoom_to_tile_features"],
            cli: &[],
            native: &["AttributeTableView"],
        },
    },
];

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::super::conformance::{
        assert_inspect_matches, assert_reads_every_argument, invoke_approved, session_with_layer,
    };
    use crate::invoke::{InvokeRequest, Outcome};
    use crate::{TileUrl, VectorTileSpec};

    /// `tile.status.describe` through `invoke` is the direct call, before
    /// and without any canvas frame (view null, with its reason); a
    /// non-tile layer fails with the session's message and an unknown one
    /// is a missing target. Nothing is fetched (the host does not exist).
    #[test]
    fn tile_status_describe_matches_session() {
        let (mut s, _dir, imported) = session_with_layer();
        let tiles = s
            .add_vector_tile_layer(VectorTileSpec {
                name: "Water".into(),
                url: TileUrl::Xyz("https://tiles.example/{z}/{x}/{y}.pbf?key=secret".into()),
                source_layer: "water".into(),
                min_zoom: 0,
                max_zoom: 14,
                attribution: None,
            })
            .unwrap()
            .id;
        s.take_change_events();
        let direct = serde_json::to_value(s.tile_layer_status(&tiles).unwrap()).unwrap();
        assert_eq!(direct["view"], json!(null));
        assert_eq!(direct["view_reason"], json!(crate::NO_CANVAS_VIEW));
        assert_eq!(direct["source"]["kind"], json!("xyz"));
        assert_eq!(
            direct["source"]["location"],
            json!("https://tiles.example/{z}/{x}/{y}.pbf")
        );
        assert_eq!(
            direct["cache"],
            json!({"tiles": 0, "empty_tiles": 0, "rows": 0, "pinned_tiles": 0})
        );
        assert_inspect_matches(
            &mut s,
            "tile.status.describe",
            json!({"layer_id": tiles}),
            direct,
        );
        assert_reads_every_argument(&mut s, "tile.status.describe", json!({"layer_id": tiles}));
        let call = |s: &mut crate::Session, id: &str| {
            invoke_approved(
                s,
                InvokeRequest::new("tile.status.describe", json!({"layer_id": id})),
            )
        };
        match call(&mut s, &imported) {
            Outcome::Failed { message } => {
                assert!(message.ends_with("is not a vector tile layer"), "{message}")
            }
            other => panic!("not failed: {}", other.to_json()),
        }
        match call(&mut s, "00000000-0000-0000-0000-000000000000") {
            Outcome::ValidationError { errors } => {
                assert_eq!(errors.len(), 1);
                assert_eq!(errors[0].path, "/layer_id");
                assert_eq!(errors[0].code, "missing_target");
            }
            other => panic!("not refused: {}", other.to_json()),
        }
    }

    /// A loopback tile server, the template's cache table, and a fetch
    /// through the cache's own path within a row budget (it returns the
    /// tiles evicted).
    struct Cache {
        server: carto_testkit::catalog::server::FaultServer,
        template: String,
        table: String,
    }

    impl Cache {
        fn fetch(
            &self,
            s: &crate::Session,
            c: carto_data::tiles::TileCoord,
            max_rows: usize,
        ) -> Vec<carto_data::tiles::TileCoord> {
            use carto_data::tiles::{TileBudget, XyzFetcher};
            let keep = Vec::new;
            let stored = s
                .database()
                .unwrap()
                .fetch_tile_within(
                    &self.table,
                    c,
                    &XyzFetcher::new(&self.template).unwrap(),
                    &TileBudget {
                        max_rows,
                        keep: &keep,
                    },
                )
                .unwrap();
            std::thread::sleep(std::time::Duration::from_millis(2));
            stored.evicted
        }
    }

    /// A session with an imported square and a `water` tile layer whose
    /// zoom 1 tiles 1/0/0 and 1/1/0 are cached from a loopback server
    /// (1/0/1 is served too); the tile layer's id and the imported layer's.
    fn cached_tiles() -> (crate::Session, tempfile::TempDir, Cache, String, String) {
        use carto_data::tiles::{TileCoord, test_tiles};
        use carto_testkit::catalog::server::{Fault, FaultServer, Resource};
        let (mut s, dir, imported) = session_with_layer();
        let server = FaultServer::start();
        for (x, y) in [(0u64, 0u64), (1, 0), (0, 1)] {
            let mvt = test_tiles::mvt_with(&[(
                "water",
                &[(
                    Some(10 * x + y),
                    "POLYGON ((0 0,4096 0,4096 4096,0 4096,0 0))",
                    json!({"class": "lake", "name": format!("lake {x}/{y}")}),
                )],
            )]);
            server.script(
                &format!("/1/{x}/{y}.pbf"),
                vec![Fault::Ok(Resource::new(
                    mvt,
                    "\"t1\"",
                    "application/x-protobuf",
                ))],
            );
        }
        let template = server.url("/{z}/{x}/{y}.pbf");
        let tiles = s
            .add_vector_tile_layer(VectorTileSpec {
                name: "Water".into(),
                url: TileUrl::Xyz(template.clone()),
                source_layer: "water".into(),
                min_zoom: 0,
                max_zoom: 14,
                attribution: None,
            })
            .unwrap()
            .id;
        let cache = Cache {
            table: TileUrl::Xyz(template.clone()).table_name(),
            template,
            server,
        };
        cache.fetch(&s, TileCoord::new(1, 0, 0).unwrap(), 100);
        cache.fetch(&s, TileCoord::new(1, 1, 0).unwrap(), 100);
        s.take_change_events();
        (s, dir, cache, tiles, imported)
    }

    /// The four tile table inspections through `invoke` are the direct
    /// calls and read every argument; an evicted tile makes the snapshot's
    /// page a validation error at `/snapshot_id` (`stale`); an unknown layer
    /// is a missing target and an imported layer fails with the session's
    /// message. Nothing is fetched by any of them.
    #[test]
    fn tile_table_rows_match_session_and_refuse_stale_snapshots() {
        use crate::{TileScopeRequest, TileTableQuery};
        let (mut s, _dir, cache, tiles, imported) = cached_tiles();
        let server = &cache.server;
        let requests = server.requests().len();
        let scope = s
            .tile_table_scope(
                &tiles,
                &TileScopeRequest::Zoom {
                    zoom: 1,
                    bbox: None,
                },
            )
            .unwrap();
        assert_eq!((scope.rows, scope.tiles.cached), (2, 2));
        let args = json!({"layer_id": tiles, "scope": "zoom", "zoom": 1});
        assert_inspect_matches(
            &mut s,
            "tile.table.describe",
            args,
            serde_json::to_value(&scope).unwrap(),
        );
        let world = carto_data::tiles::TileCoord::new(0, 0, 0).unwrap().bounds();
        assert_reads_every_argument(
            &mut s,
            "tile.table.describe",
            json!({"layer_id": tiles, "scope": "zoom", "zoom": 1, "bbox": world}),
        );
        let snapshot = scope.snapshot_id.clone();
        let query = TileTableQuery {
            snapshot_id: snapshot.clone(),
            offset: 0,
            limit: 1,
            sort: Some(crate::SortSpec {
                column: "name".into(),
                descending: true,
            }),
            filter: Some("properties->>'class' = 'lake'".into()),
        };
        let page = s.query_tile_table(&tiles, &query).unwrap();
        assert_eq!(page.rows[0].properties["name"], "lake 1/0");
        let full = json!({"layer_id": tiles, "snapshot_id": snapshot, "limit": 1, "offset": 0,
                          "sort": "name:desc", "filter": "properties->>'class' = 'lake'"});
        assert_inspect_matches(
            &mut s,
            "tile.table.query",
            full.clone(),
            serde_json::to_value(&page).unwrap(),
        );
        assert_reads_every_argument(&mut s, "tile.table.query", full);
        let oracle = "(SELECT count(*) FROM duckdb_tables()) > 0";
        let objection = s
            .check_tile_table_filter(&tiles, &snapshot, oracle)
            .unwrap();
        assert!(objection.is_some(), "a table function outside the scope");
        let check = json!({"layer_id": tiles, "snapshot_id": snapshot, "filter": "z = 1"});
        assert_inspect_matches(&mut s, "tile.filter.check", check.clone(), json!(null));
        assert_reads_every_argument(&mut s, "tile.filter.check", check);
        let fid = page.rows[0].feature_id;
        let resolved = s
            .resolve_tile_features(&tiles, &snapshot, &[fid, 5])
            .unwrap();
        assert_eq!(
            (resolved.current.clone(), resolved.stale.clone()),
            (vec![fid], vec![5])
        );
        let select = json!({"layer_id": tiles, "snapshot_id": snapshot, "feature_ids": [fid, 5]});
        assert_inspect_matches(
            &mut s,
            "tile.selection.check",
            select.clone(),
            serde_json::to_value(&resolved).unwrap(),
        );
        assert_reads_every_argument(&mut s, "tile.selection.check", select);
        assert_eq!(server.requests().len(), requests, "nothing fetched");

        // A sort key the snapshot lacks, and a malformed snapshot id.
        let refused = |s: &mut crate::Session, args| match invoke_approved(
            s,
            InvokeRequest::new("tile.table.query", args),
        ) {
            Outcome::ValidationError { errors } => (errors[0].path.clone(), errors[0].code.clone()),
            other => panic!("not refused: {}", other.to_json()),
        };
        assert_eq!(
            refused(
                &mut s,
                json!({"layer_id": tiles, "snapshot_id": snapshot, "sort": "nope"})
            ),
            ("/sort".to_string(), "enum".to_string())
        );
        assert_eq!(
            refused(&mut s, json!({"layer_id": tiles, "snapshot_id": "tts1:x"})),
            ("/snapshot_id".to_string(), "format".to_string())
        );
        // An agent call takes at most TILE_SELECTION_MAX_IDS fids; the
        // session itself takes any number (the table's Select All).
        let many: Vec<i64> = (0..=crate::TILE_SELECTION_MAX_IDS as i64).collect();
        for id in ["tile.selection.check", "tile.selection.set_view"] {
            let args = json!({"layer_id": tiles, "snapshot_id": snapshot, "feature_ids": many});
            match invoke_approved(&mut s, InvokeRequest::new(id, args)) {
                Outcome::ValidationError { errors } => {
                    assert_eq!(
                        (errors[0].path.as_str(), errors[0].code.as_str()),
                        ("/feature_ids", "range")
                    )
                }
                other => panic!("{id} not refused: {}", other.to_json()),
            }
        }
        let all = s.resolve_tile_features(&tiles, &snapshot, &many).unwrap();
        assert_eq!(all.stale.len(), many.len());
        // Evict 1/0/0: the snapshot is stale, its page refused.
        let evicted = cache.fetch(&s, carto_data::tiles::TileCoord::new(1, 0, 1).unwrap(), 2);
        assert_eq!(evicted.len(), 1);
        assert_eq!(
            refused(&mut s, json!({"layer_id": tiles, "snapshot_id": snapshot})),
            ("/snapshot_id".to_string(), "stale".to_string())
        );
        match call(&mut s, &imported) {
            Outcome::Failed { message } => {
                assert!(message.ends_with("is not a vector tile layer"), "{message}")
            }
            other => panic!("not failed: {}", other.to_json()),
        }
        match call(&mut s, "00000000-0000-0000-0000-000000000000") {
            Outcome::ValidationError { errors } => {
                assert_eq!(errors[0].path, "/layer_id");
                assert_eq!(errors[0].code, "missing_target");
            }
            other => panic!("not refused: {}", other.to_json()),
        }
        // Without a canvas frame, scope view is refused with the remedy.
        match invoke_approved(
            &mut s,
            InvokeRequest::new("tile.table.describe", json!({"layer_id": tiles})),
        ) {
            Outcome::Failed { message } => {
                assert!(message.contains("pass scope zoom"), "{message}")
            }
            other => panic!("not failed: {}", other.to_json()),
        }
        // The imported-table rows keep refusing a tile layer's fids.
        match invoke_approved(
            &mut s,
            InvokeRequest::new(
                "view.feature_extent.get",
                json!({"layer_id": tiles, "feature_ids": [fid]}),
            ),
        ) {
            Outcome::Failed { message } => {
                assert!(
                    message.contains("require imported vector data"),
                    "{message}"
                )
            }
            other => panic!("not refused: {}", other.to_json()),
        }
    }

    fn call(s: &mut crate::Session, id: &str) -> Outcome {
        invoke_approved(
            s,
            InvokeRequest::new(
                "tile.table.describe",
                json!({"layer_id": id, "scope": "zoom", "zoom": 1}),
            ),
        )
    }

    /// `tile.selection.set_view` through `invoke` is the direct call: the same
    /// view, one Undo step; with only stale features it leaves the view
    /// and the revision alone.
    #[test]
    fn tile_selection_zoom_matches_session_and_undoes() {
        use crate::TileScopeRequest;
        let (mut s, _dir, _cache, tiles, _imported) = cached_tiles();
        let snapshot = s
            .tile_table_scope(
                &tiles,
                &TileScopeRequest::Zoom {
                    zoom: 1,
                    bbox: None,
                },
            )
            .unwrap()
            .snapshot_id;
        let fid = carto_data::tiles::feature_id(
            carto_data::tiles::TileCoord::new(1, 1, 0).unwrap(),
            "water",
            0,
        );
        let before = s.project().view.clone();
        let direct = s.zoom_to_tile_features(&tiles, &snapshot, &[fid]).unwrap();
        assert!(direct.zoomed);
        let framed = s.project().view.clone();
        s.undo().unwrap();
        assert_eq!(s.project().view, before);
        let revision = s.revision();
        let args = json!({"layer_id": tiles, "snapshot_id": snapshot, "feature_ids": [fid]});
        assert_reads_every_argument(&mut s, "tile.selection.set_view", args.clone());
        s.undo().unwrap();
        match invoke_approved(&mut s, InvokeRequest::new("tile.selection.set_view", args)) {
            Outcome::Success { result, .. } => {
                assert_eq!(result, serde_json::to_value(&direct).unwrap())
            }
            other => panic!("{}", other.to_json()),
        }
        assert_eq!(s.project().view, framed);
        assert_eq!(s.undo_label(), Some("Change view"));
        s.undo().unwrap();
        assert_eq!(s.project().view, before);
        let revision_now = s.revision();
        assert!(revision_now > revision);
        let stale = json!({"layer_id": tiles, "snapshot_id": snapshot, "feature_ids": [3]});
        match invoke_approved(&mut s, InvokeRequest::new("tile.selection.set_view", stale)) {
            Outcome::Unchanged { revision } => assert_eq!(revision, revision_now),
            Outcome::Success { result, .. } => assert_eq!(result["zoomed"], json!(false)),
            other => panic!("{}", other.to_json()),
        }
        assert_eq!(s.project().view, before);
        assert_eq!(s.revision(), revision_now);
    }
}
