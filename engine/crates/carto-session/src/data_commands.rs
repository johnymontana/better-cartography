//! Commands that change the project database rather than the [`Project`]:
//! the field calculator's [`AddColumn`], [`SetColumn`] and [`DropColumn`].
//! Like every edit they are [`Command`]s, so they undo, redo and join an
//! agent's transaction like the rest; they [touch data](Command::touches_data),
//! so the session rebuilds the scene after each.
//!
//! Each change runs as one database transaction ([`Database::alter_table`]):
//! a statement that fails part way (a cast that fails for one row) leaves the
//! table as it was. Feature ids are `rowid`s, so only scalar attributes may
//! be changed: updating nested or geometry values can replace rows. The
//! same check protects restoring deleted values during undo.
//!
//! Values a command overwrites or drops are kept in a backup table,
//! `__carto_undo_<n>`, while the command is done (on the undo stack): its
//! revert restores them and drops the table, a redo makes it again, and
//! dropping the command (when it leaves the history) drops it too.
//! [`Session::open_package`](crate::Session::open_package) drops the backups
//! a crash or a save left behind.

use std::fmt;
use std::sync::{Arc, Mutex, PoisonError};

use carto_core::command::{ChangeFacet, ChangeSet, Command, CommandError};
use carto_core::{LayerId, Project};
use carto_data::{DataError, Database, quote_ident};

/// What the names of backup tables start with: `__` keeps them apart from
/// any layer's table, as `sanitize_table_name` never starts a name with `_`.
pub(crate) const UNDO_TABLE_PREFIX: &str = "__carto_undo_";

/// The connection data commands run on, shared by the session and every
/// data command it made: when the project's database is replaced (the first
/// save of an unsaved project, Save As) the session puts a connection to the
/// new one here, so that commands already in the history change the
/// database the project now reads.
#[derive(Clone)]
pub(crate) struct DataLink(Arc<DataLinkState>);
struct DataLinkState {
    database: Mutex<Option<Database>>,
    // A sealed candidate initially owns its private connection. Final commit
    // switches this preallocated flag so every recorded command/snapshot uses
    // the original shared link across subsequent database replacements.
    redirect: Option<(DataLink, Arc<std::sync::atomic::AtomicBool>)>,
}
impl Default for DataLink {
    fn default() -> Self {
        Self(Arc::new(DataLinkState {
            database: Mutex::new(None),
            redirect: None,
        }))
    }
}

impl fmt::Debug for DataLink {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("DataLink")
    }
}

impl DataLink {
    fn active(&self) -> &Self {
        match &self.0.redirect {
            Some((actual, published)) if published.load(std::sync::atomic::Ordering::Acquire) => {
                actual.active()
            }
            _ => self,
        }
    }
    pub(crate) fn staged(
        database: Database,
        actual: DataLink,
    ) -> (Self, Arc<std::sync::atomic::AtomicBool>) {
        let published = Arc::new(std::sync::atomic::AtomicBool::new(false));
        (
            Self(Arc::new(DataLinkState {
                database: Mutex::new(Some(database)),
                redirect: Some((actual, published.clone())),
            })),
            published,
        )
    }
    pub(crate) fn prepare_join_snapshot(
        &self,
        path: &std::path::Path,
        table: &str,
    ) -> Result<(), CommandError> {
        if !matches!(&self.0.redirect,Some((_,published)) if !published.load(std::sync::atomic::Ordering::Acquire))
        {
            return Err(CommandError::Other(
                "Join preparation requires an unpublished private data link".into(),
            ));
        }
        self.with(|database| database.import_join_snapshot(path, table))
            .map(|_| ())
    }
    pub(crate) fn uniquely_owned_staging(&self) -> bool {
        Arc::strong_count(&self.0) == 1
    }
    pub(crate) fn release_staging_connection(&self) -> Option<Database> {
        self.0
            .database
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
    }
    /// Run `f` on the linked database.
    pub(crate) fn with<T>(
        &self,
        f: impl FnOnce(&Database) -> Result<T, DataError>,
    ) -> Result<T, CommandError> {
        let db = self
            .active()
            .0
            .database
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let db = db
            .as_ref()
            .ok_or_else(|| CommandError::Other("the project has no database".into()))?;
        f(db).map_err(|e| CommandError::Other(e.to_string()))
    }

    /// The [id](Database::id) of the linked database, if any.
    pub(crate) fn database_id(&self) -> Option<u64> {
        let db = self
            .active()
            .0
            .database
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        db.as_ref().map(Database::id)
    }

    /// Acquire before a final commit permit. The caller moves only already
    /// prepared connections through this slot, returning displaced owners for
    /// destruction after the permit. Acquisition never waits under cancellation.
    pub(crate) fn publication_slot(&self) -> std::sync::MutexGuard<'_, Option<Database>> {
        self.active()
            .0
            .database
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// Link `db`, a connection of the commands' own.
    pub(crate) fn set(&self, db: Database) {
        *self
            .active()
            .0
            .database
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(db);
    }
}

/// Drop every backup table of `db`: what a crash, or a save while data
/// commands were on the undo stack, left behind. Run when a project opens,
/// with an empty history.
pub(crate) fn drop_undo_tables(db: &Database) -> Result<(), DataError> {
    for table in db.list_tables()? {
        if table.name.starts_with(UNDO_TABLE_PREFIX) {
            db.execute_batch(&format!(
                "DROP TABLE IF EXISTS {};",
                quote_ident(&table.name)
            ))?;
        }
    }
    Ok(())
}

/// The statements that copy `column` of `table`, by feature id, into the
/// new table `backup`.
fn back_up(table: &str, column: &str, backup: &str) -> String {
    format!(
        "CREATE TABLE {b} AS SELECT rowid AS __fid, {c} AS v FROM {t};\n",
        b = quote_ident(backup),
        c = quote_ident(column),
        t = quote_ident(table),
    )
}

/// The statements that put the values `backup` holds back into `column` of
/// `table`, and drop it.
fn restore(table: &str, column: &str, backup: &str) -> String {
    format!(
        "UPDATE {t} SET {c} = b.v FROM {b} AS b WHERE {t}.rowid = b.__fid;\nDROP TABLE {b};\n",
        b = quote_ident(backup),
        c = quote_ident(column),
        t = quote_ident(table),
    )
}

/// Restore values while retaining an immutable snapshot for another
/// compensation or redo (#595).
fn restore_retained(table: &str, column: &str, snapshot: &str) -> String {
    format!(
        "UPDATE {t} SET {c} = b.v FROM {b} AS b WHERE {t}.rowid = b.__fid;\n",
        b = quote_ident(snapshot),
        c = quote_ident(column),
        t = quote_ident(table),
    )
}

/// The statement that sets `column` of every row of `table` to `expr`,
/// which [`Database::check_column_expr`] has checked.
fn compute(table: &str, column: &str, expr: &str) -> String {
    format!(
        "UPDATE {t} SET {c} = ({expr}\n);\n",
        c = quote_ident(column),
        t = quote_ident(table),
    )
}

/// Drop `backup` if it exists, for a command that is being dropped.
fn drop_backup(link: &DataLink, backup: &str) {
    let sql = format!("DROP TABLE IF EXISTS {};", quote_ident(backup));
    if let Err(e) = link.with(|db| db.execute_batch(&sql)) {
        tracing::warn!(backup, error = %e, "could not drop an undo backup table");
    }
}

/// Commands check again at application time, including redo, so direct
/// commands cannot bypass the session's checks before schema or data edits.
fn check_target_type(db: &Database, table: &str, column: &str) -> Result<(), DataError> {
    let target = db
        .describe(table)?
        .into_iter()
        .find(|c| c.name.eq_ignore_ascii_case(column))
        .ok_or_else(|| DataError::Other(format!("the table has no column “{column}”")))?;
    db.check_column_update_type(&target.name, &target.data_type)
}

/// Add a column computed from an expression over the table's columns:
/// `ALTER TABLE … ADD COLUMN` and an `UPDATE` in one transaction. Undone by
/// dropping the column; redone by computing it again.
#[derive(Debug)]
pub struct AddColumn {
    pub(crate) link: DataLink,
    /// The layer whose table changes, for its revision (#496).
    pub layer: LayerId,
    pub table: String,
    pub column: String,
    /// A DuckDB type name, which [`Database::check_column_expr`] has checked.
    pub data_type: String,
    pub expr: String,
}

impl Command for AddColumn {
    fn changes(&self) -> ChangeSet {
        ChangeSet::layer(self.layer, ChangeFacet::Data)
    }

    fn label(&self) -> String {
        format!("Add column “{}”", self.column)
    }

    fn apply(&mut self, _: &mut Project) -> Result<(), CommandError> {
        let sql = format!(
            "ALTER TABLE {t} ADD COLUMN {c} {ty};\n{update}",
            t = quote_ident(&self.table),
            c = quote_ident(&self.column),
            ty = self.data_type,
            update = compute(&self.table, &self.column, &self.expr),
        );
        self.link.with(|db| {
            db.check_column_update_type(&self.column, &self.data_type)?;
            db.alter_table(&self.table, &sql)
        })
    }

    fn revert(&mut self, _: &mut Project) -> Result<(), CommandError> {
        let sql = format!(
            "ALTER TABLE {} DROP COLUMN {};",
            quote_ident(&self.table),
            quote_ident(&self.column)
        );
        self.link.with(|db| db.alter_table(&self.table, &sql))
    }

    fn touches_data(&self) -> bool {
        true
    }
}

/// Recompute an existing column from an expression. The old values are
/// copied into `backup` first, and undo puts them back.
#[derive(Debug)]
pub struct SetColumn {
    pub(crate) link: DataLink,
    /// The layer whose table changes, for its revision (#496).
    pub layer: LayerId,
    pub table: String,
    pub column: String,
    pub expr: String,
    /// The backup table, `__carto_undo_<n>`.
    pub backup: String,
}

impl Command for SetColumn {
    fn changes(&self) -> ChangeSet {
        ChangeSet::layer(self.layer, ChangeFacet::Data)
    }

    fn label(&self) -> String {
        format!("Recompute column “{}”", self.column)
    }

    fn apply(&mut self, _: &mut Project) -> Result<(), CommandError> {
        let sql = back_up(&self.table, &self.column, &self.backup)
            + &compute(&self.table, &self.column, &self.expr);
        self.link.with(|db| {
            check_target_type(db, &self.table, &self.column)?;
            db.alter_table(&self.table, &sql)
        })
    }

    fn revert(&mut self, _: &mut Project) -> Result<(), CommandError> {
        let sql = restore(&self.table, &self.column, &self.backup);
        self.link.with(|db| db.alter_table(&self.table, &sql))
    }

    fn touches_data(&self) -> bool {
        true
    }
}

impl Drop for SetColumn {
    fn drop(&mut self) {
        drop_backup(&self.link, &self.backup);
    }
}

/// A change-set's old column values, independently owned from History's
/// SetColumn backup. Eviction or session close drops the table. Its name
/// uses the ordinary undo prefix so package-open crash cleanup finds it.
#[derive(Debug)]
pub(crate) struct ColumnSnapshot {
    link: DataLink,
    pub(crate) name: String,
}

impl ColumnSnapshot {
    pub(crate) fn capture(link: DataLink, table: &str, column: &str) -> Result<Self, CommandError> {
        let name = format!(
            "{UNDO_TABLE_PREFIX}changeset_{}",
            uuid::Uuid::new_v4().simple()
        );
        link.with(|db| db.execute_batch(&back_up(table, column, &name)))?;
        Ok(Self { link, name })
    }

    pub(crate) fn restore_command(
        &self,
        layer: LayerId,
        table: String,
        column: String,
    ) -> Box<dyn Command> {
        Box::new(RestoreColumnSnapshot {
            link: self.link.clone(),
            layer,
            table,
            column,
            original: Some(self.name.clone()),
            retained: format!(
                "{UNDO_TABLE_PREFIX}restore_{}",
                uuid::Uuid::new_v4().simple()
            ),
            backup: format!("{UNDO_TABLE_PREFIX}{}", uuid::Uuid::new_v4().simple()),
        })
    }
}

impl Drop for ColumnSnapshot {
    fn drop(&mut self) {
        drop_backup(&self.link, &self.name);
    }
}

/// Keep a reviewed per-feature value table alive exactly as long as
/// its history command. All edits use the standard column implementations.
#[derive(Debug)]
pub(crate) struct ReviewedCalculation {
    pub(crate) inner: Box<dyn Command>,
    pub(crate) link: DataLink,
    pub(crate) values: String,
}
impl Command for ReviewedCalculation {
    fn changes(&self) -> ChangeSet {
        self.inner.changes()
    }
    fn label(&self) -> String {
        self.inner.label()
    }
    fn touches_data(&self) -> bool {
        true
    }
    fn apply(&mut self, p: &mut Project) -> Result<(), CommandError> {
        self.inner.apply(p)
    }
    fn revert(&mut self, p: &mut Project) -> Result<(), CommandError> {
        self.inner.revert(p)
    }
}
impl Drop for ReviewedCalculation {
    fn drop(&mut self) {
        drop_backup(&self.link, &self.values);
    }
}

/// A compensating restore owns both its Undo backup and a separate copy
/// of the original values. Redo therefore survives eviction of the
/// change-set ledger entry and its snapshot.
#[derive(Debug)]
struct RestoreColumnSnapshot {
    link: DataLink,
    layer: LayerId,
    table: String,
    column: String,
    original: Option<String>,
    retained: String,
    backup: String,
}

impl Command for RestoreColumnSnapshot {
    fn changes(&self) -> ChangeSet {
        ChangeSet::layer(self.layer, ChangeFacet::Data)
    }

    fn label(&self) -> String {
        format!("Restore column “{}”", self.column)
    }

    fn apply(&mut self, _: &mut Project) -> Result<(), CommandError> {
        let copy = self.original.as_ref().map_or_else(String::new, |original| {
            format!(
                "CREATE TABLE {} AS SELECT * FROM {};\n",
                quote_ident(&self.retained),
                quote_ident(original),
            )
        });
        let sql = copy
            + &back_up(&self.table, &self.column, &self.backup)
            + &restore_retained(&self.table, &self.column, &self.retained);
        self.link.with(|db| {
            check_target_type(db, &self.table, &self.column)?;
            db.alter_table(&self.table, &sql)
        })?;
        self.original = None;
        Ok(())
    }

    fn revert(&mut self, _: &mut Project) -> Result<(), CommandError> {
        self.link.with(|db| {
            db.alter_table(
                &self.table,
                &restore(&self.table, &self.column, &self.backup),
            )
        })
    }

    fn touches_data(&self) -> bool {
        true
    }
}

impl Drop for RestoreColumnSnapshot {
    fn drop(&mut self) {
        drop_backup(&self.link, &self.backup);
        drop_backup(&self.link, &self.retained);
    }
}

/// Drop a column. Its values are copied into `backup` first; undo adds the
/// column back (last, whatever its place was) with them.
#[derive(Debug)]
pub struct DropColumn {
    pub(crate) link: DataLink,
    /// The layer whose table changes, for its revision (#496).
    pub layer: LayerId,
    pub table: String,
    pub column: String,
    /// The column's DuckDB type, as the table describes it.
    pub data_type: String,
    /// The backup table, `__carto_undo_<n>`.
    pub backup: String,
}

impl Command for DropColumn {
    fn changes(&self) -> ChangeSet {
        ChangeSet::layer(self.layer, ChangeFacet::Data)
    }

    fn label(&self) -> String {
        format!("Delete column “{}”", self.column)
    }

    fn apply(&mut self, _: &mut Project) -> Result<(), CommandError> {
        let sql = format!(
            "{}ALTER TABLE {} DROP COLUMN {};",
            back_up(&self.table, &self.column, &self.backup),
            quote_ident(&self.table),
            quote_ident(&self.column)
        );
        self.link.with(|db| {
            check_target_type(db, &self.table, &self.column)?;
            db.alter_table(&self.table, &sql)
        })
    }

    fn revert(&mut self, _: &mut Project) -> Result<(), CommandError> {
        let sql = format!(
            "ALTER TABLE {} ADD COLUMN {} {};\n{}",
            quote_ident(&self.table),
            quote_ident(&self.column),
            self.data_type,
            restore(&self.table, &self.column, &self.backup)
        );
        self.link.with(|db| db.alter_table(&self.table, &sql))
    }

    fn touches_data(&self) -> bool {
        true
    }
}

impl Drop for DropColumn {
    fn drop(&mut self) {
        drop_backup(&self.link, &self.backup);
    }
}

/// Bring columns from an immutable imported table into a layer, in one undo step.
#[derive(Debug)]
pub struct JoinColumns {
    pub(crate) census: Option<carto_data::join::CensusJoin>,
    pub(crate) link: DataLink,
    /// The layer whose table changes, for its revision (#496).
    pub layer: LayerId,
    pub table: String,
    pub key: String,
    pub other_table: String,
    pub other_key: String,
    /// Source name, destination name, inferred DuckDB type.
    pub columns: Vec<(String, String, String)>,
    pub file_name: String,
    /// The file to snapshot into `other_table` when the command first runs
    /// and the snapshot does not exist yet: a change-set step (#505), which
    /// prepares the join with `&Session` and so imports nothing then. The
    /// direct call imports the snapshot before the command (`None`). Once
    /// made, the snapshot stays, so a redo never reads the file again.
    pub source: Option<std::path::PathBuf>,
}

impl Command for JoinColumns {
    fn changes(&self) -> ChangeSet {
        ChangeSet::layer(self.layer, ChangeFacet::Data)
    }

    fn label(&self) -> String {
        format!("Join “{}”", self.file_name)
    }
    fn apply(&mut self, _: &mut Project) -> Result<(), CommandError> {
        self.link.with(|db| {
            let imported = match &self.source {
                Some(path)
                    if !db
                        .list_tables()?
                        .iter()
                        .any(|t| t.name.eq_ignore_ascii_case(&self.other_table)) =>
                {
                    db.import_join_snapshot(path, &self.other_table)?;
                    true
                }
                _ => false,
            };
            // Check the immutable snapshot too. A path may have been
            // replaced after preflight but before the private import.
            let result = (|| {
                if let Some(rule) = self.census {
                    db.census_geoids(&self.table, rule.county)?;
                    rule.check_snapshot(db, &self.other_table, &self.other_key)?;
                }
                db.join_columns(
                    &self.table,
                    &self.key,
                    &self.other_table,
                    &self.other_key,
                    &self.columns,
                )
            })();
            if result.is_err() && imported {
                // A join that fails leaves no untracked snapshot behind.
                let _ = db.execute_batch(&format!(
                    "DROP TABLE IF EXISTS {};",
                    quote_ident(&self.other_table)
                ));
            }
            result
        })
    }
    fn revert(&mut self, _: &mut Project) -> Result<(), CommandError> {
        let sql = self
            .columns
            .iter()
            .map(|(_, name, _)| {
                format!(
                    "ALTER TABLE {} DROP COLUMN {};",
                    quote_ident(&self.table),
                    quote_ident(name)
                )
            })
            .collect::<Vec<_>>()
            .join("\n");
        self.link.with(|db| db.alter_table(&self.table, &sql))
    }
    fn touches_data(&self) -> bool {
        true
    }
}

impl Drop for JoinColumns {
    fn drop(&mut self) {
        // The snapshot belongs to this command's exact Redo, follows the shared
        // link across swaps, and is no longer needed when the command is gone.
        drop_backup(&self.link, &self.other_table);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An in-memory database with `places` (two points, an R-tree index on
    /// their geometry, as an import makes) and a link to it.
    fn places() -> Option<(Database, DataLink)> {
        let db = match Database::open_in_memory() {
            Ok(db) => db,
            Err(e) => {
                eprintln!("skipping: spatial extension unavailable ({e})");
                return None;
            }
        };
        db.execute_batch(
            "CREATE TABLE places AS SELECT * FROM (VALUES \
             ('A', 10, ST_Point(1, 1)), ('B', 20, ST_Point(2, 2)), ('C', 30, ST_Point(3, 3))) \
             v(name, pop, geom); \
             DELETE FROM places WHERE name = 'B'; \
             INSERT INTO places VALUES ('D', 40, ST_Point(4, 4)); \
             CREATE INDEX places_geom_rtree ON places USING RTREE (geom);",
        )
        .unwrap();
        let link = DataLink::default();
        link.set(db.try_clone().unwrap());
        Some((db, link))
    }

    fn rows(db: &Database, columns: &str) -> Vec<String> {
        db.query_json(&format!(
            "SELECT rowid AS fid, {columns} FROM places ORDER BY rowid"
        ))
        .unwrap()
    }

    fn tables(db: &Database) -> Vec<String> {
        db.list_tables()
            .unwrap()
            .into_iter()
            .map(|t| t.name)
            .collect()
    }

    fn columns(db: &Database) -> Vec<String> {
        db.describe("places")
            .unwrap()
            .into_iter()
            .map(|c| c.name)
            .collect()
    }

    /// Whether a windowed query of `places` reads through the R-tree index.
    pub(crate) fn has_rtree(db: &Database, table: &str, geometry: &str) -> bool {
        let mut stmt = db
            .conn()
            .prepare(&format!(
                "EXPLAIN SELECT * FROM {} WHERE ST_Intersects({}, ST_MakeEnvelope(0, 0, 1.5, 1.5))",
                quote_ident(table),
                quote_ident(geometry)
            ))
            .unwrap();
        let plan: Vec<String> = stmt
            .query_map([], |r| r.get::<_, String>(1))
            .unwrap()
            .map(Result::unwrap)
            .collect();
        plan.join("\n").contains("RTREE_INDEX_SCAN")
    }

    #[test]
    fn join_preserves_sparse_rowids_and_rtree_on_apply_undo_redo() {
        let Some((db, link)) = places() else { return };
        db.execute_batch("CREATE TABLE extra AS SELECT * FROM (VALUES ('A', 0.9), ('D', 0.5), ('X', 0.1)) v(code, hdi)").unwrap();
        let before = rows(&db, "name");
        let mut project = Project::new("join");
        let mut command = JoinColumns {
            census: None,
            link,
            layer: LayerId::new(),
            table: "places".into(),
            key: "name".into(),
            other_table: "extra".into(),
            other_key: "code".into(),
            columns: vec![("hdi".into(), "hdi".into(), "DOUBLE".into())],
            file_name: "extra.csv".into(),
            source: None,
        };
        for _ in 0..2 {
            command.apply(&mut project).unwrap();
            assert!(has_rtree(&db, "places", "geom"));
            assert_eq!(rows(&db, "name"), before);
            assert!(rows(&db, "hdi")[1].contains("null"));
            command.revert(&mut project).unwrap();
            assert!(has_rtree(&db, "places", "geom"));
            assert_eq!(rows(&db, "name"), before);
            assert!(!columns(&db).contains(&"hdi".into()));
        }
    }

    #[test]
    fn add_column_applies_reverts_and_redoes() {
        let Some((db, link)) = places() else {
            return;
        };
        assert!(has_rtree(&db, "places", "geom"));
        let ids = rows(&db, "name");
        let mut p = Project::new("t");
        let mut add = AddColumn {
            link,
            layer: LayerId::new(),
            table: "places".into(),
            column: "per cent".into(),
            data_type: "DOUBLE".into(),
            expr: "pop / 100 -- a comment".into(),
        };
        assert!(add.touches_data());
        assert_eq!(add.label(), "Add column “per cent”");
        add.apply(&mut p).unwrap();
        assert_eq!(
            rows(&db, "name, \"per cent\""),
            [
                r#"{"fid":0,"name":"A","per cent":0.1}"#,
                r#"{"fid":2,"name":"C","per cent":0.3}"#,
                r#"{"fid":3,"name":"D","per cent":0.4}"#,
            ]
        );
        assert_eq!(rows(&db, "name"), ids);
        assert!(
            has_rtree(&db, "places", "geom"),
            "the index survives the new column"
        );
        add.revert(&mut p).unwrap();
        assert_eq!(columns(&db), ["name", "pop", "geom"]);
        assert_eq!(rows(&db, "name"), ids);
        add.apply(&mut p).unwrap();
        assert_eq!(columns(&db), ["name", "pop", "geom", "per cent"]);
        assert!(has_rtree(&db, "places", "geom"));
    }

    #[test]
    fn set_column_backs_up_and_restores_exactly() {
        let Some((db, link)) = places() else {
            return;
        };
        let before = rows(&db, "name, pop");
        let mut p = Project::new("t");
        let mut set = SetColumn {
            link: link.clone(),
            layer: LayerId::new(),
            table: "places".into(),
            column: "pop".into(),
            expr: "pop * 2 + rowid".into(),
            backup: "__carto_undo_1".into(),
        };
        set.apply(&mut p).unwrap();
        assert_eq!(
            rows(&db, "pop"),
            [
                r#"{"fid":0,"pop":20}"#,
                r#"{"fid":2,"pop":62}"#,
                r#"{"fid":3,"pop":83}"#,
            ]
        );
        assert!(tables(&db).contains(&"__carto_undo_1".to_string()));
        set.revert(&mut p).unwrap();
        assert_eq!(rows(&db, "name, pop"), before);
        assert!(!tables(&db).contains(&"__carto_undo_1".to_string()));
        // Redo backs the values up again; dropping the command drops it.
        set.apply(&mut p).unwrap();
        assert!(tables(&db).contains(&"__carto_undo_1".to_string()));
        drop(set);
        assert_eq!(tables(&db), ["places"]);
        assert!(has_rtree(&db, "places", "geom"));
    }

    #[test]
    fn drop_column_comes_back_with_its_values() {
        let Some((db, link)) = places() else {
            return;
        };
        let before = rows(&db, "name, pop");
        let mut p = Project::new("t");
        let mut drop_pop = DropColumn {
            link,
            layer: LayerId::new(),
            table: "places".into(),
            column: "pop".into(),
            data_type: "INTEGER".into(),
            backup: "__carto_undo_2".into(),
        };
        drop_pop.apply(&mut p).unwrap();
        assert_eq!(columns(&db), ["name", "geom"]);
        assert_eq!(tables(&db), ["__carto_undo_2", "places"]);
        assert!(has_rtree(&db, "places", "geom"));
        drop_pop.revert(&mut p).unwrap();
        assert_eq!(columns(&db), ["name", "geom", "pop"]);
        assert_eq!(rows(&db, "name, pop"), before);
        assert_eq!(tables(&db), ["places"]);
        drop_pop.apply(&mut p).unwrap();
        drop(drop_pop);
        assert_eq!(tables(&db), ["places"]);
    }

    /// A value that fails for one row at run time fails the whole command:
    /// the transaction rolls back and the table is as it was.
    #[test]
    fn a_failure_while_running_changes_nothing() {
        let Some((db, link)) = places() else {
            return;
        };
        let before = rows(&db, "*");
        let mut p = Project::new("t");
        let failing = "CASE WHEN name = 'D' THEN CAST(name AS INTEGER) ELSE pop END";
        let mut add = AddColumn {
            link: link.clone(),
            layer: LayerId::new(),
            table: "places".into(),
            column: "n".into(),
            data_type: "INTEGER".into(),
            expr: failing.into(),
        };
        let error = add.apply(&mut p).unwrap_err().to_string();
        assert!(error.contains("Conversion Error"), "{error}");
        let mut set = SetColumn {
            link: link.clone(),
            layer: LayerId::new(),
            table: "places".into(),
            column: "pop".into(),
            expr: failing.into(),
            backup: "__carto_undo_3".into(),
        };
        let error = set.apply(&mut p).unwrap_err().to_string();
        assert!(error.contains("Conversion Error"), "{error}");
        assert_eq!(rows(&db, "*"), before);
        assert_eq!(tables(&db), ["places"]);
        // The connection is usable afterwards.
        add.expr = "pop".into();
        add.apply(&mut p).unwrap();
        assert_eq!(columns(&db), ["name", "pop", "geom", "n"]);
    }

    #[test]
    fn direct_commands_refuse_nested_values_before_mutation() {
        let Some((db, link)) = places() else { return };
        db.execute_batch("ALTER TABLE places ADD COLUMN vals INTEGER[]")
            .unwrap();
        let before = rows(&db, "name, pop, vals");
        let schema = columns(&db);
        let mut project = Project::new("nested");
        let mut commands: Vec<Box<dyn Command>> = vec![
            Box::new(AddColumn {
                link: link.clone(),
                layer: LayerId::new(),
                table: "places".into(),
                column: "derived".into(),
                data_type: "INTEGER[]".into(),
                expr: "[pop]".into(),
            }),
            Box::new(SetColumn {
                link: link.clone(),
                layer: LayerId::new(),
                table: "places".into(),
                column: "vals".into(),
                expr: "[pop]".into(),
                backup: "__carto_undo_nested_set".into(),
            }),
            Box::new(DropColumn {
                link,
                layer: LayerId::new(),
                table: "places".into(),
                column: "vals".into(),
                data_type: "INTEGER[]".into(),
                backup: "__carto_undo_nested_drop".into(),
            }),
        ];
        for command in &mut commands {
            let error = command.apply(&mut project).unwrap_err().to_string();
            assert!(error.contains("preserving feature IDs"), "{error}");
            assert_eq!(rows(&db, "name, pop, vals"), before);
            assert_eq!(columns(&db), schema);
            assert_eq!(tables(&db), ["places"]);
            assert!(has_rtree(&db, "places", "geom"));
        }
    }

    #[test]
    fn stale_backups_are_dropped() {
        let Some((db, _link)) = places() else {
            return;
        };
        db.execute_batch(
            "CREATE TABLE __carto_undo_7 AS SELECT 1 AS v; CREATE TABLE __carto_undo_8 (v INT);",
        )
        .unwrap();
        drop_undo_tables(&db).unwrap();
        assert_eq!(tables(&db), ["places"]);
    }
}
