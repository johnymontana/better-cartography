//! #434. Per-layer workbook bindings travel with the immutable #205 snapshots.
//! Their change and the column commands share a single History transaction.
use super::*;
use crate::{
    DataVersion,
    data_commands::{DataLink, DropColumn},
    local::{LocalFile, LocalStop, SheetMapping, SheetReview},
    prepared_data::PreparedDataPublication,
};
use carto_core::{
    LayerId, Project,
    command::{ChangeFacet, ChangeSet, CommandError},
};
use carto_data::quote_ident;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

fn error(e: impl std::fmt::Display) -> SessionError {
    SessionError::Other(e.to_string())
}

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Saved {
    snapshot: String,
    review: SheetReview,
}

#[derive(Debug)]
struct SetMapping {
    layer: LayerId,
    table: String,
    link: DataLink,
    old: Option<String>,
    new_value: Option<String>,
}
impl Command for SetMapping {
    fn changes(&self) -> ChangeSet {
        ChangeSet::layer(self.layer, ChangeFacet::Data)
    }
    fn touches_data(&self) -> bool {
        true
    }
    fn label(&self) -> String {
        if self.new_value.is_some() {
            "Save spreadsheet mapping".into()
        } else {
            "Detach spreadsheet".into()
        }
    }
    fn apply(&mut self, _: &mut Project) -> Result<(), CommandError> {
        self.link
            .with(|db| db.set_sheet_policy(&self.table, self.new_value.as_deref()))
    }
    fn revert(&mut self, _: &mut Project) -> Result<(), CommandError> {
        self.link
            .with(|db| db.set_sheet_policy(&self.table, self.old.as_deref()))
    }
}

/// The worker owns a separate connection. Its commands only see a private
/// copy, never the session's live connection or the document's Project.
pub struct SheetCapture {
    census: Option<CensusJoin>,
    live: Database,
    destination: DataLink,
    version: DataVersion,
    incarnation: String,
    revision: u64,
    layer: LayerId,
    id: String,
    table: String,
    geometry: String,
}

pub struct PreparedSheetJoin {
    prepared: PreparedDataPublication,
    version: DataVersion,
    commands: Vec<Box<dyn Command>>,
    report: SheetReview,
    label: String,
    stop: LocalStop,
}

/// SQL has already run against the candidate. Before publication both the
/// initial History apply and any compensation are no-ops. Once the database
/// swap wins, Undo and Redo use the ordinary commands and backup tables.
#[derive(Debug)]
struct StagedSheetCommand {
    command: Box<dyn Command>,
    published: Arc<AtomicBool>,
}
impl Command for StagedSheetCommand {
    fn changes(&self) -> ChangeSet {
        self.command.changes()
    }
    fn touches_data(&self) -> bool {
        true
    }
    fn label(&self) -> String {
        self.command.label()
    }
    fn apply(&mut self, project: &mut Project) -> Result<(), CommandError> {
        if self.published.load(Ordering::Acquire) {
            self.command.apply(project)?;
        }
        Ok(())
    }
    fn revert(&mut self, project: &mut Project) -> Result<(), CommandError> {
        if self.published.load(Ordering::Acquire) {
            self.command.revert(project)?;
        }
        Ok(())
    }
}

impl Session {
    pub fn capture_sheet_join(&self, id: &str) -> Result<SheetCapture, SessionError> {
        self.require_mutable_vector_data(id)?;
        let layer = Self::parse_id(id)?;
        self.check_unlocked(layer)?;
        let (table, geometry, _) = self.layer_table(id)?;
        Ok(SheetCapture {
            census: self.census_join(id)?,
            live: self
                .db
                .as_ref()
                .ok_or(SessionError::NoDatabase)?
                .try_clone()?,
            destination: self.data.clone(),
            version: self
                .vector_import_version()
                .ok_or(SessionError::NoDatabase)?,
            incarnation: self.agent_document_control().incarnation_id().to_string(),
            revision: self.revision(),
            layer,
            id: id.into(),
            table: table.into(),
            geometry: geometry.into(),
        })
    }

    /// Omit the mapping to re-inspect with the saved worksheet, key and types.
    pub fn review_sheet_join(
        &self,
        id: &str,
        path: &Path,
        mapping: Option<SheetMapping>,
        stop: &LocalStop,
    ) -> Result<SheetReview, SessionError> {
        let _lease = self
            .active_agent_run()
            .map(|a| a.track_read_cancellation(&stop.token))
            .transpose()?;
        self.capture_sheet_join(id)?.review(path, mapping, stop)
    }

    pub fn apply_sheet_join(
        &mut self,
        id: &str,
        path: &Path,
        report: &SheetReview,
    ) -> Result<(), SessionError> {
        let stop = LocalStop::default();
        let _lease = self
            .active_agent_run()
            .map(|a| a.track_read_cancellation(&stop.token))
            .transpose()?;
        let ready = self.capture_sheet_join(id)?.prepare(path, report, &stop)?;
        self.publish_sheet_join(ready)
    }

    pub fn publish_sheet_join(&mut self, ready: PreparedSheetJoin) -> Result<(), SessionError> {
        let PreparedSheetJoin {
            prepared,
            version,
            commands,
            report,
            label,
            stop,
        } = ready;
        stop.check()?;
        self.terrain_writable()?;
        if self.history.is_open()
            || self.vector_import_version() != Some(version)
            || self.revision() != report.revision
            || self.agent_document_control().incarnation_id().to_string() != report.incarnation
        {
            return Err(error("The map changed. Review the spreadsheet again."));
        }
        self.require_mutable_vector_data(&report.layer_id)?;
        self.check_unlocked(Self::parse_id(&report.layer_id)?)?;
        self.commit_prepared_data_with_job(prepared, label, None, commands, Some(&stop.publication))
    }
}

struct Analysis {
    prepared: PreparedDataPublication,
    report: SheetReview,
    command: JoinColumns,
    policy: String,
    old: Option<String>,
    replacing: Vec<String>,
}

impl SheetCapture {
    pub fn review(
        self,
        path: &Path,
        mapping: Option<SheetMapping>,
        stop: &LocalStop,
    ) -> Result<SheetReview, SessionError> {
        Ok(self.analyze(path, mapping, stop)?.report)
    }

    fn analyze(
        &self,
        path: &Path,
        request: Option<SheetMapping>,
        stop: &LocalStop,
    ) -> Result<Analysis, SessionError> {
        stop.check()?;
        let policy = format!("__carto_join_sheet_{}", self.layer);
        let prepared = Session::stage_database(&self.live, self.destination.clone(), true)?;
        stop.check()?;
        let db = &prepared.database;
        let old = db.sheet_policy(&policy)?;
        let saved: Option<Saved> = old
            .as_deref()
            .map(serde_json::from_str)
            .transpose()
            .map_err(error)?;
        let mut mapping = match (&saved, request) {
            (Some(prior), None) => {
                if prior.review.layer_id != self.id
                    || prior
                        .snapshot
                        .strip_prefix(JOIN_SNAPSHOT_PREFIX)
                        .and_then(|n| n.parse::<u64>().ok())
                        .is_none()
                {
                    return Err(error("Invalid saved mapping or snapshot"));
                }
                prior.review.mapping.clone()
            }
            (None, Some(new)) => new,
            (Some(_), Some(_)) => {
                return Err(error(
                    "This layer already has a workbook join. Choose Refresh to reuse its mapping.",
                ));
            }
            (None, None) => return Err(error("This layer has no saved workbook join.")),
        };
        let [choice] = mapping.selection.layers.as_slice() else {
            return Err(error("Select one sheet"));
        };
        if choice.x.is_some() || choice.y.is_some() || choice.missing_crs.is_some() {
            return Err(error(
                "Choose an attribute table without point coordinates to join",
            ));
        }
        let file = LocalFile::inspect_with(path, choice.sheet.as_ref(), &stop.token)?;
        let facts = file
            .report
            .sheet
            .as_ref()
            .ok_or_else(|| error("Choose XLSX, CSV or TSV"))?;
        if saved.is_some() {
            mapping.selection.digest = file.report.digest.clone()
        }
        file.verify(&mapping.selection)?;
        let columns: Vec<_> = choice
            .fields
            .iter()
            .filter(|f| f.name != mapping.other_key)
            .map(|f| f.name.clone())
            .collect();
        if !choice.fields.iter().any(|f| f.name == mapping.other_key) {
            return Err(error("Include the workbook key in the selection"));
        }
        let targets: Vec<_> = columns
            .iter()
            .map(|c| format!("{}{c}", mapping.prefix))
            .collect();
        if let Some(prev) = &saved
            && prev.review.targets != targets
        {
            return Err(error("Saved output fields changed"));
        }
        let inferred: Vec<_> = facts
            .columns
            .iter()
            .map(|c| (c.name.clone(), c.inferred))
            .collect();
        let mut changed_types = vec![];
        if let Some(prev) = &saved {
            for pair in inferred.iter().chain(&prev.review.inferred) {
                if (!inferred.contains(pair) || !prev.review.inferred.contains(pair))
                    && !changed_types.contains(&pair.0)
                {
                    changed_types.push(pair.0.clone())
                }
            }
        }
        stop.check()?;
        let snapshot = next_snapshot_name(db)?;
        let stage = format!("sheet_{}", uuid::Uuid::new_v4().simple());
        file.materialize(db, &stage, choice, &stop.token)?;
        db.execute_batch(&format!(
            "ALTER TABLE {} RENAME TO {}",
            quote_ident(&stage),
            quote_ident(&snapshot)
        ))?;
        let replacing = saved
            .as_ref()
            .map_or(&[][..], |prev| prev.review.targets.as_slice());
        if let Some(rule) = self.census {
            rule.check_snapshot(db, &snapshot, &mapping.other_key)?;
        }
        let command = Session::build_join(
            self.census,
            db,
            prepared.link.clone(),
            self.table.clone(),
            self.layer,
            path,
            &mapping.key,
            &mapping.other_key,
            Some(&columns),
            Some(&mapping.prefix),
            snapshot.clone(),
            db.describe(&snapshot)?,
            replacing,
        )?;
        stop.check()?;
        let diagnostics = db.sheet_diagnostics(
            &command.table,
            &command.key,
            &snapshot,
            &command.other_key,
            saved.as_ref().map(|s| s.snapshot.as_str()),
            &command.columns,
        )?;
        let report = SheetReview {
            incarnation: self.incarnation.clone(),
            revision: self.revision,
            layer_id: self.id.clone(),
            file_name: command.file_name.clone(),
            warnings: file.report.layers[0].warnings.clone(),
            mapping,
            targets,
            inferred,
            changed_types,
            refresh: saved.is_some(),
            diagnostics,
        };
        stop.check()?;
        Ok(Analysis {
            prepared,
            report,
            command,
            old,
            policy,
            replacing: replacing.to_vec(),
        })
    }

    pub fn prepare(
        self,
        path: &Path,
        expected: &SheetReview,
        stop: &LocalStop,
    ) -> Result<PreparedSheetJoin, SessionError> {
        if expected.incarnation != self.incarnation
            || expected.revision != self.revision
            || expected.layer_id != self.id
        {
            return Err(error("The map changed. Review the spreadsheet again."));
        }
        let request = (!expected.refresh).then(|| expected.mapping.clone());
        let Analysis {
            prepared,
            command,
            report,
            old,
            policy,
            replacing,
        } = self.analyze(path, request, stop)?;
        if &report != expected {
            return Err(error(
                "Sheet, key or layer changed after preview. Review again.",
            ));
        }
        if report.diagnostics.edited_rows != 0 {
            return Err(error(
                "Joined values have manual changes. Refresh would overwrite them.",
            ));
        }
        if report.diagnostics.duplicate_sheet != 0 {
            return Err(error(
                "Duplicate worksheet keys after conversion. No row was selected.",
            ));
        }
        if report.diagnostics.unconvertible != 0 {
            return Err(error(
                "Some workbook keys cannot be converted. Change the key policy.",
            ));
        }
        let db = &prepared.database;
        let snapshot = command.other_table.clone();
        db.join_summary(&command.table, &command.key, &snapshot, &command.other_key)?;
        let label = command.label();
        let layer = self.layer;
        let mut commands: Vec<Box<dyn Command>> = vec![];
        for target in replacing {
            stop.check()?;
            let (table, column, data_type) =
                Session::editable_table_column(db, &self.table, &self.geometry, &target)?;
            commands.push(Box::new(DropColumn {
                link: prepared.link.clone(),
                layer,
                table,
                column,
                data_type,
                backup: Session::fresh_undo_table(),
            }));
        }
        commands.push(Box::new(command));
        commands.push(Box::new(SetMapping {
            layer,
            table: policy,
            link: prepared.link.clone(),
            old,
            new_value: Some(
                serde_json::to_string(&Saved {
                    snapshot,
                    review: report.clone(),
                })
                .map_err(error)?,
            ),
        }));
        // These three command types only change the candidate database.
        let mut scratch = Project::new("Spreadsheet preparation");
        let mut staged: Vec<Box<dyn Command>> = Vec::with_capacity(commands.len());
        for mut command in commands {
            stop.check()?;
            command.apply(&mut scratch)?;
            staged.push(Box::new(StagedSheetCommand {
                command,
                published: prepared.published.clone(),
            }));
        }
        stop.check()?;
        Ok(PreparedSheetJoin {
            prepared,
            version: self.version,
            commands: staged,
            report,
            label,
            stop: stop.clone(),
        })
    }
}

/// A detachable binding records how to refresh the snapshot. Its copied
/// columns remain ordinary editable attributes after the mapping is removed.
pub struct WorkbookLink {
    id: String,
    revision: u64,
    incarnation: String,
    version: DataVersion,
    policy: String,
    saved: String,
    pub file_name: String,
    pub targets: Vec<String>,
}

impl Session {
    pub fn workbook_link(&self, id: &str) -> Result<Option<WorkbookLink>, SessionError> {
        let layer = self.existing_layer(id)?;
        let policy = format!("__carto_join_sheet_{layer}");
        let db = self.database().ok_or(SessionError::NoDatabase)?;
        let Some(saved) = db.sheet_policy(&policy)? else {
            return Ok(None);
        };
        let binding: Saved = serde_json::from_str(&saved).map_err(error)?;
        if binding.review.layer_id != id {
            return Err(error("This workbook mapping belongs to a different layer."));
        }
        Ok(Some(WorkbookLink {
            id: id.to_owned(),
            revision: self.revision(),
            incarnation: self.agent_document_control().incarnation_id().to_string(),
            version: self
                .vector_import_version()
                .ok_or(SessionError::NoDatabase)?,
            policy,
            saved,
            file_name: binding.review.file_name,
            targets: binding.review.targets,
        }))
    }

    pub fn detach_workbook(&mut self, link: &WorkbookLink) -> Result<(), SessionError> {
        self.terrain_writable()?;
        self.require_mutable_vector_data(&link.id)?;
        let layer = Self::parse_id(&link.id)?;
        self.check_unlocked(layer)?;
        if self.history.is_open()
            || self.vector_import_version() != Some(link.version)
            || self.revision() != link.revision
            || self.agent_document_control().incarnation_id().to_string() != link.incarnation
            || self
                .database()
                .ok_or(SessionError::NoDatabase)?
                .sheet_policy(&link.policy)?
                .as_ref()
                != Some(&link.saved)
        {
            return Err(error(
                "The saved join changed. Review it again before detaching.",
            ));
        }
        self.execute_data(Box::new(SetMapping {
            layer,
            link: self.data_link()?,
            table: link.policy.clone(),
            old: Some(link.saved.clone()),
            new_value: None,
        }))
    }
}

/// Formats without refresh mapping support use a one-time column copy.
/// Keep the exact imported source in the private candidate between review
/// and commit. The live source file can change without changing this copy.
pub struct ReviewedTableCopy {
    prepared: PreparedDataPublication,
    version: DataVersion,
    incarnation: String,
    revision: u64,
    command: JoinColumns,
    pub diagnostics: carto_data::join::sheet::SheetDiagnostics,
    pub targets: Vec<String>,
}

impl SheetCapture {
    pub fn review_copy(
        self,
        path: &Path,
        key: &str,
        other_key: &str,
        columns: &[String],
        prefix: Option<&str>,
    ) -> Result<ReviewedTableCopy, SessionError> {
        let prepared = Session::stage_database(&self.live, self.destination, false)?;
        let db = &prepared.database;
        let snapshot = next_snapshot_name(db)?;
        db.import_join_snapshot(path, &snapshot)?;
        // Validate the private copy that will be published, even when the
        // file format does not support a saved worksheet mapping.
        if let Some(rule) = self.census {
            rule.check_snapshot(db, &snapshot, other_key)?;
        }
        let fields = db.describe(&snapshot)?;
        let command = Session::build_join(
            self.census,
            db,
            prepared.link.clone(),
            self.table,
            self.layer,
            path,
            key,
            other_key,
            Some(columns),
            prefix,
            snapshot,
            fields,
            &[],
        )?;
        let diagnostics = db.sheet_diagnostics(
            &command.table,
            &command.key,
            &command.other_table,
            &command.other_key,
            None,
            &command.columns,
        )?;
        let targets = command.columns.iter().map(|c| c.1.clone()).collect();
        Ok(ReviewedTableCopy {
            prepared,
            version: self.version,
            incarnation: self.incarnation,
            revision: self.revision,
            command,
            diagnostics,
            targets,
        })
    }
}

impl Session {
    pub fn publish_table_copy(&mut self, plan: ReviewedTableCopy) -> Result<(), SessionError> {
        self.terrain_writable()?;
        if self.history.is_open()
            || self.revision() != plan.revision
            || self.vector_import_version() != Some(plan.version)
            || self.agent_document_control().incarnation_id().to_string() != plan.incarnation
        {
            return Err(error("The map changed. Review the table again."));
        }
        if plan.diagnostics.duplicate_sheet != 0 || plan.diagnostics.unconvertible != 0 {
            return Err(error(
                "Resolve duplicate file keys and conversion failures before joining.",
            ));
        }
        let command = plan.command;
        self.require_mutable_vector_data(&command.layer.to_string())?;
        self.check_unlocked(command.layer)?;
        self.commit_prepared_data(
            plan.prepared,
            command.label(),
            None,
            vec![Box::new(command)],
        )
    }
}
