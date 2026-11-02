//! Review and apply joins against a private immutable copy. Both file and admitted
//! table joins share #205's key coercion, destination naming and Undo command.
use super::*;
use carto_core::{DocumentId, LayerId, intake::LocalIntakeStorage};
use carto_data::join::JoinKeyAudit;
use carto_terrain::TerrainReadControl;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum JoinSource {
    File { path: PathBuf },
    Intake { intake_id: Uuid, output: usize },
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TableJoinRequest {
    pub revision: u64,
    pub layer: LayerId,
    pub source: JoinSource,
    pub key: String,
    pub other_key: String,
    pub columns: Vec<String>,
    pub prefix: Option<String>,
}
#[derive(Debug, Serialize, JsonSchema)]
pub struct TableJoinReview {
    pub document: DocumentId,
    pub revision: u64,
    pub source_name: String,
    pub columns: Vec<(String, String, String)>,
    pub audit: JoinKeyAudit,
    pub source_digest: String,
    pub preview_digest: String,
}
pub struct ReviewedTableJoin {
    lease: crate::derived_result::ResultLease,
    stage: crate::prepared_data::PreparedDataPublication,
    command: JoinColumns,
    pub review: TableJoinReview,
}
fn error(message: impl ToString) -> SessionError {
    SessionError::Other(message.to_string())
}
enum CapturedSource {
    File(PathBuf),
    Table {
        table: String,
        fields: Vec<String>,
        name: String,
    },
}

pub struct JoinReviewCapture {
    document: DocumentId,
    request: TableJoinRequest,
    target: String,
    source: CapturedSource,
    database: carto_data::DatabaseReadCapture,
    link: DataLink,
    lease: crate::derived_result::ResultLease,
    guard: crate::terrain::TerrainReadGuard,
    agent: Option<crate::AgentRunControl>,
}

impl Session {
    pub fn capture_table_join_review(
        &self,
        request: TableJoinRequest,
        control: TerrainReadControl,
    ) -> Result<JoinReviewCapture, SessionError> {
        if request.revision != self.revision() {
            return Err(error("The map has changed. Review the join again."));
        }
        let layer_id = request.layer.to_string();
        self.require_mutable_vector_data(&layer_id)?;
        if request.columns.is_empty() || request.columns.len() > 256 {
            return Err(error("Choose between 1 and 256 source attributes"));
        }
        let lease = self.capture_result_inspection_lease(vec![], control.clone())?;
        let source = match &request.source {
            JoinSource::File { path } => {
                if path
                    .extension()
                    .is_some_and(|s| s.eq_ignore_ascii_case("xlsx"))
                {
                    return Err(error(
                        "Import the worksheet with its range and field policies, then choose its saved table.",
                    ));
                }
                CapturedSource::File(path.clone())
            }
            JoinSource::Intake { intake_id, output } => {
                let entry = self
                    .project
                    .local_intakes
                    .get(intake_id)
                    .and_then(|d| d.outputs.get(*output))
                    .ok_or_else(|| error("The selected intake output no longer exists"))?;
                let LocalIntakeStorage::Table { table, fields, .. } = &entry.storage else {
                    return Err(error("Choose an imported table for this join"));
                };
                CapturedSource::Table {
                    table: table.clone(),
                    fields: fields.iter().map(|f| f.name.clone()).collect(),
                    name: entry.name.clone(),
                }
            }
        };
        Ok(JoinReviewCapture {
            document: self.document_id(),
            target: self.layer_table(&layer_id)?.0.into(),
            request,
            source,
            database: self
                .database()
                .ok_or(SessionError::NoDatabase)?
                .capture_read_snapshot()?,
            link: self.data.clone(),
            lease,
            guard: self.terrain_read_guard()?,
            agent: self.active_agent_run(),
        })
    }
    pub fn prepare_table_join_review(
        &self,
        request: &TableJoinRequest,
        control: TerrainReadControl,
    ) -> Result<ReviewedTableJoin, SessionError> {
        self.capture_table_join_review(request.clone(), control)?
            .run()
    }
}
impl JoinReviewCapture {
    pub fn run(self) -> Result<ReviewedTableJoin, SessionError> {
        let Self {
            document,
            target,
            request,
            source,
            database,
            link,
            lease,
            guard,
            agent,
        } = self;
        let control = lease.control();
        let read = guard.register(control)?;
        let _agent_stop = agent
            .as_ref()
            .map(|r| r.track_read_cancellation(control.cancellation_token()))
            .transpose()?;
        control.check_cancelled()?;
        let stage = crate::prepared_data::PreparedDataPublication::stage(link, |path| {
            Ok(database.copy_to_file(path, control)?)
        })?;
        let _interrupt = stage.database.join_interrupt(control)?;
        let snapshot = next_snapshot_name(&stage.database)?;
        let name = match source {
            CapturedSource::File(path) => {
                stage.database.import_join_snapshot(&path, &snapshot)?;
                path.file_name()
                    .and_then(|n| n.to_str())
                    .ok_or_else(|| error("Choose a named source file"))?
                    .to_owned()
            }
            CapturedSource::Table {
                table,
                fields,
                name,
            } => {
                stage.database.copy_intake_join_snapshot(
                    &table,
                    &fields.iter().map(String::as_str).collect::<Vec<_>>(),
                    &snapshot,
                )?;
                name
            }
        };
        let schema = stage.database.describe(&snapshot)?;
        let command = Session::join_command_from_schema(
            &stage.database,
            stage.link.clone(),
            request.layer,
            target,
            Path::new(&name),
            &request.key,
            &request.other_key,
            Some(&request.columns),
            request.prefix.as_deref(),
            snapshot,
            schema,
        )?;
        let audit = stage.database.audit_join_keys(
            &command.table,
            &command.key,
            &command.other_table,
            &command.other_key,
        )?;
        let fields: Vec<_> = std::iter::once(command.other_key.as_str())
            .chain(command.columns.iter().map(|(s, _, _)| s.as_str()))
            .collect();
        let source_digest = stage
            .database
            .join_content_digest(&command.other_table, &fields)?;
        let mut review = TableJoinReview {
            document,
            revision: request.revision,
            source_name: name,
            columns: command.columns.clone(),
            audit,
            source_digest,
            preview_digest: String::new(),
        };
        use sha2::{Digest, Sha256};
        review.preview_digest = format!(
            "{:x}",
            Sha256::digest(serde_json::to_vec(&(&request, &review))?)
        );
        read.check()?;
        Ok(ReviewedTableJoin {
            lease,
            stage,
            command,
            review,
        })
    }
}
impl Session {
    pub fn commit_reviewed_table_join(
        &mut self,
        prepared: ReviewedTableJoin,
        accepted: &str,
    ) -> Result<JoinSummary, SessionError> {
        let ReviewedTableJoin {
            lease,
            stage,
            command,
            review,
        } = prepared;
        self.terrain_writable()?;
        self.check_unlocked(command.layer)?;
        lease.check(self)?;
        if accepted != review.preview_digest {
            return Err(error(
                "The source, field mapping or keys differ from the reviewed join",
            ));
        }
        if review.audit.duplicate_source_keys > 0 {
            return Err(error(
                "Duplicate source keys make this join ambiguous. Resolve them before joining.",
            ));
        }
        let audit = review.audit;
        self.commit_prepared_data_with_gate(
            stage,
            command.label(),
            None,
            vec![Box::new(command)],
            Some(lease.publication_gate()),
        )?;
        Ok(JoinSummary {
            matched: audit.matched_layer_rows,
            unmatched_layer_rows: audit.unmatched_layer_rows,
            unmatched_other_rows: audit.unmatched_source_rows,
            unconvertible_keys: audit.unconvertible_source_keys,
        })
    }
}
