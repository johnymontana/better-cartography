//! Re-read the saved sheet, range, field and coordinate policies into fresh
//! physical tables, then compare before switching any document references.
use super::*;
use carto_data::intake::{IntakeKeyChanges, SelectedField};

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TableRefreshRequest {
    pub intake_id: Uuid,
    pub revision: u64,
    /// One retained, unique key per saved table output (in declaration order).
    pub keys: Vec<String>,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct TableRefreshReport {
    pub intake_id: Uuid,
    pub revision: u64,
    pub original_snapshot: String,
    pub incoming_snapshot: String,
    pub outputs: Vec<TableRefreshOutput>,
    pub digest: String,
}
#[derive(Debug, Serialize, JsonSchema)]
pub struct TableRefreshOutput {
    pub name: String,
    pub key: String,
    pub changes: IntakeKeyChanges,
    pub changed_types: Vec<String>,
    pub conflicts: Vec<String>,
}
pub struct TableRefreshCapture {
    source: LocalIntakeCapture,
    previous: LocalIntake,
    layers: Vec<Layer>,
    request: TableRefreshRequest,
}
pub struct ReviewedTableRefresh {
    prepared: PreparedIntake,
    previous: LocalIntake,
    layers: Vec<(Layer, Layer)>,
    pub report: TableRefreshReport,
}

impl Session {
    pub fn capture_table_refresh(
        &self,
        request: TableRefreshRequest,
        path: &Path,
        scratch: &Path,
        control: TerrainReadControl,
    ) -> Result<TableRefreshCapture, SessionError> {
        self.capture_table_refresh_for(
            request,
            path,
            scratch,
            control,
            false,
            "data.intake.preview_refresh",
        )
    }
    pub(crate) fn capture_table_refresh_for(
        &self,
        request: TableRefreshRequest,
        path: &Path,
        scratch: &Path,
        control: TerrainReadControl,
        inline: bool,
        operation: &'static str,
    ) -> Result<TableRefreshCapture, SessionError> {
        if request.revision != self.revision() {
            return Err(error("The document changed. Review the refresh again."));
        }
        let previous = self
            .project
            .local_intakes
            .get(&request.intake_id)
            .ok_or_else(|| error("The saved source no longer exists"))?
            .clone();
        if request.keys.len() != previous.outputs.len()
            || previous
                .outputs
                .iter()
                .any(|o| !o.storage.has_table_policy())
        {
            return Err(error(
                "Choose one retained key for each saved worksheet or delimited output.",
            ));
        }
        let mut layers = Vec::new();
        for (o, key) in previous.outputs.iter().zip(&request.keys) {
            let LocalIntakeStorage::Table {
                fields, spatial, ..
            } = &o.storage
            else {
                return Err(error("Expected a saved table"));
            };
            if !fields.iter().any(|f| &f.name == key) {
                return Err(error(format!("Choose a retained key for {}", o.name)));
            }
            if let Some(spatial) = spatial {
                let layer = self.project.layer(spatial.layer_id).ok_or_else(|| {
                    error(format!(
                        "Restore the original layer for {} before refreshing",
                        o.name
                    ))
                })?;
                layers.push(layer.clone());
            }
        }
        let source = self.capture_local_intake_for(
            path,
            scratch,
            request.intake_id,
            control,
            inline,
            operation,
        )?;
        Ok(TableRefreshCapture {
            source,
            previous,
            layers,
            request,
        })
    }

    pub fn apply_table_refresh(
        &mut self,
        reviewed: ReviewedTableRefresh,
        accepted: &str,
    ) -> Result<Uuid, SessionError> {
        let ReviewedTableRefresh {
            mut prepared,
            previous,
            layers,
            report,
        } = reviewed;
        let job = prepared
            .basis
            .job
            .take()
            .ok_or_else(|| error("This refresh was already settled"))?;
        let id = previous.id;
        let result = (|| {
            if accepted != report.digest {
                return Err(error(
                    "Incoming or saved data changed. Review the refresh again.",
                ));
            }
            if report.outputs.iter().any(|o| !o.conflicts.is_empty()) {
                return Err(error(
                    "Refresh has local conflicts. The previous tables remain available. Import the incoming file separately to reconcile the edits.",
                ));
            }
            self.terrain_writable()?;
            for (layer, _) in &layers {
                self.check_unlocked(layer.id)?;
            }
            let after = prepared.review.declaration;
            let generation = after.generation;
            self.publish_staged_command(
                &prepared.basis.lease,
                StagedEdit {
                    operation_id: generation,
                    database: prepared.db,
                    assets: None,
                    stage: Box::new(FrozenOriginal),
                    command: Box::new(RefreshTables {
                        before: previous,
                        after,
                        layers,
                    }),
                },
                || Ok(()),
                |p| {
                    p.local_intakes
                        .get(&id)
                        .is_some_and(|r| r.generation == generation)
                },
            )?;
            Ok(id)
        })();
        let receipt = result
            .as_ref()
            .ok()
            .map(|id| serde_json::json!({"intake_id":id}));
        job.finish(result, vec![], receipt)
    }
}
impl TableRefreshCapture {
    pub fn run(self) -> Result<ReviewedTableRefresh, SessionError> {
        let Self {
            source,
            previous,
            layers,
            request,
        } = self;
        let inspected = source.inspect()?;
        let snapshot = inspected.inspection.snapshot_sha256.clone();
        let mut outputs = Vec::new();
        for old in &previous.outputs {
            let LocalIntakeStorage::Table {
                read_policy,
                source_table,
                mapping,
                fields,
                spatial,
                ..
            } = &old.storage
            else {
                return Err(error("Expected selected table"));
            };
            let datasets = &inspected.inspection.datasets;
            let data = datasets
                .iter()
                .find(|d| d.member == old.member)
                .or_else(|| {
                    // A selected standalone file may have a new filename. Archive member identity is exact.
                    (!previous
                        .container
                        .path
                        .to_ascii_lowercase()
                        .ends_with(".zip")
                        && datasets.len() == 1)
                        .then(|| &datasets[0])
                })
                .ok_or_else(|| error(format!("Source member {} is missing", old.member)))?;
            let sheet = data
                .tables
                .iter()
                .find(|t| &t.name == source_table)
                .or_else(|| {
                    (matches!(read_policy, Some(TableReadPolicy::Delimited { .. }))
                        && data.tables.len() == 1)
                        .then(|| &data.tables[0])
                })
                .ok_or_else(|| error(format!("The selected sheet {source_table} is missing")))?;
            let geometry = match mapping {
                IntakeGeometryPolicy::AttributeTable => GeometrySelection::AttributeTable,
                IntakeGeometryPolicy::Declared => GeometrySelection::Declared,
                IntakeGeometryPolicy::Xy { x, y } => GeometrySelection::Xy {
                    x: x.clone(),
                    y: y.clone(),
                },
            };
            let selection = TableSelection {
                member: data.member.clone(),
                layer: sheet.name.clone(),
                read_policy: read_policy.clone(),
                fields: Some(
                    fields
                        .iter()
                        .map(|f| SelectedField {
                            name: f.name.clone(),
                            policy: if f.converted_to_text {
                                FieldPolicy::Text
                            } else {
                                FieldPolicy::Preserve
                            },
                        })
                        .collect(),
                ),
                geometry,
                missing_crs: spatial
                    .as_ref()
                    .filter(|s| s.crs.assigned)
                    .map(|s| s.crs.value.to_auth_string()),
            };
            outputs.push(IntakeChoice::Table {
                name: old.name.clone(),
                selection,
            });
        }
        let choices = LocalSelection {
            name: previous.name.clone(),
            expected_snapshot_sha256: snapshot.clone(),
            outputs,
        };
        let mut prepared = inspected.prepare(choices)?;
        let db = &prepared
            .db
            .as_ref()
            .ok_or_else(|| error("Refresh has no private database"))?
            .database;
        let control = prepared.basis.lease.control();
        let _interrupt = db.join_interrupt(control)?;
        let mut results = Vec::new();
        let mut versions = Vec::new();
        for ((before, after), key) in previous
            .outputs
            .iter()
            .zip(&mut prepared.review.declaration.outputs)
            .zip(&request.keys)
        {
            let LocalIntakeStorage::Table {
                table: old_table,
                fields: old_fields,
                read_baseline,
                spatial: old_spatial,
                ..
            } = &before.storage
            else {
                return Err(error("Saved table missing"));
            };
            let LocalIntakeStorage::Table {
                table: new_table,
                fields: new_fields,
                spatial: new_spatial,
                ..
            } = &mut after.storage
            else {
                return Err(error("Incoming table missing"));
            };
            control.check_cancelled()?;
            let fields = |attributes: &[IntakeField], spatial: &Option<IntakeSpatialColumn>| {
                attributes
                    .iter()
                    .map(|field| field.name.clone())
                    .chain(spatial.iter().map(|geom| geom.column.clone()))
                    .collect::<Vec<_>>()
            };
            let changes = db.compare_intake_keys(
                old_table,
                new_table,
                key,
                &fields(old_fields, old_spatial),
                &fields(new_fields, new_spatial),
            )?;
            let mut conflicts = Vec::new();
            let live = db.intake_read_baseline(old_table, key)?;
            if read_baseline.as_deref() != Some(live.as_str()) {
                conflicts.push("Saved data, geometry or schema has changed since import. Preserve the local edits.".into());
            }
            let changed_types = old_fields
                .iter()
                .zip(new_fields)
                .filter(|(a, b)| a.source_type != b.source_type || a.saved_type != b.saved_type)
                .map(|(a, b)| {
                    format!(
                        "{}: {} ({}) → {} ({})",
                        a.name, a.source_type, a.saved_type, b.source_type, b.saved_type
                    )
                })
                .collect();
            match (old_spatial, new_spatial) {
                (None, None) => {}
                (Some(old), Some(new)) => {
                    let current = layers
                        .iter()
                        .find(|l| l.id == old.layer_id)
                        .ok_or_else(|| error("The original map layer disappeared"))?;
                    if !current.feature_overrides.is_empty()
                        || current
                            .kind
                            .label_overrides()
                            .is_some_and(|label| !label.is_empty())
                    {
                        conflicts.push("The map layer has manual feature or label overrides. Reconcile their identities before replacement.".into());
                    }
                    let mut next = current.clone();
                    let carto_core::LayerKind::Vector {
                        source:
                            VectorSource::Table {
                                table,
                                geometry_column,
                                crs,
                                ..
                            },
                        ..
                    } = &mut next.kind
                    else {
                        return Err(error("The original map layer is no longer a table"));
                    };
                    if table != old_table {
                        return Err(error(
                            "The map layer no longer points to this saved generation",
                        ));
                    }
                    *table = new_table.clone();
                    *geometry_column = new.column.clone();
                    *crs = new.crs.value.clone();
                    new.layer_id = old.layer_id;
                    versions.push((current.clone(), next));
                }
                _ => return Err(error("Refresh changed the geometry policy")),
            }
            results.push(TableRefreshOutput {
                name: before.name.clone(),
                key: key.clone(),
                changes,
                changed_types,
                conflicts,
            });
        }
        let mut report = TableRefreshReport {
            intake_id: previous.id,
            revision: request.revision,
            original_snapshot: previous.snapshot_sha256.clone(),
            incoming_snapshot: snapshot,
            outputs: results,
            digest: String::new(),
        };
        report.digest = digest(&(previous.generation, &request, &report))?;
        Ok(ReviewedTableRefresh {
            prepared,
            previous,
            layers: versions,
            report,
        })
    }
}
impl ReviewedTableRefresh {
    pub fn finish_preview(self) -> Result<TableRefreshReport, SessionError> {
        self.prepared.finish_review()?;
        Ok(self.report)
    }
}
#[derive(Debug)]
struct RefreshTables {
    before: LocalIntake,
    after: LocalIntake,
    layers: Vec<(Layer, Layer)>,
}
impl RefreshTables {
    fn switch(&self, project: &mut Project, undo: bool) -> Result<(), CommandError> {
        let (from, to) = if undo {
            (&self.after, &self.before)
        } else {
            (&self.before, &self.after)
        };
        if project.local_intakes.get(&from.id) != Some(from)
            || self.layers.iter().any(|(a, b)| {
                let current = if undo { b } else { a };
                project.layer(current.id) != Some(current)
            })
        {
            return Err(CommandError::Other(
                "Saved source or map layer changed before refresh".into(),
            ));
        }
        to.validate().map_err(CommandError::Other)?;
        for (a, b) in &self.layers {
            let next = if undo { a } else { b };
            *project.layer_mut(next.id).expect("validated layer") = next.clone();
        }
        project.local_intakes.insert(to.id, to.clone());
        Ok(())
    }
}
impl Command for RefreshTables {
    fn label(&self) -> String {
        format!("Refresh {}", self.after.name)
    }
    fn touches_data(&self) -> bool {
        true
    }
    fn apply(&mut self, p: &mut Project) -> Result<(), CommandError> {
        self.switch(p, false)
    }
    fn revert(&mut self, p: &mut Project) -> Result<(), CommandError> {
        self.switch(p, true)
    }
}
