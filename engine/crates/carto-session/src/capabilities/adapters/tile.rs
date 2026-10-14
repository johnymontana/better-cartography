//! `tile.*` (#505): XYZ basemaps, MVT layers and PMTiles archives.
//!
//! Every add is an inline import job keyed by the call's idempotency key
//! (ADR 0012 #535), so a retried call adds no second layer. Adding an XYZ
//! or MVT source contacts no server (its tiles are fetched for the view
//! drawn); a PMTiles archive's header is read first, and only for a key
//! no job has.

use super::data::{imported, job_request, retried};
use crate::capabilities::registry::{Arguments, Handler, Reply, result_json};
use crate::{
    PmtilesSpec, Session, SessionError, TileLayerSpec, TileUrl, VectorTileSpec, prepare_pmtiles,
    tiles_info,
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
    let info = tiles_info(&path_or_url)?;
    let summary = format!(
        "{:?} tiles, zoom {}–{}, {} vector layer(s)",
        info.tile_type,
        info.min_zoom,
        info.max_zoom,
        info.vector_layers.len()
    );
    Ok(Reply::value(result_json(&info)?, summary))
}

pub(super) const HANDLERS: &[(&str, Handler)] = &[
    ("tile.mvt.add", mvt_add),
    ("tile.pmtiles.describe", pmtiles_describe),
    ("tile.pmtiles.import", pmtiles_import),
    ("tile.xyz.add", xyz_add),
];

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::super::data::tests::{
        assert_completed_job, call, keyed, refused, success, without_id,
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
}
