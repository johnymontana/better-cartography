//! Common file boundary for BCMP and BCFD. Only the column projection used
//! by the generic digest depends on file data. Its names must match plain
//! columns on a real table and are quoted individually.
use std::{collections::HashSet, fs, io::Read, path::Path};

use anyhow::{Context, Result, bail, ensure};
use carto_core::schema::published::{
    field,
    integrity::DigestWriter,
    manifest::{Format, Integrity, IntegrityTable},
    schema::{FORMAT_MAJOR, MAX_MANIFEST, META_DDL},
};
use rusqlite::{Connection, OpenFlags, config::DbConfig, limits::Limit, types::ValueRef};

fn uri(path: &Path) -> Result<String> {
    use std::fmt::Write;
    let path = fs::canonicalize(path)?;
    let mut uri = String::from("file:");
    for &b in path.as_os_str().as_encoded_bytes() {
        match b {
            b'/' | b'-' | b'.' | b'_' | b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' => {
                uri.push(b as char)
            }
            _ => write!(uri, "%{b:02X}")?,
        }
    }
    uri.push_str("?mode=ro&immutable=1");
    Ok(uri)
}

pub(crate) fn open(path: &Path, application_id: i32) -> Result<Connection> {
    let file = fs::symlink_metadata(path)?;
    ensure!(file.is_file(), "invalid_container: expected a regular file");
    if application_id == field::APPLICATION_ID {
        ensure!(file.len() <= field::MAX_BYTES, "field file exceeds 256 MiB");
    }
    let mut header = [0u8; 100];
    fs::File::open(path)?
        .read_exact(&mut header)
        .context("invalid_container: short SQLite header")?;
    ensure!(
        &header[..16] == b"SQLite format 3\0" && header[18..20] == [1, 1],
        "invalid_container: expected SQLite without WAL"
    );
    ensure!(
        header[68..72] == application_id.to_be_bytes(),
        "invalid_container: wrong application id"
    );
    let major = u32::from_be_bytes(header[60..64].try_into()?);
    ensure!(
        major == FORMAT_MAJOR,
        "needs_newer_reader: container major {major}"
    );
    let db = Connection::open_with_flags(
        uri(path)?,
        OpenFlags::SQLITE_OPEN_READ_ONLY
            | OpenFlags::SQLITE_OPEN_URI
            | OpenFlags::SQLITE_OPEN_NO_MUTEX
            | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )?;
    for (option, enable) in [
        (DbConfig::SQLITE_DBCONFIG_DEFENSIVE, true),
        (DbConfig::SQLITE_DBCONFIG_TRUSTED_SCHEMA, false),
        (DbConfig::SQLITE_DBCONFIG_ENABLE_VIEW, false),
        (DbConfig::SQLITE_DBCONFIG_ENABLE_TRIGGER, false),
        (DbConfig::SQLITE_DBCONFIG_DQS_DML, false),
        (DbConfig::SQLITE_DBCONFIG_DQS_DDL, false),
    ] {
        ensure!(
            db.set_db_config(option, enable)? == enable,
            "SQLite safety setting unavailable"
        );
    }
    let row_limit = if application_id == field::APPLICATION_ID {
        field::MAX_PHOTO_BYTES + (64 << 10)
    } else {
        5 << 20
    };
    for (limit, n) in [
        (Limit::SQLITE_LIMIT_LENGTH, row_limit as i32),
        (Limit::SQLITE_LIMIT_SQL_LENGTH, 64 << 10),
        (Limit::SQLITE_LIMIT_ATTACHED, 0),
        (Limit::SQLITE_LIMIT_COLUMN, 128),
        (Limit::SQLITE_LIMIT_EXPR_DEPTH, 64),
    ] {
        db.set_limit(limit, n)?;
    }
    db.execute_batch("PRAGMA query_only=ON; PRAGMA trusted_schema=OFF;")?;
    let actual: (i32, u32) = (
        db.query_row("PRAGMA application_id", [], |r| r.get(0))?,
        db.query_row("PRAGMA user_version", [], |r| r.get(0))?,
    );
    ensure!(
        actual == (application_id, major),
        "invalid_container: header changed"
    );
    let forbidden: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM main.sqlite_schema
        WHERE type NOT IN ('table','index') OR rootpage IS NULL OR rootpage<=0)",
        [],
        |r| r.get(0),
    )?;
    ensure!(
        !forbidden,
        "invalid_container: virtual table, view or trigger"
    );
    let unsupported: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_list
        WHERE schema='main' AND (type<>'table' OR wr<>0))",
        [],
        |r| r.get(0),
    )?;
    ensure!(
        !unsupported,
        "invalid_container: expected ordinary rowid tables"
    );
    Ok(db)
}

fn meta(db: &Connection, key: &str, limit: usize) -> Result<Vec<u8>> {
    let mut statement =
        db.prepare("SELECT value FROM main.meta NOT INDEXED WHERE key COLLATE BINARY=?1")?;
    let mut rows = statement.query([key])?;
    let row = rows
        .next()?
        .context("invalid_container: missing metadata")?;
    let value = row.get_ref(0)?.as_blob()?;
    ensure!(
        value.len() <= limit,
        "invalid_container: {key} exceeds {limit} bytes"
    );
    let bytes = value.to_vec();
    ensure!(
        rows.next()?.is_none(),
        "invalid_container: duplicate metadata"
    );
    Ok(bytes)
}

pub(crate) fn manifest(db: &Connection) -> Result<Vec<u8>> {
    meta(db, "manifest", MAX_MANIFEST)
}

pub(crate) fn check_version(
    format: &Format,
    requires: &[String],
    known: &[&str],
    min_reader: &str,
) -> Result<()> {
    ensure!(
        format.major == FORMAT_MAJOR,
        "invalid_container: manifest and file major differ"
    );
    if let Some(feature) = requires.iter().find(|key| !known.contains(&key.as_str())) {
        bail!("needs_newer_reader: requires {feature}, minimum Reader {min_reader}");
    }
    Ok(())
}

fn identifier(name: &str) -> Result<String> {
    ensure!(
        !name.is_empty()
            && name.len() <= 128
            && name.as_bytes()[0].is_ascii_alphabetic()
            && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'),
        "invalid_container: invalid integrity identifier"
    );
    Ok(format!("\"{name}\""))
}

// Check that the projection uses physical columns. In particular, missing
// quoted identifiers must never turn into string literals or implicit rowids.
fn projection(db: &Connection, table: &IntegrityTable) -> Result<String> {
    let name = identifier(&table.name)?;
    ensure!(
        !table.key.is_empty() && table.key.len() + table.columns.len() <= 128,
        "invalid_container: invalid digest column count"
    );
    let mut stmt = db.prepare("SELECT name, hidden FROM pragma_table_xinfo(?1, 'main')")?;
    let mut info = stmt.query([&table.name])?;
    let mut columns = HashSet::new();
    while let Some(entry) = info.next()? {
        ensure!(
            entry.get::<_, u32>(1)? == 0,
            "invalid_container: generated column"
        );
        columns.insert(entry.get::<_, String>(0)?);
    }
    let mut list = Vec::new();
    for column in table.key.iter().chain(&table.columns) {
        ensure!(
            columns.remove(column),
            "invalid_container: missing or duplicate digest column"
        );
        list.push(identifier(column)?);
    }
    let order = list[..table.key.len()]
        .iter()
        .map(|n| format!("{n} COLLATE BINARY"))
        .collect::<Vec<_>>()
        .join(",");
    Ok(format!(
        "SELECT {} FROM main.{name} ORDER BY {order}",
        list.join(",")
    ))
}

pub(crate) fn digest(db: &Connection, bytes: &[u8], actual: &Integrity) -> Result<[u8; 32]> {
    ensure!(
        actual.algorithm == "sha256" && actual.tables.len() <= 128,
        "invalid_container: unsupported integrity description"
    );
    let mut seen = HashSet::new();
    let mut hash = DigestWriter::new(bytes);
    for table in &actual.tables {
        let lower = table.name.to_ascii_lowercase();
        ensure!(
            lower != "meta"
                && !lower.starts_with("sqlite_")
                && !lower.starts_with("pragma_")
                && seen.insert(lower),
            "invalid_container: invalid digest table"
        );
        hash.table(&table.name);
        let sql = projection(db, table)?;
        let mut statement = db.prepare(&sql)?;
        let mut rows = statement.query([])?;
        let mut previous = Vec::new();
        while let Some(row) = rows.next()? {
            hash.row();
            let mut key = Vec::new();
            for i in 0..table.key.len() + table.columns.len() {
                let value = row.get_ref(i)?;
                if i < table.key.len() {
                    match value {
                        ValueRef::Integer(n) => key.push(Key::Integer(n)),
                        ValueRef::Text(s) if s.len() <= 4096 => key.push(Key::Text(s.to_vec())),
                        _ => bail!("invalid_container: unsupported row key"),
                    }
                }
                match value {
                    ValueRef::Null => hash.null(),
                    ValueRef::Integer(n) => hash.integer(n),
                    ValueRef::Real(n) if n.is_finite() => hash.real(n),
                    ValueRef::Real(_) => bail!("invalid_container: non-finite real"),
                    ValueRef::Text(s) => hash.text(std::str::from_utf8(s)?),
                    ValueRef::Blob(b) => hash.blob(b),
                }
            }
            ensure!(
                key > previous,
                "invalid_container: duplicate or unordered digest key"
            );
            previous = key;
        }
    }
    Ok(hash.finish())
}

#[derive(PartialEq, Eq, PartialOrd, Ord)]
enum Key {
    Integer(i64),
    Text(Vec<u8>),
}

pub(crate) fn verify_digest(
    db: &Connection,
    bytes: &[u8],
    actual: &Integrity,
    required: &Integrity,
) -> Result<()> {
    for entry in &required.tables {
        let table = actual
            .tables
            .iter()
            .find(|item| item.name == entry.name)
            .context("invalid_container: mandatory table outside digest")?;
        ensure!(
            table.key == entry.key && entry.columns.iter().all(|c| table.columns.contains(c)),
            "invalid_container: incomplete integrity projection"
        );
    }
    let recorded = meta(db, "digest", 32)?;
    ensure!(
        recorded.len() == 32 && recorded.as_slice() == digest(db, bytes, actual)?,
        "invalid_container: digest mismatch"
    );
    Ok(())
}

/// Build in a sibling file and publish only after the last check. Readers
/// never depend on an external journal or a partially populated database.
pub(crate) fn write(
    path: &Path,
    application_id: i32,
    ddl: &str,
    bytes: &[u8],
    integrity: &Integrity,
    populate: impl FnOnce(&Connection) -> Result<()>,
) -> Result<()> {
    ensure!(bytes.len() <= MAX_MANIFEST, "manifest exceeds 1 MiB");
    let dir = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let temp = tempfile::NamedTempFile::new_in(dir)?;
    {
        let mut db = Connection::open_with_flags(
            temp.path(),
            OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        db.execute_batch("PRAGMA journal_mode=DELETE; PRAGMA foreign_keys=ON;")?;
        db.pragma_update(None, "application_id", application_id)?;
        db.pragma_update(None, "user_version", FORMAT_MAJOR)?;
        let tx = db.transaction()?;
        tx.execute_batch(META_DDL)?;
        tx.execute_batch(ddl)?;
        tx.execute("INSERT INTO meta VALUES ('manifest',?1)", [bytes])?;
        populate(&tx)?;
        let digest = digest(&tx, bytes, integrity)?;
        tx.execute("INSERT INTO meta VALUES ('digest',?1)", [digest.as_slice()])?;
        tx.commit()?;
        db.execute_batch("VACUUM")?;
    }
    if application_id == field::APPLICATION_ID {
        ensure!(
            temp.as_file().metadata()?.len() <= field::MAX_BYTES,
            "field file exceeds 256 MiB"
        );
        crate::field::describe(temp.path())?;
    } else {
        crate::verify(temp.path())?;
    }
    temp.as_file().sync_all()?;
    temp.persist(path)?;
    Ok(())
}
