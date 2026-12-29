/// Replay exactly the smoke user's saved cache in an isolated child.
/// Setting a process-wide configuration directory in a threaded libtest
/// runner could expose unrelated tests to this fixture or touch real data.
fn check_feed(test_filter: &str, lookup: impl Fn(&str) -> Result<String, String>) {
    const CHILD: &str = "CARTO_FEED_REPLAY";
    const EXAMPLE: &str = include_str!("public-catalog-v1.json");
    if std::env::var(CHILD).as_deref() != Ok(test_filter) {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("public-catalog-v1.json"), EXAMPLE).unwrap();
        let result = std::process::Command::new(std::env::current_exe().unwrap())
            .env("CARTO_CONFIG_DIR", dir.path())
            .env(CHILD, test_filter)
            .arg(test_filter)
            .output()
            .unwrap();
        assert!(
            result.status.success() && String::from_utf8_lossy(&result.stdout).contains("1 passed"),
            "{} {}",
            String::from_utf8_lossy(&result.stdout),
            String::from_utf8_lossy(&result.stderr)
        );
        return;
    }
    use serde_json::{Value, from_str};
    let raw = lookup(r#"{"terms":"trails","portals":["ogc_records","dcat"]}"#).unwrap();
    assert!(!raw.contains("never-echo"));
    let page: Value = from_str(&raw).unwrap();
    let fixture: Value = from_str(EXAMPLE).unwrap();
    for i in 0usize..2 {
        let result = &page["pages"][i]["records"][0];
        let expected = &fixture["records"][i + 2];
        for key in [
            "id",
            "publisher_id",
            "publisher",
            "edition",
            "titles",
            "terms",
            "distributions",
        ] {
            assert_eq!(result[key], expected[key], "{key}");
        }
    }
    let error = lookup(r#"{"terms":"trails","portals":["dcat"],"bounds":{"west":-1,"east":1,"south":-1,"north":1}}"#).unwrap_err();
    assert!(error.contains("do not accept"));
}
