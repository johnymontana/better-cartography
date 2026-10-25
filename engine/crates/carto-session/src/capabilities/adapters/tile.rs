//! `tile.*` (#505): XYZ basemaps, MVT layers and PMTiles archives.
//!
//! Every add is an inline import job keyed by the call's idempotency key
//! (ADR 0012 #535), so a retried call adds no second layer. Adding an XYZ
//! or MVT source contacts no server (its tiles are fetched for the view
//! drawn); a PMTiles archive's header is read first, and only for a key
//! no job has.

use carto_data::pmtiles::PmtilesInfo;

use super::data::{imported, job_request, retried};
use crate::capabilities::registry::{Arguments, Handler, Reply, result_json};
use crate::{
    Bbox, PmtilesSpec, Session, SessionError, SortSpec, TILE_PAGE_MAX_ROWS, TILE_SELECTION_MAX_IDS,
    TileLayerSpec, TileScopeRequest, TileSelectionResolution, TileTableQuery, TileUrl,
    ValidationProblem, VectorTileSpec, prepare_pmtiles, tiles_info,
};

/// `carto add --xyz`'s defaults.
const XYZ_MAX_ZOOM: u8 = 19;
const XYZ_TILE_SIZE: u32 = 256;
/// `carto add --mvt`'s.
const MVT_MAX_ZOOM: u8 = 14;

fn xyz_add(s: &mut Session, args: &mut Arguments) -> Result<Reply, SessionError> {
    let url = args.str("url")?;
    let name = args.opt_str("name")?;
    let min_zoom: Option<u8> = args.opt("min_zoom")?;
    let max_zoom: Option<u8> = args.opt("max_zoom")?;
    let tile_size: Option<u32> = args.opt("tile_size")?;
    let subdomains: Option<Vec<String>> = args.opt("subdomains")?;
    let attribution = args.opt_str("attribution")?;
    let spec = TileLayerSpec {
        name: name.unwrap_or_default(),
        url,
        min_zoom: min_zoom.unwrap_or(0),
        max_zoom: max_zoom.unwrap_or(XYZ_MAX_ZOOM),
        tile_size: tile_size.unwrap_or(XYZ_TILE_SIZE),
        subdomains: subdomains.unwrap_or_default(),
        attribution,
    };
    let started = s.add_tile_layer_job(spec, job_request(args))?;
    imported(s, started)
}

fn mvt_add(s: &mut Session, args: &mut Arguments) -> Result<Reply, SessionError> {
    let url = args.str("url")?;
    let source_layer = args.str("source_layer")?;
    let name = args.opt_str("name")?;
    let min_zoom: Option<u8> = args.opt("min_zoom")?;
    let max_zoom: Option<u8> = args.opt("max_zoom")?;
    let attribution = args.opt_str("attribution")?;
    let spec = VectorTileSpec {
        name: name.unwrap_or_default(),
        url: TileUrl::Xyz(url),
        source_layer,
        min_zoom: min_zoom.unwrap_or(0),
        max_zoom: max_zoom.unwrap_or(MVT_MAX_ZOOM),
        attribution,
    };
    let started = s.add_vector_tile_layer_job(spec, job_request(args))?;
    imported(s, started)
}

fn pmtiles_import(s: &mut Session, args: &mut Arguments) -> Result<Reply, SessionError> {
    let path_or_url = args.str("path_or_url")?;
    let source_layer = args.opt_str("source_layer")?;
    let all_layers = args.opt_bool("all_layers")?;
    let name = args.opt_str("name")?;
    let min_zoom: Option<u8> = args.opt("min_zoom")?;
    let max_zoom: Option<u8> = args.opt("max_zoom")?;
    let attribution = args.opt_str("attribution")?;
    let request = job_request(args);
    if let Some(reply) = retried(s, &request) {
        return Ok(reply);
    }
    let prepared = prepare_pmtiles(&path_or_url)?;
    let spec = PmtilesSpec {
        name: name.unwrap_or_default(),
        source_layer,
        all_layers: all_layers.unwrap_or(false),
        min_zoom,
        max_zoom,
        attribution,
    };
    let started = s.add_prepared_pmtiles_job(prepared, spec, request)?;
    imported(s, started)
}

/// An inspection reads a local archive only: a remote one is read by
/// `tile.pmtiles.import`, which asks first (`policy.download`, #322), so
/// that no agent call reaches a host it chose without approval.
fn pmtiles_describe(_: &mut Session, args: &mut Arguments) -> Result<Reply, SessionError> {
    let path_or_url = args.local_path("path_or_url")?;
    describe_reply(&tiles_info(&path_or_url)?)
}

/// A remote archive's inspection (#616): its own row, which needs the
/// network and so asks first (`policy.download`, the URL as destination).
/// The schema has refused anything but `http(s)://` before the policy ran;
/// the read runs inline and commits nothing.
fn pmtiles_url_describe(_: &mut Session, args: &mut Arguments) -> Result<Reply, SessionError> {
    let url = args.str("url")?;
    if url.chars().any(char::is_control) {
        return Err(args.refuse(
            "url",
            "format",
            "a PMTiles URL must not contain control characters".into(),
        ));
    }
    describe_reply(&tiles_info(&url)?)
}

/// The reply of both PMTiles inspections: the archive's `PmtilesInfo`.
fn describe_reply(info: &PmtilesInfo) -> Result<Reply, SessionError> {
    let summary = format!(
        "{:?} tiles, zoom {}–{}, {} vector layer(s)",
        info.tile_type,
        info.min_zoom,
        info.max_zoom,
        info.vector_layers.len()
    );
    Ok(Reply::value(result_json(info)?, summary))
}

/// `tile.status.describe` (#272): a vector tile layer's view coverage and
/// cache totals; reads only, contacts no server.
fn status_describe(s: &mut Session, args: &mut Arguments) -> Result<Reply, SessionError> {
    let id = args.layer_id("layer_id")?;
    let status = s.tile_layer_status(&id)?;
    let summary = match &status.view {
        Some(v) => format!(
            "{}: view requested {}, cached {}, empty {}, pending {}, failed {} (zoom {}); cache {} tiles",
            status.layer_name,
            v.requested,
            v.cached,
            v.empty,
            v.pending,
            v.failed.len(),
            v.zoom,
            status.cache.tiles
        ),
        None => format!(
            "{}: no canvas view yet; cache {} tiles",
            status.layer_name, status.cache.tiles
        ),
    };
    Ok(Reply::value(result_json(&status)?, summary))
}

/// `tile.table.describe` (#273): a snapshot of a tile layer's cached
/// attributes, scoped to the last view's tiles or one zoom (and bbox).
fn table_describe(s: &mut Session, args: &mut Arguments) -> Result<Reply, SessionError> {
    let id = args.layer_id("layer_id")?;
    let scope = args.opt_str("scope")?;
    let zoom: Option<u8> = args.opt("zoom")?;
    let bbox: Option<Bbox> = args.opt("bbox")?;
    let request = match (scope.as_deref().unwrap_or("view"), zoom) {
        ("view", None) if bbox.is_none() => TileScopeRequest::View,
        ("view", _) => {
            let name = if zoom.is_some() { "zoom" } else { "bbox" };
            return Err(args.refuse(
                name,
                "conflict",
                format!(
                    "{name} is for scope zoom; scope view browses the last canvas frame's tiles"
                ),
            ));
        }
        (_, None) => {
            return Err(args.refuse(
                "zoom",
                "missing_required",
                "scope zoom needs a zoom level; tile.table.describe lists available_zooms".into(),
            ));
        }
        (_, Some(zoom)) => TileScopeRequest::Zoom { zoom, bbox },
    };
    let scope = s.tile_table_scope(&id, &request)?;
    let summary = format!(
        "{}: {} row(s) in {} cached tile(s) at zoom {} (of {} in scope); read-only",
        scope.layer_name, scope.rows, scope.tiles.cached, scope.zoom, scope.tiles.in_scope
    );
    Ok(Reply::value(result_json(&scope)?, summary))
}

/// `tile.table.query` (#273): one page of a snapshot.
fn table_query(s: &mut Session, args: &mut Arguments) -> Result<Reply, SessionError> {
    let id = args.layer_id("layer_id")?;
    let snapshot_id = args.str("snapshot_id")?;
    let limit: Option<u32> = args.opt("limit")?;
    let offset = args.opt_u64("offset")?;
    let sort = args.opt_str("sort")?;
    let filter = args.opt_str("filter")?;
    let limit = limit.unwrap_or(TILE_DEFAULT_PAGE_ROWS);
    if !(1..=TILE_PAGE_MAX_ROWS).contains(&limit) {
        return Err(args.refuse(
            "limit",
            "range",
            format!("a page holds 1 to {TILE_PAGE_MAX_ROWS} rows, not {limit}"),
        ));
    }
    let sort = match sort.as_deref().map(parse_tile_sort) {
        None => None,
        Some(Err(message)) => return Err(args.refuse("sort", "format", message)),
        Some(Ok(sort)) => Some(sort),
    };
    if let Some(filter) = filter.as_deref().filter(|f| !f.trim().is_empty())
        && let Some(objection) = s.check_tile_table_filter(&id, &snapshot_id, filter)?
    {
        return Err(args.refuse("filter", "format", objection));
    }
    let page = s.query_tile_table(
        &id,
        &TileTableQuery {
            snapshot_id,
            offset: offset.unwrap_or(0),
            limit,
            sort,
            filter,
        },
    )?;
    let summary = format!(
        "{} of {} row(s) of the snapshot ({} in it); {} newer tile(s)",
        page.rows.len(),
        page.total,
        page.scope_rows,
        page.newer_tiles
    );
    Ok(Reply::value(result_json(&page)?, summary))
}

/// `KEY`, `KEY:asc` or `KEY:desc`: a property key with its direction.
pub(crate) fn parse_tile_sort(s: &str) -> Result<SortSpec, String> {
    let (key, descending) = match s.rsplit_once(':') {
        Some((key, direction)) if direction.eq_ignore_ascii_case("desc") => (key, true),
        Some((key, direction)) if direction.eq_ignore_ascii_case("asc") => (key, false),
        _ => (s, false),
    };
    if key.is_empty() {
        return Err("expected a property key, e.g. class or population:desc".into());
    }
    Ok(SortSpec {
        column: key.to_string(),
        descending,
    })
}

/// `tile.filter.check` (#273).
fn filter_check(s: &mut Session, args: &mut Arguments) -> Result<Reply, SessionError> {
    let id = args.layer_id("layer_id")?;
    let snapshot_id = args.str("snapshot_id")?;
    let filter = args.str("filter")?;
    let found = s.check_tile_table_filter(&id, &snapshot_id, &filter)?;
    let summary = found
        .clone()
        .unwrap_or_else(|| "The filter is accepted".to_string());
    Ok(Reply::value(
        found.map_or(serde_json::Value::Null, serde_json::Value::from),
        summary,
    ))
}

fn selection_summary(r: &TileSelectionResolution) -> String {
    match &r.action {
        None => format!("{} current feature(s)", r.current.len()),
        Some(action) => format!("{} current; {action}", r.current.len()),
    }
}

/// `feature_ids`, at most [`TILE_SELECTION_MAX_IDS`] of them.
fn selection_ids(args: &mut Arguments) -> Result<Vec<i64>, SessionError> {
    let ids: Vec<i64> = args.get("feature_ids")?;
    if ids.len() > TILE_SELECTION_MAX_IDS {
        return Err(SessionError::Validation(vec![ValidationProblem {
            path: "/feature_ids".into(),
            code: "range".into(),
            message: format!(
                "at most {TILE_SELECTION_MAX_IDS} features at once, not {}",
                ids.len()
            ),
        }]));
    }
    Ok(ids)
}

/// `tile.selection.check` (#273).
fn selection_resolve(s: &mut Session, args: &mut Arguments) -> Result<Reply, SessionError> {
    let id = args.layer_id("layer_id")?;
    let snapshot_id = args.str("snapshot_id")?;
    let ids = selection_ids(args)?;
    let r = s.resolve_tile_features(&id, &snapshot_id, &ids)?;
    let summary = selection_summary(&r);
    Ok(Reply::value(result_json(&r)?, summary))
}

/// `tile.selection.set_view` (#273): one Undo step, or nothing when no
/// feature is current.
fn selection_zoom(s: &mut Session, args: &mut Arguments) -> Result<Reply, SessionError> {
    let id = args.layer_id("layer_id")?;
    let snapshot_id = args.str("snapshot_id")?;
    let ids = selection_ids(args)?;
    let r = s.zoom_to_tile_features(&id, &snapshot_id, &ids)?;
    let summary = if r.zoomed {
        format!("View fitted to {}", selection_summary(&r))
    } else {
        format!("View unchanged: {}", selection_summary(&r))
    };
    Ok(Reply::value(result_json(&r)?, summary))
}

/// `tile.table.query`'s rows when `limit` is not given, as `table.page.query`'s.
const TILE_DEFAULT_PAGE_ROWS: u32 = 20;

pub(super) const HANDLERS: &[(&str, Handler)] = &[
    ("tile.mvt.add", mvt_add),
    ("tile.pmtiles.describe", pmtiles_describe),
    ("tile.pmtiles.import", pmtiles_import),
    ("tile.xyz.add", xyz_add),
    ("tile.pmtiles_url.describe", pmtiles_url_describe),
    ("tile.status.describe", status_describe),
    ("tile.table.describe", table_describe),
    ("tile.table.query", table_query),
    ("tile.filter.check", filter_check),
    ("tile.selection.check", selection_resolve),
    ("tile.selection.set_view", selection_zoom),
];

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::super::data::tests::{
        assert_completed_job, call, denied, keyed, refused, success, without_id,
    };
    use crate::capabilities::conformance::{assert_inspect_matches, assert_reads_every_argument};
    use crate::capabilities::registry::result_json;
    use crate::invoke::InvokeRequest;
    use crate::{PmtilesSpec, Session, TileLayerSpec, TileUrl, VectorTileSpec, tiles_info};

    const XYZ: &str = "https://tiles.example/{z}/{x}/{y}.png";
    const MVT: &str = "https://tiles.example/{z}/{x}/{y}.mvt";

    fn kind(s: &Session, index: usize) -> Value {
        serde_json::to_value(&s.project().layers[index].kind).unwrap()
    }

    /// A tile source through `invoke` is the direct call: staged as a
    /// download (#322), one undo step, the same source; no tile is fetched
    /// (the URL's host does not exist).
    #[test]
    fn tile_xyz_add_matches_session_without_fetching() {
        let mut d = Session::new("Direct");
        let expected = d
            .add_tile_layer(TileLayerSpec {
                name: "Basemap".into(),
                url: XYZ.into(),
                min_zoom: 0,
                max_zoom: 19,
                tile_size: 256,
                subdomains: vec![],
                attribution: Some("© Fixture".into()),
            })
            .unwrap();
        let mut s = Session::new("Invoke");
        let args = json!({"url": XYZ, "name": "Basemap", "attribution": "© Fixture"});
        let staged = s.invoke(InvokeRequest::new("tile.xyz.add", args.clone()));
        assert_eq!(staged.name(), "needs_approval", "{}", staged.to_json());
        assert!(s.list_layers().is_empty());
        let (revision, result) = success(call(&mut s, "tile.xyz.add", args.clone()));
        assert_eq!(revision, 1);
        assert_eq!(
            without_id(result),
            without_id(result_json(&expected).unwrap())
        );
        assert_eq!(kind(&s, 0), kind(&d, 0));
        assert_eq!(s.project().view, d.project().view, "the view is kept");
        assert_eq!(s.take_change_events().len(), 1);
        // A keyed add is a job; its retry returns it and adds nothing.
        let (_, keyed_result) = success(keyed(&mut s, "tile.xyz.add", args.clone(), "t1"));
        let id = keyed_result["id"].as_str().unwrap().to_string();
        assert_completed_job(&mut s, "tile.xyz.add", &id);
        let revision = s.revision();
        let (again, existing) = success(keyed(&mut s, "tile.xyz.add", args, "t1"));
        assert_eq!(again, revision, "the retry commits nothing");
        assert_eq!(existing["layer_id"], json!(id));
        assert_eq!(existing["existing"], json!(true));
        assert!(existing["job_id"].is_string());
        assert_eq!(s.list_layers().len(), 2);
        assert_eq!(s.take_change_events().len(), 1, "the keyed add's only");
        s.undo().unwrap();
        assert_eq!(s.list_layers().len(), 1, "one undo step");
        let outcome = call(&mut s, "tile.xyz.add", json!({"url": XYZ, "max_zoom": 300}));
        refused(&outcome, "/max_zoom", "range");
        let outcome = call(&mut s, "tile.xyz.add", json!({"url": "file:///tmp/tiles"}));
        assert_eq!(outcome.name(), "validation_error", "{}", outcome.to_json());
        assert_reads_every_argument(
            &mut s,
            "tile.xyz.add",
            json!({"url": "https://{s}.tiles.example/{z}/{x}/{y}.png", "name": "Full",
                   "min_zoom": 2, "max_zoom": 12, "tile_size": 512, "subdomains": ["a", "b"],
                   "attribution": "© Full"}),
        );
        let full = s.project().layers[0].clone();
        let json = serde_json::to_value(&full.kind).unwrap().to_string();
        for part in ["512", "\"a\"", "© Full"] {
            assert!(json.contains(part), "{part}: {json}");
        }
    }

    #[test]
    fn tile_mvt_add_matches_session_without_fetching() {
        let mut d = Session::new("Direct");
        let expected = d
            .add_vector_tile_layer(VectorTileSpec {
                name: "Water".into(),
                url: TileUrl::Xyz(MVT.into()),
                source_layer: "water".into(),
                min_zoom: 0,
                max_zoom: 14,
                attribution: None,
            })
            .unwrap();
        let mut s = Session::new("Invoke");
        let args = json!({"url": MVT, "source_layer": "water", "name": "Water"});
        let staged = s.invoke(InvokeRequest::new("tile.mvt.add", args.clone()));
        assert_eq!(staged.name(), "needs_approval", "{}", staged.to_json());
        let (revision, result) = success(call(&mut s, "tile.mvt.add", args));
        assert_eq!(revision, 1);
        assert_eq!(
            without_id(result.clone()),
            without_id(result_json(&expected).unwrap())
        );
        assert_eq!(kind(&s, 0), kind(&d, 0));
        let id = result["id"].as_str().unwrap();
        assert_eq!(
            s.describe_layer(id).unwrap(),
            d.describe_layer(&expected.id).unwrap()
        );
        assert_eq!(s.take_change_events().len(), 1);
        s.undo().unwrap();
        assert!(s.list_layers().is_empty());
        // A retried key returns the recorded job and adds no second layer.
        let args = json!({"url": MVT, "source_layer": "water"});
        let (_, first) = success(keyed(&mut s, "tile.mvt.add", args.clone(), "m1"));
        let id = first["id"].as_str().unwrap().to_string();
        assert_completed_job(&mut s, "tile.mvt.add", &id);
        let label = s
            .job_list()
            .into_iter()
            .find(|j| j.idempotency_key.as_deref() == Some("m1"))
            .unwrap()
            .label;
        assert_eq!(
            label, "Add water",
            "an unnamed layer's job names its source layer"
        );
        let (_, existing) = success(keyed(&mut s, "tile.mvt.add", args, "m1"));
        assert_eq!(existing["layer_id"], json!(id));
        assert_eq!(existing["existing"], json!(true));
        assert_eq!(s.list_layers().len(), 1);
        s.undo().unwrap();
        assert!(s.list_layers().is_empty());
        let outcome = call(
            &mut s,
            "tile.mvt.add",
            json!({"url": MVT, "source_layer": "water", "min_zoom": 9, "max_zoom": 3}),
        );
        assert_eq!(outcome.name(), "failed", "{}", outcome.to_json());
        assert!(s.list_layers().is_empty());
        assert_reads_every_argument(
            &mut s,
            "tile.mvt.add",
            json!({"url": MVT, "source_layer": "roads", "name": "Roads", "min_zoom": 1,
                   "max_zoom": 10, "attribution": "© Roads"}),
        );
    }

    #[test]
    fn tile_pmtiles_import_matches_session_and_retries_by_key() {
        let dir = tempfile::tempdir().unwrap();
        let path = crate::pmtiles::tests::archive(dir.path());
        let mut d = Session::new("Direct");
        let expected = d
            .add_pmtiles(
                &path,
                PmtilesSpec {
                    all_layers: true,
                    ..PmtilesSpec::default()
                },
            )
            .unwrap();
        let mut s = Session::new("Invoke");
        let args = json!({"path_or_url": path, "all_layers": true});
        let staged = s.invoke(InvokeRequest::new("tile.pmtiles.import", args.clone()));
        assert_eq!(staged.name(), "needs_approval", "{}", staged.to_json());
        let (revision, result) = success(keyed(&mut s, "tile.pmtiles.import", args.clone(), "p1"));
        assert_eq!(revision, 1);
        assert_eq!(
            without_id(result.clone()),
            without_id(result_json(&expected).unwrap())
        );
        let id = result["id"].as_str().unwrap().to_string();
        assert_eq!(s.project().layers[0].children().unwrap().len(), 2);
        assert_eq!(s.take_change_events().len(), 1);
        assert_completed_job(&mut s, "tile.pmtiles.import", &id);
        let (again, existing) = success(keyed(&mut s, "tile.pmtiles.import", args, "p1"));
        assert_eq!(again, 1);
        assert_eq!(existing["layer_id"], json!(id));
        assert_eq!(s.list_layers().len(), 3, "the group and its two layers");
        s.undo().unwrap();
        assert!(s.list_layers().is_empty(), "one undo step");
        let outcome = call(
            &mut s,
            "tile.pmtiles.import",
            json!({"path_or_url": path, "source_layer": "missing"}),
        );
        assert_eq!(outcome.name(), "failed", "{}", outcome.to_json());
        assert_reads_every_argument(
            &mut s,
            "tile.pmtiles.import",
            json!({"path_or_url": path, "source_layer": "water", "all_layers": false,
                   "name": "Water", "min_zoom": 0, "max_zoom": 3, "attribution": "© Water"}),
        );
        assert_eq!(s.list_layers()[0].attribution.as_deref(), Some("© Water"));
    }

    #[test]
    fn tile_pmtiles_describe_matches_tiles_info() {
        let dir = tempfile::tempdir().unwrap();
        let path = crate::pmtiles::tests::archive(dir.path());
        let mut s = Session::new("Describe");
        let direct = result_json(&tiles_info(&path).unwrap()).unwrap();
        assert_eq!(direct["vector_layers"][0]["id"], "water");
        assert_inspect_matches(
            &mut s,
            "tile.pmtiles.describe",
            json!({"path_or_url": path}),
            direct,
        );
        assert_reads_every_argument(
            &mut s,
            "tile.pmtiles.describe",
            json!({"path_or_url": path}),
        );
    }

    /// A remote archive is not inspected: describing it would reach a host
    /// the agent chose without `policy.download`. The refusal comes before
    /// any request, which a loopback server counts.
    #[test]
    fn tile_pmtiles_describe_refuses_remote_archives_without_fetching() {
        if std::net::TcpListener::bind("127.0.0.1:0").is_err() {
            eprintln!(
                "skipped tile_pmtiles_describe_refuses_remote_archives_without_fetching: \
                 no loopback socket"
            );
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let bytes = std::fs::read(crate::pmtiles::tests::archive(dir.path())).unwrap();
        let hits = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counter = hits.clone();
        let server = carto_testkit::tiles::TileServer::start(move |_| {
            counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Some(("application/octet-stream", bytes.clone()))
        });
        let mut s = Session::new("Describe");
        for location in [
            server.url("/small-map.pmtiles?secret=exfiltrated"),
            "/vsicurl/https://example.invalid/x.pmtiles".to_string(),
        ] {
            let outcome = call(
                &mut s,
                "tile.pmtiles.describe",
                json!({"path_or_url": location}),
            );
            let message = refused(&outcome, "/path_or_url", "format");
            assert!(message.contains("tile.pmtiles.import"), "{message}");
        }
        assert_eq!(
            hits.load(std::sync::atomic::Ordering::SeqCst),
            0,
            "nothing fetched"
        );
    }

    /// A retried import answers from its job without reading the archive
    /// again: a moved file is no failure, and a server gets no request.
    #[test]
    fn tile_pmtiles_import_retry_reads_nothing_again() {
        let dir = tempfile::tempdir().unwrap();
        let path = crate::pmtiles::tests::archive(dir.path());
        let mut s = Session::new("Retry");
        let args = json!({"path_or_url": path, "source_layer": "water"});
        let (_, first) = success(keyed(&mut s, "tile.pmtiles.import", args.clone(), "l1"));
        let id = first["id"].as_str().unwrap().to_string();
        let bytes = std::fs::read(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        let (_, existing) = success(keyed(&mut s, "tile.pmtiles.import", args.clone(), "l1"));
        assert_eq!(existing["layer_id"], json!(id));
        assert_eq!(existing["existing"], json!(true));
        let outcome = keyed(&mut s, "tile.pmtiles.import", args, "l2");
        assert_eq!(outcome.name(), "failed", "a new key reads the file");
        assert_eq!(s.list_layers().len(), 1);

        if std::net::TcpListener::bind("127.0.0.1:0").is_err() {
            eprintln!("skipped tile_pmtiles_import_retry_reads_nothing_again: no loopback socket");
            return;
        }
        let hits = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counter = hits.clone();
        let server = carto_testkit::tiles::TileServer::start(move |path| {
            counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            path.starts_with("/retry.pmtiles")
                .then(|| ("application/octet-stream", bytes.clone()))
        });
        let args = json!({"path_or_url": server.url("/retry.pmtiles"), "source_layer": "water"});
        success(keyed(&mut s, "tile.pmtiles.import", args.clone(), "r1"));
        let read = hits.load(std::sync::atomic::Ordering::SeqCst);
        assert!(read > 0);
        let (_, existing) = success(keyed(&mut s, "tile.pmtiles.import", args, "r1"));
        assert_eq!(existing["existing"], json!(true));
        assert_eq!(hits.load(std::sync::atomic::Ordering::SeqCst), read);
        assert_eq!(s.list_layers().len(), 2);
    }

    const URL_DESCRIBE: &str = "tile.pmtiles_url.describe";

    /// A loopback server answering every request with the test archive,
    /// and the count of the requests it got; `None` (and a skip message)
    /// where no loopback socket can be bound.
    fn counted_archive_server(
        test: &str,
        dir: &std::path::Path,
    ) -> Option<(
        carto_testkit::tiles::TileServer,
        std::sync::Arc<std::sync::atomic::AtomicUsize>,
    )> {
        if std::net::TcpListener::bind("127.0.0.1:0").is_err() {
            eprintln!("skipped {test}: no loopback socket");
            return None;
        }
        let bytes = std::fs::read(crate::pmtiles::tests::archive(dir)).unwrap();
        let hits = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counter = hits.clone();
        let server = carto_testkit::tiles::TileServer::start(move |_| {
            counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Some(("application/octet-stream", bytes.clone()))
        });
        Some((server, hits))
    }

    /// Once approved, the remote inspection (#616) is the direct
    /// `tiles_info` read of the same URL: the same `PmtilesInfo`, no commit
    /// and no change event.
    #[test]
    fn tile_pmtiles_url_describe_matches_tiles_info_after_approval() {
        let dir = tempfile::tempdir().unwrap();
        let Some((server, _hits)) = counted_archive_server(
            "tile_pmtiles_url_describe_matches_tiles_info_after_approval",
            dir.path(),
        ) else {
            return;
        };
        let url = server.url("/remote.pmtiles");
        let direct = result_json(&tiles_info(&url).unwrap()).unwrap();
        assert_eq!(direct["vector_layers"][0]["id"], "water");
        let mut s = Session::new("Remote");
        // Granting the staged approval is part of the helper; GDAL's
        // vsicurl cache may answer the second read, so hits are not compared.
        assert_inspect_matches(&mut s, URL_DESCRIBE, json!({"url": url}), direct);
        assert_reads_every_argument(&mut s, URL_DESCRIBE, json!({"url": url}));
    }

    /// The remote inspection needs the network, so it asks first
    /// (`policy.download`, the URL as destination), its grant fits that URL
    /// only, a preview scope without it refuses it, and anything but an
    /// http(s) URL is refused by the schema. None of these reach the
    /// server, change the document or emit an event.
    #[test]
    fn tile_pmtiles_url_describe_unapproved_calls_make_no_request() {
        use crate::invoke::Outcome;
        use crate::policy::{Decision, Rule, rule_for};

        let dir = tempfile::tempdir().unwrap();
        let Some((server, hits)) = counted_archive_server(
            "tile_pmtiles_url_describe_unapproved_calls_make_no_request",
            dir.path(),
        ) else {
            return;
        };
        let url = server.url("/a.pmtiles");
        let mut s = Session::new("Unapproved");
        s.take_change_events();
        let revision = s.revision();
        let request = InvokeRequest::new(URL_DESCRIBE, json!({"url": url}));

        // (a) An unapproved call is staged, not run.
        let staged = s.invoke(request.clone());
        let approval_id = match &staged {
            Outcome::NeedsApproval {
                approval_id,
                effect,
                scope,
            } => {
                assert_eq!(*effect, crate::capabilities::Effect::Inspect);
                assert_eq!(scope, URL_DESCRIBE);
                approval_id.clone()
            }
            other => panic!("not staged: {}", other.to_json()),
        };
        // (b) The check names the download and its destination.
        match s.policy_check(&request) {
            Ok(Decision::NeedsApproval {
                reason_code,
                destination,
                estimated_bytes,
                ..
            }) => {
                assert_eq!(reason_code, "policy.download");
                assert_eq!(destination.as_deref(), Some(url.as_str()));
                assert_eq!(estimated_bytes, None, "no size is made up");
            }
            other => panic!("not an approval: {other:?}"),
        }
        // (c) From the network prerequisite; the local row is still allowed.
        let row = |id| crate::capabilities::find(id).unwrap();
        assert_eq!(
            rule_for(row(URL_DESCRIBE)),
            Rule::Approve {
                reason_code: "policy.download"
            }
        );
        assert_eq!(rule_for(row("tile.pmtiles.describe")), Rule::Allow);
        // (d) An approval nobody granted.
        let forged = InvokeRequest {
            approval_id: Some("approval-forged".into()),
            ..request.clone()
        };
        denied(&s.invoke(forged), "policy.approval_unknown");
        // (e) A grant for URL A does not reach URL B.
        s.grant_approval(&approval_id).unwrap();
        let other = InvokeRequest {
            approval_id: Some(approval_id),
            ..InvokeRequest::new(URL_DESCRIBE, json!({"url": server.url("/b.pmtiles")}))
        };
        denied(&s.invoke(other), "policy.approval_mismatch");
        // (f) Outside a preview scope that does not list the row.
        let scoped = s
            .begin_agent_run_scoped(
                &s.document_id().to_string(),
                Some(vec!["layer.tree.list".into()]),
                false,
            )
            .unwrap();
        let outcome = s.invoke_agent_controlled(&scoped, request.clone());
        assert!(
            matches!(&outcome, Outcome::Unavailable { state, .. } if state == "outside-interactive-preview"),
            "{}",
            outcome.to_json()
        );
        // (g) Only an http(s) URL, refused before the policy.
        for location in [
            "file:///tmp/x.pmtiles",
            "/vsicurl/https://example.invalid/x.pmtiles",
        ] {
            let outcome = s.invoke(InvokeRequest::new(URL_DESCRIBE, json!({"url": location})));
            refused(&outcome, "/url", "format");
        }
        // (h) Nothing reached the server or the document.
        assert_eq!(
            hits.load(std::sync::atomic::Ordering::SeqCst),
            0,
            "nothing fetched"
        );
        assert_eq!(s.revision(), revision);
        assert!(s.take_change_events().is_empty());

        // An approved URL with a control character is refused as a format
        // problem, before any read.
        let outcome = call(&mut s, URL_DESCRIBE, json!({"url": format!("{url}\n")}));
        refused(&outcome, "/url", "format");
        assert_eq!(hits.load(std::sync::atomic::Ordering::SeqCst), 0);

        // An approved read of a closed port fails, promptly, and commits
        // nothing.
        let port = {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            listener.local_addr().unwrap().port()
        };
        let closed = format!("http://127.0.0.1:{port}/closed.pmtiles");
        let started = std::time::Instant::now();
        let outcome = call(&mut s, URL_DESCRIBE, json!({"url": closed}));
        assert_eq!(outcome.name(), "failed", "{}", outcome.to_json());
        assert!(
            started.elapsed() < std::time::Duration::from_secs(60),
            "the failure does not hang"
        );
        assert_eq!(s.revision(), revision);
        assert!(s.take_change_events().is_empty());
    }
}
