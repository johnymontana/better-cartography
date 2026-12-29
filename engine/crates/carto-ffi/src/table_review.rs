//! Checked table edits retain the plan built from the displayed input.
use std::sync::Arc;

use crate::{Engine, EngineError, NativeEditAdmission};
use carto_session::table_review::CalculationReview;

#[derive(uniffi::Object)]
pub struct CheckedCalculation {
    review: CalculationReview,
}

#[derive(uniffi::Record)]
pub struct CalculationPreview {
    pub rows: i64,
    pub nulls: i64,
    pub failed: i64,
    pub data_type: String,
    pub checked: Arc<CheckedCalculation>,
}

#[uniffi::export]
impl Engine {
    pub fn review_calculation(
        &self,
        layer_id: String,
        revision: u64,
        name: String,
        recalculate: bool,
        data_type: Option<String>,
        expression: String,
    ) -> Result<CalculationPreview, EngineError> {
        let captured = self.with(|s| {
            s.capture_calculation(
                &layer_id,
                revision,
                &name,
                recalculate,
                data_type.as_deref(),
                &expression,
            )
        })?;
        let review = captured.prepare()?;
        Ok(CalculationPreview {
            rows: review.rows,
            nulls: review.nulls,
            failed: review.failed,
            data_type: review.data_type.clone(),
            checked: Arc::new(CheckedCalculation { review }),
        })
    }

    pub fn apply_calculation_native(
        &self,
        admission: Arc<NativeEditAdmission>,
        checked: Arc<CheckedCalculation>,
    ) -> Result<(), EngineError> {
        self.with_native_edit(&admission, |s| s.apply_calculation(&checked.review))
    }
}

use carto_session::local::{ReviewedTableCopy, WorkbookLink};
use std::{path::Path, sync::Mutex};

#[derive(uniffi::Object)]
pub struct SavedMapping {
    link: WorkbookLink,
}

#[derive(uniffi::Record)]
pub struct WorkbookMapping {
    pub file_name: String,
    pub targets: Vec<String>,
    pub saved: Arc<SavedMapping>,
}

#[derive(uniffi::Object)]
pub struct TableCopy {
    plan: Mutex<Option<ReviewedTableCopy>>,
}

#[derive(uniffi::Record)]
pub struct TableCopyPreview {
    pub targets: Vec<String>,
    pub matched: i64,
    pub unmatched_layer: i64,
    pub unmatched_file: i64,
    pub null_layer: i64,
    pub null_file: i64,
    pub duplicate_layer: i64,
    pub duplicate_file: i64,
    pub unconvertible: i64,
    pub prepared: Arc<TableCopy>,
}

#[uniffi::export]
impl Engine {
    pub fn workbook_link(&self, layer_id: String) -> Result<Option<WorkbookMapping>, EngineError> {
        self.with(|s| {
            Ok(s.workbook_link(&layer_id)?.map(|link| WorkbookMapping {
                file_name: link.file_name.clone(),
                targets: link.targets.clone(),
                saved: Arc::new(SavedMapping { link }),
            }))
        })
    }

    pub fn detach_workbook_native(
        &self,
        admission: Arc<NativeEditAdmission>,
        saved: Arc<SavedMapping>,
    ) -> Result<(), EngineError> {
        self.with_native_edit(&admission, |s| s.detach_workbook(&saved.link))
    }

    #[allow(clippy::too_many_arguments)]
    pub fn review_table_copy(
        &self,
        layer_id: String,
        revision: u64,
        path: String,
        key: String,
        other_key: String,
        columns: Vec<String>,
        prefix: Option<String>,
    ) -> Result<TableCopyPreview, EngineError> {
        let capture = self.with(|s| {
            s.check_revision(Some(revision))?;
            s.capture_sheet_join(&layer_id)
        })?;
        let plan = capture.review_copy(
            Path::new(&path),
            &key,
            &other_key,
            &columns,
            prefix.as_deref(),
        )?;
        let d = &plan.diagnostics;
        Ok(TableCopyPreview {
            targets: plan.targets.clone(),
            matched: d.matched,
            unmatched_layer: d.unmatched_layer,
            unmatched_file: d.unmatched_sheet,
            null_layer: d.null_layer,
            null_file: d.null_sheet,
            duplicate_layer: d.duplicate_layer,
            duplicate_file: d.duplicate_sheet,
            unconvertible: d.unconvertible,
            prepared: Arc::new(TableCopy {
                plan: Mutex::new(Some(plan)),
            }),
        })
    }

    pub fn publish_table_copy_native(
        &self,
        admission: Arc<NativeEditAdmission>,
        prepared: Arc<TableCopy>,
    ) -> Result<(), EngineError> {
        self.with_native_edit(&admission, |s| {
            let plan = prepared
                .plan
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .take()
                .ok_or_else(|| {
                    carto_session::SessionError::Other("Review this table again.".into())
                })?;
            s.publish_table_copy(plan)
        })
    }
}
