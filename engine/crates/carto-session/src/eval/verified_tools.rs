//! Private production-runner evidence (#331). This reader verifies transport
//! integrity only; #666 owns assertions against the observed tool results.
use std::io::{BufRead, BufReader, Read};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::Outcome;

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
}

/// Open the one fixed artifact without following a symlink. Hash, count, strict
/// record schema and bounded newline framing must all agree with the IPC receipt.
pub fn read_verified_tools(
    output: &Path,
    artifact: &str,
    expected_sha256: &str,
    expected_records: usize,
) -> Result<Vec<VerifiedToolRecord>, String> {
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
        let parts: Vec<_> = record.operation_key.split(':').collect();
        if record.schema_version != 1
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
    Ok(records)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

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
}
