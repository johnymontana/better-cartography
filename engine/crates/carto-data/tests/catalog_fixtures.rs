//! The M4 catalog fixture pack (#335) opened through the engine's own
//! readers: GDAL must find the counts, CRS, extents, nodata and units the
//! manifest records as literals. A fixture that decodes differently from
//! its design fails here, before any provider test relies on it.
use std::path::{Path, PathBuf};

use carto_data::tiles::decode_mvt;
use carto_data::{raster_info, transform_points, vector_info};
use carto_testkit::catalog::fixtures::{self, FixtureEntry, manifest};
use gdal::Dataset;
use gdal::vector::LayerAccess;

/// A private copy, so GDAL can never write a sidecar into `testdata`.
fn copy(dir: &Path, name: &str) -> PathBuf {
    let path = dir.join(name.replace('/', "_"));
    std::fs::write(&path, fixtures::read(name)).unwrap();
    path
}

fn entry(name: &str) -> FixtureEntry {
    manifest().outputs[name].clone()
}

fn assert_extent(name: &str, got: [f64; 4], want: [f64; 4], tolerance: f64) {
    for (g, w) in got.iter().zip(want) {
        assert!(
            (g - w).abs() <= tolerance,
            "{name}: extent {got:?}, manifest {want:?}"
        );
    }
}

fn ogr_extent(path: &Path) -> [f64; 4] {
    let ds = Dataset::open(path).unwrap();
    let layer = ds.layer(0).unwrap();
    let e = layer.get_extent().unwrap();
    [e.MinX, e.MinY, e.MaxX, e.MaxY]
}

#[test]
fn geojson_fixtures_decode_to_the_manifest_counts_crs_and_extents() {
    let dir = tempfile::tempdir().unwrap();
    for name in [
        "vector/places-v1.geojson",
        "vector/places-v2.geojson",
        "vector/dateline.geojson",
        "aoi/polygon.geojson",
        "aoi/dateline.geojson",
        "pages/page-1.json",
        "pages/page-2.json",
        "pages/page-3.json",
    ] {
        let entry = entry(name);
        let path = copy(dir.path(), name);
        let info = vector_info(&path).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(info.driver, "GeoJSON", "{name}");
        assert_eq!(info.layers.len(), 1, "{name}");
        let layer = &info.layers[0];
        assert_eq!(
            Some(layer.feature_count),
            entry.expected.feature_count,
            "{name}"
        );
        assert_eq!(
            layer.crs.as_ref().map(|c| c.to_auth_string()),
            entry.crs,
            "{name}"
        );
        assert_extent(
            name,
            ogr_extent(&path),
            entry.expected.extent.unwrap(),
            1e-9,
        );
    }
}

#[test]
fn provider_ids_survive_decoding_with_duplicates_and_gaps() {
    let dir = tempfile::tempdir().unwrap();
    for name in ["vector/places-v1.geojson", "vector/places-v2.geojson"] {
        let expected = entry(name).expected;
        let path = copy(dir.path(), name);
        let ds = Dataset::open(&path).unwrap();
        let mut layer = ds.layer(0).unwrap();
        // GDAL moves a string `id` into the `id` field; a feature without
        // one leaves the field unset, which reads as empty.
        let ids: Vec<Option<String>> = layer
            .features()
            .map(|f| {
                let index = f.field_index("id").ok()?;
                f.field_as_string(index)
                    .ok()
                    .flatten()
                    .filter(|id| !id.is_empty())
            })
            .collect();
        let present: Vec<&String> = ids.iter().flatten().collect();
        let missing = ids.len() - present.len();
        let mut unique = present.clone();
        unique.sort();
        unique.dedup();
        let duplicates: Vec<String> = unique
            .iter()
            .filter(|id| present.iter().filter(|p| p == id).count() > 1)
            .map(|id| id.to_string())
            .collect();
        assert_eq!(Some(missing as u64), expected.missing_id_count, "{name}");
        assert_eq!(Some(unique.len() as u64), expected.unique_ids, "{name}");
        assert_eq!(duplicates, expected.duplicate_ids, "{name}");
    }
}

#[test]
fn mixed_crs_tables_hold_the_same_places_in_degrees_and_metres() {
    let dir = tempfile::tempdir().unwrap();
    let read = |name: &str| {
        let path = copy(dir.path(), name);
        let info = vector_info(&path).unwrap();
        assert_eq!(info.driver, "CSV", "{name}");
        // The CRS is not in the file: that is the mixed-CRS hazard. The
        // manifest declares it, and an importer must be told.
        assert_eq!(info.layers[0].crs, None, "{name}");
        assert_eq!(
            Some(info.layers[0].feature_count),
            entry(name).expected.feature_count
        );
        let text = String::from_utf8(fixtures::read(name)).unwrap();
        let mut lines = text.lines();
        let header: Vec<String> = lines.next().unwrap().split(',').map(String::from).collect();
        let points: Vec<[f64; 2]> = lines
            .map(|l| {
                let row: Vec<&str> = l.split(',').collect();
                [row[2].parse().unwrap(), row[3].parse().unwrap()]
            })
            .collect();
        (header, points)
    };
    let (degrees_header, degrees) = read("vector/mixed-crs/places-4326.csv");
    let (metres_header, metres) = read("vector/mixed-crs/places-3857.csv");
    assert_eq!(degrees_header, ["id", "name", "lon", "lat"]);
    assert_eq!(metres_header, ["id", "name", "x", "y"]);
    assert_eq!(
        entry("vector/mixed-crs/places-4326.csv")
            .axis_order
            .as_deref(),
        Some("lon_lat")
    );
    assert_eq!(
        entry("vector/mixed-crs/places-3857.csv")
            .axis_order
            .as_deref(),
        Some("x_y")
    );
    let projected = transform_points(&degrees, "EPSG:4326", "EPSG:3857");
    for (p, m) in projected.iter().zip(&metres) {
        let p = p.expect("projects");
        assert!(
            (p[0] - m[0]).abs() < 0.01 && (p[1] - m[1]).abs() < 0.01,
            "{p:?} vs {m:?}"
        );
    }
    let extent = |points: &[[f64; 2]]| {
        let xs = points.iter().map(|p| p[0]);
        let ys = points.iter().map(|p| p[1]);
        [
            xs.clone().fold(f64::MAX, f64::min),
            ys.clone().fold(f64::MAX, f64::min),
            xs.fold(f64::MIN, f64::max),
            ys.fold(f64::MIN, f64::max),
        ]
    };
    for (name, points) in [
        ("vector/mixed-crs/places-4326.csv", &degrees),
        ("vector/mixed-crs/places-3857.csv", &metres),
    ] {
        assert_extent(
            name,
            extent(points),
            entry(name).expected.extent.unwrap(),
            1e-9,
        );
    }
}

#[test]
fn dem_fixtures_carry_crs_extent_nodata_and_vertical_unit() {
    let dir = tempfile::tempdir().unwrap();
    for (name, epsg) in [
        ("raster/dem-nodata.tif", 4326),
        ("raster/dem-3857-ft.tif", 3857),
    ] {
        let entry = entry(name);
        let path = copy(dir.path(), name);
        let info = raster_info(&path).unwrap();
        assert_eq!(info.driver, "GTiff", "{name}");
        assert_eq!((info.width, info.height, info.bands), (8, 8, 1), "{name}");
        assert_eq!(info.band_type.as_deref(), Some("Float32"), "{name}");
        let gt = info.geo_transform.unwrap();
        let extent = [
            gt[0],
            gt[3] + gt[5] * info.height as f64,
            gt[0] + gt[1] * info.width as f64,
            gt[3],
        ];
        assert_extent(name, extent, entry.expected.extent.unwrap(), 1e-9);
        assert_eq!(entry.crs.as_deref(), Some(format!("EPSG:{epsg}").as_str()));
        let ds = Dataset::open(&path).unwrap();
        let srs = ds.spatial_ref().unwrap();
        assert_eq!(srs.auth_code().ok(), Some(epsg), "{name}");
        let band = ds.rasterband(1).unwrap();
        assert_eq!(band.no_data_value(), entry.expected.nodata, "{name}");
        assert_eq!(
            Some(band.unit()),
            entry.expected.vertical_unit.clone(),
            "{name}"
        );
        let values = band.read_band_as::<f32>().unwrap().data().to_vec();
        let nodata = entry.expected.nodata.map(|n| n as f32);
        let valid: Vec<f32> = values
            .iter()
            .copied()
            .filter(|v| Some(*v) != nodata)
            .collect();
        let nodata_count = (values.len() - valid.len()) as u64;
        assert_eq!(
            serde_json::json!(nodata_count),
            entry.expected.other["nodata_count"],
            "{name}"
        );
        let range = [
            valid.iter().copied().fold(f32::MAX, f32::min) as f64,
            valid.iter().copied().fold(f32::MIN, f32::max) as f64,
        ];
        assert_eq!(
            serde_json::json!(range),
            entry.expected.other["value_range"],
            "{name}"
        );
    }
}

#[test]
fn terrarium_tiles_decode_to_their_literal_heights() {
    let dir = tempfile::tempdir().unwrap();
    let names: Vec<String> = manifest()
        .outputs
        .into_keys()
        .filter(|n| n.starts_with("tiles/terrarium/"))
        .collect();
    assert_eq!(names.len(), 6, "two z1 tiles and four overlapping z2 tiles");
    for name in names {
        let entry = entry(&name);
        let path = copy(dir.path(), &name);
        let info = raster_info(&path).unwrap();
        assert_eq!(info.driver, "PNG", "{name}");
        assert_eq!((info.width, info.height, info.bands), (16, 16, 3), "{name}");
        let ds = Dataset::open(&path).unwrap();
        let channel = |b: usize| {
            ds.rasterband(b)
                .unwrap()
                .read_band_as::<u8>()
                .unwrap()
                .data()
                .to_vec()
        };
        let (r, g, b) = (channel(1), channel(2), channel(3));
        let heights: Vec<f64> = (0..r.len())
            .map(|i| f64::from(r[i]) * 256.0 + f64::from(g[i]) + f64::from(b[i]) / 256.0 - 32768.0)
            .collect();
        let range = [
            heights.iter().copied().fold(f64::MAX, f64::min),
            heights.iter().copied().fold(f64::MIN, f64::max),
        ];
        assert_eq!(
            serde_json::json!(range),
            entry.expected.other["value_range"],
            "{name}"
        );
        // The tile's footprint, from its z/x/y, is the manifest extent.
        let parts: Vec<u32> = name
            .trim_start_matches("tiles/terrarium/")
            .trim_end_matches(".png")
            .split('/')
            .map(|p| p.parse().unwrap())
            .collect();
        let bounds = carto_data::tiles::TileCoord::new(parts[0] as u8, parts[1], parts[2])
            .unwrap()
            .bounds();
        assert_extent(
            &name,
            [bounds.min_x, bounds.min_y, bounds.max_x, bounds.max_y],
            entry.expected.extent.unwrap(),
            1e-6,
        );
    }
}

#[test]
fn the_vector_tile_decodes_through_the_engine_mvt_reader() {
    let name = "tiles/vector/0/0/0.mvt";
    let entry = entry(name);
    let features = decode_mvt(&fixtures::read(name), 0, 0, 0).unwrap();
    assert_eq!(Some(features.len() as u64), entry.expected.feature_count);
    let ids: Vec<&str> = features
        .iter()
        .map(|f| f.properties["provider_id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, ["T1", "T2", "T3"]);
    assert!(features.iter().all(|f| f.source_layer == "places"));
    // decode_mvt writes EPSG:3857 metres, the manifest's CRS for the tile:
    // its points span the manifest extent. Each is little-endian WKB
    // Point: byte order, type 1, x, y.
    assert_eq!(entry.crs.as_deref(), Some("EPSG:3857"));
    let points: Vec<[f64; 2]> = features
        .iter()
        .map(|f| {
            let g = &f.geometry;
            assert_eq!(&g[..5], &[1, 1, 0, 0, 0], "WKB point");
            let x = f64::from_le_bytes(g[5..13].try_into().unwrap());
            let y = f64::from_le_bytes(g[13..21].try_into().unwrap());
            [x, y]
        })
        .collect();
    let extent = [
        points.iter().map(|p| p[0]).fold(f64::MAX, f64::min),
        points.iter().map(|p| p[1]).fold(f64::MAX, f64::min),
        points.iter().map(|p| p[0]).fold(f64::MIN, f64::max),
        points.iter().map(|p| p[1]).fold(f64::MIN, f64::max),
    ];
    assert_extent(name, extent, entry.expected.extent.unwrap(), 1e-6);
    // GDAL's MVT driver reads the same three points in the same extent; it
    // georeferences a tile from its `z/x/y.mvt` path, so the copy keeps it.
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("0/0/0.mvt");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, fixtures::read(name)).unwrap();
    let info = vector_info(&path).unwrap();
    assert_eq!(info.driver, "MVT");
    assert_eq!(
        Some(info.layers[0].feature_count),
        entry.expected.feature_count
    );
    assert_eq!(
        info.layers[0].crs.as_ref().map(|c| c.to_auth_string()),
        entry.crs
    );
    assert_extent(
        name,
        ogr_extent(&path),
        entry.expected.extent.unwrap(),
        1e-6,
    );
}

/// The Overture-shaped GeoParquet parts (#340) decode through DuckDB's own
/// Parquet reader (GDAL has no Parquet driver here): the manifest's row
/// groups, ids, extent and a GEOMETRY column from the `geo` metadata.
#[test]
fn overture_parts_decode_through_read_parquet_with_two_row_groups() {
    let dir = tempfile::tempdir().unwrap();
    let db = carto_data::Database::open_in_memory().unwrap();
    for (name, groups) in [
        ("vector/overture/part-0.parquet", 2),
        ("vector/overture/part-1.parquet", 1),
    ] {
        let entry = entry(name);
        let path = dir.path().join(name.replace('/', "_"));
        std::fs::write(&path, fixtures::read(name)).unwrap();
        let p = format!("'{}'", path.display());
        let conn = db.conn();
        let rows: Vec<(i64, i64)> = conn
            .prepare(&format!(
                "SELECT DISTINCT row_group_id, row_group_num_rows FROM parquet_metadata({p}) ORDER BY 1"
            ))
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        let expected = entry.expected.other["row_groups"].as_array().unwrap();
        assert_eq!(rows.len(), groups, "{name}");
        for ((_, n), want) in rows.iter().zip(expected) {
            assert_eq!(*n as u64, want["rows"].as_u64().unwrap(), "{name}");
        }
        let geometry_type: String = conn
            .query_row(
                &format!("SELECT typeof(geometry) FROM read_parquet({p}) LIMIT 1"),
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(
            geometry_type.starts_with("GEOMETRY"),
            "{name}: {geometry_type}"
        );
        let (count, unique, w, s, e, n): (i64, i64, f64, f64, f64, f64) = conn
            .query_row(
                &format!(
                    "SELECT count(*), count(DISTINCT id), min(ST_X(geometry)), min(ST_Y(geometry)), \
                     max(ST_X(geometry)), max(ST_Y(geometry)) FROM read_parquet({p})"
                ),
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)),
            )
            .unwrap();
        assert_eq!(Some(count as u64), entry.expected.feature_count, "{name}");
        assert_eq!(Some(unique as u64), entry.expected.unique_ids, "{name}");
        assert_extent(name, [w, s, e, n], entry.expected.extent.unwrap(), 1e-9);
    }
}
