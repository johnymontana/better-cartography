//! The committed catalog fixture pack, `testdata/catalog-fixtures`, and its
//! manifest. `scripts/catalog-fixtures.py` generates both; the expected
//! facts in the manifest are literals in that script, never read back from
//! the output, so a test that compares a provider's result with
//! [`Expected`] compares it with what the fixture was designed to hold.
//!
//! [`read`] verifies a file's sha256 against the manifest before returning
//! it, so a fixture edited by hand (or by an `UPDATE_GOLDEN` habit, which
//! does not apply here) fails loudly instead of approving new behaviour.
use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::Deserialize;

use super::server::sha256_hex;

/// The same synthetic, anonymous layer for CLI, FFI and acquisition.
pub fn arcgis(server: &super::server::FaultServer, kind: &str) -> String {
    let root = format!("/trails/{kind}/0");
    let doc: serde_json::Value = serde_json::from_str(include_str!(
        "../../../../../testdata/catalog-arcgis/replay.json"
    ))
    .unwrap();
    for (path, reply) in doc.as_object().unwrap() {
        server.set_resource(
            &format!("{root}{path}"),
            super::server::Resource::new(
                serde_json::to_vec(reply).unwrap(),
                "\"arcgis\"",
                "application/json",
            ),
        );
    }
    server.url(&root)
}

/// Synthetic USGS and USFWS pages keyed by exact request path and query.
pub fn water_pages() -> serde_json::Value {
    serde_json::from_str(include_str!("../../../../../testdata/water/pages.json")).unwrap()
}
/// Register the same query-bound pages for CLI, FFI and session tests.
pub fn serve_water(server: &super::server::FaultServer) {
    for (route, page) in water_pages().as_object().unwrap() {
        server.set_resource(
            route,
            super::server::Resource::new(
                serde_json::to_vec(page).unwrap(),
                "\"simulated\"",
                "application/geo+json",
            ),
        );
    }
}

/// Name of the pack in `manifest.json`.
pub const PACK: &str = "catalog-fixture-pack";
/// The pack version this module reads.
pub const PACK_VERSION: u32 = 1;
/// The pack must stay this small (bytes, all files).
pub const SIZE_CAP: u64 = 256 * 1024;
/// The href placeholder in `pages/page-*.json` that harnesses rewrite.
pub const NEXT_PLACEHOLDER: &str = "{{next}}";
/// The service URL placeholder in `ogc/` and `stac/` documents (#349,
/// #347).
pub const BASE_PLACEHOLDER: &str = "{{base}}";

/// An `ogc/` document with its `{{base}}` placeholder replaced by `base`
/// (the fault server's service URL).
pub fn service_document(name: &str, base: &str) -> Vec<u8> {
    let text = String::from_utf8(read(name)).expect("service fixtures are UTF-8");
    text.replace(BASE_PLACEHOLDER, base).into_bytes()
}

/// `<repo>/testdata/catalog-fixtures`.
pub fn pack_dir() -> PathBuf {
    let repo = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    repo.canonicalize()
        .unwrap_or(repo)
        .join("testdata/catalog-fixtures")
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct FixtureManifest {
    pub pack: String,
    pub pack_version: u32,
    pub generator: String,
    pub licence: String,
    pub outputs: BTreeMap<String, FixtureEntry>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct FixtureEntry {
    pub bytes: u64,
    pub sha256: String,
    /// `vector`, `raster`, `tile`, `aoi`, `page`, `table` or `service` (a
    /// WFS or OGC API document, #349).
    pub kind: String,
    pub crs: Option<String>,
    /// `lon_lat`, `x_y`, or `lat_lon` (a WFS document in the EPSG:4326
    /// urn, #349).
    pub axis_order: Option<String>,
    pub expected: Expected,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct Expected {
    #[serde(default)]
    pub feature_count: Option<u64>,
    #[serde(default)]
    pub unique_ids: Option<u64>,
    #[serde(default)]
    pub duplicate_ids: Vec<String>,
    #[serde(default)]
    pub missing_id_count: Option<u64>,
    /// `[minx, miny, maxx, maxy]` in the entry's CRS.
    #[serde(default)]
    pub extent: Option<[f64; 4]>,
    #[serde(default)]
    pub pages: Option<u32>,
    #[serde(default)]
    pub number_matched: Option<u64>,
    #[serde(default)]
    pub nodata: Option<f64>,
    #[serde(default)]
    pub vertical_unit: Option<String>,
    /// `sha256:<hex>` of the file's bytes.
    #[serde(default)]
    pub snapshot_id: Option<String>,
    /// Facts specific to one fixture (`changes`, `clip`, `value_range`,
    /// `nodata_count`, `antimeridian_bounds`), kept rather than dropped.
    #[serde(flatten)]
    pub other: BTreeMap<String, serde_json::Value>,
}

/// The committed manifest. Panics if it is missing or is another pack.
pub fn manifest() -> FixtureManifest {
    let path = pack_dir().join("manifest.json");
    let text = std::fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("reading {}: {e}", path.display()));
    let manifest: FixtureManifest =
        serde_json::from_str(&text).unwrap_or_else(|e| panic!("parsing {}: {e}", path.display()));
    assert_eq!(manifest.pack, PACK, "{}", path.display());
    assert_eq!(manifest.pack_version, PACK_VERSION, "{}", path.display());
    manifest
}

/// The bytes of fixture `name` (pack-relative, `vector/places-v1.geojson`),
/// after checking their size and sha256 against the manifest.
pub fn read(name: &str) -> Vec<u8> {
    let manifest = manifest();
    let entry = manifest
        .outputs
        .get(name)
        .unwrap_or_else(|| panic!("{name} is not in the catalog fixture manifest"));
    let path = pack_dir().join(name);
    let bytes = std::fs::read(&path).unwrap_or_else(|e| panic!("reading {}: {e}", path.display()));
    let digest = sha256_hex(&bytes);
    assert!(
        bytes.len() as u64 == entry.bytes && digest == entry.sha256,
        "{name} does not match the manifest ({} bytes, sha256 {digest}; expected {} bytes, \
         sha256 {}). Fixtures are regenerated only by scripts/catalog-fixtures.py --write, \
         with their SPEC reviewed.",
        bytes.len(),
        entry.bytes,
        entry.sha256
    );
    bytes
}

/// The `sha256:<hex>` identity of `bytes`, as in [`Expected::snapshot_id`].
pub fn snapshot_id(bytes: &[u8]) -> String {
    format!("sha256:{}", sha256_hex(bytes))
}

/// A page fixture with its `{{next}}` placeholder replaced by `next`, or
/// its `next` link removed when `next` is `None`.
pub fn page_with_next(index: usize, next: Option<&str>) -> Vec<u8> {
    let bytes = read(&format!("pages/page-{index}.json"));
    let text = String::from_utf8(bytes).expect("page fixtures are UTF-8");
    let placeholder = format!("\"{NEXT_PLACEHOLDER}\"");
    match next {
        Some(url) => text.replace(&placeholder, &serde_json::to_string(url).unwrap()),
        None => {
            let mut page: serde_json::Value = serde_json::from_str(&text).unwrap();
            page["links"] = serde_json::Value::Array(Vec::new());
            serde_json::to_string(&page).unwrap()
        }
    }
    .into_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn committed_pack_matches_manifest() {
        let manifest = manifest();
        assert_eq!(manifest.generator, "scripts/catalog-fixtures.py");
        assert_eq!(manifest.licence, "CC0-1.0 (synthetic)");
        let dir = pack_dir();
        let mut total = std::fs::metadata(dir.join("manifest.json")).unwrap().len()
            + std::fs::metadata(dir.join("README.md")).unwrap().len();
        for (name, entry) in &manifest.outputs {
            let bytes = read(name);
            total += bytes.len() as u64;
            assert_eq!(
                entry.expected.snapshot_id.as_deref(),
                Some(snapshot_id(&bytes).as_str()),
                "{name}"
            );
            assert!(
                [
                    "vector", "raster", "tile", "aoi", "page", "table", "service"
                ]
                .contains(&entry.kind.as_str()),
                "{name}: {}",
                entry.kind
            );
            assert!(matches!(
                entry.axis_order.as_deref(),
                Some("lon_lat" | "x_y" | "lat_lon")
            ));
        }
        assert!(total < SIZE_CAP, "the pack is {total} bytes");
        // Every committed file is in the manifest (plus the manifest and README).
        let mut stack = vec![dir.clone()];
        while let Some(at) = stack.pop() {
            for entry in std::fs::read_dir(&at).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    stack.push(path);
                    continue;
                }
                let name = path
                    .strip_prefix(&dir)
                    .unwrap()
                    .to_string_lossy()
                    .into_owned();
                assert!(
                    manifest.outputs.contains_key(&name)
                        || name == "manifest.json"
                        || name == "README.md",
                    "{name} is not a generated fixture"
                );
            }
        }
    }

    #[test]
    fn committed_names_are_the_contracted_set() {
        let names: Vec<String> = manifest().outputs.into_keys().collect();
        let mut expected = vec![
            "vector/places-v1.geojson",
            "vector/places-v2.geojson",
            "vector/dateline.geojson",
            "vector/mixed-crs/places-4326.csv",
            "vector/mixed-crs/places-3857.csv",
            "aoi/polygon.geojson",
            "aoi/dateline.geojson",
            "pages/page-1.json",
            "pages/page-2.json",
            "pages/page-3.json",
            "raster/dem-nodata.tif",
            "raster/dem-3857-ft.tif",
            "tiles/terrarium/1/0/0.png",
            "tiles/terrarium/1/1/0.png",
            "tiles/terrarium/2/0/0.png",
            "tiles/terrarium/2/1/0.png",
            "tiles/terrarium/2/0/1.png",
            "tiles/terrarium/2/1/1.png",
            "tiles/vector/0/0/0.mvt",
            "vector/overture/part-0.parquet",
            "vector/overture/part-1.parquet",
            "ogc/wfs-capabilities.xml",
            "ogc/wfs-capabilities-1.1.0.xml",
            "ogc/wfs-describe.xsd",
            "ogc/wfs-hits.xml",
            "ogc/wfs-exception.xml",
            "ogc/wfs-page-1.json",
            "ogc/wfs-page-2.json",
            "ogc/wfs-page-1.gml",
            "ogc/wfs-page-2.gml",
            "ogc/landing.json",
            "ogc/conformance.json",
            "ogc/collections.json",
            "ogc/queryables.json",
            // STAC (#347)
            "stac/api/collection-s2.json",
            "stac/api/conformance.json",
            "stac/api/landing.json",
            "stac/api/search-malformed-next.json",
            "stac/api/search-page-1.json",
            "stac/api/search-page-2.json",
            "stac/bands/cloudy/B04.tif",
            "stac/bands/partial/B02.tif",
            "stac/bands/partial/B03.tif",
            "stac/bands/partial/B04.tif",
            "stac/bands/s2-32632/B02.tif",
            "stac/bands/s2-32632/B03.tif",
            "stac/bands/s2-32632/B04.tif",
            "stac/bands/s2-32632/SCL.tif",
            "stac/bands/s2-32633/B02.tif",
            "stac/bands/s2-32633/B03.tif",
            "stac/bands/s2-32633/B04.tif",
            "stac/items/cloudy.json",
            "stac/items/missing-band.json",
            "stac/items/partial.json",
            "stac/items/s2-32632.json",
            "stac/items/s2-32633.json",
            "stac/items/signed.json",
            "stac/static/catalog.json",
            "stac/static/collection.json",
            "tnm/products-1as-page-1.json",
            "tnm/products-1as-page-2.json",
            "tnm/products-mixed.json",
            "tnm/products-missing.json",
            "tnm/products-coastal.json",
            "tnm/products-empty.json",
            "tnm/products-error.json",
            "raster/dem-4269-1as.tif",
            // WMS/WMTS imagery (#348).
            "ogc-imagery/wms-1.1.1-capabilities.xml",
            "ogc-imagery/wms-1.3.0-capabilities.xml",
            "ogc-imagery/wmts-capabilities.xml",
            "ogc-imagery/wms-exception-1.1.1.xml",
            "ogc-imagery/ows-exception.xml",
            "ogc-imagery/split-256.png",
            "ogc-imagery/quadrant-256.png",
            "ogc-imagery/tile-256.png",
        ];
        expected.sort();
        assert_eq!(names, expected);
    }

    #[test]
    fn literal_expectations_are_recorded() {
        let m = manifest();
        let v1 = &m.outputs["vector/places-v1.geojson"].expected;
        assert_eq!(
            (v1.feature_count, v1.unique_ids, v1.missing_id_count),
            (Some(8), Some(6), Some(1))
        );
        assert_eq!(v1.duplicate_ids, ["E"]);
        let v2 = &m.outputs["vector/places-v2.geojson"].expected;
        assert_eq!(
            v2.other["changes"]["split"]["A"],
            serde_json::json!(["A.1", "A.2"])
        );
        let page = &m.outputs["pages/page-3.json"].expected;
        assert_eq!(
            (page.feature_count, page.pages, page.number_matched),
            (Some(1), Some(3), Some(7))
        );
        let dem = &m.outputs["raster/dem-nodata.tif"].expected;
        assert_eq!(dem.nodata, Some(-9999.0));
        assert_eq!(
            m.outputs["raster/dem-3857-ft.tif"]
                .expected
                .vertical_unit
                .as_deref(),
            Some("foot")
        );
    }

    #[test]
    fn service_fixtures_hold_their_literal_expectations() {
        let m = manifest();
        let caps = &m.outputs["ogc/wfs-capabilities.xml"];
        assert_eq!(
            (caps.kind.as_str(), caps.axis_order.as_deref()),
            ("service", Some("lat_lon"))
        );
        assert_eq!(caps.expected.other["count_default"], 2);
        let gml = &m.outputs["ogc/wfs-page-1.gml"];
        assert_eq!(gml.axis_order.as_deref(), Some("lat_lon"));
        assert_eq!(
            (gml.expected.feature_count, gml.expected.number_matched),
            (Some(2), Some(4))
        );
        let text = String::from_utf8(read("ogc/wfs-page-1.gml")).unwrap();
        // Latitude first in the urn's axis order.
        assert!(text.contains("<gml:pos>50.012 10.012</gml:pos>"));
        let landing = service_document("ogc/landing.json", "http://127.0.0.1:9");
        assert!(
            !String::from_utf8(landing)
                .unwrap()
                .contains(BASE_PLACEHOLDER)
        );
    }

    #[test]
    fn pages_rewrite_their_next_placeholder() {
        let page: serde_json::Value =
            serde_json::from_slice(&page_with_next(1, Some("http://127.0.0.1:9/p?page=2")))
                .unwrap();
        assert_eq!(page["links"][0]["href"], "http://127.0.0.1:9/p?page=2");
        let page: serde_json::Value = serde_json::from_slice(&page_with_next(2, None)).unwrap();
        assert_eq!(page["links"], serde_json::json!([]));
        assert_eq!(page["features"].as_array().unwrap().len(), 3);
    }
}
