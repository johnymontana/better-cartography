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

#[derive(Debug)]
pub struct CalculationReview {
    source: ReviewedLayer,
    column: String,
    expression: String,
    requested_type: Option<String>,
    recalculate: bool,
    pub data_type: String,
    pub rows: i64,
    pub nulls: i64,
    pub failed: i64,
}

impl Session {
    pub fn review_calculation(
        &self,
        id: &str,
        revision: u64,
        name: &str,
        recalculate: bool,
        data_type: Option<&str>,
        expr: &str,
    ) -> Result<CalculationReview, SessionError> {
        let source = ReviewedLayer::capture(self, id, revision)?;
        let column = name.trim();
        let (table, _, _) = self.layer_table(id)?;
        let db = self.database().ok_or(SessionError::NoDatabase)?;
        let resolved = if recalculate {
            self.editable_column(id, column)?.2
        } else {
            // Reuse the real preparer for identifier, collision and scalar
            // type checks, without dispatching a command to History.
            self.checked_add_column(id, column, data_type, expr)?
                .data_type
        };
        let (rows, nulls, failed) = db.column_counts(table, expr, &resolved)?;
        if rows != db.row_count(table)? {
            return Err(SessionError::Constraint(
                "Use an expression with one result for each feature.".into(),
            ));
        }
        Ok(CalculationReview {
            source,
            column: column.into(),
            expression: expr.into(),
            requested_type: data_type.map(str::to_owned),
            recalculate,
            data_type: resolved,
            rows,
            nulls,
            failed,
        })
    }

    pub fn apply_calculation(&mut self, review: &CalculationReview) -> Result<(), SessionError> {
        review.source.verify(self)?;
        if review.failed != 0 {
            return Err(SessionError::Constraint(
                "Resolve the conversion failures before calculating.".into(),
            ));
        }
        if review.recalculate {
            self.set_column(&review.source.id, &review.column, &review.expression)
        } else {
            self.add_column(
                &review.source.id,
                &review.column,
                review.requested_type.as_deref(),
                &review.expression,
            )
        }
    }
}
