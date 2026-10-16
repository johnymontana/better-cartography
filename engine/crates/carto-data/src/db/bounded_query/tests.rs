use super::*;
use serde_json::json;

#[test]
fn actual_streaming_query_returns_a_whole_row_prefix_and_exact_cap_is_complete() {
    let database = Database::open_in_memory().unwrap();
    let result = database
        .query_json_bounded("SELECT i FROM range(1002) q(i) ORDER BY i")
        .unwrap();
    assert_eq!(result.returned_rows, 1000);
    assert_eq!(result.rows.first(), Some(&json!({"i":0})));
    assert_eq!(result.rows.last(), Some(&json!({"i":999})));
    assert_eq!(result.truncation_reason, Some(QueryTruncation::Rows));
    assert!(result.truncated);
    assert_eq!(
        result.result_bytes,
        serde_json::to_vec(&result.rows).unwrap().len()
    );
    let exact = database
        .query_json_bounded("SELECT i FROM range(1000) q(i) ORDER BY i")
        .unwrap();
    assert!(!exact.truncated);
    assert_eq!(exact.returned_rows, 1000);
    assert_eq!(exact.truncation_reason, None);
    let empty = database
        .query_json_bounded("SELECT 1 AS n WHERE false")
        .unwrap();
    assert!(!empty.truncated);
    assert!(empty.rows.is_empty());
    assert_eq!(empty.result_bytes, 2);
}

#[test]
fn query_bytes_count_actual_utf8_and_escape_expansion_without_partial_cells() {
    let database = Database::open_in_memory().unwrap();
    let result = database
        .query_json_bounded("SELECT i, repeat('é', 3000) AS text FROM range(1000) q(i) ORDER BY i")
        .unwrap();
    assert_eq!(result.truncation_reason, Some(QueryTruncation::ResultBytes));
    assert!(result.returned_rows > 1 && result.returned_rows < 1000);
    assert!(result.result_bytes <= DATABASE_QUERY_LIMITS.result_bytes);
    assert_eq!(
        result.result_bytes,
        serde_json::to_vec(&result.rows).unwrap().len()
    );
    for (index, row) in result.rows.iter().enumerate() {
        assert_eq!(row["i"], index);
        assert_eq!(row["text"], "é".repeat(3000));
    }
    // 4100 newline bytes occupy 8202 JSON bytes with quotes/escaping, so
    // an 8 KiB scalar bound must reject the whole row before copying it.
    let escaped = database
        .query_json_bounded("SELECT repeat(chr(10), 4100) AS text")
        .unwrap();
    assert_eq!(escaped.truncation_reason, Some(QueryTruncation::ValueBytes));
    assert!(escaped.rows.is_empty());
    let key = format!("SELECT 1 AS {}", quote_ident(&"n".repeat(8191)));
    let metadata = database.query_json_bounded(&key).unwrap();
    assert_eq!(
        metadata.truncation_reason,
        Some(QueryTruncation::ValueBytes)
    );
    assert!(metadata.rows.is_empty());
}

#[test]
fn native_transfer_guard_bounds_huge_text_binary_and_nested_rows() {
    let database = Database::open_in_memory().unwrap();
    for query in [
        "SELECT repeat('x', 1048576) AS payload",
        "SELECT from_hex(repeat('41', 1048576)) AS payload",
        "SELECT {'values': [repeat('x', 1048576)]} AS payload",
    ] {
        let result = database.query_json_bounded(query).unwrap();
        assert_eq!(
            result.truncation_reason,
            Some(QueryTruncation::RowBytes),
            "{query}"
        );
        assert!(result.rows.is_empty());
        assert_eq!(result.result_bytes, 2);
    }
}

#[test]
fn nested_cells_columns_and_depth_have_independent_bounds() {
    let database = Database::open_in_memory().unwrap();
    let columns = (0..65)
        .map(|index| format!("{index} AS c{index}"))
        .collect::<Vec<_>>()
        .join(",");
    let result = database
        .query_json_bounded(&format!("SELECT {columns}"))
        .unwrap();
    assert_eq!(result.truncation_reason, Some(QueryTruncation::Columns));
    assert!(result.rows.is_empty());
    let cells = database
        .query_json_bounded("SELECT range(64) AS nested FROM range(1000)")
        .unwrap();
    assert_eq!(cells.truncation_reason, Some(QueryTruncation::Cells));
    assert!(cells.returned_rows > 1 && cells.returned_rows < 1000);
    assert!(
        cells
            .rows
            .iter()
            .all(|row| row["nested"].as_array().unwrap().len() == 64)
    );
    let nested = format!("{}0{}", "[".repeat(17), "]".repeat(17));
    let depth = database
        .query_json_bounded(&format!(
            "SELECT json({}) AS nested",
            quote_literal(&nested)
        ))
        .unwrap();
    assert_eq!(depth.truncation_reason, Some(QueryTruncation::Depth));
    assert!(depth.rows.is_empty());
}

#[test]
fn query_failures_are_not_truncation_and_large_integers_are_never_rounded() {
    let database = Database::open_in_memory().unwrap();
    for query in [
        "SELECT error('Parser Error: user-controlled data')",
        "SELECT * FROM read_csv('/etc/passwd')",
        "SELECT 1; CREATE TABLE injected(n INT)",
    ] {
        assert!(database.query_json_bounded(query).is_err(), "{query}");
        assert_eq!(
            database.query_json_bounded("SELECT 1 AS n").unwrap().rows,
            [json!({"n":1})]
        );
    }
    let integer = database
        .query_json_bounded("SELECT 170141183460469231731687303715884105727::HUGEINT AS n")
        .unwrap();
    assert_eq!(
        integer.truncation_reason,
        Some(QueryTruncation::NumericPrecision)
    );
    assert!(integer.rows.is_empty());
    let quoted = database
        .query_json_bounded("SELECT '170141183460469231731687303715884105727' AS n")
        .unwrap();
    assert!(!quoted.truncated);
    assert_eq!(
        quoted.rows,
        [json!({"n":"170141183460469231731687303715884105727"})]
    );
}

#[test]
fn actual_decimal_bignum_and_exponent_carriers_omit_unrepresentable_whole_rows() {
    let database = Database::open_in_memory().unwrap();
    for query in [
        "SELECT CAST('1.00000000000000000001' AS DECIMAL(38,20)) AS n",
        "SELECT CAST(repeat('9',400) AS BIGNUM) AS n",
        "SELECT CAST('1e400' AS JSON) AS n",
    ] {
        let result = database.query_json_bounded(query).unwrap();
        assert_eq!(
            result.truncation_reason,
            Some(QueryTruncation::NumericPrecision),
            "{query}"
        );
        assert!(result.truncated);
        assert!(result.rows.is_empty());
        assert_eq!(result.returned_rows, 0);
        assert_eq!(result.result_bytes, 2);
    }
    // Pinned DuckDB reparses JSON inside to_json(q); yyjson has already
    // normalized this underflow to 0.0 before our borrowed carrier exists.
    // Admission preserves what it receives and cannot recover the lost token.
    let upstream_normalized = database
        .query_json_bounded("SELECT CAST('1e-400' AS JSON) AS n")
        .unwrap();
    assert_eq!(upstream_normalized.rows, [json!({"n":0.0})]);
    assert!(!upstream_normalized.truncated);
    assert_eq!(upstream_normalized.truncation_reason, None);
    assert_eq!(upstream_normalized.returned_rows, 1);
    assert_eq!(
        upstream_normalized.result_bytes,
        serde_json::to_vec(&upstream_normalized.rows).unwrap().len()
    );
    let prefix = database.query_json_bounded(
        "SELECT i, CASE WHEN i = 0 THEN CAST('1.50000000000000000000' AS DECIMAL(38,20)) ELSE CAST('1.00000000000000000001' AS DECIMAL(38,20)) END AS n FROM range(3) q(i) ORDER BY i"
    ).unwrap();
    assert_eq!(prefix.rows, [json!({"i":0,"n":1.5})]);
    assert_eq!(prefix.returned_rows, 1);
    assert!(prefix.truncated);
    assert_eq!(
        prefix.truncation_reason,
        Some(QueryTruncation::NumericPrecision)
    );
    assert_eq!(
        prefix.result_bytes,
        serde_json::to_vec(&prefix.rows).unwrap().len()
    );
    let text = database.query_json_bounded(
        "SELECT CAST(CAST('1.00000000000000000001' AS DECIMAL(38,20)) AS VARCHAR) AS decimal_text, CAST(CAST(repeat('9',400) AS BIGNUM) AS VARCHAR) AS integer_text"
    ).unwrap();
    assert!(!text.truncated);
    assert_eq!(text.rows[0]["decimal_text"], "1.00000000000000000001");
    assert_eq!(text.rows[0]["integer_text"], "9".repeat(400));
}

#[test]
fn numeric_admission_preserves_normal_values_and_equivalent_decimal_encodings() {
    let database = Database::open_in_memory().unwrap();
    let ordinary = database.query_json_bounded(
        "SELECT 7 AS integer_value, 9223372036854775807::UBIGINT AS unsigned_value, CAST('1.50000000000000000000' AS DECIMAL(38,20)) AS decimal_value, 0.1::DOUBLE AS double_value, 1e300::DOUBLE AS large_value, 1e-300::DOUBLE AS small_value, '0.0'::DOUBLE AS positive_zero"
    ).unwrap();
    assert!(!ordinary.truncated);
    let row = &ordinary.rows[0];
    assert_eq!(row["integer_value"], 7);
    assert_eq!(row["unsigned_value"], i64::MAX as u64);
    assert_eq!(row["decimal_value"], 1.5);
    assert_eq!(row["double_value"], 0.1);
    assert_eq!(row["large_value"], 1e300);
    assert_eq!(row["small_value"], 1e-300);
    assert_eq!(
        row["positive_zero"].as_f64().unwrap().to_bits(),
        0.0_f64.to_bits()
    );
    for text in [
        "0",
        "0.0",
        "0.000e+3",
        "9223372036854775807",
        "-9223372036854775808",
        "1.5000",
        "15e-1",
        "1E+003",
        "0.00100E3",
        "1.00000000000000000000",
    ] {
        assert!(numeric_roundtrip_is_exact(text), "{text}");
        let mut result = BoundedQueryResult::empty();
        assert!(
            admit_row(&format!(r#"{{"n":{text}}}"#), &mut 0, &mut result).unwrap(),
            "{text}"
        );
        assert!(!result.truncated);
    }
    for text in [
        "9223372036854775808",
        "18446744073709551615",
        "-0",
        "-0.0",
        "-0.000e+3",
        "1.00000000000000000001",
        "1e400",
        "-1e400",
        "1e-400",
        "-1e-400",
        "1e999999999999999999999999",
    ] {
        assert!(!numeric_roundtrip_is_exact(text), "{text}");
        let mut result = BoundedQueryResult::empty();
        assert!(
            !admit_row(&format!(r#"{{"n":{text}}}"#), &mut 0, &mut result).unwrap(),
            "{text}"
        );
        assert_eq!(
            result.truncation_reason,
            Some(QueryTruncation::NumericPrecision)
        );
    }
    let mut result = BoundedQueryResult::empty();
    assert!(
        !admit_row(
            &format!(
                r#"{{"n":{}}}"#,
                "9".repeat(DATABASE_QUERY_LIMITS.value_bytes + 1)
            ),
            &mut 0,
            &mut result
        )
        .unwrap()
    );
    assert_eq!(result.truncation_reason, Some(QueryTruncation::ValueBytes));
}

#[test]
fn borrowed_numeric_carrier_boundaries_refuse_whole_rows_at_any_depth() {
    for (text, admitted) in [
        ("9223372036854775807", true),
        ("9223372036854775808", false),
        ("18446744073709551615", false),
        ("-0", false),
        ("-0.0", false),
        ("-0.000e+3", false),
        ("0", true),
        ("0.0", true),
        ("0.000e+3", true),
    ] {
        for row in [
            format!(r#"{{"n":{text}}}"#),
            format!(r#"{{"outer":[{{"n":{text},"after":"whole"}}]}}"#),
        ] {
            let mut result = BoundedQueryResult::empty();
            let mut cells = 0;
            assert!(admit_row(r#"{"prefix":7}"#, &mut cells, &mut result).unwrap());
            let prefix_bytes = result.result_bytes;
            assert_eq!(
                admit_row(&row, &mut cells, &mut result).unwrap(),
                admitted,
                "{row}"
            );
            assert_eq!(result.truncated, !admitted, "{row}");
            if admitted {
                assert_eq!(result.returned_rows, 2);
                assert_eq!(result.rows[1], serde_json::from_str::<Value>(&row).unwrap());
                assert_eq!(result.truncation_reason, None);
            } else {
                assert_eq!(result.rows, [json!({"prefix":7})]);
                assert_eq!(result.returned_rows, 1);
                assert_eq!(result.result_bytes, prefix_bytes);
                assert_eq!(
                    result.truncation_reason,
                    Some(QueryTruncation::NumericPrecision)
                );
            }
        }
    }
    for (row, reason) in [
        (
            format!(
                r#"{{"n":-0.{}}}"#,
                "0".repeat(DATABASE_QUERY_LIMITS.value_bytes)
            ),
            QueryTruncation::ValueBytes,
        ),
        (
            format!(
                r#"{{"n":-0.0,"later":"{}"}}"#,
                "x".repeat(DATABASE_QUERY_LIMITS.value_bytes)
            ),
            QueryTruncation::ValueBytes,
        ),
        (
            format!(
                r#"{{"n":18446744073709551615,"later":"{}"}}"#,
                "x".repeat(DATABASE_QUERY_LIMITS.row_bytes)
            ),
            QueryTruncation::RowBytes,
        ),
    ] {
        let mut result = BoundedQueryResult::empty();
        assert!(!admit_row(&row, &mut 0, &mut result).unwrap());
        assert_eq!(result.truncation_reason, Some(reason));
        assert!(result.rows.is_empty());
    }
}

#[test]
fn actual_native_integer_and_zero_carriers_respect_the_swift_numeric_boundary() {
    let database = Database::open_in_memory().unwrap();
    for (expression, admitted) in [
        ("9223372036854775807::UBIGINT", true),
        ("9223372036854775808::UBIGINT", false),
        ("18446744073709551615::UBIGINT", false),
        ("CAST('-0.0' AS DOUBLE)", false),
        ("CAST('0.0' AS DOUBLE)", true),
    ] {
        for nested in [false, true] {
            let query = if nested {
                format!("SELECT {{'values':[{{'n':{expression}}}]}} AS nested")
            } else {
                format!("SELECT {expression} AS n")
            };
            // Observe the actual native to_json carrier separately. In
            // particular, do not infer negative-zero behavior from SQL text:
            // upstream normalization belongs to DuckDB, before admission.
            let native: String = database
                .conn()
                .query_row(
                    &format!("SELECT CAST(to_json(q) AS VARCHAR) FROM ({query}) q"),
                    [],
                    |row| row.get(0),
                )
                .unwrap();
            eprintln!("native numeric boundary query={query:?} carrier={native}");
            let observed: Value = serde_json::from_str(&native).unwrap();
            let number = if nested {
                &observed["nested"]["values"][0]["n"]
            } else {
                &observed["n"]
            };
            if expression.ends_with("::UBIGINT") {
                let expected = expression
                    .trim_end_matches("::UBIGINT")
                    .parse::<u64>()
                    .unwrap();
                assert_eq!(number.as_u64(), Some(expected), "{native}");
            } else {
                let expected = if admitted { 0.0_f64 } else { -0.0_f64 };
                assert_eq!(
                    number.as_f64().unwrap().to_bits(),
                    expected.to_bits(),
                    "{native}"
                );
            }
            let result = database.query_json_bounded(&query).unwrap();
            assert_eq!(result.truncated, !admitted, "{native}");
            if admitted {
                assert_eq!(result.rows, [observed]);
                assert_eq!(result.returned_rows, 1);
                assert_eq!(result.truncation_reason, None);
            } else {
                assert!(result.rows.is_empty());
                assert_eq!(result.returned_rows, 0);
                assert_eq!(result.result_bytes, 2);
                assert_eq!(
                    result.truncation_reason,
                    Some(QueryTruncation::NumericPrecision)
                );
            }
        }
    }
    let prefix = database.query_json_bounded(
        "SELECT i, CASE WHEN i = 0 THEN 9223372036854775807::UBIGINT WHEN i = 1 THEN 9223372036854775808::UBIGINT ELSE 0::UBIGINT END AS n FROM range(3) q(i) ORDER BY i"
    ).unwrap();
    assert_eq!(prefix.rows, [json!({"i":0,"n":i64::MAX})]);
    assert_eq!(prefix.returned_rows, 1);
    assert!(prefix.truncated);
    assert_eq!(
        prefix.truncation_reason,
        Some(QueryTruncation::NumericPrecision)
    );
    assert_eq!(
        prefix.result_bytes,
        serde_json::to_vec(&prefix.rows).unwrap().len()
    );
    let zero_prefix_query = "SELECT i, CASE WHEN i = 0 THEN 1.5::DOUBLE WHEN i = 1 THEN CAST('-0.0' AS DOUBLE) ELSE CAST('0.0' AS DOUBLE) END AS n FROM range(3) q(i) ORDER BY i";
    let native_zero: String = database
        .conn()
        .query_row(
            &format!("SELECT CAST(to_json(q) AS VARCHAR) FROM ({zero_prefix_query}) q WHERE i = 1"),
            [],
            |row| row.get(0),
        )
        .unwrap();
    eprintln!("native numeric prefix query={zero_prefix_query:?} carrier={native_zero}");
    let observed_zero: Value = serde_json::from_str(&native_zero).unwrap();
    assert_eq!(
        observed_zero["n"].as_f64().unwrap().to_bits(),
        (-0.0_f64).to_bits()
    );
    let zero_prefix = database.query_json_bounded(zero_prefix_query).unwrap();
    assert_eq!(zero_prefix.rows, [json!({"i":0,"n":1.5})]);
    assert_eq!(zero_prefix.returned_rows, 1);
    assert!(zero_prefix.truncated);
    assert_eq!(
        zero_prefix.truncation_reason,
        Some(QueryTruncation::NumericPrecision)
    );
    assert_eq!(
        zero_prefix.result_bytes,
        serde_json::to_vec(&zero_prefix.rows).unwrap().len()
    );
    let text = database
        .query_json_bounded(
            "SELECT CAST(18446744073709551615::UBIGINT AS VARCHAR) AS unsigned_text",
        )
        .unwrap();
    assert!(!text.truncated);
    assert_eq!(text.rows, [json!({"unsigned_text":"18446744073709551615"})]);
}

#[test]
fn bounded_queries_preserve_trusted_input_runtime_and_metadata_error_classes() {
    let database = Database::open_in_memory().unwrap();
    database
        .execute_batch("CREATE TABLE sample(message VARCHAR); INSERT INTO sample VALUES ('Parser Error: user data')")
        .unwrap();
    for query in [
        "SELECT FROM",
        "SELECT absent FROM sample",
        "SELECT no_such_function(message) FROM sample",
        "SELECT * FROM read_csv('/etc/passwd')",
        "SELECT 1; DROP TABLE sample",
        "SELECT 1) q; DROP TABLE sample; SELECT * FROM (SELECT 1",
    ] {
        assert!(
            matches!(
                database.query_json_bounded_classified(query),
                Err(QueryJsonError::Input(_))
            ),
            "{query}"
        );
    }
    let failure = database
        .query_json_bounded_classified("SELECT error(message) FROM sample")
        .unwrap_err();
    assert!(matches!(&failure, QueryJsonError::Failed(_)), "{failure}");
    assert!(failure.to_string().contains("Parser Error: user data"));
    let name = "n".repeat(DATABASE_QUERY_LIMITS.value_bytes + 1);
    database
        .execute_batch(&format!("CREATE TABLE {}(n INT)", quote_ident(&name)))
        .unwrap();
    // The actual native inventory refuses an oversized identifier before it is
    // copied. That is an inspection failure, not a fabricated truncated query.
    assert!(matches!(
        database.query_json_bounded_classified("SELECT 1 AS n"),
        Err(QueryJsonError::Failed(_))
    ));
    database
        .execute_batch(&format!("DROP TABLE {}", quote_ident(&name)))
        .unwrap();
    assert_eq!(
        database.query_json_bounded("SELECT 1 AS n").unwrap().rows,
        [json!({"n":1})]
    );
}

#[test]
fn malformed_or_duplicate_native_json_is_failure_not_successful_omission() {
    for text in [
        r#"{"n":1,"n":2}"#,
        r#"{"n":NaN}"#,
        r#"{"n":1}garbage"#,
        r#"{"n":1e400,"bad":}"#,
        r#"{"n":1e400,"n":2}"#,
        r#"{"n":18446744073709551615,"n":2}"#,
        r#"{"n":-0.0,"n":2}"#,
        r#"{"n":-0.0,"bad":"\ud800"}"#,
        r#"{"n":1.00000000000000000001,"bad":"\ud800"}"#,
        r#"{"n":1e}"#,
        r#"{"n":1.}"#,
        r#"{"n":01}"#,
        r#"{"n":+1}"#,
        r#"[1e400]"#,
    ] {
        let mut result = BoundedQueryResult::empty();
        assert!(admit_row(text, &mut 0, &mut result).is_err());
        assert!(!result.truncated);
        assert!(result.rows.is_empty());
    }
    let mut quoted = BoundedQueryResult::empty();
    assert!(
        admit_row(
            r#"{"quoted":"\\\"18446744073709551616","negative_zero_text":"-0.0","n":7}"#,
            &mut 0,
            &mut quoted
        )
        .unwrap()
    );
    assert!(!quoted.truncated);
}
