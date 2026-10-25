//! MVT layers use the same database/style path as imported vector data.
//!
//! Since #272 the canvas fetches a tile layer's missing tiles in the
//! background (`carto_render::tile_loader`) and draws the cached ones
//! meanwhile; exports, `render_png` and the CLI fetch them before drawing.
//! [`Session::tile_layer_status`] reports both what the last canvas frame
//! asked for and what the cache holds.
//!
//! Status contract: `view` counts the newest canvas request's tiles as
//! `requested`, `cached` (`empty` of them the 404/204 negative cache),
//! `pending` and `failed`; a failed tile is never cached or empty, and the
//! view is complete only when every requested tile is cached. A failure
//! is `carto_data::tiles::TileFetchError`: `Retryable` (408, 5xx, timeout,
//! transport), `RetryAfter { reason, after }` (the same with the server's
//! `Retry-After` in seconds), `Invalid` (other 4xx, a payload that is not
//! a vector tile, a body over 64 MiB, an archive that cannot be read) or
//! `Cancelled` (close, database change, exit; never reported). Retryable
//! failures wait 5 s, doubling up to 5 min and never less than
//! `Retry-After`, and are retried by themselves up to five failures in a
//! row (`retry_after_ms`); past that, and for invalid ones,
//! `retry_after_ms` is null and a later rebuild asks again. Every
//! reported location and reason passes `carto_data::tiles::redacted_url`
//! (no user information, query or fragment), and an XYZ template with
//! user information is refused when the layer is added. Reading the
//! status changes nothing, schema included, and never waits for a Save.
//!
//! Feature ids: a tile feature's `fid` (`carto_data::tiles::feature_id`, a
//! fixed hash of z/x/y, source layer and feature index) is cache-scoped
//! identity for `(table, z, x, y, source_layer)`. It is stable while a
//! cached tile is kept (offline reopen, eviction and refetch of unchanged
//! content), not across zoom, URL or source content change; a URL change is
//! a new table, whose fids void the old ones. Attribute paging and
//! selection reconciliation after a source change are #273's.
//!
//! Since #273 `crate::tile_table` browses a tile layer's cached attributes
//! read-only, scoped to a snapshot of one source layer, zoom and tile range,
//! and reconciles selected fids against it (a refetch makes them stale).
use crate::{ColumnInfo, Database, LayerSchema, LayerSummary, Session, SessionError};
use carto_core::{
    Layer, LayerKind, RasterSource, TileUrl, VectorSource, command::AddLayer, library,
};
use carto_data::tiles::{TILE_GEOMETRY_VERSION, TileCacheTotals};
use carto_render::TileCoverage;
use serde::{Deserialize, Serialize};

/// Why a [`TileLayerStatus`] has no view: nothing asked for it yet.
pub const NO_CANVAS_VIEW: &str = "no canvas frame has asked for this layer in this session";

/// Where a vector tile layer reads its tiles, as reported: the location
/// without user information, query or fragment, any of which may carry a
/// credential (`carto_data::tiles::redacted_url`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct TileSourceSummary {
    /// `xyz` or `pmtiles`.
    pub kind: String,
    pub location: String,
    pub source_layer: String,
    /// The cache table (`__carto_tiles_<hash>`), shared by the layers of
    /// one tile set.
    pub table: String,
    /// The geometry preparation cached tiles have.
    pub geometry_version: u8,
}

/// A vector tile layer's completeness (#272): the tiles the newest canvas
/// frame asked for (`view`; `None` with `view_reason` when no frame has),
/// and what its cache table holds (`cache`). Requested and cached tiles are
/// distinct numbers; a failed tile is never counted as cached or empty.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct TileLayerStatus {
    pub layer_id: String,
    pub layer_name: String,
    pub source: TileSourceSummary,
    pub view: Option<TileCoverage>,
    pub view_reason: Option<String>,
    pub cache: TileCacheTotals,
}

#[derive(Debug, Clone, PartialEq)]
pub struct VectorTileSpec {
    pub name: String,
    pub url: TileUrl,
    pub source_layer: String,
    pub min_zoom: u8,
    pub max_zoom: u8,
    pub attribution: Option<String>,
}

impl Session {
    /// [`add_vector_tile_layer`](Self::add_vector_tile_layer) as an inline
    /// import job (#505) of `tile.mvt.add`, its result `{"layer_id": …}`:
    /// a retried idempotency key returns the recorded job and adds no
    /// second layer. The plain call records no job.
    pub fn add_vector_tile_layer_job(
        &mut self,
        spec: VectorTileSpec,
        request: crate::jobs::JobRequest,
    ) -> Result<crate::jobs::Started<LayerSummary>, SessionError> {
        let label = crate::tile_layers::tile_label(&spec.name, &spec.source_layer);
        self.run_inline_import(
            "tile.mvt.add",
            label,
            request,
            |s| s.add_vector_tile_layer(spec),
            |layer| layer.id.clone(),
        )
    }

    /// Add one named MVT source layer above raster basemaps, without
    /// contacting an XYZ source or changing the view; one undo transaction.
    pub fn add_vector_tile_layer(
        &mut self,
        spec: VectorTileSpec,
    ) -> Result<LayerSummary, SessionError> {
        if let TileUrl::Pmtiles(path) = &spec.url {
            let prepared = crate::prepare_pmtiles(path)?;
            return self.add_prepared_pmtiles(
                prepared,
                crate::PmtilesSpec {
                    name: spec.name,
                    source_layer: Some(spec.source_layer),
                    all_layers: false,
                    min_zoom: Some(spec.min_zoom),
                    max_zoom: Some(spec.max_zoom),
                    attribution: spec.attribution,
                },
            );
        }
        let layer = self.vector_tile_layer(spec)?;
        self.insert_tile_layer(layer, false)
    }

    pub(crate) fn vector_tile_layer(
        &mut self,
        spec: VectorTileSpec,
    ) -> Result<Layer, SessionError> {
        spec.url.validate().map_err(SessionError::Other)?;
        if spec.min_zoom > spec.max_zoom || spec.max_zoom > 30 {
            return Err(SessionError::Other(
                "tile zooms must satisfy 0 ≤ min zoom ≤ max zoom ≤ 30".into(),
            ));
        }
        if spec.source_layer.trim().is_empty() || spec.source_layer.contains('\0') {
            return Err(SessionError::Other(
                "vector tiles need a source layer name".into(),
            ));
        }
        if self.db.is_none() {
            self.db = Some(Database::open_in_memory()?);
        }
        let table = spec.url.table_name();
        self.db
            .as_ref()
            .expect("database created")
            .tile_table(&table)?;
        let name = if spec.name.trim().is_empty() {
            spec.source_layer.clone()
        } else {
            spec.name
        };
        let geometry = match spec.source_layer.to_ascii_lowercase().as_str() {
            "water" | "landuse" | "landcover" | "land" | "earth" | "building" | "buildings" => {
                "POLYGON"
            }
            "place" | "places" | "poi" | "pois" => "POINT",
            _ => "LINESTRING",
        };
        let preset_name = match spec.source_layer.as_str() {
            "transportation" => "roads",
            "place" => "places",
            other => other,
        };
        let style = library::fit_preset(library::preset_for(preset_name, Some(geometry)), &[]);
        let layer = Layer::vector(
            name,
            VectorSource::Tiles {
                url: spec.url,
                source_layer: spec.source_layer,
                min_zoom: spec.min_zoom,
                max_zoom: spec.max_zoom,
                attribution: spec.attribution,
                table,
            },
            style,
        );
        Ok(layer)
    }

    pub(crate) fn insert_tile_layer(
        &mut self,
        layer: Layer,
        raster: bool,
    ) -> Result<LayerSummary, SessionError> {
        if self.db.is_none() {
            self.db = Some(Database::open_in_memory()?);
        }
        let (id, label) = (layer.id, format!("Add “{}”", layer.name));
        let index = if raster {
            0
        } else {
            self.project
                .layers
                .iter()
                .position(|layer| {
                    !matches!(
                        &layer.kind,
                        LayerKind::Raster {
                            source: RasterSource::Xyz { .. }
                                | RasterSource::Pmtiles { .. }
                                | RasterSource::OgcService { .. },
                            ..
                        }
                    )
                })
                .unwrap_or(self.project.layers.len())
        };
        self.history.transaction(&mut self.project, label, |h, p| {
            h.execute(
                p,
                Box::new(AddLayer {
                    layer,
                    index: Some(index),
                }),
            )?;
            Ok::<_, SessionError>(())
        })?;
        self.layer_summary(id)
    }

    /// Layer `id`'s [`TileLayerStatus`]: what the last canvas frame asked
    /// of its tiles in this session and what its cache holds. Reads only;
    /// contacts no server. Refuses a layer that is not a vector tile layer.
    pub fn tile_layer_status(&self, id: &str) -> Result<TileLayerStatus, SessionError> {
        let layer_id = self.existing_layer(id)?;
        let layer = self
            .project
            .layer(layer_id)
            .ok_or_else(|| SessionError::LayerNotFound(id.to_string()))?;
        let LayerKind::Vector {
            source:
                VectorSource::Tiles {
                    url,
                    source_layer,
                    table,
                    ..
                },
            ..
        } = &layer.kind
        else {
            return Err(SessionError::Other(format!(
                "“{}” is not a vector tile layer",
                layer.name
            )));
        };
        let (kind, location) = match url {
            TileUrl::Xyz(template) => ("xyz", template),
            TileUrl::Pmtiles(path) => ("pmtiles", path),
        };
        let cache = match &self.db {
            Some(db) => db.tile_cache_totals(table)?,
            None => TileCacheTotals::default(),
        };
        let view = self.scene.tile_coverage(layer_id);
        Ok(TileLayerStatus {
            layer_id: layer_id.to_string(),
            layer_name: layer.name.clone(),
            source: TileSourceSummary {
                kind: kind.into(),
                location: carto_data::tiles::redacted_url(location),
                source_layer: source_layer.clone(),
                table: table.clone(),
                geometry_version: TILE_GEOMETRY_VERSION,
            },
            view_reason: view.is_none().then(|| NO_CANVAS_VIEW.to_string()),
            view,
            cache,
        })
    }

    /// Imported table commands identify rows by DuckDB rowid. A tile cache
    /// contains several zooms and source layers and uses a stable fid, so
    /// exposing those commands would target the wrong features or corrupt
    /// source/cache columns. Tile-aware paging is a separate follow-up.
    pub(crate) fn require_imported_attributes(&self, id: &str) -> Result<(), SessionError> {
        if matches!(
            self.project
                .layer(Self::parse_id(id)?)
                .map(|layer| &layer.kind),
            Some(LayerKind::Vector {
                source: VectorSource::Tiles { .. },
                ..
            })
        ) {
            return Err(SessionError::Other("Tile attributes are available through style SQL; the attribute table and field calculator require imported vector data. Browse cached tile attributes read-only with tile.table.describe and tile.table.query (`carto tiles table`).".into()));
        }
        Ok(())
    }

    pub(crate) fn vector_tile_schema(&self, id: &str) -> Result<Option<LayerSchema>, SessionError> {
        let Some(layer) = self.project.layer(Self::parse_id(id)?) else {
            return Ok(None);
        };
        let LayerKind::Vector {
            source:
                VectorSource::Tiles {
                    table,
                    source_layer,
                    ..
                },
            ..
        } = &layer.kind
        else {
            return Ok(None);
        };
        let db = self.db.as_ref().ok_or(SessionError::NoDatabase)?;
        db.tile_table(table)?;
        let (row_count, geometry_type, json_properties) = db.tile_schema(table, source_layer)?;
        Ok(Some(LayerSchema {
            table: table.clone(),
            geometry_column: "geom".into(),
            geometry_type,
            crs: "EPSG:3857".into(),
            row_count,
            columns: db.describe(table)?,
            json_properties: json_properties
                .into_iter()
                .map(|name| ColumnInfo {
                    name,
                    data_type: "JSON".into(),
                })
                .collect(),
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use carto_data::tiles::{TileCoord, test_tiles};
    use carto_testkit::tiles::TileServer;

    fn spec(url: String) -> VectorTileSpec {
        VectorTileSpec {
            name: "Water".into(),
            url: TileUrl::Xyz(url),
            source_layer: "water".into(),
            min_zoom: 0,
            max_zoom: 14,
            attribution: Some("© Test tiles".into()),
        }
    }

    #[test]
    fn vector_tiles_add_render_cache_describe_undo_and_reopen() {
        let server = TileServer::start(|_| Some(("application/x-protobuf", test_tiles::mvt())));
        let mut session = Session::new("map");
        let extent = TileCoord::new(0, 0, 0).unwrap().bounds();
        session.set_view_extent(extent).unwrap();
        let before = session.project.clone();
        let layer = session
            .add_vector_tile_layer(spec(server.url("/{z}/{x}/{y}.pbf")))
            .unwrap();
        assert_eq!(session.project.view, before.view);
        assert_eq!(session.data_extent().unwrap(), None);
        assert_eq!(layer.attribution.as_deref(), Some("© Test tiles"));
        assert!(server.requests().is_empty());
        assert!(session.add_column(&layer.id, "extra", None, "1").is_err());
        assert!(session.set_column(&layer.id, "fid", "0").is_err());
        assert!(
            session
                .query_table(&layer.id, &crate::TableQuery::default())
                .is_err()
        );
        session.undo().unwrap();
        assert_eq!(
            crate::revision::content(&session.project),
            crate::revision::content(&before)
        );
        session.redo().unwrap();
        let style = r##"{"rules":[{"name":"ocean","filter":"properties->>'class'='ocean'","symbol":{"layers":[{"type":"fill","color":"#cfe3f3"}]}}]}"##;
        session
            .set_style(
                &layer.id,
                carto_core::VectorStyle::from_json(style).unwrap(),
            )
            .unwrap();
        assert_eq!(
            session
                .check_style_sql(
                    &layer.id,
                    crate::StyleSqlKind::Filter,
                    "properties->>'class'='ocean'"
                )
                .unwrap(),
            None
        );
        let first = session.render_png(512, 512).unwrap();
        let requests = server.requests();
        assert!(!requests.is_empty());
        assert_eq!(session.render_png(512, 512).unwrap(), first);
        assert_eq!(server.requests(), requests);
        let schema = session.describe_layer(&layer.id).unwrap();
        assert_eq!(schema.row_count, 1);
        assert!(
            schema
                .json_properties
                .iter()
                .any(|column| column.name == "class" && column.data_type == "JSON")
        );
        let dir = tempfile::tempdir().unwrap();
        let package = dir.path().join("tiles.bcarto");
        session.save_package(&package).unwrap();
        drop(server);
        let reopened = Session::open_package(&package).unwrap();
        assert_eq!(
            reopened.render_png(512, 512).unwrap(),
            first,
            "visited tiles reopen offline"
        );
        assert_eq!(reopened.describe_layer(&layer.id).unwrap(), schema);
    }

    // #272: the canvas path without a GPU. A frame of the scene cache is
    // what `render_into_texture` asks for before drawing it.

    fn mvt() -> carto_testkit::catalog::server::Resource {
        carto_testkit::catalog::server::Resource::new(
            test_tiles::mvt(),
            "\"t1\"",
            "application/x-protobuf",
        )
    }

    /// The longest a test waits on a worker: a hang guard only.
    const HANG_GUARD: std::time::Duration = std::time::Duration::from_secs(60);

    /// Held by each test that holds a response on the process's tile
    /// workers, so they never compete for its `TILE_WORKERS` threads: each
    /// one's proof is about its own document.
    static CANVAS_POOL: std::sync::Mutex<()> = std::sync::Mutex::new(());

    fn canvas_pool() -> std::sync::MutexGuard<'static, ()> {
        CANVAS_POOL
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    impl Session {
        /// One settled canvas frame of the world, 1024 points square (tile
        /// zoom 1); whether it was stale.
        fn canvas_frame(&mut self) -> bool {
            let view =
                carto_render::Viewport::fit(TileCoord::new(0, 0, 0).unwrap().bounds(), 1024, 1024);
            self.scene
                .frame_with_optional_database(
                    self.db.as_ref(),
                    &self.project,
                    view,
                    carto_render::FrameKind::Settled,
                )
                .unwrap()
                .stale
        }
    }

    /// A Web Mercator world map with one MVT layer on `template`.
    fn world_session(template: String) -> (Session, String) {
        let mut session = Session::new("map");
        session
            .set_view_extent(TileCoord::new(0, 0, 0).unwrap().bounds())
            .unwrap();
        let layer = session.add_vector_tile_layer(spec(template)).unwrap().id;
        (session, layer)
    }

    /// The status reports the newest canvas view and the cache: cached,
    /// genuinely empty, pending while a tile is held, then a failure with
    /// its reason and retry time, which is neither cached nor empty.
    #[test]
    fn tile_status_reports_cached_pending_and_failed() {
        let _pool = canvas_pool();
        use carto_testkit::catalog::server::{Fault, FaultServer, Gate};
        let server = FaultServer::start();
        let gate = Gate::new();
        server.script("/1/0/0.pbf?k=s", vec![Fault::Ok(mvt())]);
        server.script(
            "/1/1/0.pbf?k=s",
            vec![Fault::PauseBody {
                resource: mvt(),
                after_bytes: 0,
                gate: gate.clone(),
            }],
        );
        server.script(
            "/1/0/1.pbf?k=s",
            vec![Fault::Status {
                code: 503,
                body: vec![],
                headers: vec![],
            }],
        );
        // /1/1/1 is a 404: genuinely empty.
        let (mut session, layer) = world_session(server.url("/{z}/{x}/{y}.pbf?k=s"));
        session.take_change_events();
        let revision = session.revision();
        let status = session.tile_layer_status(&layer).unwrap();
        assert_eq!(status.view, None);
        assert_eq!(status.view_reason.as_deref(), Some(crate::NO_CANVAS_VIEW));
        assert_eq!(status.source.location, server.url("/{z}/{x}/{y}.pbf"));
        assert!(session.canvas_frame(), "the first frame is stale");
        let id: carto_core::LayerId = layer.parse().unwrap();
        assert!(session.scene.wait_for_tile_coverage(id, HANG_GUARD, |c| {
            c.pending == 1 && c.failed.len() == 1 && c.cached == 2
        }));
        let status = session.tile_layer_status(&layer).unwrap();
        let view = status.view.clone().unwrap();
        assert_eq!(status.view_reason, None);
        assert_eq!(
            (
                view.zoom,
                view.requested,
                view.cached,
                view.empty,
                view.pending
            ),
            (1, 4, 2, 1, 1)
        );
        let failure = &view.failed[0];
        assert_eq!((failure.z, failure.x, failure.y), (1, 0, 1));
        assert!(
            failure.reason.ends_with("/1/0/1.pbf: HTTP 503"),
            "{failure:?}"
        );
        assert!(!failure.reason.contains("k=s"), "query stripped");
        // On the real clock the backoff may have ended by now (a slow
        // machine), which reports no retry time; the exact times are the
        // injected-clock tests' (`carto_render::tile_loader`).
        assert!(
            failure
                .retry_after_ms
                .is_none_or(|ms| ms <= carto_render::TILE_RETRY_BACKOFF.as_millis() as u64),
            "{failure:?}"
        );
        assert_eq!(
            status.cache,
            carto_data::tiles::TileCacheTotals {
                tiles: 2,
                empty_tiles: 1,
                rows: 2,
                pinned_tiles: 0,
            }
        );
        let json = serde_json::to_value(&status).unwrap();
        assert_eq!(json["view"]["failed"][0]["x"], 0);
        assert!(json["view"].get("complete").is_none());
        gate.release();
        session.wait_for_scene();
        let view = session.tile_layer_status(&layer).unwrap().view.unwrap();
        assert_eq!((view.cached, view.pending, view.failed.len()), (3, 0, 1));
        // Tiles are cache, not project state: no revision, no Undo step,
        // no change event.
        assert_eq!(session.revision(), revision);
        assert!(session.take_change_events().is_empty());
        assert!(
            session.undo().unwrap().is_some(),
            "the add is the Undo step"
        );
    }

    /// Neither a template's key nor a presigned remote PMTiles archive's
    /// query and user information reaches `tile.status.describe`: not its
    /// `location`, not a failed tile's `reason`, not the canvas warning.
    /// An XYZ template with user information is refused when it is added,
    /// with the credential policy and without the secret, and sends nothing;
    /// the archive's 403 (an expired signature) is GDAL's message with the
    /// URL in it, redacted.
    #[test]
    fn tile_status_never_shows_url_credentials() {
        let _pool = canvas_pool();
        use carto_testkit::catalog::server::{Fault, FaultServer};
        let server = FaultServer::start();
        let route = "/world.pmtiles?X-Amz-Signature=s3cr3t&X-Amz-Credential=AKIA";
        let denied = || Fault::Status {
            code: 403,
            body: b"<Error>AccessDenied</Error>".to_vec(),
            headers: vec![],
        };
        server.script(route, vec![denied()]);
        for (x, y) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
            server.script(&format!("/1/{x}/{y}.pbf?key=k3y"), vec![denied()]);
        }
        let mut refused = Session::new("map");
        let userinfo = server
            .url("/{z}/{x}/{y}.pbf?key=k3y")
            .replace("http://", "http://user:hunter2@");
        let error = refused
            .add_vector_tile_layer(spec(userinfo))
            .unwrap_err()
            .to_string();
        assert!(
            error.contains("user information") && error.contains("credentials"),
            "{error}"
        );
        assert!(!error.contains("hunter2"), "{error}");
        assert!(refused.project.layers.is_empty(), "nothing was added");
        assert!(server.requests().is_empty(), "and nothing was sent");
        let (mut session, xyz) = world_session(server.url("/{z}/{x}/{y}.pbf?key=k3y"));
        let archive = server.url(route).replace("http://", "http://u:pw@");
        let layer = session
            .vector_tile_layer(VectorTileSpec {
                url: TileUrl::Pmtiles(archive),
                ..spec(String::new())
            })
            .unwrap();
        let pmtiles = session.insert_tile_layer(layer, false).unwrap().id;
        let (first, secrets) = (
            session.canvas_frame(),
            [
                "hunter2",
                "user:",
                "k3y",
                "s3cr3t",
                "Signature",
                "AKIA",
                "pw@",
                "%3F",
            ],
        );
        assert!(first);
        for layer in [&xyz, &pmtiles] {
            let id: carto_core::LayerId = layer.parse().unwrap();
            assert!(session.scene.wait_for_tile_coverage(id, HANG_GUARD, |c| {
                c.pending == 0 && c.failed.len() == 4
            }));
        }
        session.wait_for_scene();
        let mut shown = Vec::new();
        for layer in [&xyz, &pmtiles] {
            let status = session.tile_layer_status(layer).unwrap();
            let view = status.view.as_ref().unwrap();
            assert!(
                view.failed.iter().all(|f| f.retry_after_ms.is_none()),
                "invalid, not retried by itself: {view:?}"
            );
            shown.push(serde_json::to_string(&status).unwrap());
        }
        assert!(
            shown[0].contains(&server.url("/{z}/{x}/{y}.pbf")),
            "{}",
            shown[0]
        );
        assert!(
            shown[1].contains(&server.url("/world.pmtiles")),
            "{}",
            shown[1]
        );
        assert!(
            shown[1].contains("403"),
            "the archive's own reason: {}",
            shown[1]
        );
        let view =
            carto_render::Viewport::fit(TileCoord::new(0, 0, 0).unwrap().bounds(), 1024, 1024);
        let frame = session
            .scene
            .settled_scene_with_optional_database(session.db.as_ref(), &session.project, view)
            .unwrap();
        shown.extend(frame.list.warnings.iter().cloned());
        assert!(shown.len() >= 4, "both layers warn: {shown:?}");
        for text in &shown {
            for secret in secrets {
                assert!(!text.contains(secret), "{secret} in {text}");
            }
        }
    }

    /// Closing the document while a tile is held on the server cancels the
    /// request: the fetch ends cancelled without a panic and stores nothing.
    #[test]
    fn closing_the_document_cancels_in_flight_tile_fetches() {
        let _pool = canvas_pool();
        use carto_testkit::catalog::server::{Fault, FaultServer, Gate};
        let server = FaultServer::start();
        let gate = Gate::new();
        for route in ["/1/0/0.pbf", "/1/1/0.pbf", "/1/0/1.pbf", "/1/1/1.pbf"] {
            server.script(route, vec![Fault::Hold(gate.clone())]);
        }
        let (mut session, _) = world_session(server.url("/{z}/{x}/{y}.pbf"));
        let monitor = session.scene.tile_fetch_monitor();
        session.canvas_frame();
        assert!(server.wait_for_requests(1, HANG_GUARD));
        let asked = server.requests().len();
        drop(session);
        assert!(
            monitor.wait_cancelled(1, HANG_GUARD),
            "the held fetch was cancelled"
        );
        // Nothing more is asked once the document closed: at most the
        // requests already being made when it did.
        let after = server.requests().len();
        assert!(after <= asked + carto_render::TILE_WORKERS, "{after}");
        gate.release();
        assert!(server.wait_idle(HANG_GUARD));
        assert_eq!(server.requests().len(), after);
    }

    /// A Save while a tile's body is paused mid-transfer copies only whole
    /// tiles: the package reopens offline with every `_fetched` tile's
    /// features present, and the paused tile, which landed after the copy,
    /// is not in it.
    #[test]
    fn save_during_fetch_reopens_with_whole_tiles_only() {
        let _pool = canvas_pool();
        use carto_testkit::catalog::server::{Fault, FaultServer, Gate};
        let server = FaultServer::start();
        let gate = Gate::new();
        server.script("/1/0/0.pbf", vec![Fault::Ok(mvt())]);
        server.script("/1/1/1.pbf", vec![Fault::Ok(mvt())]);
        server.script(
            "/1/1/0.pbf",
            vec![Fault::PauseBody {
                resource: mvt(),
                after_bytes: 64,
                gate: gate.clone(),
            }],
        );
        let (mut session, layer) = world_session(server.url("/{z}/{x}/{y}.pbf"));
        let id: carto_core::LayerId = layer.parse().unwrap();
        session.canvas_frame();
        assert!(
            session
                .scene
                .wait_for_tile_coverage(id, HANG_GUARD, |c| { c.cached == 3 && c.pending == 1 })
        );
        assert!(server.wait_for_sent("/1/1/0.pbf", 64, HANG_GUARD));
        let dir = tempfile::tempdir().unwrap();
        let package = dir.path().join("tiles.bcarto");
        session.save_package(&package).unwrap();
        gate.release();
        session.wait_for_scene();
        assert_eq!(session.tile_layer_status(&layer).unwrap().cache.tiles, 4);
        drop(session);
        drop(server);
        let reopened = Session::open_package(&package).unwrap();
        let db = reopened.db.as_ref().unwrap();
        let LayerKind::Vector {
            source: VectorSource::Tiles { table, .. },
            ..
        } = &reopened.project.layer(id).unwrap().kind
        else {
            unreachable!()
        };
        let fetched = format!("\"{table}_fetched\"");
        let incomplete: i64 = db
            .conn()
            .query_row(
                &format!(
                    "SELECT count(*) FROM {fetched} f WHERE f.status = 200 AND \
                     (SELECT count(*) FROM \"{table}\" t WHERE t.z=f.z AND t.x=f.x AND t.y=f.y) <> 2"
                ),
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(incomplete, 0, "every stored tile is whole");
        let status = reopened.tile_layer_status(&layer).unwrap();
        assert_eq!(
            status.cache.tiles, 3,
            "the paused tile landed after the copy"
        );
        assert_eq!(status.cache.rows, 4);
        assert_eq!(status.view, None, "a reopened session has no canvas view");
    }
}
