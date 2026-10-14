//! Privately prepared vector data, published with its document commit (#579).
//! Preparation never mutates the live database or opens a History transaction.
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use carto_core::{
    Crs, Layer, VectorSource, View,
    command::{AddLayer, SetView},
};
use carto_data::{Database, ImportSummary, sanitize_table_name};

use crate::{DataVersion, LayerSummary, Session, SessionError};

/// Owned read basis for an import. The cloned source connection keeps its
/// original private file lease; preparing can run without a Session/Engine lock.
pub struct VectorImportSnapshot {
    document_id: String,
    instance: u64,
    version: Option<DataVersion>,
    database: Option<Database>,
    source: PathBuf,
    name: Option<String>,
    crs: Crs,
    view: View,
    empty: bool,
}

/// A complete candidate database and model edit. Every connection retains its
/// staging directory. Discarding this value publishes neither tables nor layers.
pub struct PreparedVectorImport {
    basis: VectorImportSnapshot,
    database: Database,
    linked: Database,
    layer: Layer,
    view: Option<View>,
    imported: ImportSummary,
}

impl VectorImportSnapshot {
    pub fn prepare(self) -> Result<PreparedVectorImport, SessionError> {
        let directory = Arc::new(
            tempfile::Builder::new()
                .prefix("carto-vector-stage-")
                .tempdir()
                .map_err(|e| SessionError::Other(format!("staging vector import: {e}")))?,
        );
        let path = directory.path().join("candidate.duckdb");
        if let Some(database) = &self.database {
            database.copy_to_file(&path)?;
        }
        let mut database = Database::open(&path)?;
        database.retain_directory(directory);
        let stem = self
            .source
            .file_stem()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| "layer".into());
        let display_name = self.name.clone().unwrap_or_else(|| stem.clone());
        let table = sanitize_table_name(&stem);
        let imported = database.import_vector(&self.source, &table)?;
        let crs = imported
            .crs
            .as_deref()
            .map(Crs::parse_auth_string)
            .or_else(|| carto_data::vector_crs(&self.source))
            .unwrap_or(Crs::WGS84);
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
        let layer = Layer::vector(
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
            .map(|extent| View {
                extent: extent.padded(0.05),
                ..self.view.clone()
            });
        // All connection setup/SQL happens before the final publication permit.
        let linked = database.try_clone()?;
        Ok(PreparedVectorImport {
            basis: self,
            database,
            linked,
            layer,
            view,
            imported,
        })
    }
}

impl Session {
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
            name: name.map(str::to_owned),
            crs: self.project.crs.clone(),
            view: self.project.view.clone(),
            empty: self.project.layers.is_empty(),
        })
    }

    fn vector_import_version(&self) -> Option<DataVersion> {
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
        if prepared.basis.document_id != self.document_id().to_string()
            || prepared.basis.instance != self.terrain_instance()
            || prepared.basis.version != self.vector_import_version()
            || prepared.basis.crs != self.project.crs
            || prepared.basis.empty != self.project.layers.is_empty()
            || (prepared.basis.empty && prepared.basis.view != self.project.view)
        {
            return Err(SessionError::Other("Document or relevant data/view changed while preparing the vector import; prepare again".into()));
        }
        let PreparedVectorImport {
            basis: _,
            database,
            linked,
            layer,
            view,
            imported,
        } = prepared;
        let id = layer.id;
        let label = format!("Import “{}”", layer.name);
        #[cfg(test)]
        let injected = self.import_failure.take();
        // Acquire this before History takes the tiny cancellation permit. A
        // cleanup holder may run SQL; no such wait belongs inside the permit.
        let mut link = self.data.publication_slot();
        let slot = &mut self.db;
        let revision = &mut self.data_revision;
        let (_, displaced) = self.history.transaction_for_with_publication(
            &mut self.project,
            label,
            None,
            |history, project| {
                history.execute(project, Box::new(AddLayer { layer, index: None }))?;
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
        )?;
        // Retired connections/temp directories and their possible I/O are
        // destroyed only after History has released its publication permit.
        drop(displaced);
        self.terrain_model_changed();
        self.scene.invalidate();
        tracing::info!(table=%id,rows=imported.rows,"imported vector layer");
        self.layer_summary(id)
    }
}
