//! The attribute table's engine calls (#202): pages of a layer's rows with
//! typed cells, a filter check, and the extent of chosen features.
//!
//! The row record is `TablePageRow`, not `TableRow`, which SwiftUI already
//! names (its `Table` builder's row), so that the pane can use both.

use crate::style::ColumnInfo;
use crate::{Engine, EngineError, ViewExtent};

/// Which page of a layer's table `Engine.query_table` reads.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct TableQuery {
    /// Rows skipped before the page, in the sorted and filtered order.
    pub offset: u64,
    /// Rows in the page, 1 to 1000.
    pub limit: u32,
    /// The column to sort by (`NULL`s last); table order when `None`.
    pub sort: Option<SortSpec>,
    /// A SQL condition on the layer's columns (`POP_EST > 1e8`).
    pub filter: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SortSpec {
    pub column: String,
    pub descending: bool,
}

/// One page of a layer's table.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct TablePage {
    /// The columns in table order, the geometry column left out.
    pub columns: Vec<ColumnInfo>,
    pub rows: Vec<TablePageRow>,
    /// Rows the filter keeps, over all pages.
    pub total: i64,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct TablePageRow {
    /// The feature id (`rowid`) that `features_extent` and
    /// `zoom_to_features` take.
    pub feature_id: i64,
    /// One per column of the page.
    pub cells: Vec<CellValue>,
}

/// A cell, read by its column's DuckDB type.
#[derive(Debug, Clone, PartialEq, uniffi::Enum)]
pub enum CellValue {
    Null,
    Boolean(bool),
    Integer(i64),
    Real(f64),
    Text(String),
    /// Any other type as DuckDB writes it (dates, lists, structs, blobs).
    Other(String),
}

impl From<TableQuery> for carto_session::TableQuery {
    fn from(q: TableQuery) -> Self {
        carto_session::TableQuery {
            offset: q.offset,
            limit: q.limit,
            sort: q.sort.map(|s| carto_session::SortSpec {
                column: s.column,
                descending: s.descending,
            }),
            filter: q.filter,
        }
    }
}

impl From<carto_session::CellValue> for CellValue {
    fn from(c: carto_session::CellValue) -> Self {
        use carto_session::CellValue as C;
        match c {
            C::Null => CellValue::Null,
            C::Boolean(b) => CellValue::Boolean(b),
            C::Integer(i) => CellValue::Integer(i),
            C::Real(r) => CellValue::Real(r),
            C::Text(s) => CellValue::Text(s),
            C::Other(s) => CellValue::Other(s),
        }
    }
}

impl From<carto_session::TablePage> for TablePage {
    fn from(p: carto_session::TablePage) -> Self {
        TablePage {
            columns: p
                .columns
                .into_iter()
                .map(|c| ColumnInfo {
                    name: c.name,
                    data_type: c.data_type,
                })
                .collect(),
            rows: p
                .rows
                .into_iter()
                .map(|r| TablePageRow {
                    feature_id: r.feature_id,
                    cells: r.cells.into_iter().map(Into::into).collect(),
                })
                .collect(),
            total: p.total,
        }
    }
}

/// Results of joining file attributes into a layer.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct JoinSummary {
    pub matched: i64,
    pub unmatched_layer_rows: i64,
    pub unmatched_other_rows: i64,
    pub unconvertible_keys: i64,
}
impl From<carto_session::JoinSummary> for JoinSummary {
    fn from(s: carto_session::JoinSummary) -> Self {
        Self {
            matched: s.matched,
            unmatched_layer_rows: s.unmatched_layer_rows,
            unmatched_other_rows: s.unmatched_other_rows,
            unconvertible_keys: s.unconvertible_keys,
        }
    }
}

#[derive(uniffi::Object)]
pub struct ReviewedAttributeJoin {
    prepared: std::sync::Mutex<Option<carto_session::joins::ReviewedTableJoin>>,
    report: String,
}
#[uniffi::export]
impl ReviewedAttributeJoin {
    pub fn report_json(&self) -> String {
        self.report.clone()
    }
}
#[uniffi::export]
impl Engine {
    pub fn review_attribute_join(
        &self,
        request_json: String,
        control: std::sync::Arc<crate::TerrainOperationControl>,
    ) -> Result<std::sync::Arc<ReviewedAttributeJoin>, EngineError> {
        let request = serde_json::from_str(&request_json)
            .map_err(|e| EngineError::Failed(format!("Invalid join request: {e}")))?;
        let capture =
            self.with(|s| s.capture_table_join_review(request, control.control.clone()))?;
        let prepared = capture.run()?;
        let report = serde_json::to_string(&prepared.review)
            .map_err(|e| EngineError::Failed(e.to_string()))?;
        Ok(std::sync::Arc::new(ReviewedAttributeJoin {
            prepared: std::sync::Mutex::new(Some(prepared)),
            report,
        }))
    }
    pub fn join_reviewed_native(
        &self,
        admission: std::sync::Arc<crate::NativeEditAdmission>,
        reviewed: std::sync::Arc<ReviewedAttributeJoin>,
        digest: String,
    ) -> Result<JoinSummary, EngineError> {
        self.with_native_edit(&admission, |s| {
            let prepared = reviewed
                .prepared
                .lock()
                .map_err(|_| carto_session::SessionError::Other("Join handle unavailable".into()))?
                .take()
                .ok_or_else(|| {
                    carto_session::SessionError::Other("This join was already consumed".into())
                })?;
            s.commit_reviewed_table_join(prepared, &digest)
        })
        .map(Into::into)
    }
}

// The attribute table's part of the engine (#202).
#[uniffi::export]
impl Engine {
    /// Inspect a table file before joining it; no project table is created.
    pub fn table_columns(&self, path: String) -> Result<Vec<ColumnInfo>, EngineError> {
        self.with(|s| s.table_columns(std::path::Path::new(&path)))
            .map(|columns| {
                columns
                    .into_iter()
                    .map(|c| ColumnInfo {
                        name: c.name,
                        data_type: c.data_type,
                    })
                    .collect()
            })
    }

    /// Copy file columns into the layer by key, as one undo step. Duplicate
    /// file keys are refused; unmatched layer rows receive NULL values.
    pub fn join_table(
        &self,
        layer_id: String,
        path: String,
        key: String,
        other_key: String,
        columns: Option<Vec<String>>,
        prefix: Option<String>,
    ) -> Result<JoinSummary, EngineError> {
        self.with(|s| {
            s.join_table(
                &layer_id,
                std::path::Path::new(&path),
                &key,
                &other_key,
                columns.as_deref(),
                prefix.as_deref(),
            )
        })
        .map(Into::into)
    }

    /// One page of the vector layer's table, sorted and filtered. The
    /// filter is checked as style SQL is and nothing is written; a filter
    /// DuckDB refuses is an error with its message.
    pub fn query_table(
        &self,
        layer_id: String,
        query: TableQuery,
    ) -> Result<TablePage, EngineError> {
        self.with(|s| s.query_table(&layer_id, &query.into()).map(Into::into))
    }

    /// Check a table filter for the layer without running it: `None` when
    /// DuckDB accepts it, else its one-line objection.
    pub fn check_table_filter(
        &self,
        layer_id: String,
        filter: String,
    ) -> Result<Option<String>, EngineError> {
        self.with(|s| s.check_table_filter(&layer_id, &filter))
    }

    /// The extent, in the map CRS, of the layer's features with these ids;
    /// `None` when none is found.
    pub fn features_extent(
        &self,
        layer_id: String,
        feature_ids: Vec<i64>,
    ) -> Result<Option<ViewExtent>, EngineError> {
        self.with(|s| {
            s.features_extent(&layer_id, &feature_ids)
                .map(|e| e.map(Into::into))
        })
    }

    /// Frame the layer's features with these ids, padded 5 %, as one undo
    /// step. `false`, with the view left as it was, when none is found.
    pub fn zoom_to_features(
        &self,
        layer_id: String,
        feature_ids: Vec<i64>,
    ) -> Result<bool, EngineError> {
        self.with(|s| s.zoom_to_features(&layer_id, &feature_ids))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn join_file_columns_summary_and_undo_cross_the_ffi() {
        let engine = Engine::new();
        let dir = tempfile::tempdir().unwrap();
        let csv = dir.path().join("hdi.csv");
        std::fs::write(&csv, "code,hdi\nA,0.9\nX,0.1\n").unwrap();
        let Ok(columns) = engine.table_columns(csv.to_string_lossy().into_owned()) else {
            eprintln!("skipped join_file_columns_summary_and_undo_cross_the_ffi: no spatial");
            return;
        };
        assert_eq!(
            columns.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(),
            ["code", "hdi"]
        );
        let geojson = dir.path().join("places.geojson");
        std::fs::write(&geojson, r#"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{"key":"A"},"geometry":{"type":"Point","coordinates":[1,1]}},{"type":"Feature","properties":{"key":"B"},"geometry":{"type":"Point","coordinates":[2,2]}}]}"#).unwrap();
        let layer = engine
            .import_vector(geojson.to_string_lossy().into_owned(), None)
            .unwrap();
        let summary = engine
            .join_table(
                layer.id.clone(),
                csv.to_string_lossy().into_owned(),
                "key".into(),
                "code".into(),
                Some(vec!["hdi".into()]),
                Some("stats_".into()),
            )
            .unwrap();
        assert_eq!(
            summary,
            JoinSummary {
                matched: 1,
                unmatched_layer_rows: 1,
                unmatched_other_rows: 1,
                unconvertible_keys: 0
            }
        );
        assert!(
            engine
                .describe_layer(layer.id.clone())
                .unwrap()
                .columns
                .iter()
                .any(|c| c.name == "stats_hdi")
        );
        engine.undo().unwrap();
        assert!(
            !engine
                .describe_layer(layer.id)
                .unwrap()
                .columns
                .iter()
                .any(|c| c.name == "stats_hdi")
        );
    }

    /// Every kind of cell reaches the records the Swift bindings are made
    /// from, and a zoom to a feature is one undo step.
    #[test]
    fn table_pages_carry_typed_cells_and_zoom_undoes() {
        let engine = Engine::new();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("places.geojson");
        std::fs::write(
            &path,
            r#"{"type": "FeatureCollection", "features": [
              {"type": "Feature", "properties": {"NAME": "A", "POP": 10},
               "geometry": {"type": "Point", "coordinates": [0, 0]}},
              {"type": "Feature", "properties": {"NAME": null, "POP": 20},
               "geometry": {"type": "Polygon", "coordinates": [[[10, 10], [20, 10], [20, 20], [10, 10]]]}}]}"#,
        )
        .unwrap();
        let Ok(layer) = engine.import_vector(path.to_string_lossy().into_owned(), None) else {
            eprintln!("skipped table_pages_carry_typed_cells_and_zoom_undoes: no spatial");
            return;
        };
        engine
            .with(|s| {
                Ok(s.database().unwrap().execute_batch(
                    "ALTER TABLE places ADD COLUMN ok BOOLEAN DEFAULT true; \
                     ALTER TABLE places ADD COLUMN area DOUBLE DEFAULT 2.5; \
                     ALTER TABLE places ADD COLUMN day DATE DEFAULT DATE '2024-01-02';",
                )?)
            })
            .unwrap();
        let page = engine
            .query_table(
                layer.id.clone(),
                TableQuery {
                    offset: 0,
                    limit: 10,
                    sort: Some(SortSpec {
                        column: "POP".into(),
                        descending: true,
                    }),
                    filter: Some("POP > 0".into()),
                },
            )
            .unwrap();
        let names: Vec<&str> = page.columns.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["NAME", "POP", "ok", "area", "day"]);
        assert_eq!(page.total, 2);
        assert_eq!(page.rows[0].feature_id, 1);
        assert_eq!(
            page.rows[0].cells,
            [
                CellValue::Null,
                CellValue::Integer(20),
                CellValue::Boolean(true),
                CellValue::Real(2.5),
                CellValue::Other("2024-01-02".into()),
            ]
        );
        assert_eq!(page.rows[1].cells[0], CellValue::Text("A".into()));

        assert_eq!(
            engine
                .check_table_filter(layer.id.clone(), "POP > 1".into())
                .unwrap(),
            None
        );
        assert!(
            engine
                .check_table_filter(layer.id.clone(), "NOPE > 1".into())
                .unwrap()
                .is_some()
        );
        assert!(
            engine
                .query_table(
                    layer.id.clone(),
                    TableQuery {
                        offset: 0,
                        limit: 0,
                        sort: None,
                        filter: None,
                    },
                )
                .is_err()
        );

        let extent = engine
            .features_extent(layer.id.clone(), vec![1])
            .unwrap()
            .unwrap();
        assert!(extent.min_x > 1_000_000.0, "{extent:?}");
        let before = engine.view_extent();
        assert!(engine.zoom_to_features(layer.id.clone(), vec![1]).unwrap());
        assert_ne!(engine.view_extent(), before);
        assert!(!engine.zoom_to_features(layer.id.clone(), vec![9]).unwrap());
        engine.undo().unwrap();
        assert_eq!(engine.view_extent(), before);
    }
}
