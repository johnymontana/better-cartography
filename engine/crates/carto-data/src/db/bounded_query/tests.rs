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
        Some(QueryTruncation::IntegerPrecision)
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
    for text in [r#"{"n":1,"n":2}"#, r#"{"n":NaN}"#, r#"{"n":1}garbage"#] {
        let mut result = BoundedQueryResult::empty();
        assert!(admit_row(text, &mut 0, &mut result).is_err());
        assert!(!result.truncated);
        assert!(result.rows.is_empty());
    }
    assert!(exact_integers(
        r#"{"quoted":"\\\"18446744073709551616","n":7}"#
    ));
    assert!(!exact_integers(
        r#"{"quoted":"\\\"18446744073709551616","n":18446744073709551616}"#
    ));
}
