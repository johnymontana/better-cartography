use super::*;
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ResultSummary {
    pub result_id: ResultId,
    pub name: String,
    pub operation_id: ResultId,
    pub source: LayerId,
    pub source_key: String,
    pub output_layer: Option<LayerId>,
    pub records: u64,
}
impl Session {
    pub fn result_summaries(&self) -> Vec<ResultSummary> {
        self.inspect_results()
            .into_iter()
            .filter_map(|r| {
                let DerivedOperation::ExtractByKeyV1 { key_column, .. } = &r.recipe.parameters;
                let first = r.outputs.first()?;
                Some(ResultSummary {
                    result_id: r.id,
                    name: r.name.clone(),
                    operation_id: r.run_id,
                    source: r.recipe.sources.first()?.layer_id,
                    source_key: key_column.clone(),
                    output_layer: first.layer_id,
                    records: first.records,
                })
            })
            .collect()
    }
    pub fn snapshot_extract_inspection(
        &self,
        source: LayerId,
        key_column: String,
    ) -> Result<ExtractInspection, SessionError> {
        if key_column.is_empty() {
            return Err(error("Choose a stable key column"));
        }
        Ok(ExtractInspection {
            table: self.snapshot_extract_table(source)?,
            key_column,
        })
    }
    pub fn snapshot_extract_table(&self, source: LayerId) -> Result<ExtractTable, SessionError> {
        let layer = self.project.layer(source).ok_or_else(|| {
            error("The source layer was removed. Its snapshot remains in the result.")
        })?;
        let LayerKind::Vector {
            source:
                VectorSource::Table {
                    table,
                    geometry_column,
                    crs,
                    ..
                },
            ..
        } = &layer.kind
        else {
            return Err(error("The source is no longer an imported vector table"));
        };
        Ok(ExtractTable {
            owner: ReadOwner::capture(self)?,
            revision: self.revision(),
            db: self
                .db
                .as_ref()
                .ok_or(SessionError::NoDatabase)?
                .try_clone()?,
            table: table.clone(),
            geometry: geometry_column.clone(),
            crs: crs.to_auth_string(),
        })
    }
    pub fn snapshot_result_status(
        &self,
        id: ResultId,
    ) -> Result<ResultStatusInspection, SessionError> {
        let result = self
            .project
            .derived_results
            .get(&id)
            .ok_or_else(|| error("Result does not exist"))?;
        let DerivedOperation::ExtractByKeyV1 { key_column, .. } = &result.recipe.parameters;
        let captured = &result.recipe.sources[0];
        let source = self.snapshot_extract_inspection(captured.layer_id, key_column.clone());
        Ok(ResultStatusInspection {
            guard: self.terrain_read_guard()?,
            source,
            revision: self.revision(),
            recorded_hash: captured.content_sha256.clone(),
            policy_changed: result.recipe.measurement != self.measurement_policy().policy,
        })
    }
}

struct ReadOwner {
    guard: crate::terrain::TerrainReadGuard,
    agent: Option<crate::AgentRunControl>,
}
impl ReadOwner {
    fn capture(session: &Session) -> Result<Self, SessionError> {
        Ok(Self {
            guard: session.terrain_read_guard()?,
            agent: session.active_agent_run(),
        })
    }
    fn read<T>(
        &self,
        control: &TerrainReadControl,
        work: impl FnOnce() -> Result<T, SessionError>,
    ) -> Result<T, SessionError> {
        let lease = self.guard.register(control)?;
        let _stop = self
            .agent
            .as_ref()
            .map(|run| run.track_read_cancellation(control.cancellation_token()))
            .transpose()?;
        let value = work();
        lease.check()?;
        value
    }
}
pub struct ExtractTable {
    owner: ReadOwner,
    revision: u64,
    db: Database,
    table: String,
    geometry: String,
    crs: String,
}
impl ExtractTable {
    pub fn key_columns(self, control: &TerrainReadControl) -> Result<Vec<String>, SessionError> {
        self.owner.read(control, || {
            Ok(carto_data::derived_result::extract_key_columns(
                self.db,
                &self.table,
                &self.geometry,
                control,
            )?)
        })
    }
}
pub struct ExtractInspection {
    table: ExtractTable,
    key_column: String,
}
impl ExtractInspection {
    pub fn estimate(
        self,
        control: &TerrainReadControl,
    ) -> Result<(u64, ExtractEstimate), SessionError> {
        let revision = self.table.revision;
        let (estimate, _) = self.read(false, control)?;
        Ok((revision, estimate))
    }
    fn read(
        self,
        fingerprint: bool,
        control: &TerrainReadControl,
    ) -> Result<(ExtractEstimate, Option<String>), SessionError> {
        self.table.owner.read(control, || {
            Ok(carto_data::derived_result::inspect_extract_input(
                self.table.db,
                &self.table.table,
                &self.table.geometry,
                &self.table.crs,
                &self.key_column,
                fingerprint,
                control,
            )?)
        })
    }
}
pub struct ResultStatusInspection {
    guard: crate::terrain::TerrainReadGuard,
    source: Result<ExtractInspection, SessionError>,
    revision: u64,
    recorded_hash: String,
    policy_changed: bool,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum ResultSourceState {
    Current,
    Stale { reason: String },
    Unavailable { reason: String },
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ResultStatus {
    pub revision: u64,
    pub source: ResultSourceState,
}
impl ResultStatusInspection {
    pub fn read(self, control: &TerrainReadControl) -> Result<ResultStatus, SessionError> {
        control.check_cancelled()?;
        let result = self.source.and_then(|s| s.read(true, control));
        self.guard.check()?;
        control.check_cancelled()?;
        let status = match result {
            Err(SessionError::Cancelled) => return Err(SessionError::Cancelled),
            Err(e) => ResultSourceState::Unavailable {
                reason: e.to_string(),
            },
            Ok((_, Some(hash))) if hash != self.recorded_hash => ResultSourceState::Stale {
                reason: "Source attributes, schema, coordinates or CRS changed.".into(),
            },
            Ok(_) if self.policy_changed => ResultSourceState::Stale {
                reason: "The document measurement policy changed.".into(),
            },
            Ok(_) => ResultSourceState::Current,
        };
        Ok(ResultStatus {
            revision: self.revision,
            source: status,
        })
    }
}
