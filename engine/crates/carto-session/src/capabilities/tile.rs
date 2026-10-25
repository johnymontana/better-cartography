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
}
