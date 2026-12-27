//! #434. Per-layer workbook bindings travel with the immutable #205 snapshots.
//! Their change and the column commands share a single History transaction.
use super::*;
use crate::{
    data_commands::DataLink,
    local::{LocalFile, LocalStop, SheetMapping, SheetReview},
};
use carto_core::{
    LayerId, Project,
    command::{ChangeFacet, ChangeSet, CommandError},
};
use carto_data::quote_ident;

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
    new_value: String,
}
impl Command for SetMapping {
    fn changes(&self) -> ChangeSet {
        ChangeSet::layer(self.layer, ChangeFacet::Data)
    }
    fn touches_data(&self) -> bool {
        true
    }
    fn label(&self) -> String {
        "Save spreadsheet mapping".into()
    }
    fn apply(&mut self, _: &mut Project) -> Result<(), CommandError> {
        self.link
            .with(|db| db.set_sheet_policy(&self.table, Some(&self.new_value)))
    }
    fn revert(&mut self, _: &mut Project) -> Result<(), CommandError> {
        self.link
            .with(|db| db.set_sheet_policy(&self.table, self.old.as_deref()))
    }
}

impl Session {
    /// Omit the mapping to re-inspect with the saved worksheet, key and types.
    pub fn review_sheet_join(
        &mut self,
        id: &str,
        path: &Path,
        mapping: Option<SheetMapping>,
        stop: &LocalStop,
    ) -> Result<SheetReview, SessionError> {
        self.sheet_join(id, path, mapping, None, stop)
    }

    pub fn apply_sheet_join(
        &mut self,
        id: &str,
        path: &Path,
        report: &SheetReview,
    ) -> Result<(), SessionError> {
        self.check_page_snapshot(&report.incarnation, report.revision)?;
        if id != report.layer_id {
            return Err(error("Join target changed"));
        }
        let request = (!report.refresh).then(|| report.mapping.clone());
        self.sheet_join(id, path, request, Some(report), &LocalStop::default())?;
        Ok(())
    }

    fn sheet_join(
        &mut self,
        id: &str,
        path: &Path,
        request: Option<SheetMapping>,
        reviewed: Option<&SheetReview>,
        stop: &LocalStop,
    ) -> Result<SheetReview, SessionError> {
        self.require_mutable_vector_data(id)?;
        let layer = Self::parse_id(id)?;
        self.check_unlocked(layer)?;
        let _lease = self
            .active_agent_run()
            .map(|a| a.track_read_cancellation(&stop.token))
            .transpose()?;
        stop.check()?;
        let policy = format!("__carto_join_sheet_{layer}");
        let live = self.db.as_ref().ok_or(SessionError::NoDatabase)?;
        let old = live.sheet_policy(&policy)?;
        let saved: Option<Saved> = old
            .as_deref()
            .map(serde_json::from_str)
            .transpose()
            .map_err(error)?;
        let mut mapping = match (&saved, request) {
            (Some(prior), None) => {
                if prior.review.layer_id != id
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
        let snapshot = next_snapshot_name(live)?;
        let stage = format!("sheet_{}", uuid::Uuid::new_v4().simple());
        let prepared = self.stage_publication(true)?;
        let db = &prepared.database;
        file.materialize(db, &stage, choice, &stop.token)?;
        db.execute_batch(&format!(
            "ALTER TABLE {} RENAME TO {}",
            quote_ident(&stage),
            quote_ident(&snapshot)
        ))?;
        let replacing = saved
            .as_ref()
            .map_or(&[][..], |prev| prev.review.targets.as_slice());
        let command = self.with_preparing_data(prepared.link.clone(), |s| {
            s.build_join(
                id,
                path,
                &mapping.key,
                &mapping.other_key,
                Some(&columns),
                Some(&mapping.prefix),
                snapshot.clone(),
                Some(db.describe(&snapshot)?),
                replacing,
            )
        })?;
        let diagnostics = db.sheet_diagnostics(
            &command.table,
            &command.key,
            &snapshot,
            &command.other_key,
            saved.as_ref().map(|s| s.snapshot.as_str()),
            &command.columns,
        )?;
        let report = SheetReview {
            incarnation: self.agent_document_control().incarnation_id().to_string(),
            revision: self.revision(),
            layer_id: id.into(),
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
        let Some(expected) = reviewed else {
            return Ok(report);
        };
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
        db.join_summary(&command.table, &command.key, &snapshot, &command.other_key)?;
        let label = command.label();
        let mut commands: Vec<Box<dyn Command>> = vec![];
        self.with_preparing_data(prepared.link.clone(), |s| {
            for target in replacing {
                if let Some(drop) = s.prepare_drop_column(id, target, Self::fresh_undo_table())? {
                    commands.push(drop)
                }
            }
            Ok(())
        })?;
        commands.push(Box::new(command));
        commands.push(Box::new(SetMapping {
            layer,
            table: policy,
            link: prepared.link.clone(),
            old,
            new_value: serde_json::to_string(&Saved {
                snapshot,
                review: report.clone(),
            })
            .map_err(error)?,
        }));
        stop.check()?;
        self.commit_prepared_data(prepared, label, None, commands)?;
        Ok(report)
    }
}
