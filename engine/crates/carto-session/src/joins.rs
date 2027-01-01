//! Undoable imports of file attributes into an existing vector layer.
pub(crate) mod sheet;
use std::{collections::HashSet, path::Path};

use crate::{
    ColumnInfo, Database, JoinColumns, Session, SessionError, check_column_name,
    sanitize_table_name,
};
use carto_core::command::Command;
use carto_data::JoinSummary;
use carto_data::join::{CensusJoin, JOIN_SNAPSHOT_PREFIX};

impl Session {
    fn census_join(&self, id: &str) -> Result<Option<CensusJoin>, SessionError> {
        let Some(source) = self.layer_source(id)? else {
            return Ok(None);
        };
        if source.snapshot.provider_id != "census" {
            return Ok(None);
        }
        let a = carto_catalog::census::archive(&source.snapshot.dataset_id).ok_or_else(|| {
            SessionError::Other(
                "Unknown Census geography. Review the GEOID vintage before joining.".into(),
            )
        })?;
        let (table, _, _) = self.layer_table(id)?;
        self.db
            .as_ref()
            .ok_or(SessionError::NoDatabase)?
            .census_geoids(table, a.level == "county")?;
        Ok(Some(CensusJoin {
            county: a.level == "county",
            vintage: a.vintage,
        }))
    }

    pub fn table_columns(&self, path: &Path) -> Result<Vec<ColumnInfo>, SessionError> {
        if let Some(db) = &self.db {
            Ok(db.table_columns(path)?)
        } else {
            Ok(Database::open_in_memory()?.table_columns(path)?)
        }
    }

    /// Import a file snapshot and copy its attributes into a layer, as one
    /// undo step. The snapshot stays in the database, including after undo;
    /// later joins get a fresh name so they cannot change an earlier redo.
    pub fn join_table(
        &mut self,
        id: &str,
        path: &Path,
        key: &str,
        other_key: &str,
        columns: Option<&[String]>,
        prefix: Option<&str>,
    ) -> Result<JoinSummary, SessionError> {
        self.join_table_job(
            id,
            path,
            key,
            other_key,
            columns,
            prefix,
            crate::JobRequest::default(),
        )?
        .into_new()
    }

    /// Keyed private join preparation. Snapshot/SQL are owned by a candidate
    /// database; final History publication alone exposes its columns and source
    /// snapshot. A retry reads neither the source nor the live database again.
    #[allow(clippy::too_many_arguments)]
    pub fn join_table_job(
        &mut self,
        id: &str,
        path: &Path,
        key: &str,
        other_key: &str,
        columns: Option<&[String]>,
        prefix: Option<&str>,
        request: crate::JobRequest,
    ) -> Result<crate::Started<JoinSummary>, SessionError> {
        let handle = match self
            .register_job(crate::JobSpec::import("data.join.apply", request).run_inline())?
        {
            crate::JobTicket::Existing(record) => return Ok(crate::Started::Existing(record)),
            crate::JobTicket::New(handle) => handle,
        };
        handle.start()?;
        handle.progress("prepare-private-join", 0, None);
        let result = (|| {
            let prepared = self.prepare_data_publication()?;
            let other_table =
                next_snapshot_name(self.db.as_ref().ok_or(SessionError::NoDatabase)?)?;
            let command = self.with_preparing_data(prepared.link.clone(), |session| {
                session.join_command(id, path, key, other_key, columns, prefix, other_table)
            })?;
            prepared
                .database
                .import_join_snapshot(path, &command.other_table)?;
            let summary = prepared.database.join_summary(
                &command.table,
                &command.key,
                &command.other_table,
                &command.other_key,
            )?;
            let label = command.label();
            self.commit_prepared_data(prepared, label, None, vec![Box::new(command)])?;
            Ok(summary)
        })();
        let value=result.as_ref().ok().map(|summary|serde_json::json!({"layer_id":id,"join":summary,"rollback_scope":"document-only"}));
        handle
            .finish(result, Vec::new(), value)
            .map(crate::Started::New)
    }

    /// [`join_table`](Self::join_table)'s checks and command, for the
    /// `data.join.apply` change-set step (#505), with the signature of
    /// every #44 preparer. It holds `&self`, so it imports nothing: the
    /// file's keys are checked where the file is (duplicate keys, also
    /// after conversion, are refused here as the direct call refuses them),
    /// and the command snapshots `path` when it first runs (under a
    /// snapshot name no other join has). The names the joined columns get
    /// come from [`join_targets`](Self::join_targets).
    pub(crate) fn prepare_join_table(
        &self,
        id: &str,
        path: &Path,
        key: &str,
        other_key: &str,
        columns: Option<&[String]>,
        prefix: Option<&str>,
    ) -> Result<Option<Box<dyn Command>>, SessionError> {
        let other_table = format!("{JOIN_SNAPSHOT_PREFIX}{}", uuid::Uuid::new_v4().as_u128());
        let mut command =
            self.join_command(id, path, key, other_key, columns, prefix, other_table)?;
        self.db
            .as_ref()
            .ok_or(SessionError::NoDatabase)?
            .check_join_file_keys(&command.table, &command.key, path, &command.other_key)?;
        if let Some(link) = &self.preparing_data_link {
            // Commit preparation owns a private database. Copy source bytes
            // before History opens; apply only joins already-owned tables.
            link.prepare_join_snapshot(path, &command.other_table)?;
            command.source = None;
        } else {
            command.source = Some(path.to_path_buf());
        }
        Ok(Some(Box::new(command)))
    }

    /// The `(file column, layer column)` names of the join
    /// [`prepare_join_table`](Self::prepare_join_table) prepares on the
    /// same arguments, in order, after the same layer, lock and column
    /// checks: the destination columns a change-set step pins in its ledger.
    pub(crate) fn join_targets(
        &self,
        id: &str,
        path: &Path,
        key: &str,
        other_key: &str,
        columns: Option<&[String]>,
        prefix: Option<&str>,
    ) -> Result<Vec<(String, String)>, SessionError> {
        let mut command =
            self.join_command(id, path, key, other_key, columns, prefix, String::new())?;
        Ok(std::mem::take(&mut command.columns)
            .into_iter()
            .map(|(source, target, _)| (source, target))
            .collect())
    }

    /// The join's checks, in order: the layer (a vector layer of the
    /// project database) and its lock, the file's columns, the keys, the
    /// chosen columns and the names they get. The command reads
    /// `other_table`, which the caller fills.
    #[allow(clippy::too_many_arguments)]
    fn join_command(
        &self,
        id: &str,
        path: &Path,
        key: &str,
        other_key: &str,
        columns: Option<&[String]>,
        prefix: Option<&str>,
        other_table: String,
    ) -> Result<JoinColumns, SessionError> {
        self.require_mutable_vector_data(id)?;
        let (table, _, _) = self.layer_table(id)?;
        self.check_unlocked(Self::parse_id(id)?)?;
        let db = self.db.as_ref().ok_or(SessionError::NoDatabase)?;
        let census = self.census_join(id)?;
        if let Some(rule) = census
            && key.eq_ignore_ascii_case("GEOID")
        {
            rule.check_file(db, path, other_key)?;
        }
        Self::build_join(
            census,
            db,
            self.data_link()?,
            table.to_owned(),
            Self::parse_id(id)?,
            path,
            key,
            other_key,
            columns,
            prefix,
            other_table,
            db.table_columns(path)?,
            &[],
        )
    }

    /// Shared checks for file joins and detached workbook snapshots. The
    /// caller validates the destination's identity and edit permissions.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn build_join(
        census: Option<CensusJoin>,
        db: &Database,
        link: crate::data_commands::DataLink,
        table: String,
        layer: carto_core::LayerId,
        path: &Path,
        key: &str,
        other_key: &str,
        columns: Option<&[String]>,
        prefix: Option<&str>,
        other_table: String,
        source_columns: Vec<ColumnInfo>,
        replacing: &[String],
    ) -> Result<JoinColumns, SessionError> {
        let mut layer_columns = db.describe(&table)?;
        layer_columns.retain(|c| !replacing.contains(&c.name));
        let find = |columns: &[ColumnInfo], name: &str| -> Result<ColumnInfo, SessionError> {
            columns
                .iter()
                .find(|c| c.name.eq_ignore_ascii_case(name))
                .cloned()
                .ok_or_else(|| SessionError::Other(format!("no column named “{name}”")))
        };
        let key = find(&layer_columns, key)?;
        let other_key = find(&source_columns, other_key)?;
        if census.is_some() && !key.name.eq_ignore_ascii_case("GEOID") {
            return Err(SessionError::Other(
                "Select GEOID as the Census boundary key for a geography join.".into(),
            ));
        }
        let chosen = match columns {
            Some(names) => names
                .iter()
                .map(|name| find(&source_columns, name))
                .collect::<Result<Vec<_>, _>>()?,
            None => source_columns
                .into_iter()
                .filter(|c| c.name != other_key.name)
                .collect(),
        };
        if chosen.is_empty() {
            return Err(SessionError::Other(
                "choose at least one column to join".into(),
            ));
        }
        let stem =
            sanitize_table_name(path.file_stem().and_then(|s| s.to_str()).unwrap_or("table"));
        let mut names: HashSet<String> = layer_columns
            .iter()
            .map(|c| c.name.to_lowercase())
            .collect();
        let mut joined = Vec::new();
        let mut sources = HashSet::new();
        for column in chosen {
            db.check_column_update_type(&column.name, &column.data_type)?;
            if !sources.insert(column.name.to_lowercase()) {
                return Err(SessionError::Other(format!(
                    "column “{}” was selected more than once",
                    column.name
                )));
            }
            let target = match prefix {
                Some(prefix) => format!("{prefix}{}", column.name),
                None if names.contains(&column.name.to_lowercase()) => {
                    format!("{stem}_{}", column.name)
                }
                None => column.name.clone(),
            };
            check_column_name(&target)?;
            if !names.insert(target.to_lowercase()) {
                return Err(SessionError::Other(format!(
                    "the joined column “{target}” already exists; choose a different prefix"
                )));
            }
            joined.push((column.name, target, column.data_type));
        }
        if census.is_some()
            && joined.iter().all(|(name, _, _)| {
                matches!(name.to_ascii_uppercase().as_str(), "GEOLEVEL" | "VINTAGE")
            })
        {
            return Err(SessionError::Other(
                "Choose a separate statistics measure to join on GEOID.".into(),
            ));
        }
        Ok(JoinColumns {
            census,
            link,
            layer,
            table,
            key: key.name,
            other_table,
            other_key: other_key.name,
            columns: joined,
            file_name: path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned(),
            source: None,
        })
    }
}

/// The first `__carto_join_<n>` no table of `db` has.
fn next_snapshot_name(db: &Database) -> Result<String, SessionError> {
    let existing = db.list_tables()?;
    let mut suffix = 1;
    loop {
        let name = format!("{JOIN_SNAPSHOT_PREFIX}{suffix}");
        if !existing.iter().any(|t| t.name.eq_ignore_ascii_case(&name)) {
            return Ok(name);
        }
        suffix += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project() -> Option<(Session, String, tempfile::TempDir)> {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("places.geojson");
        std::fs::write(&file, r#"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{"key":1,"name":"A"},"geometry":{"type":"Point","coordinates":[1,1]}},{"type":"Feature","properties":{"key":2,"name":"B"},"geometry":{"type":"Point","coordinates":[2,2]}},{"type":"Feature","properties":{"key":3,"name":"C"},"geometry":{"type":"Point","coordinates":[3,3]}}]}"#).unwrap();
        let mut session = Session::new("join");
        let id = match session.import_vector(&file, None) {
            Ok(layer) => layer.id,
            Err(e) => {
                eprintln!("skipping: spatial unavailable ({e})");
                return None;
            }
        };
        Some((session, id, dir))
    }

    #[test]
    fn editorial_join_checks_duplicates_nulls_geometry_and_one_undo() {
        let data = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../testdata");
        let original = data.join("m5.5/editorial.csv");
        let mut map = Session::new("Editorial");
        let id = map
            .import_vector(&data.join("tetons/towns.geojson"), None)
            .unwrap()
            .id;
        let before = map.describe_layer(&id).unwrap();
        assert_eq!(before.row_count, 11);
        let table = carto_data::quote_ident(&before.table);
        let geom = carto_data::quote_ident(&before.geometry_column);
        let inspect = |map: &Session| {
            map.database()
                .unwrap()
                .query_json(&format!("SELECT rowid AS fid, gnis_id, ST_AsText({geom}) AS point FROM {table} ORDER BY rowid"))
                .unwrap()
        };
        let features = inspect(&map);
        let columns = ["numerator".to_owned(), "denominator".to_owned()];
        let join = |map: &mut Session, path: &Path| {
            map.join_table(&id, path, "gnis_id", "gnis_id", Some(&columns), None)
        };
        assert!(join(&mut map, &original).is_err());
        assert_eq!(map.describe_layer(&id).unwrap(), before);
        let dir = tempfile::tempdir().unwrap();
        let subset = dir.path().join("five.csv");
        let rows = std::fs::read_to_string(original).unwrap();
        std::fs::write(&subset, rows.lines().take(6).collect::<Vec<_>>().join("\n")).unwrap();
        let result = join(&mut map, &subset).unwrap();
        assert_eq!(result.matched, 5);
        assert_eq!(result.unmatched_layer_rows, 6);
        assert_eq!(result.unmatched_other_rows, 0);
        assert_eq!(result.unconvertible_keys, 0);
        assert_eq!(
            map.database().unwrap().query_json(&format!("SELECT count(*) AS absent FROM {table} WHERE denominator IS NULL AND numerator IS NULL")).unwrap(),
            [r#"{"absent":6}"#]
        );
        assert_eq!(features, inspect(&map));
        map.undo().unwrap();
        assert_eq!(map.describe_layer(&id).unwrap(), before);
        assert_eq!(features, inspect(&map));
    }

    #[test]
    fn join_reports_failed_casts_keeps_ids_and_undoes_one_step() {
        let Some((mut session, id, dir)) = project() else {
            return;
        };
        let csv = dir.path().join("stats.csv");
        std::fs::write(&csv, "code,hdi\n1,0.9\n3,0.5\nbad,0.8\n4,0.7\n").unwrap();
        let ids = session
            .database()
            .unwrap()
            .query_json("SELECT rowid AS fid FROM places ORDER BY rowid")
            .unwrap();
        let summary = session
            .join_table(&id, &csv, "key", "code", None, None)
            .unwrap();
        assert_eq!(
            summary,
            JoinSummary {
                matched: 2,
                unmatched_layer_rows: 1,
                unmatched_other_rows: 2,
                unconvertible_keys: 1
            }
        );
        assert_eq!(session.undo_label(), Some("Join “stats.csv”"));
        assert!(
            session
                .describe_layer(&id)
                .unwrap()
                .columns
                .iter()
                .any(|c| c.name == "hdi")
        );
        assert!(
            session
                .check_style_sql(&id, crate::StyleSqlKind::Number, "hdi")
                .unwrap()
                .is_none()
        );
        let rows = session
            .database()
            .unwrap()
            .query_json("SELECT hdi FROM places ORDER BY rowid")
            .unwrap();
        assert_eq!(rows, ["{\"hdi\":0.9}", "{\"hdi\":null}", "{\"hdi\":0.5}"]);
        assert_eq!(
            session
                .database()
                .unwrap()
                .query_json("SELECT rowid AS fid FROM places ORDER BY rowid")
                .unwrap(),
            ids
        );
        session.undo().unwrap();
        assert!(
            !session
                .describe_layer(&id)
                .unwrap()
                .columns
                .iter()
                .any(|c| c.name == "hdi")
        );
        assert!(
            session
                .database()
                .unwrap()
                .list_tables()
                .unwrap()
                .iter()
                .any(|t| t.name == "__carto_join_1")
        );
        // A redo uses the imported snapshot even if the original file changed.
        std::fs::write(&csv, "code,hdi\n1,0.1\n").unwrap();
        session.redo().unwrap();
        assert_eq!(
            session
                .database()
                .unwrap()
                .query_json("SELECT hdi FROM places ORDER BY rowid")
                .unwrap(),
            rows
        );
        let package = dir.path().join("joined.bcarto");
        session.save_package(&package).unwrap();
        session.undo().unwrap(); // The command follows the database after Save As.
        assert!(
            !session
                .describe_layer(&id)
                .unwrap()
                .columns
                .iter()
                .any(|c| c.name == "hdi")
        );
        session.redo().unwrap();
        drop(session);
        let reopened = Session::open_package(&package).unwrap();
        assert!(
            reopened
                .describe_layer(&id)
                .unwrap()
                .columns
                .iter()
                .any(|c| c.name == "hdi")
        );
    }

    #[test]
    fn imports_cannot_replace_join_snapshots_or_change_redo_values() {
        let Some((mut session, id, dir)) = project() else {
            return;
        };
        let csv = dir.path().join("stats.csv");
        std::fs::write(&csv, "code,hdi\n1,0.9\n3,0.5\n").unwrap();
        session
            .join_table(&id, &csv, "key", "code", None, None)
            .unwrap();
        let joined = || "SELECT rowid AS fid, key, hdi FROM places ORDER BY rowid";
        let before = session.database().unwrap().query_json(joined()).unwrap();
        let snapshot = session
            .database()
            .unwrap()
            .list_tables()
            .unwrap()
            .into_iter()
            .find(|table| table.name.starts_with(JOIN_SNAPSHOT_PREFIX))
            .unwrap()
            .name;
        let replacement = r#"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{"code":1,"hdi":0.1},"geometry":{"type":"Point","coordinates":[0,0]}}]}"#;
        // This was the old snapshot name. It remains a valid ordinary
        // import, but cannot replace the join's now-reserved source.
        let ordinary = dir.path().join("places_join_stats.geojson");
        std::fs::write(&ordinary, replacement).unwrap();
        session.import_vector(&ordinary, None).unwrap();
        session.undo().unwrap(); // Remove the ordinary imported layer.
        session.undo().unwrap(); // Remove the joined columns.
        std::fs::write(&csv, "code,hdi\n1,0.2\n").unwrap();
        session.redo().unwrap();
        assert_eq!(
            session.database().unwrap().query_json(joined()).unwrap(),
            before
        );
        for name in [snapshot.clone(), snapshot.to_ascii_uppercase()] {
            let reserved = dir.path().join(format!("{name}.geojson"));
            std::fs::write(&reserved, replacement).unwrap();
            let project = session.project.clone();
            let history = session.undo_label().map(str::to_owned);
            // Session filenames are normalized into the user namespace;
            // an explicit reserved table name is refused by Database.
            let imported = session.import_vector(&reserved, None).unwrap();
            assert_ne!(
                session.describe_layer(&imported.id).unwrap().table,
                snapshot
            );
            assert_eq!(
                session.database().unwrap().query_json(joined()).unwrap(),
                before
            );
            session.undo().unwrap();
            assert_eq!(
                crate::revision::content(&session.project),
                crate::revision::content(&project)
            );
            assert_eq!(session.undo_label(), history.as_deref());
            assert_eq!(
                session.database().unwrap().query_json(joined()).unwrap(),
                before
            );
        }
        // A later join gets a new immutable snapshot even after undo.
        session
            .join_table(&id, &csv, "key", "code", None, Some("later_"))
            .unwrap();
        assert_eq!(
            session
                .database()
                .unwrap()
                .list_tables()
                .unwrap()
                .iter()
                .filter(|table| table.name.starts_with(JOIN_SNAPSHOT_PREFIX))
                .count(),
            2
        );
        session.undo().unwrap();
        session.undo().unwrap();
        session.redo().unwrap();
        assert_eq!(
            session.database().unwrap().query_json(joined()).unwrap(),
            before
        );
    }

    #[test]
    fn tile_layers_refuse_joins_before_reading_files_or_changing_data() {
        let Some((mut session, _, dir)) = project() else {
            return;
        };
        let layer = session
            .add_vector_tile_layer(crate::VectorTileSpec {
                name: "Water".into(),
                url: crate::TileUrl::Xyz("https://tiles.example/{z}/{x}/{y}.pbf".into()),
                source_layer: "water".into(),
                min_zoom: 0,
                max_zoom: 14,
                attribution: None,
            })
            .unwrap();
        let before = session.project.clone();
        let tables = session.database().unwrap().list_tables().unwrap();
        let revision = session.data_revision;
        let undo = session.undo_label().map(str::to_owned);
        let error = session
            .join_table(
                &layer.id,
                &dir.path().join("missing.csv"),
                "fid",
                "id",
                None,
                None,
            )
            .unwrap_err()
            .to_string();
        assert!(error.contains("require imported vector data"), "{error}");
        assert_eq!(session.project, before);
        assert_eq!(session.database().unwrap().list_tables().unwrap(), tables);
        assert_eq!(session.data_revision, revision);
        assert_eq!(session.undo_label(), undo.as_deref());
    }

    #[test]
    fn duplicate_and_colliding_keys_fail_without_mutation() {
        let Some((mut session, id, dir)) = project() else {
            return;
        };
        let csv = dir.path().join("stats.csv");
        // Differently spelled text keys collide after casting to BIGINT.
        std::fs::write(&csv, "code,hdi\n1,0.9\n01,0.5\nbad,0.8\n").unwrap();
        let before = session.database().unwrap().list_tables().unwrap();
        let undo = session.undo_label().map(str::to_owned);
        assert!(
            session
                .join_table(&id, &csv, "key", "code", None, None)
                .unwrap_err()
                .to_string()
                .contains("duplicate")
        );
        assert_eq!(session.database().unwrap().list_tables().unwrap(), before);
        assert_eq!(session.undo_label(), undo.as_deref());
        std::fs::write(&csv, "code,name\n1,other\n").unwrap();
        assert!(
            session
                .join_table(&id, &csv, "key", "code", None, Some(""))
                .is_err()
        );
        assert!(
            session
                .join_table(&id, &csv, "missing", "code", None, None)
                .is_err()
        );
        assert!(
            session
                .join_table(
                    &id,
                    &csv,
                    "key",
                    "code",
                    Some(&["name".into(), "NAME".into()]),
                    None,
                )
                .unwrap_err()
                .to_string()
                .contains("more than once")
        );
        assert_eq!(session.database().unwrap().list_tables().unwrap(), before);
        session
            .join_table(&id, &csv, "key", "code", None, None)
            .unwrap();
        assert!(
            session
                .describe_layer(&id)
                .unwrap()
                .columns
                .iter()
                .any(|c| c.name == "stats_name")
        );
        session.set_layer_locked(&id, true).unwrap();
        assert!(
            session
                .join_table(&id, &csv, "key", "code", None, Some("another_"))
                .unwrap_err()
                .to_string()
                .contains("locked")
        );
    }

    #[test]
    fn committed_joins_invalidate_snapshots_and_rejected_private_candidates_preserve_them() {
        let Some((mut session, id, dir)) = project() else {
            return;
        };
        let csv = dir.path().join("stats.csv");
        for (contents, succeeds) in [
            ("code,hdi\n1,0.9\n1,0.5\n", false),
            ("code,hdi\n1,0.9\n3,0.5\n", true),
        ] {
            std::fs::write(&csv, contents).unwrap();
            let version = session
                .snapshot_svg_export(160, 100, &crate::SvgExportOptions::default())
                .unwrap()
                .data_version();
            assert_eq!(
                session
                    .join_table(&id, &csv, "key", "code", None, None)
                    .is_ok(),
                succeeds
            );
            let stale = Err(SessionError::Other("stale column binding".into()));
            let validation = session.complete_svg_export(version, &stale);
            if succeeds {
                assert_eq!(
                    validation.unwrap_err().to_string(),
                    "Map data changed during export; try again"
                );
            } else {
                validation.unwrap();
            }
        }
    }

    #[test]
    fn nested_file_columns_are_refused_before_import_without_changing_ids_or_history() {
        let Some((mut session, id, dir)) = project() else {
            return;
        };
        let file = dir.path().join("nested.parquet");
        session.database().unwrap().execute_batch(&format!(
            "COPY (SELECT * FROM (VALUES (1, [10,20], 0.9), (3, [30], 0.5)) v(code, vals, hdi)) TO '{}' (FORMAT PARQUET)",
            file.to_string_lossy().replace('\'', "''")
        )).unwrap();
        let tables = session.database().unwrap().list_tables().unwrap();
        let ids = session
            .database()
            .unwrap()
            .query_json("SELECT rowid AS fid FROM places ORDER BY rowid")
            .unwrap();
        let undo = session.undo_label().map(str::to_owned);
        let error = session
            .join_table(&id, &file, "key", "code", None, None)
            .unwrap_err()
            .to_string();
        assert!(
            error.contains("vals") && error.contains("preserving feature IDs"),
            "{error}"
        );
        assert_eq!(session.database().unwrap().list_tables().unwrap(), tables);
        assert_eq!(session.undo_label(), undo.as_deref());
        assert_eq!(
            session
                .database()
                .unwrap()
                .query_json("SELECT rowid AS fid FROM places ORDER BY rowid")
                .unwrap(),
            ids
        );
        session
            .join_table(&id, &file, "key", "code", Some(&["hdi".into()]), None)
            .unwrap();
        assert_eq!(
            session
                .database()
                .unwrap()
                .query_json("SELECT rowid AS fid FROM places ORDER BY rowid")
                .unwrap(),
            ids
        );
    }
}
