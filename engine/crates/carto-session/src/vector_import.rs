//! Privately prepared vector data, published with its document commit (#579).
//! Preparation never mutates the live database or opens a History transaction.
pub mod local;
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use carto_core::{
    Bbox, Crs, Layer, VectorSource, View,
    command::{AddLayer, SetView},
};
use carto_data::{Database, ImportSummary, sanitize_table_name};

use crate::{DataVersion, LayerSummary, Session, SessionError};

/// Import-time observations; ordinary layer inspection keeps LayerSummary's
/// established shape and does not invent diagnostics for historical imports.
#[derive(Debug, Clone, serde::Serialize)]
pub struct LayerImportSummary {
    #[serde(flatten)]
    pub layer: LayerSummary,
    /// None for an importer which did not record these vector diagnostics.
    pub import_diagnostics: Option<carto_data::ImportDiagnostics>,
}

/// Owned read basis for an import. The cloned source connection keeps its
/// original private file lease; preparing can run without a Session/Engine lock.
pub struct VectorImportSnapshot {
    document_id: String,
    instance: u64,
    version: Option<DataVersion>,
    database: Option<Database>,
    source: PathBuf,
    source_window: Option<Bbox>,
    name: Option<String>,
    crs: Crs,
    view: View,
    empty: bool,
}

/// A complete candidate database and model edit. Every connection retains its
/// staging directory. Discarding this value publishes neither tables nor layers.
pub struct PreparedVectorImport {
    kml_refresh: Option<carto_data::local::KmlRefresh>,
    basis: VectorImportSnapshot,
    database: Database,
    linked: Database,
    layer: Layer,
    view: Option<View>,
    imported: ImportSummary,
    staging_path: PathBuf,
}

impl VectorImportSnapshot {
    /// Read `path` instead of the file named when the snapshot was taken:
    /// an acquisition (#336) snapshots the document under the lock before
    /// it knows which file its download will deliver.
    pub(crate) fn set_source(&mut self, path: &Path) {
        self.source = path.to_path_buf();
    }

    /// A coarse envelope in the verified source CRS, before exact clipping.
    pub(crate) fn set_source_window(&mut self, window: Bbox) {
        self.source_window = Some(window);
    }

    pub fn prepare(self) -> Result<PreparedVectorImport, SessionError> {
        self.prepare_inputs(None)
    }

    fn prepare_inputs(
        self,
        selection: Option<&local::Plan<'_>>,
    ) -> Result<PreparedVectorImport, SessionError> {
        let directory = Arc::new(
            tempfile::Builder::new()
                .prefix("carto-vector-stage-")
                .tempdir()
                .map_err(|e| SessionError::Other(format!("staging vector import: {e}")))?,
        );
        let staging_path = directory.path().to_path_buf();
        let path = directory.path().join("candidate.duckdb");
        let recovery = staging_path.clone();
        let result = (|| {
            if let Some(database) = &self.database {
                database.copy_to_file(&path)?;
            }
            let mut database = if selection.is_some() {
                Database::open_local_candidate(Some(&path))?
            } else {
                Database::open(&path)?
            };
            database.retain_directory(directory);
            if let Some(plan) = selection {
                plan.file.archive_gpx(&database, &plan.archive)?;
            }
            let mut layers = Vec::new();
            let mut first = None;
            let mut view = None;
            for i in 0..selection.map_or(1, |s| s.selection.layers.len()) {
                let input = selection.map(|p| (p, &p.selection.layers[i]));
                let (layer, imported, fit) = self.populate(&database, input)?;
                first.get_or_insert(imported);
                view = view.or(fit);
                layers.push(layer);
            }
            let imported = first.ok_or_else(|| SessionError::Other("No layers selected".into()))?;
            let layer = if let Some(plan) = selection
                && plan.file.report.kml.is_some()
            {
                plan.assemble_kml(
                    self.source
                        .file_stem()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .into_owned(),
                    layers,
                )?
            } else if layers.len() == 1 {
                layers.remove(0)
            } else {
                Layer::group(
                    self.source
                        .file_stem()
                        .unwrap_or_default()
                        .to_string_lossy(),
                    layers,
                )
            };
            let linked = database.try_clone()?;
            Ok(PreparedVectorImport {
                kml_refresh: selection.and_then(|p| p.selection.refresh.clone()),
                basis: self,
                database,
                linked,
                layer,
                view,
                imported,
                staging_path,
            })
        })();
        result.map_err(|error| crate::prepared_data::preparation_failure(error, &recovery))
    }

    fn populate(
        &self,
        database: &Database,
        input: Option<(&local::Plan<'_>, &carto_data::local::LocalChoice)>,
    ) -> Result<(Layer, ImportSummary, Option<View>), SessionError> {
        let stem = self
            .source
            .file_stem()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| "layer".into());
        let display_name = match input {
            Some((plan, choice)) => plan.file.layer(choice)?.name.clone(),
            None => self.name.clone().unwrap_or_else(|| stem.clone()),
        };
        let base = sanitize_table_name(&stem);
        let tables: std::collections::HashSet<_> = database
            .list_tables()?
            .into_iter()
            .map(|table| table.name)
            .collect();
        let table = if tables.contains(&base) {
            (2_u64..)
                .map(|n| format!("{base}_{n}"))
                .find(|name| !tables.contains(name))
                .expect("unused table suffix")
        } else {
            base
        };
        // Import never rewrites data used by a pre-existing layer. Its History
        // command owns only the added layer; an unreferenced new table is safe
        // after Undo, whereas overwriting an old table was not reversible.
        let mut imported = match input {
            Some((plan, choice)) => plan
                .file
                .materialize_interruptible(database, &table, choice, plan.stop)?,
            None => database.import_vector_window(&self.source, &table, self.source_window)?,
        };
        let crs = imported
            .resolved_source_crs
            .as_deref()
            .map(Crs::parse_auth_string)
            .unwrap_or(Crs::WGS84);
        imported
            .diagnostics
            .apply_document_crs(crs.to_auth_string(), imported.resolved_source_crs.is_none());
        let geometry_column = imported.geometry_column.clone().ok_or_else(|| {
            SessionError::Other(format!("{} has no geometry column", self.source.display()))
        })?;
        let columns = database.describe(&table)?;
        let columns: Vec<&str> = columns.iter().map(|c| c.name.as_str()).collect();
        let geometry_types = database.geometry_types(&table, &geometry_column)?;
        let geometry_types: Vec<&str> = geometry_types.iter().map(String::as_str).collect();
        let style = crate::library::default_style_for(
            &format!("{display_name} {stem}"),
            &geometry_types,
            &geometry_column,
            &columns,
        );
        let extent = database.extent_transformed(
            &table,
            &geometry_column,
            &crs.to_auth_string(),
            &self.crs.to_auth_string(),
        )?;
        let mut layer = Layer::vector(
            display_name,
            VectorSource::Table {
                table,
                geometry_column,
                crs,
                derived: None,
            },
            style,
        );
        let view = extent
            .filter(|extent| self.empty && extent.is_valid())
            .map(|extent| extent.padded(0.05))
            .filter(Bbox::is_valid)
            .map(|extent| View {
                extent,
                ..self.view.clone()
            });
        if let Some((plan, choice)) = input {
            layer.source = Some(plan.source(&self.source, choice)?);
        }
        Ok((layer, imported, view))
    }
}

impl PreparedVectorImport {
    /// Logical size of the whole candidate database being published, not
    /// the growth attributable to one table. Include uncheckpointed data.
    pub(crate) fn database_bytes(&self) -> Option<u64> {
        let db = self
            .staging_path
            .join("candidate.duckdb")
            .metadata()
            .ok()?
            .len();
        let wal = match self.staging_path.join("candidate.duckdb.wal").metadata() {
            Ok(m) => m.len(),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => 0,
            Err(_) => return None,
        };
        db.checked_add(wal)
    }

    pub fn import_diagnostics(&self) -> &carto_data::ImportDiagnostics {
        &self.imported.diagnostics
    }

    /// Keep only the rows that intersect `bounds` (lon/lat), for an
    /// acquisition clipped to its area (#336): deleted from the private
    /// candidate table before anything is published, the row count and
    /// extent recounted, and the first layer's view refitted. Returns the
    /// rows left.
    pub(crate) fn clip_to_lonlat_bounds(
        &mut self,
        bounds: carto_catalog::GeographicBounds,
    ) -> Result<u64, SessionError> {
        let (table, geometry_column, crs) = self.table_source()?;
        let rows = self.database.clip_to_lonlat(
            &table,
            &geometry_column,
            &crs,
            [bounds.west, bounds.south, bounds.east, bounds.north],
        )?;
        self.recount(rows, &table, &geometry_column, &crs)
    }

    /// Keep only the rows that intersect the lon/lat shape `wkt` (#778),
    /// each cut to it with `cut`, as [`Self::clip_to_lonlat_bounds`] keeps
    /// the rows of a rectangle: the row count and extent recounted and the
    /// first layer's view refitted. Returns the rows left.
    pub(crate) fn clip_to_lonlat_shape(
        &mut self,
        wkt: &str,
        cut: bool,
    ) -> Result<u64, SessionError> {
        let (table, geometry_column, crs) = self.table_source()?;
        let rows = self
            .database
            .clip_to_lonlat_shape(&table, &geometry_column, &crs, wkt, cut)?;
        self.recount(rows, &table, &geometry_column, &crs)
    }

    /// The candidate's table, geometry column and CRS.
    fn table_source(&self) -> Result<(String, String, String), SessionError> {
        match &self.layer.kind {
            carto_core::LayerKind::Vector {
                source:
                    VectorSource::Table {
                        table,
                        geometry_column,
                        crs,
                        ..
                    },
                ..
            } => Ok((table.clone(), geometry_column.clone(), crs.to_auth_string())),
            _ => Err(SessionError::Other(
                "the import is not a vector table".into(),
            )),
        }
    }

    /// After a clip: `rows` left, the extent recounted, the view refitted.
    fn recount(
        &mut self,
        rows: i64,
        table: &str,
        geometry_column: &str,
        crs: &str,
    ) -> Result<u64, SessionError> {
        self.imported.rows = rows;
        let map_crs = self.basis.crs.to_auth_string();
        let extent = self
            .database
            .extent_transformed(table, geometry_column, crs, &map_crs)?;
        self.view = extent
            .filter(|extent| self.basis.empty && extent.is_valid())
            .map(|extent| extent.padded(0.05))
            .filter(Bbox::is_valid)
            .map(|extent| View {
                extent,
                ..self.basis.view.clone()
            });
        Ok(rows.max(0) as u64)
    }

    /// The candidate table's extent in lon/lat; `None` when it is empty.
    pub(crate) fn lonlat_extent(&self) -> Result<Option<Bbox>, SessionError> {
        let carto_core::LayerKind::Vector {
            source:
                VectorSource::Table {
                    table,
                    geometry_column,
                    crs,
                    ..
                },
            ..
        } = &self.layer.kind
        else {
            return Ok(None);
        };
        Ok(self.database.extent_transformed(
            table,
            geometry_column,
            &crs.to_auth_string(),
            carto_catalog::AREA_CRS,
        )?)
    }

    /// The candidate's private database, for checks before publication.
    pub(crate) fn candidate(&self) -> &Database {
        &self.database
    }

    /// The candidate table's name and its geometry column.
    pub(crate) fn table(&self) -> Option<(&str, &str)> {
        match &self.layer.kind {
            carto_core::LayerKind::Vector {
                source:
                    VectorSource::Table {
                        table,
                        geometry_column,
                        ..
                    },
                ..
            } => Some((table, geometry_column)),
            _ => None,
        }
    }

    /// Record where the layer's data came from (#57): the layer carries it
    /// in the same `AddLayer`, so one Undo removes layer and record.
    pub(crate) fn set_layer_source(&mut self, source: carto_core::LayerSource) {
        self.layer.source = Some(source);
    }

    /// Whether `s` is still the document, data version, CRS and (for an
    /// empty map) view this import was prepared against: the check a
    /// commit makes before it publishes the candidate database.
    pub(crate) fn basis_matches(&self, s: &Session) -> bool {
        self.basis.document_id == s.document_id().to_string()
            && self.basis.instance == s.terrain_instance()
            && self.basis.version == s.vector_import_version()
            && self.basis.crs == s.project.crs
            && self.basis.empty == s.project.layers.is_empty()
            && (!self.basis.empty || self.basis.view == s.project.view)
    }

    /// The candidate's layer as prepared (its table, geometry column, CRS).
    pub(crate) fn layer(&self) -> &Layer {
        &self.layer
    }

    /// The parts a caller publishing the candidate database itself needs
    /// (a refresh, #360): the basis, the database and its linked clone, the
    /// prepared layer and the staging directory.
    pub(crate) fn into_publication(
        self,
    ) -> (VectorImportSnapshot, Database, Database, Layer, PathBuf) {
        (
            self.basis,
            self.database,
            self.linked,
            self.layer,
            self.staging_path,
        )
    }
}

impl Session {
    pub(crate) fn add_vector_diagnosed(
        &mut self,
        path: &Path,
        name: Option<&str>,
    ) -> Result<LayerImportSummary, SessionError> {
        let prepared = self.snapshot_vector_import(path, name)?.prepare()?;
        let diagnostics = prepared.import_diagnostics().clone();
        let layer = self.commit_vector_import(prepared)?;
        Ok(LayerImportSummary {
            layer,
            import_diagnostics: Some(diagnostics),
        })
    }
    /// Capture only metadata and an independent read connection; no import runs.
    pub fn snapshot_vector_import(
        &self,
        path: &Path,
        name: Option<&str>,
    ) -> Result<VectorImportSnapshot, SessionError> {
        Ok(VectorImportSnapshot {
            document_id: self.document_id().to_string(),
            instance: self.terrain_instance(),
            version: self.vector_import_version(),
            database: self.db.as_ref().map(Database::try_clone).transpose()?,
            source: path.to_path_buf(),
            source_window: None,
            name: name.map(str::to_owned),
            crs: self.project.crs.clone(),
            view: self.project.view.clone(),
            empty: self.project.layers.is_empty(),
        })
    }

    pub(crate) fn vector_import_version(&self) -> Option<DataVersion> {
        self.db.as_ref().map(|database| DataVersion {
            database_id: database.id(),
            revision: self.data_revision,
        })
    }

    /// Atomically publish the prepared database, shared DataLink and project/
    /// History revision. A Stop before final publication compensates only model
    /// commands, because no live data was modified during their application.
    pub fn commit_vector_import(
        &mut self,
        prepared: PreparedVectorImport,
    ) -> Result<LayerSummary, SessionError> {
        let label = format!("Import “{}”", prepared.layer.name);
        self.commit_vector_import_as(prepared, label)
    }

    /// [`commit_vector_import`](Self::commit_vector_import) as one Undo
    /// step named `label` (an acquisition's "Add “…”", #336).
    pub(crate) fn commit_vector_import_as(
        &mut self,
        prepared: PreparedVectorImport,
        label: String,
    ) -> Result<LayerSummary, SessionError> {
        self.commit_vector_import_with_job(prepared, label, None)
    }

    pub(crate) fn commit_vector_import_with_job(
        &mut self,
        prepared: PreparedVectorImport,
        label: String,
        job: Option<&carto_core::command::CommitControl>,
    ) -> Result<LayerSummary, SessionError> {
        if !prepared.basis_matches(self) {
            let path = prepared.staging_path.clone();
            drop(prepared);
            return Err(crate::prepared_data::preparation_failure(SessionError::Other("Document or relevant data/view changed while preparing the vector import; prepare again".into()),&path));
        }
        let refresh = prepared
            .kml_refresh
            .as_ref()
            .map(|target| self.kml_refresh_target(target))
            .transpose()?;
        let PreparedVectorImport {
            kml_refresh: _,
            basis: _,
            database,
            linked,
            layer,
            view,
            imported,
            staging_path,
        } = prepared;
        let id = layer.id;
        #[cfg(test)]
        let injected = self.import_failure.take();
        // Acquire this before History takes the tiny cancellation permit. A
        // cleanup holder may run SQL; no such wait belongs inside the permit.
        let mut link = self.data.publication_slot();
        let slot = &mut self.db;
        let revision = &mut self.data_revision;
        let publication = self.history.transaction_for_with_job_publication(
            &mut self.project,
            label,
            None,
            job,
            |history, project| {
                history.execute(project, Box::new(AddLayer { layer, index: None }))?;
                if let Some((group, batch)) = refresh {
                    use carto_core::command::{MoveLayer, SetLayerVisibility};
                    history.execute(project, Box::new(MoveLayer::new(id, Some(group), 0)))?;
                    if project.layer(batch).is_some_and(|layer| layer.visible) {
                        history
                            .execute(project, Box::new(SetLayerVisibility::new(batch, false)))?;
                    }
                }
                if let Some(view) = view {
                    history.execute(project, Box::new(SetView::new(view)))?;
                }
                #[cfg(test)]
                if let Some(command) = injected {
                    history.execute(project, command)?;
                }
                Ok::<_, SessionError>(())
            },
            || {
                let old_database = slot.replace(database);
                let old_link = link.replace(linked);
                *revision = revision.wrapping_add(1);
                // Unlock only the metadata guard. Native owners remain in the
                // return value. Core may then clean discarded redo commands,
                // whose backup destructors must be able to acquire DataLink.
                drop(link);
                (old_database, old_link)
            },
        );
        let (_, displaced) = match publication {
            Ok(published) => published,
            Err(error) => {
                if staging_path.exists() {
                    return Err(SessionError::PrivatePreparation {
                        message: error.to_string(),
                        recovery_directory: staging_path,
                    });
                }
                return Err(error);
            }
        };
        // Retired connections/temp directories and their possible I/O are
        // destroyed only after History has released its publication permit.
        drop(displaced);
        self.terrain_model_changed();
        self.scene.invalidate();
        tracing::info!(table=%id,rows=imported.rows,"imported vector layer");
        self.layer_summary(refresh.map_or(id, |(group, _)| group))
    }
}

impl VectorImportSnapshot {
    /// Prepare this import on top of `prev`'s private candidate instead of
    /// the live database (#361's recipe: each later vector role's
    /// candidate holds every earlier role's table, so the last one
    /// publishes them all). The basis captured at begin (document,
    /// instance, data version, CRS, emptiness, view) is kept, so the
    /// commit still checks the live document; a repeated table name gets
    /// the usual `_2` suffix.
    pub(crate) fn chain_onto(&mut self, prev: &PreparedVectorImport) -> Result<(), SessionError> {
        self.database = Some(prev.database.try_clone()?);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::changeset::{ChangeSetOutcome, ChangeSetSpec, ChangeStep};
    use carto_core::command::{Command, CommandError};
    use serde_json::json;
    const ROWS: &str = r#"{"type":"FeatureCollection","features":[
        {"type":"Feature","properties":{"name":"first"},"geometry":{"type":"Point","coordinates":[0,0]}},
        {"type":"Feature","properties":{"name":null},"geometry":{"type":"Point","coordinates":[1,0]}},
        {"type":"Feature","properties":{"name":"third — café"},"geometry":{"type":"Point","coordinates":[2,0]}}
    ]}"#;
    fn rows(session: &Session) -> Vec<String> {
        session
            .database()
            .unwrap()
            .query_json("SELECT rowid AS fid,name FROM first ORDER BY rowid")
            .unwrap()
    }
    fn fixture() -> (Session, tempfile::TempDir, PathBuf, String) {
        let directory = tempfile::tempdir().unwrap();
        let first = directory.path().join("first.geojson");
        std::fs::write(&first, ROWS).unwrap();
        let second = directory.path().join("second.geojson");
        std::fs::write(&second, ROWS).unwrap();
        let mut session = Session::new("Private data publication");
        let layer = session.import_vector(&first, None).unwrap().id;
        (session, directory, second, layer)
    }
    #[derive(Debug)]
    struct StopDuringApply(crate::AgentRunControl);
    impl Command for StopDuringApply {
        fn label(&self) -> String {
            "Stop interposer".into()
        }
        fn apply(&mut self, _: &mut carto_core::Project) -> Result<(), CommandError> {
            self.0.stop();
            Ok(())
        }
        fn revert(&mut self, _: &mut carto_core::Project) -> Result<(), CommandError> {
            Ok(())
        }
    }
    #[test]
    fn preparation_and_stop_leave_live_data_model_and_events_untouched() {
        let (mut session, _directory, path, _layer) = fixture();
        let before = session.project_json().unwrap();
        let data = rows(&session);
        let database = session.database().unwrap().id();
        let control = session
            .begin_agent_run(&session.document_id().to_string())
            .unwrap();
        let prepared = session
            .snapshot_vector_import(&path, None)
            .unwrap()
            .prepare()
            .unwrap();
        let private = prepared.database.id();
        assert_ne!(private, database);
        assert_eq!(rows(&session), data);
        assert_eq!(session.project_json().unwrap(), before);
        session.take_change_events();
        session.active_agent_control = Some(control.clone());
        session.history.set_commit_control(Some(control.commit()));
        session.import_failure = Some(Box::new(StopDuringApply(control)));
        assert!(session.commit_vector_import(prepared).is_err());
        session.history.set_commit_control(None);
        session.active_agent_control = None;
        assert_eq!(session.project_json().unwrap(), before);
        assert_eq!(session.database().unwrap().id(), database);
        assert_eq!(rows(&session), data);
        assert!(session.take_change_events().is_empty());
        assert!(!session.history.is_open());

        assert!(
            !session
                .database()
                .unwrap()
                .list_tables()
                .unwrap()
                .iter()
                .any(|t| t.name == "second")
        );
    }
    #[test]
    fn failed_import_never_replaces_a_live_table_with_same_source_stem() {
        let (mut session, directory, _path, _layer) = fixture();
        let before = rows(&session);
        let database = session.database().unwrap().id();
        let path = directory.path().join("first.geojson");
        std::fs::write(&path, ROWS.replace("first", "replacement")).unwrap();
        let prepared = session
            .snapshot_vector_import(&path, None)
            .unwrap()
            .prepare()
            .unwrap();
        let control = session
            .begin_agent_run(&session.document_id().to_string())
            .unwrap();
        session.history.set_commit_control(Some(control.commit()));
        session.import_failure = Some(Box::new(StopDuringApply(control)));
        assert!(session.commit_vector_import(prepared).is_err());
        session.history.set_commit_control(None);
        assert_eq!(rows(&session), before);
        assert_eq!(session.database().unwrap().id(), database);
    }
    #[test]
    fn database_swap_preserves_old_undo_redo_and_retained_column_snapshots() {
        let (mut session, _directory, path, layer) = fixture();
        let before = rows(&session);
        assert_eq!(
            before,
            [
                r#"{"fid":0,"name":"first"}"#,
                r#"{"fid":1,"name":null}"#,
                r#"{"fid":2,"name":"third — café"}"#
            ]
        );
        session
            .begin_change_set(ChangeSetSpec {
                operation_id: "columns-before-import".into(),
                label: "Remember old values".into(),
                expected_revision: Some(session.revision()),
                reads: Vec::new(),
                steps: vec![ChangeStep {
                    operation: "data.column.set".into(),
                    arguments: json!({"layer_id":layer,"name":"name","expression":"'replacement'"}),
                }],
            })
            .unwrap();
        session.commit_change_set("columns-before-import").unwrap();
        let after = rows(&session);
        let old_database = session.database().unwrap().id();
        session.import_vector(&path, None).unwrap();
        assert_ne!(session.database().unwrap().id(), old_database);
        assert_eq!(rows(&session), after);
        session.undo().unwrap(); // Imported layer is removed, candidate DB remains.
        session.undo().unwrap();
        assert_eq!(rows(&session), before);
        session.redo().unwrap();
        assert_eq!(rows(&session), after);
        session.redo().unwrap();
        assert_eq!(rows(&session), after);
        assert!(matches!(
            session.revert_change_set("columns-before-import").unwrap(),
            ChangeSetOutcome::Committed(_)
        ));
        assert_eq!(rows(&session), before);
        session.undo().unwrap();
        assert_eq!(rows(&session), after);
        session.redo().unwrap();
        assert_eq!(rows(&session), before);
    }
    #[test]
    fn repeated_source_stem_never_rewrites_the_existing_layers_data() {
        let (mut session, directory, _path, layer) = fixture();
        let before = rows(&session);
        let path = directory.path().join("first.geojson");
        std::fs::write(&path, ROWS.replace("first", "replacement")).unwrap();
        let added = session.import_vector(&path, None).unwrap();
        assert_eq!(rows(&session), before);
        assert_ne!(
            session.describe_layer(&layer).unwrap().table,
            session.describe_layer(&added.id).unwrap().table
        );
        session.undo().unwrap();
        assert_eq!(rows(&session), before);
        session.redo().unwrap();
        assert_eq!(rows(&session), before);
    }

    #[test]
    fn publishing_after_undo_releases_data_slot_before_discarded_redo_cleanup() {
        let (mut session, _directory, path, layer) = fixture();
        let before = rows(&session);
        session.set_column(&layer, "name", "'changed'").unwrap();
        session.undo().unwrap();
        assert!(session.can_redo());
        session.import_vector(&path, None).unwrap();
        assert!(!session.can_redo());
        assert_eq!(rows(&session), before);
    }
    #[test]
    fn prepared_import_refuses_later_data_edits_or_session_replacement() {
        let (mut session, _directory, path, layer) = fixture();
        let prepared = session
            .snapshot_vector_import(&path, None)
            .unwrap()
            .prepare()
            .unwrap();
        session.set_column(&layer, "name", "'manual'").unwrap();
        let manual = rows(&session);
        assert!(session.commit_vector_import(prepared).is_err());
        assert_eq!(rows(&session), manual);
        let prepared = session
            .snapshot_vector_import(&path, None)
            .unwrap()
            .prepare()
            .unwrap();
        let json = session.project_json().unwrap();
        session.load_project_json(&json).unwrap();
        assert!(session.commit_vector_import(prepared).is_err());
    }
}
