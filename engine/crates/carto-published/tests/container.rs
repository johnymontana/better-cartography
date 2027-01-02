//! PM-02, PM-04 and PM-05 apply to future extensions as well as known tables.
use std::{fs, path::Path};

use anyhow::Result;
use carto_published::{field, verify};
use rusqlite::Connection;

const FUTURE: &[u8] = include_bytes!("../../../../testdata/published-map/future.bcmap");

fn refuses(path: &Path, reason: &str) -> Result<()> {
    let before = fs::read(path)?;
    let err = verify(path).expect_err("accepted malformed container");
    assert!(
        err.to_string().contains(reason),
        "expected {reason}, got {err:#}"
    );
    assert_eq!(fs::read(path)?, before);
    Ok(())
}

#[test]
fn refuse_ambiguous_or_computed_rows_before_comparing_digests() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("changed.bcmap");
    for (sql, reason) in [
        (
            "ALTER TABLE notes_v2 RENAME TO original;
             CREATE VIEW notes_v2 AS SELECT * FROM original;",
            "view",
        ),
        (
            "ALTER TABLE notes_v2 RENAME TO original;
             CREATE TABLE notes_v2 AS SELECT * FROM original;
             INSERT INTO notes_v2 VALUES (1, 'duplicate');",
            "duplicate or unordered digest key",
        ),
        (
            "ALTER TABLE meta RENAME TO original;
             CREATE TABLE meta AS SELECT * FROM original;
             INSERT INTO meta SELECT * FROM original WHERE key='manifest';",
            "duplicate metadata",
        ),
        (
            "ALTER TABLE notes_v2 RENAME COLUMN body TO content;
             ALTER TABLE notes_v2 ADD COLUMN body TEXT AS (content);",
            "generated column",
        ),
    ] {
        fs::write(&path, FUTURE)?;
        Connection::open(&path)?.execute_batch(sql)?;
        refuses(&path, reason)?;
        assert_eq!(fs::read_dir(dir.path())?.count(), 1);
    }
    Ok(())
}

#[test]
fn check_container_type_and_major_even_when_the_manifest_cannot_parse() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("renamed.bcfield");
    fs::write(&path, FUTURE)?;
    let err = field::describe(&path).unwrap_err();
    assert!(err.to_string().contains("wrong application id"), "{err:#}");
    assert_eq!(fs::read(&path)?, FUTURE);

    Connection::open(&path)?.execute_batch(
        "UPDATE meta SET value=x'ff' WHERE key='manifest'; PRAGMA user_version=2;",
    )?;
    refuses(&path, "needs_newer_reader")?;
    Connection::open(&path)?.execute_batch("PRAGMA journal_mode=WAL;")?;
    refuses(&path, "without WAL")?;
    assert_eq!(fs::read_dir(dir.path())?.count(), 1);
    Ok(())
}

#[test]
fn opening_a_single_file_ignores_unlisted_data_and_leaves_siblings_untouched() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("future.bcmap");
    fs::write(&path, FUTURE)?;
    Connection::open(&path)?
        .execute_batch("CREATE TABLE cache(payload BLOB); INSERT INTO cache VALUES (x'ff');")?;
    let before = fs::read(&path)?;
    let journal = dir.path().join("future.bcmap-journal");
    fs::write(&journal, b"unrelated bytes")?;
    verify(&path)?;
    assert_eq!(fs::read(&path)?, before);
    assert_eq!(fs::read(&journal)?, b"unrelated bytes");
    assert_eq!(fs::read_dir(dir.path())?.count(), 2);
    Ok(())
}
