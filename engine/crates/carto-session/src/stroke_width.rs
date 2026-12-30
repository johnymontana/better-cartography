//! One checked width edit to a stroke. The table query controls visibility
//! only. The saved condition uses source attributes, never physical row IDs.
use std::collections::BTreeSet;

use crate::{CellValue, Session, SessionError, StyleSqlKind, TableQuery};
use carto_core::{Expr, SymbolLayer, VectorStyle};
use carto_data::{quote_ident, quote_literal};

#[derive(Clone, Debug)]
pub enum StrokeScope {
    Layer,
    ByName(String),
    Selected(Vec<i64>),
}

/// Created only by the session. Reordering a pass, replacing the document,
/// editing attributes or undoing another operation invalidates this plan.
#[derive(Debug)]
pub struct StrokeWidthPlan {
    incarnation: uuid::Uuid,
    document: carto_core::DocumentId,
    layer: String,
    revision: u64,
    database_id: u64,
    data_revision: u64,
    before: VectorStyle,
    after: VectorStyle,
    pub matched: i64,
    pub total: i64,
    pub expression: String,
    pub key: String,
}

fn refuse(reason: &str) -> SessionError {
    SessionError::Constraint(format!(
        "{reason} Review the rule and its Width expression in Style."
    ))
}

impl Session {
    pub fn plan_stroke_width(
        &self,
        id: &str,
        revision: u64,
        rule: u32,
        pass: u32,
        scope: StrokeScope,
        width: f64,
    ) -> Result<StrokeWidthPlan, SessionError> {
        self.check_revision(Some(revision))?;
        if !width.is_finite() || !(0.0..=100.0).contains(&width) {
            return Err(refuse("Enter a width between 0 and 100 pt."));
        }
        self.require_imported_attributes(id)?;
        let before = self.style(id)?;
        let mut after = before.clone();
        let [target] = after.rules.as_mut_slice() else {
            return Err(refuse(
                "Multiple or missing rules prevent an unambiguous count.",
            ));
        };
        if rule != 0
            || target.filter.is_some()
            || target.min_scale.is_some()
            || target.max_scale.is_some()
        {
            return Err(refuse("This rule already limits features or scales."));
        }
        let Some(SymbolLayer::Stroke(stroke)) = target.symbol.layers.get_mut(pass as usize) else {
            return Err(refuse("The selected stroke is no longer available."));
        };
        let schema = self.describe_layer(id)?;
        let total = schema.row_count;
        if total < 1 {
            return Err(refuse("The layer has no features."));
        }
        let (predicate, matched, key) = match scope {
            StrokeScope::Layer => (None, total, "All features".to_owned()),
            StrokeScope::ByName(name) => {
                if name.trim().is_empty() || name.len() > 1024 || name.contains('\0') {
                    return Err(refuse("Enter a feature name."));
                }
                let column = schema
                    .columns
                    .iter()
                    .find(|c| {
                        c.name.eq_ignore_ascii_case("name")
                            && c.data_type.eq_ignore_ascii_case("VARCHAR")
                    })
                    .ok_or_else(|| refuse("The layer has no text name column."))?;
                let condition = format!("{} = {}", quote_ident(&column.name), quote_literal(&name));
                let count = self
                    .query_table(
                        id,
                        &TableQuery {
                            limit: 1,
                            filter: Some(condition.clone()),
                            ..Default::default()
                        },
                    )?
                    .total;
                if count == 0 {
                    return Err(refuse("No features match that exact name."));
                }
                (Some(condition), count, column.name.clone())
            }
            StrokeScope::Selected(ids) => {
                if schema
                    .columns
                    .iter()
                    .any(|c| c.name.eq_ignore_ascii_case("rowid"))
                {
                    return Err(refuse("This table shadows the feature identifier."));
                }
                let (condition, key) = self.selected_stroke_condition(id, &ids)?;
                (Some(condition), ids.len() as i64, key)
            }
        };
        let expression = if let Some(predicate) = predicate {
            // A newline ends any trailing single-line comment in the old SQL.
            let otherwise = match &stroke.width {
                Expr::Constant(n) => n.to_string(),
                // Match the renderer before CASE infers a common type. A text
                // width like '0.85' otherwise rounds to DECIMAL(2,1) for 1.2.
                Expr::Sql { sql } => format!("TRY_CAST((\n{sql}\n) AS DOUBLE)"),
            };
            let sql =
                format!("CASE WHEN {predicate} THEN CAST({width} AS DOUBLE) ELSE {otherwise} END");
            if sql.len() > 65536 {
                return Err(refuse("The resulting width expression would be too long."));
            }
            if let Some(problem) = self.check_style_sql(id, StyleSqlKind::Number, &sql)? {
                return Err(refuse(&problem));
            }
            stroke.width = Expr::Sql { sql: sql.clone() };
            sql
        } else {
            stroke.width = Expr::Constant(width);
            width.to_string()
        };
        self.prepare_style_for(id, after.clone(), crate::EditIntent::Manual)?;
        Ok(StrokeWidthPlan {
            incarnation: self.agent_document_control().incarnation_id(),
            document: self.document_id(),
            layer: id.into(),
            revision,
            database_id: self.database().ok_or(SessionError::NoDatabase)?.id(),
            data_revision: self.data_revision,
            before,
            after,
            matched,
            total,
            expression,
            key,
        })
    }

    pub fn apply_stroke_width(&mut self, plan: &StrokeWidthPlan) -> Result<bool, SessionError> {
        self.check_revision(Some(plan.revision))?;
        if self.document_id() != plan.document
            || self.agent_document_control().incarnation_id() != plan.incarnation
        {
            return Err(refuse("This width was reviewed in another map."));
        }
        if self.data_revision != plan.data_revision
            || self.database().map(|db| db.id()) != Some(plan.database_id)
        {
            return Err(refuse("The source data changed after review."));
        }
        self.set_style_if_current(&plan.layer, &plan.before, plan.after.clone())
    }

    fn selected_stroke_condition(
        &self,
        id: &str,
        ids: &[i64],
    ) -> Result<(String, String), SessionError> {
        let expected = ids.iter().copied().collect::<BTreeSet<_>>();
        if ids.is_empty() || ids.len() > 256 || ids.len() != expected.len() {
            return Err(refuse("Choose between 1 and 256 distinct features."));
        }
        let list = ids.iter().map(i64::to_string).collect::<Vec<_>>().join(",");
        let rows = self.query_table(
            id,
            &TableQuery {
                filter: Some(format!("rowid IN ({list})")),
                limit: 256,
                ..Default::default()
            },
        )?;
        if rows
            .rows
            .iter()
            .map(|r| r.feature_id)
            .collect::<BTreeSet<_>>()
            != expected
        {
            return Err(refuse("Some selected features are no longer present."));
        }
        // A declared refresh key is authoritative, even when it is missing
        // or ambiguous. Only unkeyed imports may try a known natural key.
        let layer = self
            .project
            .layer(self.existing_layer(id)?)
            .ok_or_else(|| SessionError::LayerNotFound(id.into()))?;
        let declared = if let Some(result) = &layer.derived_result {
            Some(result.recipe.output_key().to_owned())
        } else {
            self.layer_source(id)?
                .and_then(|r| r.snapshot.feature_key)
                .map(|k| k.column)
                .or_else(|| layer.feature_overrides.key_column.clone())
        };
        self.resolve_stroke_rows(id, &rows, &expected, declared.as_deref())
    }

    fn resolve_stroke_rows(
        &self,
        id: &str,
        rows: &crate::TablePage,
        expected: &BTreeSet<i64>,
        declared: Option<&str>,
    ) -> Result<(String, String), SessionError> {
        let declared_column = [declared.unwrap_or_default()];
        let candidates: &[&[&str]] = if declared.is_some() {
            &[&declared_column]
        } else {
            &[
                &["gnis_id", "huc8"],
                &["gnis_id"],
                &["globalid"],
                &["geoid"],
                &["feature_id"],
                &["ne_id"],
                &["osm_id"],
                &["id"],
            ]
        };
        for candidate in candidates {
            let Some(indices) = candidate
                .iter()
                .map(|name| {
                    rows.columns
                        .iter()
                        .position(|c| c.name.eq_ignore_ascii_case(name))
                })
                .collect::<Option<Vec<_>>>()
            else {
                continue;
            };
            let predicates = rows
                .rows
                .iter()
                .map(|row| {
                    let terms = indices
                        .iter()
                        .map(|&i| {
                            let value = match &row.cells[i] {
                                CellValue::Integer(k) => k.to_string(),
                                CellValue::Text(t)
                                    if !t.trim().is_empty()
                                        && t.len() <= 512
                                        && !t.contains('\0') =>
                                {
                                    quote_literal(t)
                                }
                                _ => return None,
                            };
                            Some(format!("{} = {value}", quote_ident(&rows.columns[i].name)))
                        })
                        .collect::<Option<Vec<_>>>()?;
                    Some(format!("({})", terms.join(" AND ")))
                })
                .collect::<Option<BTreeSet<_>>>();
            let Some(predicates) = predicates else {
                continue;
            };
            if predicates.len() != expected.len() {
                continue;
            }
            let condition = predicates.into_iter().collect::<Vec<_>>().join(" OR ");
            if condition.len() > 60000 {
                continue;
            }
            let checked = self.query_table(
                id,
                &TableQuery {
                    filter: Some(condition.clone()),
                    limit: 256,
                    ..Default::default()
                },
            )?;
            if checked.total == expected.len() as i64
                && checked
                    .rows
                    .iter()
                    .map(|r| r.feature_id)
                    .collect::<BTreeSet<_>>()
                    == *expected
            {
                return Ok((
                    condition,
                    indices
                        .iter()
                        .map(|&i| rows.columns[i].name.as_str())
                        .collect::<Vec<_>>()
                        .join(" + "),
                ));
            }
        }
        Err(refuse(
            "No unique, nonempty source key identifies each selected feature.",
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rivers(duplicate: bool) -> (Session, String, tempfile::TempDir) {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("rivers.geojson");
        let features = (0..24)
            .map(|n| {
                let snake = n == 8 || n == 22;
                serde_json::json!({
                    "type":"Feature", "geometry":{"type":"LineString","coordinates":[[0,n],[1,n]]},
                    "properties":{
                        "name": if snake { "Snake River" } else { "King's Creek" },
                        "gnis_id": if snake { "01533479" } else { "01533478" },
                        "huc8": if n == 22 && !duplicate { "17040103" } else { "17040101" }
                    }
                })
            })
            .collect::<Vec<_>>();
        std::fs::write(
            &path,
            serde_json::json!({"type":"FeatureCollection","features":features}).to_string(),
        )
        .unwrap();
        let mut s = Session::new("Scope");
        let id = s.import_vector(&path, None).unwrap().id;
        let style = include_str!("../../../../docs/qa/tetons-fixture/rivers-style.json");
        s.set_style_json(&id, style).unwrap();
        (s, id, temp)
    }

    #[test]
    fn count_matches_and_persist_only_requested_width() {
        let (mut s, id, tmp) = rivers(false);
        let baseline = s.style(&id).unwrap();
        for (scope, n) in [
            (StrokeScope::Layer, 24),
            (StrokeScope::ByName("King's Creek".into()), 22),
            (StrokeScope::ByName("Snake River".into()), 2),
            (StrokeScope::Selected(vec![22]), 1),
        ] {
            let revision = s.revision();
            let plan = s
                .plan_stroke_width(&id, revision, 0, 0, scope, 1.2)
                .unwrap();
            assert_eq!((plan.matched, plan.total), (n, 24));
            assert_eq!(s.revision(), revision);
            assert!(s.apply_stroke_width(&plan).unwrap());
            let mut edited = s.style(&id).unwrap();
            let SymbolLayer::Stroke(stroke) = &mut edited.rules[0].symbol.layers[0] else {
                panic!("missing stroke")
            };
            if n == 24 {
                assert_eq!(stroke.width.constant(), Some(&1.2));
            } else {
                let expression = stroke.width.sql().unwrap();
                assert!(!expression.to_lowercase().contains("rowid"));
                let matches = s
                    .query_table(
                        &id,
                        &TableQuery {
                            filter: Some(format!("({expression}) = 1.2")),
                            ..Default::default()
                        },
                    )
                    .unwrap();
                assert_eq!(matches.total, n);
                let rest = s
                    .query_table(
                        &id,
                        &TableQuery {
                            filter: Some(format!("({expression}) = 0.8")),
                            ..Default::default()
                        },
                    )
                    .unwrap();
                assert_eq!(rest.total, 24 - n);
                if n == 1 {
                    assert_eq!(matches.rows[0].feature_id, 22);
                    let path = tmp.path().join("one.bcarto");
                    s.save_package(&path).unwrap();
                    let reopened = Session::open_package(&path).unwrap();
                    assert_eq!(reopened.style(&id).unwrap(), s.style(&id).unwrap());
                    let check = reopened
                        .query_table(
                            &id,
                            &TableQuery {
                                filter: Some(format!("({expression}) = 1.2")),
                                ..Default::default()
                            },
                        )
                        .unwrap();
                    assert_eq!(check.rows[0].feature_id, 22);
                    assert_eq!(check.total, 1);
                }
            }
            stroke.width = Expr::Constant(0.8);
            assert_eq!(edited, baseline);
            s.undo().unwrap();
            assert_eq!(s.style(&id).unwrap(), baseline);
        }
    }

    #[test]
    fn declared_keys_do_not_fall_back_and_a_database_swap_invalidates_review() {
        let (mut s, id, tmp) = rivers(false);
        let page = s
            .query_table(
                &id,
                &TableQuery {
                    filter: Some("rowid = 22".into()),
                    ..Default::default()
                },
            )
            .unwrap();
        let ids = BTreeSet::from([22]);
        for declared in ["gnis_id", "missing"] {
            assert!(
                s.resolve_stroke_rows(&id, &page, &ids, Some(declared))
                    .is_err()
            );
        }
        let (_, key) = s
            .resolve_stroke_rows(&id, &page, &ids, Some("huc8"))
            .unwrap();
        assert_eq!(key, "huc8");
        let plan = s
            .plan_stroke_width(
                &id,
                s.revision(),
                0,
                0,
                StrokeScope::Selected(vec![22]),
                1.2,
            )
            .unwrap();
        let database = tmp.path().join("swap.duckdb");
        assert!(s.export_database(&database).unwrap());
        s.attach_database(&database).unwrap();
        assert!(s.apply_stroke_width(&plan).is_err());
        assert_eq!(s.style(&id).unwrap(), plan.before);
    }

    #[test]
    fn numeric_text_keeps_renderer_precision_outside_the_scope() {
        let (mut s, id, _tmp) = rivers(false);
        for old in ["'0.85'", "CAST(0.85 AS VARCHAR) -- comment"] {
            let mut rules = s.style(&id).unwrap();
            let SymbolLayer::Stroke(stroke) = &mut rules.rules[0].symbol.layers[0] else {
                panic!("stroke")
            };
            stroke.width = Expr::Sql { sql: old.into() };
            s.set_style(&id, rules).unwrap();
            let plan = s
                .plan_stroke_width(
                    &id,
                    s.revision(),
                    0,
                    0,
                    StrokeScope::ByName("Snake River".into()),
                    1.2,
                )
                .unwrap();
            assert!(s.apply_stroke_width(&plan).unwrap());
            for (value, count) in [(0.85, 22), (1.2, 2)] {
                let filter = format!("TRY_CAST(({}) AS DOUBLE) = {value}", plan.expression);
                assert_eq!(
                    s.query_table(
                        &id,
                        &TableQuery {
                            filter: Some(filter),
                            ..Default::default()
                        }
                    )
                    .unwrap()
                    .total,
                    count
                );
            }
        }
    }

    #[test]
    fn refuse_missing_ambiguous_and_stale_scopes_and_keep_previous_expression() {
        let (mut s, id, _tmp) = rivers(true);
        let revision = s.revision();
        for scope in [
            StrokeScope::Selected(vec![22]),
            StrokeScope::Selected(vec![80]),
            StrokeScope::Selected(vec![]),
            StrokeScope::ByName("Missing".into()),
        ] {
            assert!(
                s.plan_stroke_width(&id, revision, 0, 0, scope, 1.2)
                    .is_err()
            );
        }
        assert_eq!(revision, s.revision());
        let mut rules = s.style(&id).unwrap();
        let SymbolLayer::Stroke(stroke) = &mut rules.rules[0].symbol.layers[0] else {
            panic!("stroke")
        };
        stroke.width = Expr::Sql {
            sql: "CASE WHEN name IS NULL THEN 0.5 ELSE 0.9 END".into(),
        };
        s.set_style(&id, rules.clone()).unwrap();
        let proposal = s
            .plan_stroke_width(
                &id,
                s.revision(),
                0,
                0,
                StrokeScope::ByName("Snake River".into()),
                1.2,
            )
            .unwrap();
        assert!(
            proposal
                .expression
                .contains("CASE WHEN name IS NULL THEN 0.5 ELSE 0.9 END")
        );
        rules.rules.push(rules.rules[0].clone());
        s.set_style(&id, rules.clone()).unwrap();
        assert!(s.apply_stroke_width(&proposal).is_err());
        assert!(
            s.plan_stroke_width(&id, s.revision(), 0, 0, StrokeScope::Layer, 1.2)
                .is_err()
        );
        assert_eq!(s.style(&id).unwrap(), rules);
    }
}
