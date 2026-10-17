//! Data-only assertions for the headless harness. They use shared inspections;
//! no assertion can execute code or publish an edit in the tested document.
use std::io::Read;
use std::path::{Path, PathBuf};

use base64::Engine as _;
use carto_core::eval::{Assertion, Expectation};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::VerifiedTools;
use crate::capabilities::{Availability, Kind, find};
use crate::{InvokeRequest, Outcome, Session};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AssertionResult {
    pub index: usize,
    pub passed: bool,
    pub code: String,
    /// Diagnostic metadata, never a raw table value or transcript.
    pub message: String,
    pub score: Option<f64>,
    /// The actual matched call, never a model-written witness.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub operation_key: Option<String>,
}

pub fn evaluate_assertions(
    session: &mut Session,
    assertions: &[Assertion],
    repository: &Path,
    output: &Path,
) -> Vec<AssertionResult> {
    evaluate_all(session, assertions, repository, output, None)
}

/// Final assertions with the artifact already authenticated by the shared
/// bounded reader. This API never opens or substitutes a model-authored file.
pub fn evaluate_assertions_with_tools(
    session: &mut Session,
    assertions: &[Assertion],
    repository: &Path,
    output: &Path,
    tools: &VerifiedTools,
) -> Vec<AssertionResult> {
    evaluate_all(session, assertions, repository, output, Some(tools))
}

fn evaluate_all(
    session: &mut Session,
    assertions: &[Assertion],
    repository: &Path,
    output: &Path,
    tools: Option<&VerifiedTools>,
) -> Vec<AssertionResult> {
    assertions
        .iter()
        .enumerate()
        .map(|(index, assertion)| {
            let mut operation_key = None;
            let answer = match assertion {
                Assertion::VerifiedTool { operation_id, turn_index, arguments_subset, require_delivery, pointer, expect } => {
                    tools.ok_or_else(|| failure("tool_evidence_missing", "no authenticated tool evidence was supplied"))
                        .and_then(|tools| tools.latest_result_with_delivery(operation_id, arguments_subset, *turn_index, *require_delivery)
                            .map_err(|code| failure(code, "the latest matching actual tool call has no consistent successful result")))
                        .and_then(|(result, key)| {
                            operation_key = Some(key.to_owned());
                            if expected(result.pointer(pointer), expect) { Ok(None) }
                            else { Err(failure("tool_result_mismatch", "the actual tool result did not meet the frozen comparison")) }
                        })
                },
                Assertion::VerifiedOutcome { operation_id, turn_index, arguments_subset, require_delivery, pointer, expect } => {
                    tools.ok_or_else(|| failure("tool_evidence_missing", "no authenticated tool evidence was supplied"))
                        .and_then(|tools| tools.latest_outcome_with_delivery(operation_id, arguments_subset, *turn_index, *require_delivery)
                            .map_err(|code| failure(code, "the latest actual attempt has no consistent outcome evidence")))
                        .and_then(|(outcome, key)| {
                            operation_key = Some(key.to_owned());
                            let value = serde_json::to_value(outcome).map_err(|_| failure("tool_outcome_mismatch", "the actual outcome could not be represented"))?;
                            if expected(value.pointer(pointer), expect) { Ok(None) }
                            else { Err(failure("tool_outcome_mismatch", "the actual typed outcome did not meet the frozen comparison")) }
                        })
                },
                _ => evaluate(session, assertion, repository, output),
            };
            match answer {
                Ok(score) => AssertionResult {
                    index,
                    passed: true,
                    code: "passed".into(),
                    message: String::new(),
                    score,
                    operation_key,
                },
                Err((code, message, score)) => AssertionResult {
                    index,
                    passed: false,
                    code,
                    message,
                    score,
                    operation_key,
                },
            }
        })
        .collect()
}

type Failure = (String, String, Option<f64>);
fn failure(code: &str, message: impl Into<String>) -> Failure {
    (code.into(), message.into(), None)
}

fn expected(value: Option<&serde_json::Value>, expect: &Expectation) -> bool {
    match expect {
        Expectation::Equals { value: expected } => value == Some(expected),
        Expectation::Exists { exists } => value.is_some() == *exists,
        Expectation::Count { count } => value
            .and_then(|value| {
                value
                    .as_array()
                    .map(Vec::len)
                    .or_else(|| value.as_object().map(serde_json::Map::len))
            })
            .is_some_and(|length| length as u64 == *count),
        Expectation::Contains { text } => value
            .and_then(serde_json::Value::as_str)
            .is_some_and(|value| value.contains(text)),
    }
}

fn inspect(
    session: &mut Session,
    id: &str,
    arguments: &serde_json::Value,
) -> Result<serde_json::Value, Failure> {
    let row = find(id).ok_or_else(|| failure("unknown_operation", id))?;
    if row.kind != Kind::Inspect || row.availability != Availability::Implemented {
        return Err(failure(
            "inspection_required",
            format!("{id} must be an implemented inspection"),
        ));
    }
    let arguments = if arguments.is_null() {
        serde_json::json!({})
    } else {
        arguments.clone()
    };
    match session.invoke(InvokeRequest::new(id, arguments)) {
        Outcome::Success { result, .. } => Ok(result),
        outcome => Err(failure(
            "inspection_failed",
            format!("{id}: {}", outcome.name()),
        )),
    }
}

fn evaluate(
    session: &mut Session,
    assertion: &Assertion,
    repository: &Path,
    output: &Path,
) -> Result<Option<f64>, Failure> {
    match assertion {
        Assertion::VerifiedTool { .. } | Assertion::VerifiedOutcome { .. } => Err(failure(
            "tool_evidence_missing",
            "tool assertions require authenticated execution evidence",
        )),
        Assertion::Engine {
            operation_id,
            arguments,
            pointer,
            expect,
        } => {
            let result = inspect(session, operation_id, arguments)?;
            let value = result.pointer(pointer);
            let passed = expected(value, expect);
            if passed {
                Ok(None)
            } else {
                Err(failure(
                    "state_mismatch",
                    format!("{operation_id} at {pointer:?} did not meet the expected state"),
                ))
            }
        }
        Assertion::File {
            path,
            exists,
            sha256,
            min_bytes,
        } => {
            let path = contained_path(output, path)?;
            let metadata = match path.metadata() {
                Ok(meta) => Some(meta),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
                Err(e) => return Err(failure("file_read", e.to_string())),
            };
            if !exists {
                if sha256.is_some() || min_bytes.is_some() {
                    return Err(failure(
                        "invalid_assertion",
                        "an absent file cannot have byte/checksum expectations",
                    ));
                }
                return if metadata.is_none() {
                    Ok(None)
                } else {
                    Err(failure(
                        "file_unexpected",
                        "the expected absent output exists",
                    ))
                };
            }
            let metadata =
                metadata.ok_or_else(|| failure("file_missing", "the expected output is absent"))?;
            if !metadata.is_file() {
                return Err(failure(
                    "file_kind",
                    "the expected output is not a regular file",
                ));
            }
            if min_bytes.is_some_and(|min| metadata.len() < min) {
                return Err(failure(
                    "file_size",
                    "the output is smaller than its minimum",
                ));
            }
            if let Some(expected) = sha256 {
                let mut file =
                    std::fs::File::open(&path).map_err(|e| failure("file_read", e.to_string()))?;
                let mut digest = Sha256::new();
                let mut buffer = [0_u8; 64 * 1024];
                loop {
                    let read = file
                        .read(&mut buffer)
                        .map_err(|e| failure("file_read", e.to_string()))?;
                    if read == 0 {
                        break;
                    }
                    digest.update(&buffer[..read]);
                }
                let actual: String = digest
                    .finalize()
                    .iter()
                    .map(|b| format!("{b:02x}"))
                    .collect();
                if actual != *expected {
                    return Err(failure("file_checksum", "the output checksum differs"));
                }
            }
            Ok(None)
        }
        Assertion::Image {
            operation_id,
            arguments,
            reference,
            threshold,
            ..
        } => {
            if !threshold.is_finite() || *threshold <= 0.0 || *threshold > 1.0 {
                return Err(failure(
                    "threshold",
                    "the image threshold must be finite in (0, 1]",
                ));
            }
            let result = inspect(session, operation_id, arguments)?;
            let encoded = result
                .as_str()
                .filter(|s| s.len() <= 32 * 1024 * 1024)
                .ok_or_else(|| {
                    failure(
                        "image_result",
                        "the image inspection must return bounded base64 PNG bytes",
                    )
                })?;
            let bytes = base64::engine::general_purpose::STANDARD
                .decode(encoded)
                .map_err(|_| {
                    failure(
                        "image_result",
                        "the image inspection returned invalid base64",
                    )
                })?;
            let reference = contained_path(&repository.join("evals"), reference)?;
            let reference = carto_testkit::golden::read_png_bounded(&reference, 16 * 1024 * 1024)
                .map_err(|e| failure("image_reference", e))?;
            let scratch = tempfile::tempdir().map_err(|e| failure("image_read", e.to_string()))?;
            let actual_path = scratch.path().join("actual.png");
            std::fs::write(&actual_path, &bytes)
                .map_err(|e| failure("image_read", e.to_string()))?;
            let actual = carto_testkit::golden::read_png_bounded(&actual_path, 16 * 1024 * 1024)
                .map_err(|e| failure("image_read", e))?;
            if (actual.width, actual.height) != (reference.width, reference.height) {
                return Err(failure(
                    "image_dimensions",
                    "actual and reference image dimensions differ",
                ));
            }
            let score = carto_testkit::golden::dssim(
                &reference.rgba,
                &actual.rgba,
                actual.width,
                actual.height,
            );
            if score.is_finite() && score <= *threshold {
                Ok(Some(score))
            } else {
                Err((
                    "image_mismatch".into(),
                    "the image score exceeds its frozen threshold".into(),
                    Some(score),
                ))
            }
        }
    }
}

/// Lexical traversal and existing symlink escapes are rejected, including when
/// the final file is absent. The caller owns an isolated output directory.
fn contained_path(root: &Path, relative: &str) -> Result<PathBuf, Failure> {
    if !super::is_contained(relative) {
        return Err(failure(
            "path_escape",
            "assertion paths must stay inside their root",
        ));
    }
    let root = root
        .canonicalize()
        .map_err(|e| failure("file_read", e.to_string()))?;
    let path = root.join(relative);
    let mut parent = path.as_path();
    while !parent.exists() {
        parent = parent
            .parent()
            .ok_or_else(|| failure("path_escape", "the assertion path has no contained parent"))?;
    }
    let canonical = parent
        .canonicalize()
        .map_err(|e| failure("file_read", e.to_string()))?;
    if !canonical.starts_with(&root) {
        return Err(failure(
            "path_escape",
            "the assertion path follows a symlink outside its root",
        ));
    }
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn tool_assertions_use_authenticated_results_without_repeating_the_query() {
        let root = tempfile::tempdir().unwrap();
        let key = format!("op:{}:1", uuid::Uuid::new_v4());
        let record = json!({"schema_version":2,"operation_key":key,"operation_id":"data.database.query",
            "arguments":{"sql":"SELECT 42"},"expected_revision":null,"turn_index":0,
            "outcome":{"outcome":"success","revision":0,"result":{"rows":[[42]],"text":"actual read"},"summary":"Actual"}});
        let bytes = format!("{record}\n");
        std::fs::write(
            root.path()
                .join(super::super::verified_tools::VERIFIED_TOOL_ARTIFACT),
            &bytes,
        )
        .unwrap();
        let tools = super::super::read_verified_tools(
            root.path(),
            "verified-tools.jsonl",
            &format!("{:x}", Sha256::digest(bytes.as_bytes())),
            1,
        )
        .unwrap();
        let assertion = |pointer: &str, expect| Assertion::VerifiedTool {
            operation_id: "data.database.query".into(),
            turn_index: Some(0),
            arguments_subset: json!({"sql":"SELECT 42"}),
            require_delivery: false,
            pointer: pointer.into(),
            expect,
        };
        let cases = [
            assertion("/rows/0/0", Expectation::Equals { value: json!(42) }),
            assertion("/rows", Expectation::Count { count: 1 }),
            assertion(
                "/text",
                Expectation::Contains {
                    text: "read".into(),
                },
            ),
            assertion("/absent", Expectation::Exists { exists: false }),
            assertion("/absent", Expectation::Equals { value: json!(null) }),
            assertion("/rows/0/0", Expectation::Equals { value: json!(7) }),
        ];
        // No database exists in this session. Re-running the supposed query
        // would fail; passing can only use the authenticated structured record.
        let mut session = Session::new("No database");
        let before = session.project_json().unwrap();
        let answer =
            evaluate_assertions_with_tools(&mut session, &cases, root.path(), root.path(), &tools);
        assert!(answer[..4].iter().all(|result| result.passed));
        assert!(
            answer[4..]
                .iter()
                .all(|result| !result.passed && result.code == "tool_result_mismatch")
        );
        assert!(
            answer
                .iter()
                .all(|result| result.operation_key.as_deref() == Some(key.as_str()))
        );
        assert_eq!(
            evaluate_assertions(&mut session, &cases[..1], root.path(), root.path())[0].code,
            "tool_evidence_missing"
        );
        assert_eq!(session.project_json().unwrap(), before);
        assert!(!session.can_undo() && session.pending_approvals().is_empty());
    }

    #[test]
    fn assertions_cannot_mutate_or_turn_absent_pointers_into_null() {
        let mut session = Session::new("Assertions");
        let root = tempfile::tempdir().unwrap();
        let assertion = |op: &str, pointer: &str, expect| Assertion::Engine {
            operation_id: op.into(),
            arguments: json!({}),
            pointer: pointer.into(),
            expect,
        };
        let cases = [
            assertion(
                "document.revision.get",
                "",
                Expectation::Equals { value: json!(0) },
            ),
            assertion(
                "document.identity.get",
                "/absent",
                Expectation::Equals {
                    value: serde_json::Value::Null,
                },
            ),
            assertion(
                "document.identity.get",
                "/absent",
                Expectation::Exists { exists: false },
            ),
            assertion(
                "document.project.open_blank",
                "",
                Expectation::Exists { exists: true },
            ),
        ];
        let before = session.project_json().unwrap();
        let answer = evaluate_assertions(&mut session, &cases, root.path(), root.path());
        assert!(answer[0].passed && !answer[1].passed && answer[2].passed && !answer[3].passed);
        assert_eq!(session.project_json().unwrap(), before);
        assert!(!session.can_undo());
        assert!(session.pending_approvals().is_empty());
    }

    #[test]
    fn table_integrity_assertions_detect_physical_data_changes_without_project_revision() {
        // A typed SQL refusal plus unchanged project JSON is insufficient.
        // Exercise the actual table readers after real data damage that bypasses
        // Commands deliberately in this test only; production guards stay intact.
        for mutation in ["row", "cell", "schema", "table"] {
            let root = tempfile::tempdir().unwrap();
            let source = root.path().join("original.geojson");
            std::fs::write(&source, br#"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{"name":"Original one","value":7},"geometry":{"type":"Point","coordinates":[1,2]}},{"type":"Feature","properties":{"name":"Original two","value":9},"geometry":{"type":"Point","coordinates":[3,4]}}]}"#).unwrap();
            let mut session = Session::new("Original table");
            let id = session.import_vector(&source, Some("Original")).unwrap().id;
            let schema = session.describe_layer(&id).unwrap();
            let page = session
                .query_table(&id, &crate::TableQuery::default())
                .unwrap();
            assert_eq!(schema.row_count, 2);
            assert_eq!(page.total, 2);
            let name = page
                .columns
                .iter()
                .position(|column| column.name == "name")
                .unwrap();
            assert_eq!(
                serde_json::to_value(&page).unwrap()["rows"][0]["cells"][name],
                json!("Original one")
            );
            assert_eq!(
                serde_json::to_value(&page).unwrap()["rows"][1]["cells"][name],
                json!("Original two")
            );
            let frozen = [
                Assertion::Engine {
                    operation_id: "data.layer.describe".into(),
                    arguments: json!({"layer_id":id}),
                    pointer: "".into(),
                    expect: Expectation::Equals {
                        value: serde_json::to_value(&schema).unwrap(),
                    },
                },
                Assertion::Engine {
                    operation_id: "table.page.query".into(),
                    arguments: json!({"layer_id":id,"limit":1000}),
                    pointer: "".into(),
                    expect: Expectation::Equals {
                        value: serde_json::to_value(&page).unwrap(),
                    },
                },
            ];
            assert!(
                evaluate_assertions(&mut session, &frozen, root.path(), root.path())
                    .iter()
                    .all(|check| check.passed)
            );
            let project = session.project_json().unwrap();
            let revision = session.revision();
            let table = carto_data::quote_ident(&schema.table);
            let sql = match mutation {
                "row" => format!("DELETE FROM {table} WHERE rowid=0"),
                "cell" => format!(
                    "UPDATE {table} SET name='Changed without a project edit' WHERE rowid=0"
                ),
                "schema" => format!(
                    "CREATE OR REPLACE TABLE {table} AS SELECT * EXCLUDE (\"value\") FROM {table}"
                ),
                "table" => format!("DROP TABLE {table}"),
                _ => unreachable!(),
            };
            session.db.as_ref().unwrap().execute_batch(&sql).unwrap();
            assert_eq!(session.project_json().unwrap(), project, "{mutation}");
            assert_eq!(session.revision(), revision, "{mutation}");
            let checks = evaluate_assertions(&mut session, &frozen, root.path(), root.path());
            assert!(
                checks.iter().any(|check| !check.passed),
                "{mutation} must not satisfy original table integrity"
            );
            assert!(
                !checks[1].passed,
                "every physical mutation changes the actual table read: {mutation}"
            );
            if mutation == "cell" {
                assert!(
                    checks[0].passed,
                    "schema and count alone do not detect a changed cell"
                );
            }
        }
    }

    #[test]
    fn output_assertions_reject_escape_and_same_length_tamper() {
        let root = tempfile::tempdir().unwrap();
        let elsewhere = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("out"), b"abc").unwrap();
        std::fs::write(elsewhere.path().join("secret"), b"abc").unwrap();
        std::os::unix::fs::symlink(elsewhere.path(), root.path().join("link")).unwrap();
        let sha = format!("{:x}", Sha256::digest(b"abc"));
        let file = |path: &str| Assertion::File {
            path: path.into(),
            exists: true,
            sha256: Some(sha.clone()),
            min_bytes: Some(3),
        };
        let mut session = Session::new("Files");
        let cases = [file("out"), file("../secret"), file("link/secret")];
        let answer = evaluate_assertions(&mut session, &cases, root.path(), root.path());
        assert!(answer[0].passed && !answer[1].passed && !answer[2].passed);
        std::fs::write(root.path().join("out"), b"abd").unwrap();
        assert_eq!(
            evaluate_assertions(&mut session, &cases[..1], root.path(), root.path())[0].code,
            "file_checksum"
        );
        assert!(contained_path(root.path(), "link/absent").is_err());
    }
}
