//! An authorized external query owns immutable input and a private connection.
//! Only capture and exact-document finish use Session; DuckDB and its interrupt
//! watcher execute and settle outside the document mutex.
use crate::capabilities::registry::{Arguments, result_json};
use crate::invoke::outcome_of_error;
use crate::terrain::{TerrainReadControl, TerrainReadLease};
use crate::{
    AgentDocumentControl, AgentRunControl, InvokeTransport, Outcome, Session, SessionError,
};
use std::path::PathBuf;

const ROW: &str = "data.database.query";

pub struct DatabaseQueryInvocation {
    path: PathBuf,
    query: String,
    target: QueryTarget,
    #[cfg(any(test, feature = "test-support"))]
    configure: Option<QueryTestConfiguration>,
}
pub struct CompletedDatabaseQuery {
    target: QueryTarget,
    outcome: Outcome,
}
struct QueryTarget {
    document: AgentDocumentControl,
    revision: u64,
    agent: Option<AgentRunControl>,
    control: TerrainReadControl,
    _cancel: Option<crate::agent_control::AgentReadCancellationLease>,
    read: TerrainReadLease,
}
#[cfg(any(test, feature = "test-support"))]
type ConfigureQuery =
    dyn Fn(&carto_data::Database, &TerrainReadControl) -> Result<(), SessionError> + Send + Sync;
#[cfg(any(test, feature = "test-support"))]
type QuerySettled = dyn Fn(&Result<carto_data::BoundedQueryResult, SessionError>) + Send + Sync;
#[cfg(any(test, feature = "test-support"))]
#[derive(Clone)]
pub struct QueryTestConfiguration {
    pub configure: std::sync::Arc<ConfigureQuery>,
    pub settled: Option<std::sync::Arc<QuerySettled>>,
}

pub(crate) fn prepare(
    session: &Session,
    arguments: &mut Arguments,
) -> Result<DatabaseQueryInvocation, SessionError> {
    let path = PathBuf::from(arguments.local_path("database")?);
    let query = arguments.str("query")?;
    let control = TerrainReadControl::new(256 * 1024)?;
    let agent = session.active_agent_run();
    let cancel = agent
        .as_ref()
        .map(|agent| agent.track_read_cancellation(control.cancellation_token()))
        .transpose()?;
    let read = session.terrain_read_guard()?.register(&control)?;
    Ok(DatabaseQueryInvocation {
        path,
        query,
        target: QueryTarget {
            document: session.agent_document_control(),
            revision: session.revision(),
            agent,
            control,
            _cancel: cancel,
            read,
        },
        #[cfg(any(test, feature = "test-support"))]
        configure: session.database_query_test_configuration.clone(),
    })
}

impl DatabaseQueryInvocation {
    pub fn run(self) -> CompletedDatabaseQuery {
        let Self {
            path,
            query,
            target,
            #[cfg(any(test, feature = "test-support"))]
            configure,
        } = self;
        let result = target.read.check().and_then(|()| {
            crate::database_files::query_database_with(&path, &query, Some(&target.control), |db| {
                #[cfg(any(test, feature = "test-support"))]
                if let Some(configure) = &configure {
                    return (configure.configure)(db, &target.control);
                }
                let _ = db;
                Ok(())
            })
        });
        #[cfg(any(test, feature = "test-support"))]
        if let Some(observer) = configure
            .as_ref()
            .and_then(|configuration| configuration.settled.as_ref())
        {
            observer(&result);
        }
        // Database, statements and the joined interrupt watcher have settled
        // before claiming this completion. Stop wins against an unfinished read;
        // a later Stop cannot rewrite an already settled, accepted outcome.
        let cancelled = target.control.check_cancelled().is_err()
            || target
                .agent
                .as_ref()
                .is_some_and(|agent| agent.accept_read_completion().is_err());
        let outcome = if cancelled {
            Outcome::Cancelled { job_id: None }
        } else {
            match result.and_then(|rows| {
                let summary = if rows.truncated {
                    format!(
                        "{} row(s) returned; result truncated, inspect truncation_reason",
                        rows.returned_rows
                    )
                } else {
                    format!("{} row(s)", rows.returned_rows)
                };
                result_json(&rows).map(|result| Outcome::Success {
                    revision: target.revision,
                    result,
                    summary,
                })
            }) {
                Ok(outcome) => outcome,
                Err(error) => match crate::capabilities::find(ROW) {
                    Some(row) => outcome_of_error(
                        row,
                        &serde_json::json!({"database":path,"query":query}),
                        error,
                    ),
                    None => Outcome::Failed {
                        message: error.to_string(),
                    },
                },
            }
        };
        CompletedDatabaseQuery { target, outcome }
    }
}

impl Session {
    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    pub fn set_database_query_test_configuration(
        &mut self,
        configure: Option<QueryTestConfiguration>,
    ) {
        self.database_query_test_configuration = configure;
    }
    pub fn finish_database_query(&self, completed: CompletedDatabaseQuery) -> InvokeTransport {
        let CompletedDatabaseQuery { target, outcome } = completed;
        if target.document.is_closed()
            || !target
                .document
                .same_document(&self.agent_document_control())
        {
            return Outcome::Denied {
                diagnostic: None,
                reason_code: "host.document_closed_or_replaced".into(),
                scope: ROW.into(),
            }
            .into();
        }
        if matches!(outcome, Outcome::Cancelled { .. }) {
            return outcome.into();
        }
        if self.revision() != target.revision {
            return Outcome::StaleRevision {
                expected: target.revision,
                actual: self.revision(),
            }
            .into();
        }
        outcome.into()
    }
}
