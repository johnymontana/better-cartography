//! `carto catalog search … --offline` through the real binary (#835): the
//! process denies networking before the search runs and the bundled
//! Earth Search descriptors are returned. Sends nothing.
use std::process::Command;

#[test]
fn catalog_cli_offline_search_finds_sentinel_2() {
    let output = Command::new(env!("CARGO_BIN_EXE_carto"))
        .env("CARTO_JOB_JOURNAL_DIR", "")
        .args(["catalog", "search", "sentinel", "--offline"])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8(output.stdout).unwrap();
    let lines: Vec<&str> = stdout.lines().collect();
    assert!(
        lines[0].starts_with(
            "stac.sentinel-2-c1-l2a-a7f9cdcd  Sentinel-2 Collection 1 Level-2A  Earth Search by Element 84 \
             (earth-search.aws.element84.com)  raster  licence known: Copernicus Sentinel data terms  \
             features unknown: unknown until scenes are chosen  matched "
        ),
        "{stdout}"
    );
    assert!(lines.last().unwrap().starts_with("descriptors cached "));
}

#[test]
fn catalog_cli_offline_landsat_keeps_data_terms_separate_from_aws_access() {
    let output = Command::new(env!("CARGO_BIN_EXE_carto"))
        .env("CARTO_JOB_JOURNAL_DIR", "")
        .args(["catalog", "search", "landsat", "--offline", "--json"])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let page: carto_session::CatalogSearchPage = serde_json::from_slice(&output.stdout).unwrap();
    let hit = &page.hits[0];
    assert_eq!(hit.dataset_id, carto_session::LANDSAT_DATASET);
    assert_eq!(hit.licence_status, carto_session::LicenceStatus::Known);
    assert_eq!(hit.licence_name.as_deref(), Some("Public domain"));
    assert_eq!(hit.unavailable, None);
    assert_eq!(
        hit.credential,
        carto_catalog::CredentialNeed::ApiKey {
            provider_profile: "landsat-aws".into(),
        }
    );
}

#[test]
fn catalog_cli_lookouts_preserves_the_pinned_source_evidence() {
    let output = Command::new(env!("CARGO_BIN_EXE_carto"))
        .args(["catalog", "lookouts"])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let result: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(result["accepted_rows"], 82);
    assert_eq!(result["crs"], "EPSG:4269");
    let black_spring = result["records"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["site_id"] == "gnis:768985")
        .unwrap();
    assert_eq!(black_spring["raw"]["PRIM_LAT_DEC"], "45.6449894");
    assert!(black_spring["observer_height_m"].is_null());
}

#[test]
fn catalog_cli_worldcover_legend_and_comparability() {
    let run = |id: &str| {
        Command::new(env!("CARGO_BIN_EXE_carto"))
            .args([
                "catalog",
                "legend",
                id,
                "--compare-with",
                "worldcover.map-2020-v100",
                "--json",
            ])
            .output()
            .unwrap()
    };
    let output = run("worldcover.map-2021-v200");
    assert!(output.status.success());
    let r: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(r["comparable"], false);
    assert_eq!(
        r["legend"]["classes"][0],
        serde_json::json!([10, "#006400", "Tree cover"])
    );
    assert!(!run("other").status.success());
}
