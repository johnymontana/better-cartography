//! tetons-fixture-pack@1 through `Session`: the same steps, in the same order,
//! as `docs/qa/tetons-fixture/recipe.sh` runs through the CLI.
#![allow(dead_code)] // The golden test and the example each use part of it.

use std::path::{Path, PathBuf};

use carto_session::map_export::{
    ExportCommitState, MapExportControl, MapExportFormat, MapExportOptions, MapExportResult,
};
use carto_session::terrain::{TerrainImportSpec, TerrainReadControl};
use carto_session::{
    Bbox, ExportSize, LabelOverride, RasterExportOptions, Session, SessionError, SvgExportOptions,
    SvgUnit, TableQuery,
};

pub const WIDTH: u32 = 800;
pub const HEIGHT: u32 = 1000;
pub const LAYERS: [(&str, &str); 4] = [
    ("Relief", "terrain"),
    ("Lakes", "vector"),
    ("Rivers", "vector"),
    ("Towns", "vector"),
];
pub const GOLDEN: &str = "tetons-relief";
pub const SKIP: &str =
    "skipped tetons map: run `python3 testdata/tetons/fetch.py --fetch tetons-n44w111`";
const PRESET: &str = "swiss-generalization-v1-100000";
/// Where recipe.sh pins the Colter Bay Village label (EPSG:4326, the layer's
/// CRS): automatic placement finds no room for it beside Jackson Lake.
const COLTER_BAY_LABEL: [f64; 2] = [-110.603, 43.9055];

fn repo() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../..")
}

/// The fetched 1800 × 1800 Float32 DEM window (gitignored).
pub fn dem_path() -> PathBuf {
    repo().join("testdata/downloads/tetons/tetons-n44w111.tif")
}

/// The committed golden directory shared with the other rendering goldens.
pub fn golden_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../carto-render/tests/golden")
}

fn other(error: impl std::fmt::Display) -> SessionError {
    SessionError::Other(error.to_string())
}

fn layer_id(session: &Session, name: &str) -> Result<String, SessionError> {
    session
        .list_layers()
        .into_iter()
        .find(|layer| layer.name == name)
        .map(|layer| layer.id)
        .ok_or_else(|| other(format!("no layer called {name}")))
}

/// The labelled Swiss-style relief map, or `None` when the DEM window has not
/// been fetched. Vectors come from the committed subsets in testdata/tetons.
pub fn build() -> Result<Option<Session>, SessionError> {
    let dem = dem_path();
    if !dem.is_file() {
        return Ok(None);
    }
    let docs = repo().join("docs/qa/tetons-fixture");
    let pack = repo().join("testdata/tetons");
    let dem = dem.canonicalize().map_err(other)?;
    let spec = include_str!("../../../../../docs/qa/tetons-fixture/terrain-import.json.in")
        .replace(
            "@DEM@",
            dem.to_str().ok_or_else(|| other("DEM path is not UTF-8"))?,
        );
    let spec: TerrainImportSpec = serde_json::from_str(&spec).map_err(other)?;

    let mut session = Session::new("Tetons relief");
    session.set_crs("EPSG:26912")?;
    let prepared = session
        .snapshot_terrain_import(spec, TerrainReadControl::new(128 * 1024 * 1024)?)?
        .prepare()?;
    let relief = session.commit_terrain_import(prepared, "Relief")?.id;
    session.apply_builtin_terrain_preset(&relief, PRESET)?;
    let diagnostics = Session::validate_terrain_document(&session.terrain_document(&relief)?);
    if !diagnostics.is_empty() {
        return Err(other(format!("terrain document invalid: {diagnostics:?}")));
    }
    session.import_vector(&pack.join("lakes.geojson"), Some("Lakes"))?;
    let rivers = session
        .import_vector(&pack.join("rivers.geojson"), Some("Rivers"))?
        .id;
    session.set_style_json(
        &rivers,
        &std::fs::read_to_string(docs.join("rivers-style.json")).map_err(other)?,
    )?;
    let towns = session
        .import_vector(&pack.join("towns.geojson"), Some("Towns"))?
        .id;
    let colter = session.query_table(
        &towns,
        &TableQuery {
            filter: Some("name = 'Colter Bay Village'".into()),
            ..TableQuery::default()
        },
    )?;
    let feature = colter
        .rows
        .first()
        .ok_or_else(|| other("Colter Bay Village is missing from towns.geojson"))?
        .feature_id;
    session.set_label_override(
        &towns,
        feature,
        LabelOverride {
            position: Some(COLTER_BAY_LABEL),
            ..LabelOverride::default()
        },
    )?;
    for (index, (name, _)) in LAYERS.iter().enumerate() {
        let id = layer_id(&session, name)?;
        session.move_layer(&id, None, index)?;
    }
    session.zoom_to_all()?;
    Ok(Some(session))
}

/// Export the current view through the shared terrain-aware map export, as
/// `carto export` does (Session::render_png has no terrain scene source).
pub fn export(session: &Session, path: &Path, svg: bool) -> Result<MapExportResult, SessionError> {
    let extent: Option<Bbox> = None;
    let options = if svg {
        MapExportOptions {
            size: MapExportOptions::svg_scene_size(WIDTH, HEIGHT, 72., SvgUnit::Px),
            extent,
            format: MapExportFormat::Svg(SvgExportOptions {
                illustrator: true,
                ..Default::default()
            }),
            terrain_layer: None,
        }
    } else {
        MapExportOptions::from(RasterExportOptions {
            size: ExportSize::Pixels {
                width: WIDTH,
                height: HEIGHT,
                dpi: 72.,
            },
            ..RasterExportOptions::default()
        })
    };
    let control = MapExportControl::new()?;
    let prepared = session.capture_map_export(options, &control)?.prepare()?;
    let written = session
        .finish_map_export(prepared)?
        .run(path, &mut |_| true);
    if written.publication.state != ExportCommitState::Committed {
        return Err(other(format!(
            "export was not committed: {:?}",
            written.publication.diagnostic
        )));
    }
    Ok(written)
}
