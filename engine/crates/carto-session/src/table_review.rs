//! Read-only reviews of table operations. A count never authorizes an edit
//! to a replacement document or to a refreshed source.
use crate::{DataVersion, Session, SessionError};

#[derive(Debug)]
struct ReviewedLayer {
    id: String,
    revision: u64,
    incarnation: uuid::Uuid,
    data: DataVersion,
}

impl ReviewedLayer {
    fn capture(s: &Session, id: &str, revision: u64) -> Result<Self, SessionError> {
        s.check_revision(Some(revision))?;
        s.require_mutable_vector_data(id)?;
        s.check_unlocked(Session::parse_id(id)?)?;
        Ok(Self {
            id: id.into(),
            revision,
            incarnation: s.agent_document_control().incarnation_id(),
            data: s.vector_import_version().ok_or(SessionError::NoDatabase)?,
        })
    }

    fn verify(&self, s: &Session) -> Result<(), SessionError> {
        s.terrain_writable()?;
        s.check_revision(Some(self.revision))?;
        if self.incarnation != s.agent_document_control().incarnation_id()
            || s.vector_import_version() != Some(self.data)
            || s.history.is_open()
        {
            return Err(SessionError::Constraint(
                "The source changed. Review the current table again.".into(),
            ));
        }
        s.require_mutable_vector_data(&self.id)?;
        s.check_unlocked(Session::parse_id(&self.id)?)
    }
}

use crate::data_commands::{AddColumn, DataLink, ReviewedCalculation, SetColumn};
use crate::prepared_data::PreparedDataPublication;
use carto_core::command::Command;
use carto_data::{Database, quote_ident};
use std::sync::Mutex;

pub struct CalculationInput {
    source: ReviewedLayer,
    table: String,
    column: String,
    expression: String,
    recalculate: bool,
    data_type: String,
    live: Database,
    destination: DataLink,
}

pub struct CalculationReview {
    source: ReviewedLayer,
    prepared: Mutex<Option<(PreparedDataPublication, ReviewedCalculation)>>,
    pub data_type: String,
    pub rows: i64,
    pub nulls: i64,
    pub failed: i64,
}

impl CalculationInput {
    /// The expensive read and snapshot run off the session lock.
    pub fn prepare(self) -> Result<CalculationReview, SessionError> {
        let prepared = Session::stage_database(&self.live, self.destination, true)?;
        let values = Session::fresh_undo_table();
        let (rows, nulls, failed) = prepared.database.snapshot_column_values(
            &self.table,
            &self.expression,
            &self.data_type,
            &values,
        )?;
        let expr = format!(
            "SELECT v FROM {} WHERE fid = {}.rowid",
            quote_ident(&values),
            quote_ident(&self.table)
        );
        let layer = Session::parse_id(&self.source.id)?;
        let inner: Box<dyn Command> = if self.recalculate {
            Box::new(SetColumn {
                link: prepared.link.clone(),
                layer,
                table: self.table,
                column: self.column,
                expr,
                backup: Session::fresh_undo_table(),
            })
        } else {
            Box::new(AddColumn {
                link: prepared.link.clone(),
                layer,
                table: self.table,
                column: self.column,
                expr,
                data_type: self.data_type.clone(),
            })
        };
        let command = ReviewedCalculation {
            inner,
            link: prepared.link.clone(),
            values,
        };
        Ok(CalculationReview {
            source: self.source,
            prepared: Mutex::new(Some((prepared, command))),
            data_type: self.data_type,
            rows,
            nulls,
            failed,
        })
    }
}

impl Session {
    pub fn capture_calculation(
        &self,
        id: &str,
        revision: u64,
        name: &str,
        recalculate: bool,
        data_type: Option<&str>,
        expr: &str,
    ) -> Result<CalculationInput, SessionError> {
        let source = ReviewedLayer::capture(self, id, revision)?;
        let (table, column, data_type) = if recalculate {
            if name.trim() != name {
                return Err(SessionError::Constraint(
                    "Choose a column whose name has no leading or trailing spaces.".into(),
                ));
            }
            let (table, column, ty) = self.editable_column(id, name)?;
            if column != name {
                return Err(SessionError::Constraint(
                    "Choose the current column again.".into(),
                ));
            }
            (table, column, ty)
        } else {
            let add = self.checked_add_column(id, name, data_type, expr)?;
            (add.table, add.column, add.data_type)
        };
        let live = self
            .database()
            .ok_or(SessionError::NoDatabase)?
            .try_clone()?;
        Ok(CalculationInput {
            source,
            table,
            column,
            expression: expr.into(),
            recalculate,
            data_type,
            live,
            destination: self.data.clone(),
        })
    }

    pub fn review_calculation(
        &self,
        id: &str,
        revision: u64,
        name: &str,
        recalculate: bool,
        data_type: Option<&str>,
        expr: &str,
    ) -> Result<CalculationReview, SessionError> {
        self.capture_calculation(id, revision, name, recalculate, data_type, expr)?
            .prepare()
    }

    pub fn apply_calculation(&mut self, review: &CalculationReview) -> Result<(), SessionError> {
        review.source.verify(self)?;
        if review.failed != 0 {
            return Err(SessionError::Constraint(
                "Resolve the conversion failures before calculating.".into(),
            ));
        }
        let (prepared, command) = review
            .prepared
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take()
            .ok_or_else(|| SessionError::Constraint("Review the calculation again.".into()))?;
        self.commit_prepared_data(prepared, command.label(), None, vec![Box::new(command)])
    }
}
