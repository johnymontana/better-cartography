//! `carto catalog search … --offline` through the real binary (#835): the
//! process denies networking before the search runs and the bundled
//! Earth Search Sentinel-2 descriptor is printed. Sends nothing.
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
            "stac.sentinel-2-l2a-01fccd95  Sentinel-2 Level-2A  Earth Search by Element 84 \
             (earth-search.aws.element84.com)  raster  licence known: Copernicus Sentinel data terms  \
             features unknown: unknown until scenes are chosen  matched "
        ),
        "{stdout}"
    );
    assert!(lines.last().unwrap().starts_with("descriptors cached "));
}
