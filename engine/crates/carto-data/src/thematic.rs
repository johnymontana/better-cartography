//! One set of SQL expressions serves both the bounded preview and the
//! ordinary DuckDB rule filters. Neither mutates data nor stores row ids.
use crate::{DataError, Database, DatabaseReadSnapshot, measurement, quote_ident, quote_literal};
use carto_core::{
    VectorStyle,
    measurement::{MeasurementMethod, MeasurementPolicy},
    thematic::{Binding, Density, MAX_ROWS, Method, Observation, ThematicSpec, recolor},
};
use serde_json::Value;
use std::sync::atomic::{AtomicBool, Ordering};

/// A density rule must use the original table geometry. Only use a formula
/// that remains representable in a style filter without a second, unpinned
/// coordinate operation. Each result is checked against #431 before apply.
pub fn density(
    policy: MeasurementPolicy,
    source_crs: String,
    geometry_column: String,
) -> Result<Density, DataError> {
    let metres_per_unit = match policy.method {
        MeasurementMethod::Ellipsoidal if source_crs == "EPSG:4326" => None,
        MeasurementMethod::Planar if policy.processing_crs.as_ref() == Some(&source_crs) => {
            measurement::validate_processing_crs(&source_crs)
                .map_err(|e|DataError::Other(e.to_string()))?;
            Some(gdal::spatial_ref::SpatialRef::from_definition(&source_crs)?.linear_units())
        }
        _ => return Err(DataError::Other("Density requires WGS 84 polygons for ellipsoidal measurement or polygons in the projected processing CRS for planar measurement.".into())),
    };
    Ok(Density {
        policy,
        source_crs,
        geometry_column,
        metres_per_unit,
    })
}

// Bind through the same one-SELECT gate as style SQL. Narrow the accepted
// AST further for repeatability: no random/time, lists, subqueries, window
// functions or cardinality-changing expressions. Let DuckDB parse the SQL.
fn scalar(db: &Database, table: &str, expr: &str) -> Result<(), DataError> {
    fn allowed(node: &Value, columns: &[crate::ColumnInfo]) -> bool {
        match node {
            Value::Object(map) => {
                if let Some(class) = map.get("class").and_then(Value::as_str)
                    && !matches!(
                        class,
                        "COLUMN_REF"
                            | "CONSTANT"
                            | "FUNCTION"
                            | "CAST"
                            | "CASE"
                            | "COMPARISON"
                            | "CONJUNCTION"
                            | "OPERATOR"
                            | "BETWEEN"
                    )
                {
                    return false;
                }
                if let Some(function) = map.get("function_name").and_then(Value::as_str)
                    && !matches!(
                        function,
                        "+" | "-"
                            | "*"
                            | "/"
                            | "//"
                            | "%"
                            | "^"
                            | "abs"
                            | "sqrt"
                            | "ln"
                            | "log"
                            | "log10"
                            | "exp"
                            | "pow"
                            | "power"
                            | "round"
                            | "ceil"
                            | "floor"
                            | "greatest"
                            | "least"
                            | "coalesce"
                            | "nullif"
                            | "if"
                            | "lower"
                            | "upper"
                            | "trim"
                            | "length"
                            | "isfinite"
                            | "isnan"
                            | "isinf"
                            | "json_extract_string"
                            | "json_extract"
                            | "->>"
                            | "->"
                    )
                {
                    return false;
                }
                if let Some(names) = map.get("column_names") {
                    let Some([name]) = names.as_array().map(Vec::as_slice) else {
                        return false;
                    };
                    if !columns.iter().any(|c| {
                        name.as_str()
                            .is_some_and(|n| n.eq_ignore_ascii_case(&c.name))
                    }) {
                        return false;
                    }
                }
                map.values().all(|value| allowed(value, columns))
            }
            Value::Array(values) => values.iter().all(|value| allowed(value, columns)),
            _ => true,
        }
    }
    let sql = format!("SELECT ({expr}\n) AS v");
    let text: String = db
        .parser()?
        .prepare_cached("SELECT json_serialize_sql(CAST(? AS VARCHAR))")?
        .query_row([sql], |r| r.get(0))?;
    let tree: Value = serde_json::from_str(&text).map_err(|e| DataError::Other(e.to_string()))?;
    let node = &tree["statements"][0]["node"];
    if node["select_list"].as_array().map(Vec::len) != Some(1)
        || node["type"] != "SELECT_NODE"
        || node["from_table"]["type"] != "EMPTY"
        || !allowed(node, &db.describe(table)?)
    {
        return Err(DataError::Other(
            "Use one repeatable scalar SQL expression over this layer's fields.".into(),
        ));
    }
    db.check_column_expr(table, expr, None)?;
    Ok(())
}

struct Expressions {
    value: String,
    missing: String,
    numerator: String,
    denominator: String,
    good: String,
}

impl Expressions {
    fn new(spec: &ThematicSpec, density: Option<&Density>) -> Self {
        let raw = format!("({}\n)", spec.value_sql);
        let divisor = if let Some(d) = density {
            let g = quote_ident(&d.geometry_column);
            let area = match d.metres_per_unit {
                None => format!("ST_Area_Spheroid(ST_FlipCoordinates({g}::GEOMETRY))"),
                Some(units) => format!("ST_Area({g}) * {units:e} * {units:e}"),
            };
            format!("({area} / 1e6)")
        } else {
            spec.denominator_sql
                .as_ref()
                .map_or_else(|| "1".to_string(), |s| format!("({s}\n)"))
        };
        let missing = format!("({raw} IS NULL OR {divisor} IS NULL)");
        let numerator = format!("TRY_CAST({raw} AS DOUBLE)");
        let denominator = format!("TRY_CAST({divisor} AS DOUBLE)");
        let value = if spec.method == Method::Categorical {
            format!("CAST({raw} AS VARCHAR)")
        } else {
            format!("({numerator} / NULLIF({denominator}, 0))")
        };
        let good = format!(
            "COALESCE(isfinite({numerator}) AND isfinite({denominator}) AND isfinite({value}), false)"
        );
        Self {
            value,
            missing,
            numerator,
            denominator,
            good,
        }
    }
}

const DENSITY_ROWS: usize = 2048;

/// Use a private, interruptible snapshot and refuse oversize inputs. Sampling
/// would bias the tails and invalidate an explicit membership review.
pub fn read(
    snapshot: &DatabaseReadSnapshot,
    table: &str,
    spec: &ThematicSpec,
    density: Option<&Density>,
    cancel: &AtomicBool,
) -> Result<Vec<Observation>, DataError> {
    Ok(read_observations(snapshot, table, spec, density, cancel, false)?.rows)
}

pub struct Observations {
    pub rows: Vec<Observation>,
    pub ids: Option<Vec<i64>>,
}

/// Fetch row identifiers in the same SELECT as the observations. Parallel
/// scans need not yield the same physical order as a second query.
pub fn read_observations(
    snapshot: &DatabaseReadSnapshot,
    table: &str,
    spec: &ThematicSpec,
    density: Option<&Density>,
    cancel: &AtomicBool,
    include_ids: bool,
) -> Result<Observations, DataError> {
    spec.validate().map_err(DataError::Other)?;
    let db = snapshot.database();
    scalar(db, table, &spec.value_sql)?;
    if let Some(den) = &spec.denominator_sql {
        scalar(db, table, den).map_err(|error| {
            DataError::Other(format!(
                "Check the denominator field or expression. {error}"
            ))
        })?;
    }
    let limit = if density.is_some() {
        DENSITY_ROWS
    } else {
        MAX_ROWS
    };
    let count = db.row_count(table)?;
    if count > limit as i64 {
        return Err(DataError::Other(format!(
            "This classification supports up to {limit} features."
        )));
    }
    let Expressions {
        value,
        missing,
        numerator,
        denominator,
        ..
    } = Expressions::new(spec, density);
    let fields = if spec.method == Method::Categorical {
        format!("left({value},129)")
    } else {
        let geom = density.map_or_else(String::new, |d| {
            let g = quote_ident(&d.geometry_column);
            format!(", CASE WHEN ST_NPoints({g}) <= 4096 THEN ST_AsWKB({g}) END")
        });
        format!("{missing},{numerator},{denominator},{value}{geom}")
    };
    // A real column shadows the DuckDB pseudo-column even when qualified.
    // Keep the portable scalar query intact and omit untrustworthy IDs.
    let with_ids = include_ids
        && !db
            .describe(table)?
            .iter()
            .any(|c| c.name.eq_ignore_ascii_case("rowid"));
    let identity = if with_ids { ", rowid" } else { "" };
    let sql = format!(
        "SELECT {fields}{identity} FROM {} LIMIT {}",
        quote_ident(table),
        limit + 1
    );
    db.check_select(&sql, &[table])?;
    let mut stmt = db.conn().prepare(&sql)?;
    let mut rows = stmt.query([])?;
    let mut observations = Vec::new();
    let mut ids = with_ids.then(Vec::new);
    while let Some(row) = rows.next()? {
        if cancel.load(Ordering::Acquire) {
            return Err(DataError::Other("Classification cancelled.".into()));
        }
        let observation = if spec.method == Method::Categorical {
            row.get::<_, Option<String>>(0)?
                .map_or(Observation::Null, Observation::Category)
        } else if row.get::<_, bool>(0)? {
            Observation::Null
        } else {
            let n = row.get::<_, Option<f64>>(1)?;
            let d = row.get::<_, Option<f64>>(2)?;
            let q = row.get::<_, Option<f64>>(3)?;
            if let (Some(d), Some(density)) = (d, density) {
                let bytes = row.get::<_, Option<Vec<u8>>>(4)?.ok_or_else(|| {
                    DataError::Other("Density supports up to 4096 vertices per feature.".into())
                })?;
                let measured =
                    measurement::measure_wkb(&bytes, &density.source_crs, density.policy.clone())
                        .map_err(|e| DataError::Other(e.to_string()))?;
                let expected = measured.area_m2 / 1e6;
                if !d.is_finite() || (expected - d).abs() > expected.abs() * 1e-8 {
                    return Err(DataError::Other(
                        "Style area disagrees with the document measurement policy.".into(),
                    ));
                }
            }
            match (n, d, q) {
                (None, _, _) | (_, None, _) => Observation::Invalid,
                (_, Some(0.), _) => Observation::ZeroDenominator,
                (Some(n), Some(d), Some(q)) if n.is_finite() && d.is_finite() && q.is_finite() => {
                    Observation::Number(q)
                }
                _ => Observation::NonFinite,
            }
        };
        if let Some(ids) = &mut ids {
            ids.push(row.get::<_, i64>(row.as_ref().column_count() - 1)?);
        }
        observations.push(observation);
    }
    if observations.len() as i64 != count {
        return Err(DataError::Other(
            "Expression must produce exactly one value per feature.".into(),
        ));
    }
    Ok(Observations {
        rows: observations,
        ids,
    })
}

/// Emit one ordinary marker-size expression. Do the physical-unit conversion
/// exactly once. CASE guards the negative domain and sqrt is safe even if a
/// vectorized query evaluates an inactive branch.
fn magnitude_sql(
    binding: &Binding,
    rule: &mut carto_core::Rule,
    index: usize,
    value: &str,
) -> Result<(), String> {
    use carto_core::thematic::magnitude::{Mapping, Outside, circle};
    let Some(size) = &binding.spec.size else {
        return Ok(());
    };
    let marker = circle(&mut rule.symbol)?;
    let missing = size.special(size.missing);
    let sql = if index >= binding.classes.len() {
        format!("{missing:e}")
    } else {
        let scale = format!("(greatest(0e0,{value})/{:e})", size.reference_value);
        let target = match size.mapping {
            Mapping::Area => format!("({:e}*sqrt({scale}))", size.reference_pt),
            Mapping::Linear => format!("({:e}*{scale})", size.reference_pt),
            Mapping::Graduated => format!("{:e}", size.graduated_pt[index]),
        };
        let lo = size.minimum_pt;
        let hi = size.maximum_pt;
        let clipped = match size.outside {
            Outside::Clamp => format!("least({hi:e},greatest({lo:e},{target}))"),
            Outside::Omit => {
                format!("CASE WHEN {target} BETWEEN {lo:e} AND {hi:e} THEN {target} ELSE 0e0 END")
            }
        };
        format!(
            "CASE WHEN {value} < 0 THEN {:e} WHEN {value} = 0 THEN {:e} ELSE ({clipped})*{:e} END",
            size.special(size.negative),
            size.special(size.zero),
            size.factor()
        )
    };
    // Suppress the entire mark, including its outline, for omitted rows.
    let filter = rule
        .filter
        .take()
        .ok_or("Magnitude requires a classified rule.")?;
    rule.filter = Some(format!("({filter}) AND ({sql}) > 0"));
    marker.size = carto_core::Expr::Sql { sql };
    Ok(())
}

pub fn generated_style(binding: &Binding, original: &VectorStyle) -> Result<VectorStyle, String> {
    binding.validate()?;
    let spec = &binding.spec;
    let Expressions {
        value,
        missing,
        good,
        ..
    } = Expressions::new(spec, binding.density.as_ref());
    let mut style = original.clone();
    style.rules.clear();
    let mut push = |name: &str, filter: String, color| {
        let mut rule = binding.template.clone();
        rule.name = name.into();
        rule.filter = Some(filter);
        recolor(&mut rule, color)?;
        magnitude_sql(binding, &mut rule, style.rules.len(), &value)?;
        style.rules.push(rule);
        Ok::<(), String>(())
    };
    let mut categories = Vec::new();
    for class in &binding.classes {
        let filter = if let Some(category) = &class.category {
            let literal = quote_literal(category);
            categories.push(literal.clone());
            format!("{value} = {literal}")
        } else {
            let mut filter = good.clone();
            if let Some(a) = class.lower_inclusive {
                filter.push_str(&format!(" AND {value} >= {a:e}"));
            }
            if let Some(b) = class.upper_exclusive {
                filter.push_str(&format!(" AND {value} < {b:e}"));
            }
            filter
        };
        push(&class.label, filter, class.color)?;
    }
    push("No data", missing.clone(), spec.null_color)?;
    let invalid = if categories.is_empty() {
        format!("NOT {missing} AND NOT {good}")
    } else {
        format!("{value} NOT IN ({})", categories.join(","))
    };
    push("Invalid or unclassified", invalid, spec.invalid_color)?;
    Ok(style)
}

#[cfg(test)]
mod tests {
    use super::*;
    use carto_core::thematic::{BreakPolicy, VERSION, estimate};
    use serde_json::json;

    fn fixture() -> (Database, ThematicSpec) {
        let db = Database::open_in_memory().unwrap();
        db.execute_batch(
            "CREATE TABLE thematic_rows(v VARCHAR, den DOUBLE);
            INSERT INTO thematic_rows VALUES ('-8',2),('0',2), ('0',1), ('6',2), ('1000',1),
            ('2',0), ('NaN',1), ('inf',1), ('no',1), (NULL,2), ('4',NULL);",
        )
        .unwrap();
        let spec=serde_json::from_value(json!({
            "value_sql":"v", "denominator_sql":"den", "method":"manual", "classes":3, "breaks":[1,4],
            "units":"per person", "low":"#abc", "high":"#456", "null_color":"#aaa","invalid_color":"#000"
        })).unwrap();
        (db, spec)
    }

    #[test]
    fn shadowed_text_rowid_preserves_classification_but_never_exposes_ids() {
        let (db, spec) = fixture();
        db.execute_batch("ALTER TABLE thematic_rows ADD COLUMN RowID VARCHAR DEFAULT 'shared'")
            .unwrap();
        let snapshot = db.capture_read_snapshot().unwrap().prepare().unwrap();
        let cancel = AtomicBool::default();
        let portable = read(&snapshot, "thematic_rows", &spec, None, &cancel).unwrap();
        let result =
            read_observations(&snapshot, "thematic_rows", &spec, None, &cancel, true).unwrap();
        assert!(result.ids.is_none());
        assert_eq!(result.rows.len(), portable.len());
        assert_eq!(result.rows.len(), 11);
    }

    fn classify(db: &Database, spec: ThematicSpec) -> (Binding, VectorStyle) {
        let snapshot = db.capture_read_snapshot().unwrap().prepare().unwrap();
        let rows = read(
            &snapshot,
            "thematic_rows",
            &spec,
            None,
            &AtomicBool::default(),
        )
        .unwrap();
        let (classes, summary) = estimate(&spec, &rows, &AtomicBool::default()).unwrap();
        let original = if spec.size.is_some() {
            VectorStyle::default_point()
        } else {
            VectorStyle::default_polygon()
        };
        let mut binding = Binding {
            algorithm_version: VERSION,
            sizes: None,
            break_policy: BreakPolicy::Fixed,
            input_revision: 4,
            spec,
            density: None,
            classes,
            summary,
            template: original.rules[0].clone(),
        };
        binding.sizes = binding.size_report(&rows).unwrap();
        let style = generated_style(&binding, &original).unwrap();
        (binding, style)
    }

    fn counts(db: &Database, style: &VectorStyle) -> Vec<i64> {
        style
            .rules
            .iter()
            .map(|rule| {
                let filter = rule.filter.as_ref().unwrap();
                let sql = format!("SELECT count(*) FROM thematic_rows WHERE ({filter})");
                db.check_select(&sql, &["thematic_rows"]).unwrap();
                db.conn().query_row(&sql, [], |row| row.get(0)).unwrap()
            })
            .collect()
    }

    #[test]
    fn thematic_preview_and_rule_filters_partition_ties_invalids_and_new_rows() {
        let (db, spec) = fixture();
        let (binding, style) = classify(&db, spec);
        let s = binding.summary;
        assert_eq!(
            (
                s.rows,
                s.nulls,
                s.negative,
                s.non_finite,
                s.zero_denominators,
                s.invalid,
                s.excluded
            ),
            (11, 2, 1, 2, 1, 1, 6)
        );
        assert_eq!((s.minimum, s.maximum), (Some(-4.), Some(1000.)));
        assert_eq!(s.counts, [3, 1, 1]);
        assert_eq!(counts(&db, &style), [3, 1, 1, 2, 4]);
        db.execute_batch("INSERT INTO thematic_rows VALUES ('-900',1),('2000',1)")
            .unwrap();
        assert_eq!(counts(&db, &style), [4, 1, 2, 2, 4]);
    }

    #[test]
    fn thematic_category_quotes_and_unsafe_or_unstable_expressions() {
        let (db, mut spec) = fixture();
        for input in [
            "random()",
            "current_timestamp",
            "(SELECT COUNT(*) FROM thematic_rows)",
            "sum(den)",
            "unnest([1,2])",
            "den); DELETE FROM thematic_rows; SELECT (den",
            "ST_Area(geom)",
        ] {
            assert!(scalar(&db, "thematic_rows", input).is_err(), "{input}");
        }
        scalar(
            &db,
            "thematic_rows",
            "CASE WHEN den>0 THEN 1/den ELSE 0 END",
        )
        .unwrap();
        db.execute_batch("DELETE FROM thematic_rows; INSERT INTO thematic_rows VALUES ('O''Brien',0),('fish',1),(NULL,1)").unwrap();
        spec.method = Method::Categorical;
        spec.denominator_sql = None;
        spec.breaks.clear();
        let (binding, style) = classify(&db, spec);
        assert_eq!(binding.classes[0].category.as_deref(), Some("O'Brien"));
        db.execute_batch("INSERT INTO thematic_rows VALUES ('new',1)")
            .unwrap();
        assert_eq!(counts(&db, &style), [1, 1, 1, 1]);
    }

    #[test]
    fn thematic_ground_density_refuses_square_degrees() {
        let (db, mut spec) = fixture();
        let policy = MeasurementPolicy::default();
        assert!(
            density(
                MeasurementPolicy {
                    method: MeasurementMethod::Planar,
                    processing_crs: Some("EPSG:4326".into()),
                    ..policy.clone()
                },
                "EPSG:4326".into(),
                "geom".into()
            )
            .is_err()
        );
        let d = density(policy, "EPSG:4326".into(), "geom".into()).unwrap();
        db.execute_batch("CREATE TABLE polygons AS SELECT 12300.0 AS v, ST_GeomFromText('POLYGON((0 0,1 0,1 1,0 1,0 0))') AS geom").unwrap();
        let snapshot = db.capture_read_snapshot().unwrap().prepare().unwrap();
        spec.per_square_km = true;
        spec.denominator_sql = None;
        let obs = read(
            &snapshot,
            "polygons",
            &spec,
            Some(&d),
            &AtomicBool::default(),
        )
        .unwrap();
        assert!(matches!(obs.as_slice(),[Observation::Number(v)] if (*v-1.0).abs()<0.001));
    }

    #[test]
    fn magnitude_filters_match_the_typed_probe_for_rates_and_missing_rows() {
        use carto_core::thematic::magnitude::SizeProbe;
        let (db, mut spec) = fixture();
        for (mapping, graduated) in [
            ("area", vec![]),
            ("linear", vec![]),
            ("graduated", vec![3., 6., 8.]),
        ] {
            spec.size=Some(serde_json::from_value(json!({
                "mapping":mapping,"reference_value":4,"reference_pt":6,"minimum_pt":1,"maximum_pt":12,
                "samples":[0,3,4],"graduated_pt":graduated,"decimals":0
            })).unwrap());
            let (binding, style) = classify(&db, spec.clone());
            assert_eq!(counts(&db, &style), [0, 1, 1, 0, 0]);
            let probes = binding
                .inspect_sizes(SizeProbe {
                    values: vec![Some(3.), Some(1000.)],
                })
                .unwrap();
            for (rule, probe) in style.rules[1..3].iter().zip(&probes.entries) {
                let carto_core::SymbolLayer::Marker(marker) = &rule.symbol.layers[0] else {
                    panic!()
                };
                let sql = format!(
                    "SELECT ({}) FROM thematic_rows WHERE ({})",
                    marker.size.sql().unwrap(),
                    rule.filter.as_ref().unwrap()
                );
                let actual: f64 = db.conn().query_row(&sql, [], |r| r.get(0)).unwrap();
                assert!((actual - probe.diameter_pt).abs() < 1e-10);
            }
        }
    }
}
