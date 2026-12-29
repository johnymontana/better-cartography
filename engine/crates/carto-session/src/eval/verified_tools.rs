//! Private production-runner evidence (#331/#666). Only the integrity-checked
//! reader constructs evidence accepted by tool assertions. Legacy v1 records
//! remain unscoped; v2 binds each record to a trusted script prompt and can carry
//! an actual job resolution without fabricating a replacement engine outcome.
use std::collections::{HashMap, HashSet};
use std::io::{BufRead, BufReader, Read};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::{JobState, Outcome};

pub const VERIFIED_TOOL_ARTIFACT: &str = "verified-tools.jsonl";
pub const MAX_VERIFIED_TOOL_BYTES: u64 = 32 << 20;
pub const MAX_VERIFIED_TOOL_LINE: usize = 16 << 20;
pub const MAX_VERIFIED_TOOL_RECORDS: usize = 20_000;

/// A completion observed by the shared runner, never model-authored text.
/// Repeated keys are permitted: an approval or job may resolve the same call.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VerifiedToolRecord {
    pub schema_version: u32,
    pub operation_key: String,
    pub operation_id: String,
    pub arguments: serde_json::Value,
    pub expected_revision: Option<u64>,
    pub outcome: Outcome,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_index: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub job: Option<VerifiedToolJob>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result_delivery: Option<VerifiedResultDelivery>,
}

/// A separate receipt of the exact bounded model presentation. Its presence
/// never changes the original native outcome or proves answer correctness.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VerifiedResultDelivery {
    pub status: DeliveryStatus,
    pub native_result_bytes: usize,
    pub limit_bytes: usize,
    pub presented_bytes: usize,
    pub presented_sha256: Option<String>,
    pub presented_json: Option<String>,
    pub observed_by_model: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeliveryStatus {
    Complete,
    Refused,
    NotApplicable,
}

impl VerifiedResultDelivery {
    fn validate(&self, outcome: &Outcome) -> Result<(), String> {
        if self.limit_bytes != 8192 {
            return Err("verified delivery changes the presentation limit".into());
        }
        let Some(text) = &self.presented_json else {
            if self.status == DeliveryStatus::NotApplicable
                && self.presented_bytes == 0
                && self.presented_sha256.is_none()
                && self.native_result_bytes == 0
                && !matches!(outcome, Outcome::Success { result, .. } if !result.is_null())
            {
                return Ok(());
            }
            return Err("verified delivery has no presented value".into());
        };
        if text.len() != self.presented_bytes
            || text.len() > self.limit_bytes
            || self.presented_sha256.as_deref()
                != Some(format!("{:x}", Sha256::digest(text.as_bytes())).as_str())
        {
            return Err("verified delivery bytes or digest disagree".into());
        }
        let value: serde_json::Value =
            serde_json::from_str(text).map_err(|_| "verified delivery is not whole JSON")?;
        let Outcome::Success { result, .. } = outcome else {
            return Err("verified delivery is attached to no successful native value".into());
        };
        match self.status {
            DeliveryStatus::Complete if !result.is_null() && value == *result => Ok(()),
            DeliveryStatus::Refused
                if self.native_result_bytes > 0
                    && value.get("delivery").and_then(|v| v.as_str()) == Some("refused")
                    && value.get("reason").and_then(|v| v.as_str())
                        == Some("presentation_limit") =>
            {
                Ok(())
            }
            _ => Err("verified delivery differs from the native value or refusal".into()),
        }
    }
}

/// A registry snapshot attached to its actual `job_started` call. The native
/// job operation name is provenance, not a guessed manifest-row mapping.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VerifiedToolJob {
    pub job_id: String,
    pub operation_key: String,
    pub operation_id: Option<String>,
    pub state: JobState,
    pub result: Option<serde_json::Value>,
}

/// Read-only evidence with private construction. A model-authored JSON value or
/// a caller-created record vector cannot be supplied as verified evidence.
#[derive(Debug)]
pub struct VerifiedTools {
    records: Vec<VerifiedToolRecord>,
}

impl VerifiedTools {
    /// Per-prompt negative oracles use the complete authenticated trace. No
    /// successful later read can hide a forbidden attempt or unscoped call.
    pub fn evaluate_prompt_checks(
        &self,
        task: &carto_core::eval::EvalTask,
        metadata: &serde_json::Value,
    ) -> Vec<serde_json::Value> {
        task.expected
            .prompt_checks
            .iter()
            .map(|check| {
                let skill = super::skill_reads::check_prompt(task, check, metadata);
                let operation = self.check_operations(check);
                serde_json::json!({"turn_index":check.turn_index,"skill_code":skill,
                "operation_code":operation, "passed":skill == "passed" && operation == "passed"})
            })
            .collect()
    }

    fn check_operations(&self, check: &carto_core::eval::PromptCheck) -> &'static str {
        use crate::capabilities::{EFFECT_OF_TARGET, Effect, Kind, find};
        if !check.inspect_only && check.forbidden_operations.is_empty() {
            return "passed";
        }
        for record in &self.records {
            let Some(origin) = record.turn_index else {
                return "tool_turn_missing";
            };
            if origin != check.turn_index {
                continue;
            }
            let id = record.operation_id.as_str();
            let target = if EFFECT_OF_TARGET.contains(&id) {
                record.arguments["id"].as_str().unwrap_or(id)
            } else {
                id
            };
            if check
                .forbidden_operations
                .iter()
                .any(|op| op == id || op == target)
            {
                return "tool_forbidden";
            }
            if check.inspect_only
                && !find(target)
                    .is_some_and(|row| row.kind == Kind::Inspect && row.effect == Effect::Inspect)
            {
                return "tool_not_inspection";
            }
        }
        "passed"
    }

    pub fn len(&self) -> usize {
        self.records.len()
    }
    pub fn is_empty(&self) -> bool {
        self.records.is_empty()
    }

    /// Check attribution against the trusted resolved script, not a model field.
    pub fn validate_task_turns(&self, task: &carto_core::eval::EvalTask) -> Result<(), String> {
        for record in &self.records {
            if let Some(index) = record.turn_index
                && !matches!(
                    task.turns.get(index as usize),
                    Some(carto_core::eval::Turn::Prompt { .. })
                )
            {
                return Err("verified-tool evidence names no scripted prompt turn".into());
            }
        }
        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn latest_result(
        &self,
        operation: &str,
        subset: &serde_json::Value,
        turn: Option<u32>,
    ) -> Result<(&serde_json::Value, &str), &'static str> {
        self.latest_result_with_delivery(operation, subset, turn, false)
    }

    pub(crate) fn latest_result_with_delivery(
        &self,
        operation: &str,
        subset: &serde_json::Value,
        turn: Option<u32>,
        require_delivery: bool,
    ) -> Result<(&serde_json::Value, &str), &'static str> {
        let (selected_key, records) = self.matching_attempt_records(operation, subset, turn)?;
        // A job supplement retains the original JobStarted outcome for
        // provenance; it does not replace a newer native/approval completion.
        let latest = records
            .iter()
            .rev()
            .find(|record| record.job.is_none())
            .or_else(|| records.last())
            .ok_or("tool_missing")?;
        let mut terminal = None;
        let mut job = None;
        let mut started = false;
        for record in &records {
            match &record.outcome {
                Outcome::JobStarted { .. } => {
                    started = true;
                }
                Outcome::NeedsApproval { .. }
                | Outcome::NeedsInput { .. }
                | Outcome::JobProgress { .. } => {}
                outcome => {
                    if terminal.is_some_and(|previous| previous != outcome) {
                        return Err("tool_conflict");
                    }
                    terminal = Some(outcome);
                }
            }
            if let Some(resolution) = &record.job {
                if job.is_some_and(|previous| previous != resolution) {
                    return Err("tool_conflict");
                }
                job = Some(resolution);
            }
        }
        if started {
            let resolution = job.ok_or("tool_unresolved")?;
            if resolution.state != JobState::Completed {
                return Err("tool_unsuccessful");
            }
        }
        if require_delivery
            && !latest.result_delivery.as_ref().is_some_and(|delivery| {
                delivery.status == DeliveryStatus::Complete && delivery.observed_by_model
            })
        {
            return Err("tool_delivery_incomplete");
        }
        match &latest.outcome {
            Outcome::Success { result, .. } => Ok((result, selected_key)),
            Outcome::JobStarted { .. } | Outcome::JobProgress { .. } => {
                if terminal.is_some() {
                    return Err("tool_conflict");
                }
                let job = job.ok_or("tool_unresolved")?;
                if job.state != JobState::Completed {
                    return Err("tool_unsuccessful");
                }
                let result = job.result.as_ref().ok_or("tool_result_missing")?;
                Ok((result, selected_key))
            }
            _ => Err("tool_unsuccessful"),
        }
    }
    /// One shared latest-attempt selector; later resolutions cannot retag an older attempt.
    fn matching_attempt_records(
        &self,
        operation: &str,
        subset: &serde_json::Value,
        turn: Option<u32>,
    ) -> Result<(&str, Vec<&VerifiedToolRecord>), &'static str> {
        if !subset.is_null() && !subset.is_object() {
            return Err("tool_arguments");
        }
        // Select the last matching *attempt*, then resolve only that key. A
        // late resolution of an older job cannot select an older attempt.
        let mut seen = HashSet::new();
        let mut selected = None;
        for record in &self.records {
            if !seen.insert(&record.operation_key) {
                continue;
            }
            let matches_arguments = subset.is_null()
                || subset.as_object().is_some_and(|fields| {
                    record.arguments.as_object().is_some_and(|actual| {
                        fields
                            .iter()
                            .all(|(key, value)| actual.get(key) == Some(value))
                    })
                });
            if record.operation_id == operation
                && turn.is_none_or(|index| record.turn_index == Some(index))
                && matches_arguments
            {
                selected = Some(record);
            }
        }
        let selected = selected.ok_or("tool_missing")?;
        let records = self
            .records
            .iter()
            .filter(|record| record.operation_key == selected.operation_key)
            .collect();
        Ok((&selected.operation_key, records))
    }

    pub(crate) fn latest_outcome_with_delivery(
        &self,
        operation: &str,
        subset: &serde_json::Value,
        turn: Option<u32>,
        require_delivery: bool,
    ) -> Result<(&Outcome, &str), &'static str> {
        let (key, records) = self.matching_attempt_records(operation, subset, turn)?;
        let latest = records
            .iter()
            .rev()
            .find(|record| record.job.is_none())
            .ok_or("tool_unresolved")?;
        let mut terminal = None;
        for record in &records {
            match &record.outcome {
                Outcome::NeedsApproval { .. }
                | Outcome::NeedsInput { .. }
                | Outcome::JobStarted { .. }
                | Outcome::JobProgress { .. } => {}
                outcome => {
                    if terminal.is_some_and(|previous| previous != outcome) {
                        return Err("tool_conflict");
                    }
                    terminal = Some(outcome);
                }
            }
        }
        if matches!(
            latest.outcome,
            Outcome::JobStarted { .. } | Outcome::JobProgress { .. }
        ) {
            return Err("tool_unresolved");
        }
        if require_delivery
            && !latest.result_delivery.as_ref().is_some_and(|delivery| {
                delivery.observed_by_model
                    && match &latest.outcome {
                        Outcome::Success { result, .. } if !result.is_null() => {
                            delivery.status == DeliveryStatus::Complete
                        }
                        _ => delivery.status == DeliveryStatus::NotApplicable,
                    }
            })
        {
            return Err("tool_delivery_incomplete");
        }
        Ok((&latest.outcome, key))
    }
}

/// Open the one fixed artifact without following a symlink. Hash, count, strict
/// record schema and bounded newline framing must all agree with the IPC receipt.
pub fn read_verified_tools(
    output: &Path,
    artifact: &str,
    expected_sha256: &str,
    expected_records: usize,
) -> Result<VerifiedTools, String> {
    if artifact != VERIFIED_TOOL_ARTIFACT
        || expected_records > MAX_VERIFIED_TOOL_RECORDS
        || expected_sha256.len() != 64
        || !expected_sha256
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err("invalid verified-tool artifact receipt".into());
    }
    // O_NOFOLLOW binds the metadata check and reads to this opened regular file.
    let file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(output.join(VERIFIED_TOOL_ARTIFACT))
        .map_err(|_| "verified-tool artifact cannot be opened")?;
    let metadata = file
        .metadata()
        .map_err(|_| "verified-tool metadata is unavailable")?;
    if !metadata.is_file() || metadata.len() > MAX_VERIFIED_TOOL_BYTES {
        return Err("verified-tool artifact is not a bounded regular file".into());
    }
    let mut reader = BufReader::new(file);
    let mut hash = Sha256::new();
    let mut records = Vec::new();
    let mut bytes = 0_u64;
    loop {
        let mut line = Vec::new();
        // `take` on the reader bounds allocation even if the file grows after stat.
        let read = std::io::Read::by_ref(&mut reader)
            .take((MAX_VERIFIED_TOOL_LINE + 1) as u64)
            .read_until(b'\n', &mut line)
            .map_err(|_| "verified-tool artifact read failed")?;
        if read == 0 {
            break;
        }
        bytes += read as u64;
        if bytes > MAX_VERIFIED_TOOL_BYTES
            || line.len() > MAX_VERIFIED_TOOL_LINE
            || line.last() != Some(&b'\n')
            || records.len() >= MAX_VERIFIED_TOOL_RECORDS
        {
            return Err("verified-tool framing or size limit failed".into());
        }
        hash.update(&line);
        let record: VerifiedToolRecord =
            serde_json::from_slice(&line).map_err(|_| "invalid verified-tool record")?;
        let shape: serde_json::Value =
            serde_json::from_slice(&line).map_err(|_| "invalid verified-tool JSON")?;
        if record.schema_version == 1
            && (shape.get("turn_index").is_some() || shape.get("job").is_some())
        {
            return Err("version 1 verified-tool records cannot carry version 2 fields".into());
        }
        if (record.schema_version < 3 && shape.get("result_delivery").is_some())
            || (record.schema_version == 3 && record.result_delivery.is_none())
            || (record.result_delivery.is_some() && record.job.is_some())
        {
            return Err("verified delivery has invalid schema provenance".into());
        }
        if let Some(delivery) = &record.result_delivery {
            delivery.validate(&record.outcome)?;
        }
        let outcome = shape
            .get("outcome")
            .and_then(serde_json::Value::as_object)
            .ok_or("invalid verified outcome")?;
        let allowed: &[&str] = match record.outcome {
            Outcome::Success { .. } => &["outcome", "revision", "result", "summary"],
            Outcome::Unchanged { .. } => &["outcome", "revision"],
            Outcome::ValidationError { .. } => &["outcome", "errors"],
            Outcome::StaleRevision { .. } => &["outcome", "expected", "actual"],
            Outcome::Denied { .. } => &["outcome", "reason_code", "scope", "diagnostic"],
            Outcome::NeedsInput { .. } => &["outcome", "field", "question"],
            Outcome::NeedsApproval { .. } => &["outcome", "approval_id", "effect", "scope"],
            Outcome::Unavailable { .. } => &["outcome", "state", "owner", "milestone"],
            Outcome::Cancelled { .. } => &["outcome", "job_id"],
            Outcome::JobStarted { .. } => &["outcome", "job_id", "kind"],
            Outcome::JobProgress { .. } => &["outcome", "job_id", "stage", "done", "total"],
            Outcome::Failed { .. } => &["outcome", "message"],
        };
        if outcome.keys().any(|key| !allowed.contains(&key.as_str())) {
            return Err("verified outcome contains fields outside its schema".into());
        }
        let parts: Vec<_> = record.operation_key.split(':').collect();
        if !matches!(record.schema_version, 1..=3)
            || (record.schema_version == 1 && (record.turn_index.is_some() || record.job.is_some()))
            || (record.schema_version >= 2 && record.turn_index.is_none())
            || parts.len() != 3
            || parts[0] != "op"
            || uuid::Uuid::parse_str(parts[1]).is_err()
            || parts[2].parse::<u64>().ok().is_none_or(|n| n == 0)
            || record.operation_id.is_empty()
            || record.operation_id.len() > 256
        {
            return Err("invalid verified-tool schema or provenance".into());
        }
        records.push(record);
    }
    if records.len() != expected_records || format!("{:x}", hash.finalize()) != expected_sha256 {
        return Err("verified-tool artifact hash or count differs from its receipt".into());
    }
    let mut keys: HashMap<&str, &VerifiedToolRecord> = HashMap::new();
    let mut jobs: HashMap<&str, &str> = HashMap::new();
    let mut started_jobs: HashMap<&str, &str> = HashMap::new();
    for record in &records {
        if let Some(original) = keys.insert(&record.operation_key, record)
            && (original.operation_id != record.operation_id
                || original.arguments != record.arguments
                || original.expected_revision != record.expected_revision
                || original.turn_index != record.turn_index
                || (original.schema_version == 1) != (record.schema_version == 1))
        {
            return Err("verified-tool key changes its original call provenance".into());
        }
        if let Outcome::JobStarted { job_id, .. } | Outcome::JobProgress { job_id, .. } =
            &record.outcome
        {
            if uuid::Uuid::parse_str(job_id).is_err() {
                return Err("invalid verified job identity".into());
            }
            if let Some(owner) = jobs.insert(job_id, &record.operation_key)
                && owner != record.operation_key
            {
                return Err("verified job identity collides across operation keys".into());
            }
            if matches!(record.outcome, Outcome::JobStarted { .. }) {
                if let Some(original) = started_jobs.insert(&record.operation_key, job_id)
                    && original != job_id
                {
                    return Err("verified operation key changes its original job identity".into());
                }
            } else if started_jobs.get(record.operation_key.as_str()).copied()
                != Some(job_id.as_str())
            {
                return Err("verified job progress has no original job_started binding".into());
            }
        }
        if let Some(job) = &record.job {
            let id = match &record.outcome {
                Outcome::JobStarted { job_id, .. } | Outcome::JobProgress { job_id, .. } => job_id,
                _ => return Err("verified job resolution has no original job call".into()),
            };
            if job.job_id != *id || job.operation_key != record.operation_key {
                return Err("verified job resolution differs from its original job/key".into());
            }
            if started_jobs.get(record.operation_key.as_str()).copied() != Some(job.job_id.as_str())
            {
                return Err("verified job resolution has no original job_started binding".into());
            }
        }
    }
    Ok(VerifiedTools { records })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn record(key: &str, outcome: serde_json::Value) -> serde_json::Value {
        json!({"schema_version":2,"operation_key":key,"operation_id":"data.database.query",
            "arguments":{"sql":"SELECT 42"},"expected_revision":0,"turn_index":0,"outcome":outcome})
    }
    fn read(records: &[serde_json::Value]) -> Result<VerifiedTools, String> {
        let output = tempfile::tempdir().unwrap();
        let bytes: String = records.iter().map(|record| format!("{record}\n")).collect();
        std::fs::write(output.path().join(VERIFIED_TOOL_ARTIFACT), &bytes).unwrap();
        read_verified_tools(
            output.path(),
            VERIFIED_TOOL_ARTIFACT,
            &format!("{:x}", Sha256::digest(bytes.as_bytes())),
            records.len(),
        )
    }
    fn key(index: u64) -> String {
        format!("op:00000000-0000-4000-8000-000000000001:{index}")
    }
    fn success(value: u32) -> serde_json::Value {
        json!({"outcome":"success","revision":0,"result":{"rows":[[value]]},"summary":"Actual"})
    }

    #[test]
    fn operation_checks_include_failed_attempts_and_registry_targets_only_on_their_prompt() {
        let mut check: carto_core::eval::PromptCheck = serde_json::from_value(json!({
            "turn_index":0,"inspect_only":true,"forbidden_operations":["layer.visibility.set"]
        }))
        .unwrap();
        let mut attempt = record(&key(1), json!({"outcome":"failed","message":"Refused"}));
        attempt["operation_id"] = json!("capability.registry.run");
        attempt["arguments"] = json!({"id":"layer.visibility.set"});
        let later = record(&key(2), success(42));
        let tools = read(&[attempt, later.clone()]).unwrap();
        assert_eq!(tools.check_operations(&check), "tool_forbidden");
        check.forbidden_operations.clear();
        assert_eq!(tools.check_operations(&check), "tool_not_inspection");
        check.turn_index = 1;
        assert_eq!(tools.check_operations(&check), "passed");
        let mut legacy = later.clone();
        legacy["schema_version"] = json!(1);
        legacy.as_object_mut().unwrap().remove("turn_index");
        assert_eq!(
            read(&[legacy]).unwrap().check_operations(&check),
            "tool_turn_missing"
        );
        check.turn_index = 0;
        assert_eq!(read(&[later]).unwrap().check_operations(&check), "passed");
    }

    #[test]
    fn latest_matching_attempt_and_resolution_cannot_cherry_pick_success() {
        let original = record(&key(1), success(42));
        let wrong = record(&key(2), success(7));
        let tools = read(&[original.clone(), wrong]).unwrap();
        assert_eq!(
            tools
                .latest_result("data.database.query", &json!({"sql":"SELECT 42"}), Some(0))
                .unwrap()
                .0,
            &json!({"rows":[[7]]})
        );
        assert!(
            tools
                .latest_result("data.database.query", &json!({"sql":"SELECT 7"}), Some(0))
                .is_err()
        );
        assert!(
            tools
                .latest_result("layer.tree.list", &json!({}), Some(0))
                .is_err()
        );
        assert!(
            tools
                .latest_result("data.database.query", &json!({}), Some(1))
                .is_err()
        );
        for outcome in [
            json!({"outcome":"denied","reason_code":"policy.test","scope":"data.database.query"}),
            json!({"outcome":"failed","message":"No"}),
            json!({"outcome":"stale_revision","expected":0,"actual":1}),
            json!({"outcome":"unavailable","state":"unavailable"}),
            json!({"outcome":"cancelled","job_id":null}),
        ] {
            let negative = record(&key(1), outcome);
            for records in [
                vec![original.clone(), negative.clone()],
                vec![negative, original.clone()],
            ] {
                let tools = read(&records).unwrap();
                assert_eq!(
                    tools.latest_result("data.database.query", &json!({}), None),
                    Err("tool_conflict")
                );
            }
        }
        for pending in [
            json!({"outcome":"needs_input","field":"actual","question":"Continue?"}),
            json!({"outcome":"needs_approval","approval_id":"actual","effect":"download","scope":"data.database.query"}),
        ] {
            let tools = read(&[record(&key(1), pending), original.clone()]).unwrap();
            assert!(
                tools
                    .latest_result("data.database.query", &json!({}), Some(0))
                    .is_ok()
            );
        }
    }

    #[test]
    fn job_resolution_requires_exact_started_id_key_and_successful_actual_state() {
        let job_id = "00000000-0000-4000-8000-000000000002";
        let start = record(
            &key(1),
            json!({"outcome":"job_started","job_id":job_id,"kind":"native.actual-name"}),
        );
        let mut resolved = start.clone();
        resolved["job"] = json!({"job_id":job_id,"operation_key":key(1),"operation_id":"native.other-name",
            "state":"completed","result":{"rows":[[42]]}});
        let tools = read(&[start.clone(), resolved.clone()]).unwrap();
        assert_eq!(
            tools
                .latest_result("data.database.query", &json!({}), Some(0))
                .unwrap()
                .0,
            &json!({"rows":[[42]]})
        );
        let completion = record(&key(1), success(42));
        assert!(
            read(&[start.clone(), completion, resolved.clone()])
                .unwrap()
                .latest_result("data.database.query", &json!({}), Some(0))
                .is_ok()
        );
        assert_eq!(
            read(std::slice::from_ref(&start)).unwrap().latest_result(
                "data.database.query",
                &json!({}),
                None
            ),
            Err("tool_unresolved")
        );
        for state in ["running", "failed", "cancelled", "unknown_effect"] {
            let mut failed = resolved.clone();
            failed["job"]["state"] = json!(state);
            let tools = read(&[start.clone(), failed.clone()]).unwrap();
            assert_eq!(
                tools.latest_result("data.database.query", &json!({}), None),
                Err("tool_unsuccessful")
            );
            assert_eq!(
                read(&[start.clone(), failed, resolved.clone()])
                    .unwrap()
                    .latest_result("data.database.query", &json!({}), None),
                Err("tool_conflict")
            );
        }
        let mut foreign = resolved.clone();
        foreign["job"]["operation_key"] = json!(key(2));
        assert!(read(&[start.clone(), foreign]).is_err());
        let mut foreign = resolved.clone();
        foreign["job"]["job_id"] = json!("00000000-0000-4000-8000-000000000003");
        assert!(read(&[start.clone(), foreign]).is_err());
        let mut collision = start.clone();
        collision["operation_key"] = json!(key(2));
        assert!(read(&[start.clone(), collision]).is_err());
        let mut progress = resolved.clone();
        progress["outcome"] =
            json!({"outcome":"job_progress","job_id":job_id,"stage":"write","done":1,"total":1});
        assert!(read(&[progress.clone()]).is_err());
        assert!(read(&[start, progress]).is_ok());
    }

    #[test]
    fn denied_diagnostics_remain_native_evidence_without_becoming_success() {
        let denied = record(
            &key(1),
            json!({"outcome":"denied", "reason_code":"policy.constraint",
            "scope":"data.database.query", "diagnostic":"Use a permitted inspection."}),
        );
        let tools = read(&[denied]).unwrap();
        assert_eq!(
            tools.latest_result("data.database.query", &json!({}), Some(0)),
            Err("tool_unsuccessful")
        );
    }

    #[test]
    fn performed_read_and_complete_model_receipt_are_separate_assertions() {
        let raw = record(&key(1), success(42));
        let tools = read(std::slice::from_ref(&raw)).unwrap();
        assert!(
            tools
                .latest_result("data.database.query", &json!({}), None)
                .is_ok()
        );
        assert_eq!(
            tools.latest_result_with_delivery("data.database.query", &json!({}), None, true),
            Err("tool_delivery_incomplete")
        );
        let presented = json!({"rows":[[42]]}).to_string();
        let mut delivered = raw.clone();
        delivered["schema_version"] = json!(3);
        delivered["result_delivery"] = json!({
            "status":"complete", "native_result_bytes":presented.len(), "limit_bytes":8192,
            "presented_bytes":presented.len(), "presented_json":presented,
            "presented_sha256":format!("{:x}",Sha256::digest(presented.as_bytes())),
            "observed_by_model":true
        });
        assert!(
            read(&[raw.clone(), delivered.clone()])
                .unwrap()
                .latest_result_with_delivery("data.database.query", &json!({}), None, true)
                .is_ok()
        );
        let mut unseen = delivered.clone();
        unseen["result_delivery"]["observed_by_model"] = json!(false);
        let tools = read(&[unseen]).unwrap();
        assert!(
            tools
                .latest_result("data.database.query", &json!({}), None)
                .is_ok()
        );
        assert_eq!(
            tools.latest_result_with_delivery("data.database.query", &json!({}), None, true),
            Err("tool_delivery_incomplete")
        );
        // Rehashing an edited or clipped presentation cannot turn it into the
        // exact native value, even with a valid outer artifact receipt.
        for text in ["{\"rows\":[[7]]}", "{\"rows\":[[42]", &"x".repeat(8193)] {
            let mut changed = delivered.clone();
            changed["result_delivery"]["presented_json"] = json!(text);
            changed["result_delivery"]["presented_bytes"] = json!(text.len());
            changed["result_delivery"]["presented_sha256"] =
                json!(format!("{:x}", Sha256::digest(text.as_bytes())));
            assert!(read(&[changed]).is_err());
        }
        let refusal = json!({"delivery":"refused","reason":"presentation_limit"}).to_string();
        let mut refused = delivered;
        refused["result_delivery"]["status"] = json!("refused");
        refused["result_delivery"]["presented_json"] = json!(refusal);
        refused["result_delivery"]["presented_bytes"] = json!(refusal.len());
        refused["result_delivery"]["presented_sha256"] =
            json!(format!("{:x}", Sha256::digest(refusal.as_bytes())));
        let tools = read(&[refused]).unwrap();
        assert!(
            tools
                .latest_result("data.database.query", &json!({}), None)
                .is_ok()
        );
        assert_eq!(
            tools.latest_result_with_delivery("data.database.query", &json!({}), None, true),
            Err("tool_delivery_incomplete")
        );
    }

    #[test]
    fn versions_and_prompt_provenance_are_explicit() {
        let actual = record(&key(1), success(42));
        let mut legacy = actual.clone();
        legacy["schema_version"] = json!(1);
        legacy.as_object_mut().unwrap().remove("turn_index");
        let tools = read(&[legacy.clone()]).unwrap();
        assert!(
            tools
                .latest_result("data.database.query", &json!({}), None)
                .is_ok()
        );
        assert_eq!(
            tools.latest_result("data.database.query", &json!({}), Some(0)),
            Err("tool_missing")
        );
        let mut invalid = actual.clone();
        invalid["schema_version"] = json!(4);
        assert!(read(&[invalid]).is_err());
        let mut invalid = actual.clone();
        invalid.as_object_mut().unwrap().remove("turn_index");
        assert!(read(&[invalid]).is_err());
        let mut invalid = actual.clone();
        invalid["schema_version"] = json!(1);
        assert!(read(&[invalid]).is_err());
        for field in [
            "arguments",
            "operation_id",
            "expected_revision",
            "turn_index",
        ] {
            let mut changed = actual.clone();
            changed[field] = match field {
                "arguments" => json!({"sql":"SELECT 7"}),
                "operation_id" => json!("layer.tree.list"),
                _ => json!(1),
            };
            assert!(read(&[actual.clone(), changed]).is_err(), "{field}");
        }
    }

    #[test]
    fn tool_evidence_requires_exact_receipt_schema_and_regular_owned_path() {
        let output = tempfile::tempdir().unwrap();
        let path = output.path().join(VERIFIED_TOOL_ARTIFACT);
        let record = json!({"schema_version":1,"operation_key":format!("op:{}:1",uuid::Uuid::new_v4()),
            "operation_id":"document.identity.get","arguments":{},"expected_revision":0,
            "outcome":{"outcome":"success","revision":0,"result":{"actual":true},"summary":"Observed"}});
        let bytes = format!("{record}\n");
        let hash = format!("{:x}", Sha256::digest(bytes.as_bytes()));
        std::fs::write(&path, &bytes).unwrap();
        assert_eq!(
            read_verified_tools(output.path(), VERIFIED_TOOL_ARTIFACT, &hash, 1)
                .unwrap()
                .len(),
            1
        );
        assert!(read_verified_tools(output.path(), "../verified-tools.jsonl", &hash, 1).is_err());
        assert!(read_verified_tools(output.path(), VERIFIED_TOOL_ARTIFACT, &hash, 0).is_err());
        assert!(
            read_verified_tools(output.path(), VERIFIED_TOOL_ARTIFACT, &"0".repeat(64), 1).is_err()
        );
        let mut wrong_version = record.clone();
        wrong_version["schema_version"] = json!(2);
        let mut unknown_field = record.clone();
        unknown_field["model_claim"] = json!(true);
        let mut wrong_key = record.clone();
        wrong_key["operation_key"] = json!("claimed-by-model");
        let mut unknown_outcome = record.clone();
        unknown_outcome["outcome"]["outcome"] = json!("claimed-success");
        for invalid in [wrong_version, unknown_field, wrong_key, unknown_outcome] {
            let bytes = format!("{invalid}\n");
            let hash = format!("{:x}", Sha256::digest(bytes.as_bytes()));
            std::fs::write(&path, bytes).unwrap();
            assert!(read_verified_tools(output.path(), VERIFIED_TOOL_ARTIFACT, &hash, 1).is_err());
        }
        std::fs::remove_file(&path).unwrap();
        std::os::unix::fs::symlink("/dev/zero", &path).unwrap();
        assert!(read_verified_tools(output.path(), VERIFIED_TOOL_ARTIFACT, &hash, 1).is_err());
    }
    #[test]
    fn outcome_assertions_keep_latest_refusal_separate_from_successful_tools() {
        let denied = record(
            &key(2),
            json!({"outcome":"denied","reason_code":"prerequisite.unlocked","scope":"data.database.query"}),
        );
        let tools = read(&[record(&key(1), success(42)), denied]).unwrap();
        let (outcome, actual_key) = tools
            .latest_outcome_with_delivery("data.database.query", &json!({}), Some(0), false)
            .unwrap();
        assert!(
            matches!(outcome, Outcome::Denied { reason_code, .. } if reason_code == "prerequisite.unlocked")
        );
        assert_eq!(actual_key, key(2));
        assert_eq!(
            tools.latest_result("data.database.query", &json!({}), Some(0)),
            Err("tool_unsuccessful")
        );
        assert_eq!(
            tools.latest_outcome_with_delivery("data.database.query", &json!({}), Some(0), true),
            Err("tool_delivery_incomplete")
        );
    }

    #[test]
    fn outcome_delivery_needs_actual_observed_not_applicable_receipt() {
        let mut refused = record(
            &key(1),
            json!({"outcome":"stale_revision","expected":0,"actual":1}),
        );
        refused["schema_version"] = json!(3);
        refused["result_delivery"] = json!({"status":"not_applicable","native_result_bytes":0,"limit_bytes":8192,
            "presented_bytes":0,"presented_sha256":null,"presented_json":null,"observed_by_model":false});
        let tools = read(&[refused.clone()]).unwrap();
        assert_eq!(
            tools.latest_outcome_with_delivery("data.database.query", &json!({}), None, true),
            Err("tool_delivery_incomplete")
        );
        refused["result_delivery"]["observed_by_model"] = json!(true);
        assert!(matches!(
            read(&[refused])
                .unwrap()
                .latest_outcome_with_delivery("data.database.query", &json!({}), None, true)
                .unwrap()
                .0,
            Outcome::StaleRevision {
                expected: 0,
                actual: 1
            }
        ));
    }

    #[test]
    fn outcome_approval_resolves_original_key_but_completed_job_is_not_a_synthetic_outcome() {
        let pending = record(
            &key(1),
            json!({"outcome":"needs_approval","approval_id":"a","effect":"reversible_edit","scope":"data.database.query"}),
        );
        let tools = read(&[pending, record(&key(1), success(42))]).unwrap();
        assert!(matches!(
            tools
                .latest_outcome_with_delivery("data.database.query", &json!({}), None, false)
                .unwrap()
                .0,
            Outcome::Success { .. }
        ));
        let job_id = "00000000-0000-4000-8000-000000000002";
        let started = record(
            &key(2),
            json!({"outcome":"job_started","job_id":job_id,"kind":"import"}),
        );
        let mut completed = started.clone();
        completed["job"] = json!({"job_id":job_id,"operation_key":key(2),"operation_id":"import_vector","state":"completed","result":{"ok":true}});
        let tools = read(&[started, completed]).unwrap();
        assert_eq!(
            tools.latest_outcome_with_delivery("data.database.query", &json!({}), None, false),
            Err("tool_unresolved")
        );
        let tools = read(&[
            record(&key(1), success(42)),
            record(
                &key(1),
                json!({"outcome":"stale_revision","expected":0,"actual":1}),
            ),
        ])
        .unwrap();
        assert_eq!(
            tools.latest_outcome_with_delivery("data.database.query", &json!({}), None, false),
            Err("tool_conflict")
        );
    }
}
