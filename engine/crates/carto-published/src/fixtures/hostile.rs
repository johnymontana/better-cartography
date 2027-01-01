//! Data-only negative controls for the decoder. Recompute each digest when
//! possible so the tests reach payload validation instead of just the hash.
use super::{Path, Result, fs, json, pixels};
use crate::{Reader, container};
use anyhow::{bail, ensure};
use carto_core::schema::published::{manifest::Integrity, schema::MAX_MANIFEST};
use rusqlite::Connection;
use serde_json::Value;

fn update(db: &Connection, manifest: &Value) -> Result<()> {
    let bytes = serde_json::to_vec(manifest)?;
    let integrity: Integrity = serde_json::from_value(manifest["integrity"].clone())?;
    db.execute("UPDATE meta SET value=?1 WHERE key='manifest'", [&bytes])?;
    let digest = container::digest(db, &bytes, &integrity)?;
    db.execute(
        "UPDATE meta SET value=?1 WHERE key='digest'",
        [digest.as_slice()],
    )?;
    Ok(())
}

fn negative(path: &Path) -> Result<()> {
    ensure!(
        Reader::open(path).is_err(),
        "unexpectedly accepted fixture {}",
        path.display()
    );
    Ok(())
}

pub(super) fn generate(dir: &Path) -> Result<()> {
    let src = dir.join("view.bcmap");
    let hostile = dir.join("hostile");
    fs::create_dir(&hostile)?;
    let newer = dir.join("needs-newer.bcmap");
    fs::copy(&src, &newer)?;
    {
        let db = Connection::open(&newer)?;
        let mut manifest: Value = serde_json::from_slice(&container::manifest(&db)?)?;
        manifest["requires"] = json!(["plane.vector.v1"]);
        manifest["writer"]["min_reader"] = json!("2.0");
        update(&db, &manifest)?;
    }
    negative(&newer)?;
    for name in [
        "truncated",
        "digest",
        "short-tile",
        "bad-grid",
        "lattice-cap",
        "trigger",
        "virtual-table",
        "oversize-manifest",
        "oversize-tile",
    ] {
        let file = hostile.join(format!("{name}.bcmap"));
        fs::copy(&src, &file)?;
        {
            let db = Connection::open(&file)?;
            let mut manifest: Value = serde_json::from_slice(&container::manifest(&db)?)?;
            match name {
                "truncated" => {
                    db.execute("UPDATE lattices SET data=x'FF' WHERE id=1", [])?;
                }
                "short-tile" => {
                    db.execute(
                        "UPDATE tiles SET codec=3,data=x'000000' WHERE level=0 AND col=0",
                        [],
                    )?;
                }
                "bad-grid" => {
                    db.execute("UPDATE grids SET data=x'010101'", [])?;
                }
                "lattice-cap" => {
                    manifest["sheets"][0]["frames"][0]["georef"]["forward"]["cols"] = json!(1026)
                }
                "digest" => {
                    db.execute("UPDATE meta SET value=zeroblob(32) WHERE key='digest'", [])?;
                }
                "trigger" => db.execute_batch(
                    "CREATE TRIGGER unexpected AFTER DELETE ON tiles BEGIN SELECT 1; END;",
                )?,
                "virtual-table" => {
                    db.execute_batch("CREATE VIRTUAL TABLE unexpected USING fts5(content);")?
                }
                "oversize-manifest" => {
                    db.execute(
                        "UPDATE meta SET value=zeroblob(?1) WHERE key='manifest'",
                        [MAX_MANIFEST as i64 + 1],
                    )?;
                }
                "oversize-tile" => {
                    db.execute(
                        "UPDATE tiles SET data=zeroblob(4194305) WHERE level=0 AND col=0",
                        [],
                    )?;
                }
                _ => bail!("unknown negative control"),
            }
            if !matches!(name, "digest" | "oversize-manifest") {
                update(&db, &manifest)?;
            }
        }
        negative(&file)?;
        if name.starts_with("oversize-") {
            // Keep repository and mobile test bundles small. These two cases
            // are expanded into private files by the conformance harness.
            let compressed = pixels::deflate(&fs::read(&file)?)?;
            fs::write(file.with_extension("bcmap.deflate"), compressed)?;
            fs::remove_file(&file)?;
        }
    }
    Ok(())
}
