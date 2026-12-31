//! Publish the recipient's files only. Private approvals, project IDs and
//! diagnostics stay on the author's side of the publication boundary.
use super::*;
use crate::{
    scene_glb::{
        KitOptions, KitReport,
        kit::{KitGrant, KitManifest},
    },
    scene_transfer::TransferApproval,
};
use sha2::{Digest, Sha256};
use std::{fs, io::Read};

// A kit includes at most 66 distinct public credits (360 bytes each) plus
// conventions, registration and 10 product checksums. Bound untrusted JSON
// before allocating its decoded strings and lists on a recipient's machine.
const MANIFEST_LIMIT: u64 = 64 << 10;
const VERIFY_MEMORY: u64 = 4 << 20;

pub struct SceneKit {
    build: SceneBuild,
    grant: KitGrant,
    approval: TransferApproval,
}

pub struct PreparedSceneKit {
    source: PreparedSceneSurface,
    data: Option<crate::DataVersion>,
    profile_id: String,
    fingerprint: String,
    approval: TransferApproval,
    folder: PrivateOutput,
    report: KitReport,
}

pub struct IssuedSceneKit {
    job: JobHandle,
    folder: PrivateOutput,
    report: KitReport,
    audit: serde_json::Value,
}

impl Session {
    pub fn capture_scene_kit(
        &self,
        scene_id: &str,
        profile_id: &str,
        expected_revision: u64,
        options: KitOptions,
        approval: &TransferApproval,
        control: TerrainReadControl,
    ) -> Result<SceneKit, SessionError> {
        control.check_cancelled()?;
        let (resolved, grant) =
            self.grant_scene_kit(scene_id, profile_id, expected_revision, options, approval)?;
        let task = SurfaceTask::Glb {
            clip: resolved.profile.settings.clip,
            selection: Some(grant.selection.clone()),
            kit: true,
        };
        let build =
            self.capture_surface_build(scene_id, expected_revision, control, resolved, task)?;
        Ok(SceneKit {
            build,
            grant,
            approval: approval.clone(),
        })
    }

    pub fn finish_scene_kit(
        &self,
        pending: PreparedSceneKit,
    ) -> Result<IssuedSceneKit, SessionError> {
        let PreparedSceneKit {
            source,
            data,
            profile_id,
            fingerprint,
            approval,
            folder,
            report,
        } = pending;
        let PreparedSceneSurface {
            proof,
            sources,
            result,
            job,
        } = source;
        let admission = (|| {
            proof.control.check_cancelled()?;
            self.check_revision(Some(proof.revision))?;
            if self.project.scene(proof.scene.id) != Some(&proof.scene)
                || !proof.scene.surface.is_current(&self.project)
                || data != self.mask_version()
            {
                return Err(problem(
                    "The scene or layer data changed. Review the artist kit again.",
                ));
            }
            let (resolved, _) = self.grant_scene_kit(
                &result.scene_id,
                &profile_id,
                proof.revision,
                report.options,
                &approval,
            )?;
            if resolved.fingerprint != fingerprint {
                return Err(problem(
                    "The reviewed kit inputs changed. Review and retry.",
                ));
            }
            self.check_scene_appearance(&result)?;
            sources.sources.check_source_revisions(&proof.control)?;
            if job.cancel_requested() {
                return Err(SessionError::Cancelled);
            }
            let audit = json!({
                "writer":"scene-artist-kit/1", "profile_id":profile_id,
                "revision":proof.revision, "fingerprint":resolved.fingerprint,
                "review":approval.fingerprint, "options":report.options,
                "manifest_sha256":report.manifest_sha256, "artifact_bytes":report.artifact_bytes,
            });
            self.publish_captured_runtime_state(&proof.owner, None, || {
                proof.lease.check()?;
                proof.control.check_cancelled()?;
                job.mark_external_issued();
                Ok(audit)
            })
        })();
        match admission {
            Ok(audit) => Ok(IssuedSceneKit {
                job,
                folder,
                report,
                audit,
            }),
            Err(error) => job.finish(Err(error), Vec::new(), None),
        }
    }
}

impl SceneKit {
    pub fn prepare(self, destination: &Path) -> Result<PreparedSceneKit, SessionError> {
        let SceneBuild {
            snapshot,
            resolved,
            journal,
            data,
        } = self.build;
        let source = snapshot.prepare()?;
        let control = &source.proof.control;
        let work = (|| {
            control.check_cancelled()?;
            let scratch = self.grant.scratch(&source.result)?;
            let _local = control.reserve_bytes(scratch)?;
            let _global = carto_terrain::process_terrain_budget()?
                .control()
                .reserve_bytes(scratch)?;
            let folder = PrivateOutput::new(destination, journal.as_deref())?;
            if !source
                .job
                .progress("encode model and registered layers", 1, Some(3))
            {
                return Err(SessionError::Cancelled);
            }
            let (mut manifest, files) = self.grant.encode(&source.result, &resolved, control)?;
            let limit = resolved.profile.settings.byte_limit.min(MAX_ARTIFACT_BYTES);
            let mut total = 0_u64;
            let mut names = manifest.expected();
            names.remove("manifest.json");
            for (name, bytes) in &files {
                if !names.remove(*name) || bytes.is_empty() {
                    return Err(problem("Unexpected or empty artist kit file."));
                }
                total = total.checked_add(bytes.len() as u64).filter(|n| *n <= limit)
                    .ok_or_else(|| problem("The artist kit exceeds the profile byte limit. Reduce the clip or sidecars."))?;
            }
            if let Some(missing) = names.first() {
                return Err(problem(&format!(
                    "Missing required artist kit file {missing}."
                )));
            }
            if !source.job.progress("write artist kit", 2, Some(3)) {
                return Err(SessionError::Cancelled);
            }
            let path = folder.stage.candidate();
            folder::require_space(path, total + MANIFEST_LIMIT)?;
            for (name, bytes) in files {
                manifest.files.push(BuildArtifact {
                    name: name.into(),
                    bytes: bytes.len() as u64,
                    sha256: folder.write(name, &bytes, control)?,
                });
            }
            manifest.validate()?;
            let bytes = serde_json::to_vec_pretty(&manifest)?;
            if bytes.len() as u64 > MANIFEST_LIMIT || total + bytes.len() as u64 > limit {
                return Err(problem(
                    "The artist kit manifest exceeds the delivery limit.",
                ));
            }
            let digest = folder.write("manifest.json", &bytes, control)?;
            fs::File::open(path)
                .and_then(|d| d.sync_all())
                .map_err(|e| problem(&e.to_string()))?;
            if !source.job.progress("verify artist kit", 3, Some(3)) {
                return Err(SessionError::Cancelled);
            }
            let report = inspect(path, control)?;
            if report.manifest_sha256 != digest {
                return Err(problem("manifest.json changed during export."));
            }
            folder.stage.verify_basis()?;
            Ok((folder, report))
        })();
        match work {
            Ok((folder, report)) => Ok(PreparedSceneKit {
                source,
                data,
                profile_id: resolved.profile.id.to_string(),
                fingerprint: resolved.fingerprint,
                approval: self.approval,
                folder,
                report,
            }),
            Err(e) => source.job.finish(Err(e), Vec::new(), None),
        }
    }
}

impl IssuedSceneKit {
    pub fn publish(self) -> Result<KitReport, SessionError> {
        let Self {
            job,
            mut folder,
            report,
            audit,
        } = self;
        let stage = &mut folder.stage;
        // The host can hold a prepared job across an interaction. Do not move
        // a changed private staging folder into the recipient's delivery.
        let checked = verify_scene_kit(stage.candidate()).and_then(|current| {
            if current != report {
                return Err(problem("The staged artist kit changed. Export again."));
            }
            Ok(())
        });
        if let Err(error) = checked {
            return job.finish(Err(error), Vec::new(), None);
        }
        stage.mark_issued();
        job.record_external_issued(stage.outputs(), Some(stage.recovery_directory()));
        match stage.publish() {
            Ok(()) => job.finish(Ok(report), stage.outputs(), Some(audit)),
            Err(failure) if failure.published => {
                let message = failure.error.to_string();
                job.finish_unknown(message.clone(), stage.outputs(), failure.recovery_directory);
                Err(SessionError::Other(message))
            }
            Err(failure) => job.finish(Err(failure.error), stage.outputs(), None),
        }
    }
}

/// Verify a received kit without opening any project, following links, or
/// interpreting the file payloads as programs. Checksums establish integrity.
pub fn verify_scene_kit(path: &Path) -> Result<KitReport, SessionError> {
    let control = TerrainReadControl::new(VERIFY_MEMORY)?;
    let _grant = carto_terrain::process_terrain_budget()?
        .control()
        .reserve_bytes(VERIFY_MEMORY)?;
    inspect(path, &control)
}

fn inspect(path: &Path, control: &TerrainReadControl) -> Result<KitReport, SessionError> {
    control.check_cancelled()?;
    if !fs::symlink_metadata(path).is_ok_and(|m| m.is_dir()) {
        return Err(problem("Select an artist kit folder."));
    }
    let (file, len) = folder::open(&path.join("manifest.json"), MANIFEST_LIMIT)
        .map_err(|_| problem("Missing or invalid manifest.json."))?;
    let mut bytes = Vec::with_capacity(len as usize);
    file.take(len + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| problem("Unreadable manifest.json."))?;
    if bytes.len() as u64 != len {
        return Err(problem("manifest.json changed during verification."));
    }
    let manifest: KitManifest =
        serde_json::from_slice(&bytes).map_err(|_| problem("Invalid manifest.json."))?;
    manifest.validate()?;
    let mut expected = manifest.expected();
    for entry in fs::read_dir(path).map_err(|_| problem("Cannot inspect the artist kit folder."))? {
        let name = entry
            .map_err(|_| problem("Unreadable artist kit entry."))?
            .file_name();
        if !name.to_str().is_some_and(|s| expected.remove(s)) {
            return Err(problem(&format!(
                "Unexpected artist kit file {}.",
                name.to_string_lossy()
            )));
        }
    }
    if let Some(missing) = expected.first() {
        return Err(problem(&format!("Missing artist kit file {missing}.")));
    }
    let mut total = len;
    let mut block = vec![0_u8; 64 * 1024];
    for item in &manifest.files {
        let failure = || {
            problem(&format!(
                "Missing, modified or invalid artist kit file {}.",
                item.name
            ))
        };
        let (mut file, mut left) = folder::open(&path.join(&item.name), MAX_ARTIFACT_BYTES - total)
            .map_err(|_| failure())?;
        if left != item.bytes {
            return Err(failure());
        }
        total += left;
        let mut hash = Sha256::new();
        while left > 0 {
            control.check_cancelled()?;
            let n = left.min(block.len() as u64) as usize;
            file.read_exact(&mut block[..n]).map_err(|_| failure())?;
            hash.update(&block[..n]);
            left -= n as u64;
        }
        if format!("{:x}", hash.finalize()) != item.sha256
            || file.metadata().map_err(|_| failure())?.len() != item.bytes
        {
            return Err(failure());
        }
    }
    let record = BuildArtifact {
        name: "manifest.json".into(),
        bytes: len,
        sha256: format!("{:x}", Sha256::digest(bytes)),
    };
    Ok(manifest.report(record, total))
}
