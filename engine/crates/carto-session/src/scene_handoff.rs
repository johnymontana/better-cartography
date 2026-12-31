//! One flattened compatibility copy for a person without a scene reader.
//! Never save a project here. Only pixels and a closed, public loss report
//! cross the boundary. Private audit data stays with the host job.
use super::{
    JobHandle, JobRequest, PREVIEW_HEIGHT, PREVIEW_WIDTH, PreparedSceneSurface, PreviewPose,
    SceneSurfaceSnapshot, Session, SessionError, SurfaceTask, TerrainReadControl,
    build::{PrivateOutput, stage_directory},
};
use crate::scene_transfer::{AuthorizedTransfer, TransferApproval};
use carto_core::{
    scene_profile::{PublishTarget, TransferMode},
    scene_view::ScenePose,
};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

const WRITER: &str = "scene-static-preview/1";
const ENCODING_BUDGET: u64 = 16 << 20;

fn denied(message: impl ToString) -> SessionError {
    SessionError::Other(message.to_string())
}

/// Safe to accompany the image. No layer, project or profile identifier,
/// camera, source URI, geography, private diagnostic or source attribute.
#[derive(Debug, Serialize)]
pub struct HandoffReport {
    pub version: u32,
    pub image: &'static str,
    pub width: u32,
    pub height: u32,
    pub image_sha256: String,
    pub bytes: u64,
    pub attribution: Vec<String>,
    pub losses: Vec<String>,
}

pub struct SceneHandoff {
    snapshot: SceneSurfaceSnapshot,
    transfer: AuthorizedTransfer,
    approval: TransferApproval,
    pose: ScenePose,
    journal: Option<PathBuf>,
    data: Option<crate::DataVersion>,
}
pub struct PreparedHandoff {
    source: PreparedSceneSurface,
    approval: TransferApproval,
    data: Option<crate::DataVersion>,
    profile_id: String,
    folder: PrivateOutput,
    report: HandoffReport,
}
pub struct IssuedHandoff {
    job: JobHandle,
    folder: PrivateOutput,
    report: HandoffReport,
    review: String,
}

impl Session {
    pub fn capture_scene_handoff(
        &self,
        scene_id: &str,
        profile_id: &str,
        expected_revision: u64,
        approval: &TransferApproval,
        accept_losses: bool,
        control: TerrainReadControl,
    ) -> Result<SceneHandoff, SessionError> {
        control.check_cancelled()?;
        if !accept_losses {
            return Err(denied(
                "Confirm a flat 960 × 640 draft with no editable scene, geographic registration, vector overlays, labels or print resolution.",
            ));
        }
        let transfer =
            self.authorize_scene_transfer(scene_id, profile_id, expected_revision, approval)?;
        let scene = crate::scene_view::target(&self.project, scene_id)?;
        let settings = &transfer.resolved.profile.settings;
        let mut pose = transfer
            .resolved
            .pose
            .ok_or_else(|| denied("Choose a page profile with a saved color view."))?;
        if settings.target != PublishTarget::Page || !pose.show_colors {
            return Err(denied(
                "The static copy needs a page profile with a saved color view.",
            ));
        }
        if settings.layers.iter().any(|rule| {
            rule.layer_id != scene.surface.layer
                && !matches!(rule.mode, TransferMode::Bake | TransferMode::Omit)
        }) {
            return Err(denied(
                "Bake water into the image and omit other overlays for a static copy.",
            ));
        }
        let clip = settings.clip;
        if pose.crop.is_some_and(|b| {
            clip.min_x < b.min_x
                || clip.max_x > b.max_x
                || clip.min_y < b.min_y
                || clip.max_y > b.max_y
        }) {
            return Err(denied("Set the profile clip inside the saved view crop."));
        }
        pose.camera.exaggeration = settings.height_factor;
        pose.camera.pivot_m = settings.pivot_m;
        // Omitted vectors are never queried. The profile crop constrains the
        // sampled lattice, even when the original scene is much larger.
        let snapshot = self
            .capture_scene_surface(
                scene_id,
                None,
                expected_revision,
                control,
                JobRequest::default(),
                SurfaceTask::Handoff { clip },
            )?
            .into_new()?;
        Ok(SceneHandoff {
            snapshot,
            transfer,
            approval: approval.clone(),
            pose,
            journal: self
                .job_journal_root
                .as_ref()
                .map(|root| stage_directory(root, self.document_id())),
            data: self.mask_version(),
        })
    }

    pub fn finish_scene_handoff(
        &self,
        pending: PreparedHandoff,
    ) -> Result<IssuedHandoff, SessionError> {
        let PreparedHandoff {
            source,
            approval,
            data,
            profile_id,
            folder,
            report,
        } = pending;
        let PreparedSceneSurface {
            proof,
            sources,
            result,
            job,
        } = source;
        let admit = (|| {
            proof.control.check_cancelled()?;
            self.check_revision(Some(proof.revision))?;
            if self.project.scene(proof.scene.id) != Some(&proof.scene)
                || data != self.mask_version()
            {
                return Err(denied("The source changed. Review this handoff again."));
            }
            // Re-resolve the reviewed geometry and rights, including local
            // source edits that may have no corresponding document edit.
            self.authorize_scene_transfer(
                &result.scene_id,
                &profile_id,
                proof.revision,
                &approval,
            )?;
            self.check_scene_appearance(&result)?;
            sources.sources.check_source_revisions(&proof.control)?;
            if job.cancel_requested() {
                return Err(SessionError::Cancelled);
            }
            self.publish_captured_runtime_state(&proof.owner, None, || {
                proof.lease.check()?;
                proof.control.check_cancelled()?;
                job.mark_external_issued();
                Ok(())
            })
        })();
        match admit {
            Ok(()) => Ok(IssuedHandoff {
                job,
                folder,
                report,
                review: approval.fingerprint,
            }),
            Err(e) => job.finish(Err(e), vec![], None),
        }
    }
}

impl SceneHandoff {
    pub fn prepare(self, destination: &Path) -> Result<PreparedHandoff, SessionError> {
        let source = self.snapshot.prepare()?;
        let control = &source.proof.control;
        let work = (|| {
            control.check_cancelled()?;
            let _local = control.reserve_bytes(ENCODING_BUDGET)?;
            let _process = carto_terrain::process_terrain_budget()?
                .control()
                .reserve_bytes(ENCODING_BUDGET)?;
            let folder = PrivateOutput::new(destination, self.journal.as_deref())?;
            if !source.job.progress("flatten", 1, Some(2)) {
                return Err(SessionError::Cancelled);
            }
            let plane = self.transfer.crop_surface(&source.result)?;
            let frame = plane.preview(PreviewPose::View(self.pose), control)?;
            let mut pixels = frame.image.rgba().to_vec();
            if pixels.chunks_exact(4).all(|p| p[3] == 0) {
                return Err(denied(
                    "No terrain is visible. Choose another view or crop.",
                ));
            }
            for p in pixels.chunks_exact_mut(4) {
                if p[3] == 0 {
                    p.fill(0);
                }
            }
            control.check_cancelled()?;
            let mut png = Vec::new();
            let mut encoder = png::Encoder::new(&mut png, PREVIEW_WIDTH, PREVIEW_HEIGHT);
            encoder.set_color(png::ColorType::Rgba);
            encoder.set_depth(png::BitDepth::Eight);
            encoder.set_compression(png::Compression::Fast);
            let mut writer = encoder.write_header().map_err(denied)?;
            writer.write_image_data(&pixels).map_err(denied)?;
            writer.finish().map_err(denied)?;
            let mut losses = vec![
                "Static 960 × 640 screen preview. Page dimensions, layout and print resolution are discarded.".into(),
                "Terrain and color are sampled at draft quality. Any included water is baked into the pixels.".into(),
                "No editable scene, source data, heights, georeferencing, layers, camera or live updates.".into(),
                "Vector overlays, lettering, leaders and fonts are excluded.".into(),
            ];
            if plane.textures.is_none() {
                losses.push(
                    "No scene palette was configured. The image uses preview elevation colors."
                        .into(),
                );
            }
            let report = HandoffReport {
                version: 1,
                image: "scene.png",
                width: PREVIEW_WIDTH,
                height: PREVIEW_HEIGHT,
                image_sha256: format!("{:x}", Sha256::digest(&png)),
                bytes: png.len() as u64,
                attribution: self.transfer.manifest.attribution.clone(),
                losses,
            };
            let description = serde_json::to_vec_pretty(&report)?;
            if report.bytes + description.len() as u64
                > self.transfer.resolved.profile.settings.byte_limit
            {
                return Err(denied(
                    "The flattened image and loss report exceed the profile byte limit.",
                ));
            }
            if !source.job.progress("verify", 2, Some(2)) {
                return Err(SessionError::Cancelled);
            }
            folder.store_handoff(&png, &description, control)?;
            Ok((folder, report))
        })();
        match work {
            Ok((folder, report)) => Ok(PreparedHandoff {
                source,
                approval: self.approval,
                data: self.data,
                profile_id: self.transfer.resolved.profile.id.to_string(),
                folder,
                report,
            }),
            Err(e) => source.job.finish(Err(e), vec![], None),
        }
    }
}

impl IssuedHandoff {
    pub fn publish(self) -> Result<HandoffReport, SessionError> {
        let Self {
            job,
            mut folder,
            report,
            review,
        } = self;
        let stage = &mut folder.stage;
        stage.mark_issued();
        job.record_external_issued(stage.outputs(), Some(stage.recovery_directory()));
        match stage.publish() {
            Ok(()) => {
                let record = serde_json::json!({"writer":WRITER, "review":review, "image_sha256":report.image_sha256, "image_bytes":report.bytes});
                job.finish(Ok(report), stage.outputs(), Some(record))
            }
            Err(failure) if failure.published => {
                let message = failure.error.to_string();
                job.finish_unknown(message.clone(), stage.outputs(), failure.recovery_directory);
                Err(denied(message))
            }
            Err(failure) => job.finish(Err(failure.error), stage.outputs(), None),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        scene_profile::ProfileEdit,
        scene_view::SceneViewSummary,
        terrain::test_support::{read_control, terrain_session},
    };
    use carto_core::{
        LayerKind,
        scene_mesh::SceneCamera,
        scene_profile::{ProfileSettings, PublishQuality, PublishSize, PublishUnits, TransferRule},
        scene_view::ViewEdit,
    };
    use std::{fs, io::Cursor};

    fn fixture() -> (tempfile::TempDir, Session, String, String, TransferApproval) {
        let (dir, mut s, layer) = terrain_session();
        let id = s.existing_layer(&layer).unwrap();
        let LayerKind::Terrain { document } = &mut s.project.layer_mut(id).unwrap().kind else {
            unreachable!()
        };
        let credit = &mut document.sources[0].provenance;
        credit.license = "CC0".into();
        credit.attribution = "Test survey".into();
        let scene = s
            .create_terrain_scene(&layer, "Confidential", None, None, s.revision())
            .unwrap();
        let clip = scene.crop;
        let pose = ScenePose {
            camera: SceneCamera {
                target_e_m: (clip.min_x + clip.max_x) / 2.,
                target_n_m: (clip.min_y + clip.max_y) / 2.,
                target_h_m: 70.,
                heading_deg: 0.,
                depression_deg: 90.,
                width_m: 230.,
                pivot_m: 0.,
                exaggeration: 1.,
            },
            crop: None,
            show_colors: true,
        };
        let id_scene = scene.scene_id;
        let view = s
            .edit_scene_view(
                &id_scene,
                ViewEdit::Save {
                    name: "Confidential view".into(),
                    pose,
                },
                s.revision(),
            )
            .unwrap()
            .unwrap();
        let settings = ProfileSettings {
            version: 1,
            target: PublishTarget::Page,
            units: PublishUnits::Inches,
            size: Some(PublishSize {
                width: 12.,
                height: 8.,
                ppi: Some(300),
            }),
            view_id: Some(SceneViewSummary::parse_id(&view).unwrap()),
            clip,
            height_factor: 2.,
            pivot_m: 0.,
            quality: PublishQuality::Draft,
            byte_limit: 8 << 20,
            triangle_limit: 1_000_000,
            layers: vec![TransferRule {
                layer_id: id,
                required: true,
                mode: TransferMode::Preserve,
            }],
        };
        let profile = s
            .edit_scene_profile(
                &id_scene,
                ProfileEdit::Create {
                    name: "Confidential page".into(),
                    settings,
                },
                s.revision(),
            )
            .unwrap()
            .unwrap();
        let package = dir.path().join("working.bcarto");
        s.save_package(&package).unwrap();
        drop(s);
        let s = Session::open_package(&package).unwrap();
        let mut review = s
            .scene_transfer_plan(&id_scene, &profile, s.revision())
            .unwrap()
            .template;
        for layer in &mut review.layers {
            layer.losses_confirmed = true;
            layer.rights_confirmed = true;
            layer.site_reviewed = true;
        }
        (dir, s, id_scene, profile, review)
    }

    #[test]
    fn static_handoff_keeps_original_and_excludes_live_inputs() {
        let (dir, mut s, id, profile, approval) = fixture();
        s.set_terrain_edit_permission(false);
        let source = dir.path().join("working.bcarto/project.json");
        let original = fs::read(&source).unwrap();
        let before = s.project_json().unwrap();
        let out = dir.path().join("handoff");
        let capture = || {
            s.capture_scene_handoff(&id, &profile, s.revision(), &approval, true, read_control())
                .unwrap()
        };
        let pending = capture().prepare(&out).unwrap();
        assert!(!out.exists());
        let report = s.finish_scene_handoff(pending).unwrap().publish().unwrap();
        assert_eq!(fs::read_dir(&out).unwrap().count(), 2);
        let png = fs::read(out.join("scene.png")).unwrap();
        assert_eq!(report.image_sha256, format!("{:x}", Sha256::digest(&png)));
        let json = fs::read_to_string(out.join("losses.json")).unwrap();
        assert_eq!(json, serde_json::to_string_pretty(&report).unwrap());
        assert_eq!(report.attribution, ["Test survey"]);
        assert!(!report.losses.is_empty());
        for name in [&id, &profile, "Confidential", "working.bcarto", "dem.tif"] {
            assert!(!json.contains(name));
            assert!(
                !png.windows(name.len())
                    .any(|bytes| bytes == name.as_bytes())
            );
        }
        let mut reader = png::Decoder::new(Cursor::new(&png)).read_info().unwrap();
        let mut pixels = vec![0; 960 * 640 * 4];
        let frame = reader.next_frame(&mut pixels).unwrap();
        assert_eq!((frame.width, frame.height), (960, 640));
        assert!(pixels.chunks_exact(4).any(|p| p[3] != 0));
        assert!(capture().prepare(&out).is_err());
        assert_eq!(fs::read(out.join("scene.png")).unwrap(), png);
        assert_eq!(s.project_json().unwrap(), before);
        assert_eq!(fs::read(source).unwrap(), original);
    }

    #[test]
    fn static_handoff_denies_unreviewed_and_stale_outputs() {
        let (dir, mut s, id, profile, approval) = fixture();
        let out = dir.path().join("handoff");
        let request = |s: &Session, review: &TransferApproval, accept, token| {
            s.capture_scene_handoff(&id, &profile, s.revision(), review, accept, token)
        };
        assert!(request(&s, &approval, false, read_control()).is_err());
        let mut unreviewed = approval.clone();
        unreviewed.layers[0].rights_confirmed = false;
        assert!(request(&s, &unreviewed, true, read_control()).is_err());
        assert!(
            request(&s, &approval, true, read_control())
                .unwrap()
                .prepare(&dir.path().join("working.bcarto/static"))
                .is_err()
        );
        let stop = read_control();
        let pending = request(&s, &approval, true, stop.clone())
            .unwrap()
            .prepare(&out)
            .unwrap();
        stop.cancel();
        assert!(s.finish_scene_handoff(pending).is_err());
        assert!(!out.exists());
        let pending = request(&s, &approval, true, read_control())
            .unwrap()
            .prepare(&out)
            .unwrap();
        s.rename_terrain_scene(&id, "Updated", s.revision())
            .unwrap();
        assert!(s.finish_scene_handoff(pending).is_err());
        assert!(!out.exists());
        assert!(!fs::read_dir(dir.path()).unwrap().flatten().any(|e| {
            e.file_name()
                .to_string_lossy()
                .starts_with(".carto-effect-")
        }));
    }
}
