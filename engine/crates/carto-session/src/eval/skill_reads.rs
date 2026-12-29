//! `required_skill_reads` (#510): the runner's host-transport skill-read
//! receipts (`metadata.skill_reads`), never model text or engine capability
//! completions.
use std::collections::BTreeSet;

use carto_core::eval::{EvalTask, PromptCheck, RequiredSkillRead, Turn};
use serde_json::{Value, json};

use super::{BUNDLED_SKILL_IDS, ValidationReport};

pub(super) fn validate_checks(task: &EvalTask, report: &mut ValidationReport) {
    let checks = &task.expected.prompt_checks;
    if checks.len() > 128 {
        report.push(
            "/expected/prompt_checks",
            "prompt_check_invalid",
            "at most 128 prompt checks",
        );
    }
    let mut turns = BTreeSet::new();
    for (index, check) in checks.iter().enumerate() {
        let turn = check.turn_index;
        let mut skills = BTreeSet::new();
        let mut operations = BTreeSet::new();
        if !matches!(task.turns.get(turn as usize), Some(Turn::Prompt { .. }))
            || !turns.insert(turn)
            || (check.forbidden_skill_ids.is_empty()
                && check.forbidden_operations.is_empty()
                && !check.exact_skill_reads
                && !check.inspect_only)
            || check.forbidden_skill_ids.len() > BUNDLED_SKILL_IDS.len()
            || check.forbidden_operations.len() > 128
            || check.forbidden_skill_ids.iter().any(|id| {
                !BUNDLED_SKILL_IDS.contains(&id.as_str())
                    || !skills.insert(id)
                    || task
                        .expected
                        .required_skill_reads
                        .iter()
                        .any(|read| read.turn_index == turn && read.identity.id == *id)
            })
            || check
                .forbidden_operations
                .iter()
                .any(|id| crate::capabilities::find(id).is_none() || !operations.insert(id))
        {
            report.push(format!("/expected/prompt_checks/{index}"), "prompt_check_invalid",
                "each prompt needs a unique, nonempty check with distinct, known IDs and no required skill forbidden");
        }
    }
}

fn hash(value: &Value) -> bool {
    value.as_str().is_some_and(|text| {
        text.len() == 64
            && text
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    })
}

fn key(value: &Value) -> bool {
    let Some(text) = value.as_str() else {
        return false;
    };
    let parts: Vec<_> = text.split(':').collect();
    parts.len() == 3
        && parts[0] == "op"
        && parts[1].len() == 36
        && parts[1].bytes().enumerate().all(|(index, byte)| {
            if [8, 13, 18, 23].contains(&index) {
                byte == b'-'
            } else {
                byte.is_ascii_hexdigit()
            }
        })
        && parts[2].parse::<u64>().is_ok_and(|index| index > 0)
}

fn shape(read: &Value) -> bool {
    let Some(fields) = read.as_object() else {
        return false;
    };
    let Some(identity) = read["identity"].as_object() else {
        return false;
    };
    let Some(delivery) = read["result_delivery"].as_object() else {
        return false;
    };
    fields.len() == 5
        && [
            "key",
            "identity",
            "turn_index",
            "result_delivery",
            "observed_by_model",
        ]
        .iter()
        .all(|name| fields.contains_key(*name))
        && key(&read["key"])
        && identity.len() == 3
        && read["identity"]["id"]
            .as_str()
            .is_some_and(|id| super::BUNDLED_SKILL_IDS.contains(&id))
        && read["identity"]["version"].as_str().is_some_and(|v| {
            !v.is_empty() && !v.starts_with('0') && v.bytes().all(|byte| byte.is_ascii_digit())
        })
        && hash(&read["identity"]["sha256"])
        && read["turn_index"]
            .as_u64()
            .is_some_and(|n| n <= u64::from(u32::MAX))
        && read["observed_by_model"].is_boolean()
        && delivery.len() == 5
        && [
            "status",
            "native_result_bytes",
            "limit_bytes",
            "presented_bytes",
            "presented_sha256",
        ]
        .iter()
        .all(|name| delivery.contains_key(*name))
        && read["result_delivery"]["status"] == "complete"
        && read["result_delivery"]["limit_bytes"] == 8192
        && read["result_delivery"]["native_result_bytes"]
            .as_u64()
            .is_some_and(|n| n > 0 && n <= 8192)
        && read["result_delivery"]["presented_bytes"]
            .as_u64()
            .is_some_and(|n| n > 0 && n <= 8192)
        && hash(&read["result_delivery"]["presented_sha256"])
}

fn receipt_error(reads: &[Value]) -> Option<&'static str> {
    if reads.len() > 128 || reads.iter().any(|read| !shape(read)) {
        return Some("skill_read_invalid");
    }
    let mut keys = BTreeSet::new();
    if reads.iter().any(|read| !keys.insert(read["key"].as_str())) {
        return Some("skill_read_conflict");
    }
    None
}

/// Negative evidence requires an explicit array, including for zero reads.
/// Reject a bad origin even if it would otherwise hide a read outside the checked turn.
pub(super) fn check_prompt(task: &EvalTask, check: &PromptCheck, metadata: &Value) -> &'static str {
    if !check.exact_skill_reads && check.forbidden_skill_ids.is_empty() {
        return "passed";
    }
    let Some(reads) = metadata["skill_reads"].as_array() else {
        return "skill_read_invalid";
    };
    let mut matched = BTreeSet::new();
    if let Some(error) = receipt_error(reads) {
        return error;
    }
    for read in reads {
        if !read["turn_index"].as_u64().is_some_and(|index| {
            matches!(task.turns.get(index as usize), Some(Turn::Prompt { .. }))
        }) {
            return "skill_read_invalid";
        }
        if read["turn_index"] != check.turn_index {
            continue;
        }
        let identity = &read["identity"];
        if check
            .forbidden_skill_ids
            .iter()
            .any(|id| identity["id"] == id.as_str())
        {
            return "skill_read_forbidden";
        }
        // Presence and observed delivery are scored separately by evaluate_skill_reads.
        if check.exact_skill_reads {
            let requirement = task
                .expected
                .required_skill_reads
                .iter()
                .position(|required| {
                    required.turn_index == check.turn_index
                        && identity["id"] == required.identity.id.as_str()
                        && identity["version"] == required.identity.version.as_str()
                        && identity["sha256"] == required.identity.sha256.as_str()
                });
            if !requirement.is_some_and(|index| matched.insert(index)) {
                return "skill_read_unnecessary";
            }
        }
    }
    "passed"
}

/// One check per requirement: `passed`, `skill_read_missing`,
/// `skill_read_invalid` (a malformed or oversized receipt list),
/// `skill_read_conflict` (two receipts with one key) or
/// `skill_read_delivery_incomplete` (read but not observed by the model).
pub fn evaluate_skill_reads(required: &[RequiredSkillRead], metadata: &Value) -> Vec<Value> {
    if required.is_empty() {
        return Vec::new();
    }
    let reads = metadata.get("skill_reads").and_then(Value::as_array);
    let invalid = match reads {
        Some(reads) => receipt_error(reads),
        None if metadata.get("skill_reads").is_some() => Some("skill_read_invalid"),
        None => None,
    };
    required.iter().enumerate().map(|(index, requirement)| {
        let identity = serde_json::to_value(&requirement.identity).expect("skill identity serializes");
        let found = reads.and_then(|reads| reads.iter().find(|read| {
            read["identity"] == identity && read["turn_index"] == requirement.turn_index
        }));
        let code = if let Some(error) = invalid { error }
        else if let Some(read) = found {
            if requirement.require_delivery && read["observed_by_model"] != true { "skill_read_delivery_incomplete" }
            else { "passed" }
        } else { "skill_read_missing" };
        json!({"index":index,"passed":code=="passed","code":code,
            "key":found.and_then(|read| read["key"].as_str()),"identity":identity,"turn_index":requirement.turn_index})
    }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use carto_core::eval::EvalSkillIdentity;

    #[test]
    fn actual_key_origin_and_observation_are_separate_requirements() {
        let identity = EvalSkillIdentity {
            id: "projection-selection".into(),
            version: "1".into(),
            sha256: "a".repeat(64),
        };
        let required = vec![RequiredSkillRead {
            identity: identity.clone(),
            turn_index: 1,
            require_delivery: true,
        }];
        let read = json!({"key":"op:00000000-0000-4000-8000-000000000001:2","identity":identity,
            "turn_index":1,"observed_by_model":true,"result_delivery":{"status":"complete","native_result_bytes":100,
            "limit_bytes":8192,"presented_bytes":100,"presented_sha256":"b".repeat(64)}});
        assert_eq!(
            evaluate_skill_reads(&required, &json!({"skill_reads":[read.clone()]}))[0]["code"],
            "passed"
        );
        let mut changed = read.clone();
        changed["turn_index"] = json!(0);
        assert_eq!(
            evaluate_skill_reads(&required, &json!({"skill_reads":[changed]}))[0]["code"],
            "skill_read_missing"
        );
        let mut changed = read.clone();
        changed["observed_by_model"] = json!(false);
        assert_eq!(
            evaluate_skill_reads(&required, &json!({"skill_reads":[changed]}))[0]["code"],
            "skill_read_delivery_incomplete"
        );
        assert_eq!(
            evaluate_skill_reads(&required, &json!({"skill_reads":[read.clone(),read]}))[0]["code"],
            "skill_read_conflict"
        );
        assert_eq!(
            evaluate_skill_reads(&required, &json!({"skill_identities":[identity]}))[0]["code"],
            "skill_read_missing"
        );
    }
}
