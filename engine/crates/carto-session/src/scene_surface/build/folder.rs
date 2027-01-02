//! A private new folder, promoted with the existing exclusive, pinned publisher.
//! Never follow artifact names from a receipt without the closed name check.
use super::{
    BuildArtifact, BuildReceipt, Files, GLB_WRITER, MATERIAL_WRITER, MAX_ARTIFACT_BYTES,
    MAX_RECEIPT_BYTES, PROBE_WRITER, PublicationStage, SessionError, TEST_WRITER,
    TerrainReadControl, problem, recovery,
};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    os::unix::fs::{DirBuilderExt, OpenOptionsExt},
    path::Path,
};

pub(super) const HANDOFF: [&str; 2] = ["scene.png", "losses.json"];
const RECEIPT: &str = "receipt.json";
pub(super) const ALLOWED: [&str; 3] = ["measurement.json", "probe.glb", "proof.png"];
pub(super) const GLB_FILES: [&str; 2] = ["terrain.glb", "credits.json"];
const BLOCK: usize = 64 * 1024;

fn products(writer: &str) -> Result<&'static [&'static str], SessionError> {
    match writer {
        TEST_WRITER => Ok(&["measurement.json"]),
        PROBE_WRITER => Ok(&ALLOWED),
        GLB_WRITER | MATERIAL_WRITER => Ok(&GLB_FILES),
        _ => Err(problem("Unrecognized scene writer.")),
    }
}

pub(in crate::scene_surface) struct PrivateOutput {
    pub stage: PublicationStage,
    _lease: Option<recovery::Lease>,
}
fn io<E: std::fmt::Display>(error: E) -> SessionError {
    SessionError::Other(format!("Private scene build: {error}"))
}
pub(super) fn require_space(path: &Path, bytes: u64) -> Result<(), SessionError> {
    crate::acquisition::checkpoint::require_space(path, bytes).map_err(io)
}

impl PrivateOutput {
    pub fn new(destination: &Path, journal: Option<&Path>) -> Result<Self, SessionError> {
        let dest = std::path::absolute(destination).map_err(io)?;
        let parent = dest
            .parent()
            .ok_or_else(|| problem("Choose a new folder name."))?;
        let canonical = fs::canonicalize(parent).map_err(io)?;
        if canonical.ancestors().chain(dest.ancestors()).any(|p| {
            p.extension()
                .is_some_and(|s| s.eq_ignore_ascii_case("bcarto"))
        }) {
            return Err(problem("Choose a destination outside a map package."));
        }
        if dest.try_exists().map_err(io)? {
            return Err(problem(
                "That destination already exists. Choose a new version to keep the previous build.",
            ));
        }
        require_space(&canonical, MAX_RECEIPT_BYTES)?;
        let stage = PublicationStage::new_absent(&dest)?;
        let lease = journal
            .map(|directory| recovery::Lease::create(directory, &stage))
            .transpose()?;
        fs::DirBuilder::new()
            .mode(0o700)
            .create(stage.candidate())
            .map_err(io)?;
        Ok(Self {
            stage,
            _lease: lease,
        })
    }
    pub(super) fn write(
        &self,
        name: &str,
        bytes: &[u8],
        control: &TerrainReadControl,
    ) -> Result<String, SessionError> {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(self.stage.candidate().join(name))
            .map_err(io)?;
        let mut hash = Sha256::new();
        for part in bytes.chunks(BLOCK) {
            control.check_cancelled()?;
            file.write_all(part).map_err(io)?;
            hash.update(part);
        }
        file.sync_all().map_err(io)?;
        Ok(format!("{:x}", hash.finalize()))
    }
    /// The standalone fallback never stages a receipt, project or source.
    /// Keep its exact file set separate from the private writer allowlist.
    pub(in crate::scene_surface) fn store_handoff(
        &self,
        image: &[u8],
        report: &[u8],
        control: &TerrainReadControl,
    ) -> Result<(), SessionError> {
        let path = self.stage.candidate();
        require_space(path, (image.len() + report.len()) as u64)?;
        let mut block = vec![0; BLOCK];
        for (name, bytes) in HANDOFF.into_iter().zip([image, report]) {
            self.write(name, bytes, control)?;
            let (mut file, len) = open(&path.join(name), bytes.len() as u64)?;
            if len != bytes.len() as u64 {
                return Err(problem("Incomplete static handoff."));
            }
            for part in bytes.chunks(BLOCK) {
                control.check_cancelled()?;
                file.read_exact(&mut block[..part.len()]).map_err(io)?;
                if &block[..part.len()] != part {
                    return Err(problem("The staged static handoff changed."));
                }
            }
        }
        if fs::read_dir(path).map_err(io)?.take(3).count() != HANDOFF.len() {
            return Err(problem("Unexpected file in static handoff."));
        }
        File::open(path)
            .and_then(|dir| dir.sync_all())
            .map_err(io)?;
        self.stage.verify_basis()
    }
    pub fn store(
        &self,
        writer: &str,
        files: Files,
        limit: u64,
        control: &TerrainReadControl,
    ) -> Result<Vec<BuildArtifact>, SessionError> {
        let allowed = products(writer)?;
        if files.len() != allowed.len() {
            return Err(problem("Unexpected number of scene products."));
        }
        let mut total = 0u64;
        for (name, bytes) in &files {
            if !allowed.contains(name) || bytes.is_empty() {
                return Err(problem("Unrecognized or empty scene product."));
            }
            total=total.checked_add(bytes.len() as u64).filter(|n| *n<=limit.min(MAX_ARTIFACT_BYTES))
                .ok_or_else(||problem("Private output exceeds the profile or staging limit. Choose a smaller clip."))?;
        }
        require_space(self.stage.candidate(), total + MAX_RECEIPT_BYTES)?;
        files
            .into_iter()
            .map(|(name, data)| {
                Ok(BuildArtifact {
                    name: name.into(),
                    sha256: self.write(name, &data, control)?,
                    bytes: data.len() as u64,
                })
            })
            .collect()
    }
    pub fn verify(
        &self,
        receipt: &BuildReceipt,
        control: &TerrainReadControl,
    ) -> Result<(), SessionError> {
        let bytes = serde_json::to_vec_pretty(receipt)?;
        if bytes.len() as u64 > MAX_RECEIPT_BYTES {
            return Err(problem("The private receipt exceeds 1 MiB."));
        }
        self.write(RECEIPT, &bytes, control)?;
        let path = self.stage.candidate();
        File::open(path)
            .and_then(|dir| dir.sync_all())
            .map_err(io)?;
        if inspect(path, control)? != *receipt {
            return Err(problem("The private receipt changed before publication."));
        }
        self.stage.verify_basis()
    }
}
pub(super) fn open(path: &Path, cap: u64) -> Result<(File, u64), SessionError> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .map_err(io)?;
    let metadata = file.metadata().map_err(io)?;
    if !metadata.is_file() || metadata.len() == 0 || metadata.len() > cap {
        return Err(problem(
            "Unexpected file type or length in the private build.",
        ));
    }
    Ok((file, metadata.len()))
}
pub(super) fn inspect(
    path: &Path,
    control: &TerrainReadControl,
) -> Result<BuildReceipt, SessionError> {
    if !fs::symlink_metadata(path).map_err(io)?.is_dir() {
        return Err(problem("Select a private scene build folder."));
    }
    let (file, _) = open(&path.join(RECEIPT), MAX_RECEIPT_BYTES)?;
    let receipt: BuildReceipt = serde_json::from_reader(file.take(MAX_RECEIPT_BYTES))?;
    let allowed = products(&receipt.writer)?;
    if receipt.version != 1
        || receipt.artifacts.len() != allowed.len()
        || receipt.glb.is_some() != matches!(receipt.writer.as_str(), GLB_WRITER | MATERIAL_WRITER)
        || receipt.components.is_some() != (receipt.writer == MATERIAL_WRITER)
        || receipt.artifact_bytes > MAX_ARTIFACT_BYTES
        || receipt.decisions["private_only"] != true
    {
        return Err(problem("Unexpected or incomplete private receipt."));
    }
    if receipt.writer != TEST_WRITER
        && receipt.decisions["approvals"]["layers"]
            .as_array()
            .is_none_or(|v| v.is_empty())
    {
        return Err(problem(
            "The private receipt is missing a required product or approval.",
        ));
    }
    if let Some(metrics) = &receipt.glb {
        metrics.check_receipt(&receipt)?;
    }
    let mut remaining = receipt.artifact_bytes;
    let mut names = std::collections::BTreeSet::new();
    let mut block = vec![0; BLOCK];
    for item in &receipt.artifacts {
        if !allowed.contains(&item.name.as_str()) || !names.insert(item.name.as_str()) {
            return Err(problem("Unexpected or repeated artifact name."));
        }
        let (mut input, bytes) = open(&path.join(&item.name), remaining)?;
        if bytes != item.bytes {
            return Err(problem("Artifact size differs from the receipt."));
        }
        remaining -= bytes;
        let mut hash = Sha256::new();
        let mut left = bytes;
        while left != 0 {
            control.check_cancelled()?;
            let n = left.min(BLOCK as u64) as usize;
            input.read_exact(&mut block[..n]).map_err(io)?;
            hash.update(&block[..n]);
            left -= n as u64;
        }
        if format!("{:x}", hash.finalize()) != item.sha256
            || input.metadata().map_err(io)?.len() != bytes
        {
            return Err(problem(
                "Artifact hash mismatch. Keep the original and retry to a new destination.",
            ));
        }
    }
    if remaining != 0
        || fs::read_dir(path)
            .map_err(io)?
            .take(allowed.len() + 2)
            .count()
            != names.len() + 1
    {
        return Err(problem("Unexpected files or sizes in the private build."));
    }
    Ok(receipt)
}
