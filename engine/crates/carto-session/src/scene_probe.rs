//! Host-only development trial. A single reviewed sample window feeds both
//! products. No file I/O, encoding or rendering runs in the admission step.
use crate::{
    Session, SessionError,
    scene_surface::build::{PreparedSceneBuild, SceneBuild},
    scene_transfer::{AuthorizedTransfer, TransferApproval},
};
use carto_core::scene_mesh::SurfaceGrid;
use carto_terrain::TerrainReadControl;
use std::path::Path;

mod kernel;

pub struct GuideProbe {
    build: SceneBuild,
    transfer: AuthorizedTransfer,
    approval: TransferApproval,
}

impl Session {
    pub fn capture_guide_probe(
        &self,
        scene_id: &str,
        profile_id: &str,
        expected_revision: u64,
        approval: &TransferApproval,
        control: TerrainReadControl,
    ) -> Result<GuideProbe, SessionError> {
        control.check_cancelled()?;
        let transfer =
            self.authorize_scene_transfer(scene_id, profile_id, expected_revision, approval)?;
        transfer.authorize_guide_probe()?;
        let build = self.capture_resolved_build(
            scene_id,
            expected_revision,
            control,
            transfer.resolved.clone(),
            true,
        )?;
        Ok(GuideProbe {
            build,
            transfer,
            approval: approval.clone(),
        })
    }
}

impl GuideProbe {
    pub fn prepare(self, path: &Path) -> Result<PreparedSceneBuild, SessionError> {
        let Self {
            build,
            transfer,
            approval,
        } = self;
        build.prepare_with(
            path,
            kernel::RESERVED,
            serde_json::to_value(approval)?,
            |raw, resolved, control, job| {
                control.check_cancelled()?;
                if transfer.resolved.fingerprint != resolved.fingerprint {
                    return Err(SessionError::Other(
                        "The reviewed inputs changed. Check the transfer plan again.".into(),
                    ));
                }
                let s = transfer.crop_surface(raw)?;
                if (raw.x,raw.y,raw.width,raw.height) != (s.x,s.y,s.width,s.height) {
                    return Err(SessionError::Other(
                        "A sample lies on an ambiguous crop boundary. Move the crop slightly and review again.".into()
                    ));
                }
                let t = s.textures.as_ref().ok_or_else(|| {
                    SessionError::Other("Prepare the terrain colors and water mask first.".into())
                })?;
                let settings = &resolved.profile.settings;
                let mut camera = resolved
                    .pose
                    .ok_or_else(|| {
                        SessionError::Other("Save a color camera before running the probe.".into())
                    })?
                    .camera;
                // Preserve the saved camera in the project. Only the proof uses the
                // page's vertical treatment. The alternate model stays at 1×.
                camera.exaggeration = settings.height_factor;
                camera.pivot_m = settings.pivot_m;
                let grid = SurfaceGrid {
                    width: s.width,
                    height: s.height,
                    west_m: s.easting_m,
                    north_m: s.northing_m,
                    step_m: s.resolution_m * f64::from(s.stride),
                    elevations_m: &s.heights_m,
                    rgba: &s.rgba,
                    baked: true,
                };
                let result = kernel::pair(
                    grid,
                    &t.albedo_rgba,
                    camera,
                    settings.triangle_limit,
                    settings.byte_limit,
                    || control.check_cancelled().is_err(),
                    |stage| job.progress(stage, 2, Some(5)),
                );
                control.check_cancelled()?;
                let pair = result.map_err(SessionError::Other)?;
                let mut metadata: serde_json::Value = serde_json::from_slice(&pair.measurement)?;
                metadata["attribution"] = serde_json::to_value(&transfer.manifest.attribution)?;
                metadata["profile_fingerprint"] = resolved.fingerprint.clone().into();
                Ok(vec![
                    ("probe.glb", pair.glb),
                    ("proof.png", pair.proof),
                    ("measurement.json", serde_json::to_vec_pretty(&metadata)?),
                ])
            },
        )
    }
}
