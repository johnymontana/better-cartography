//! Check the durable landmark brief against one freshly prepared page
//! surface. No comparison drafts, alternate poses or area estimates here.
use super::{Visibility, check_frame_clip, classify};
use crate::{
    SessionError, scene_labels::target, scene_surface::SceneSurface, terrain_source::problem,
};
use carto_core::{
    ArtId, ArtKind, LayerId, Project,
    art::terrain_frame::{TerrainRequirement, resolve},
    scene_view::ScenePose,
};
use carto_terrain::TerrainReadControl;
use uuid::Uuid;

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct VisibilityFailure {
    pub feature_id: Uuid,
    pub layer_id: LayerId,
    pub label_id: Option<Uuid>,
    pub key: String,
    pub status: Visibility,
}

/// Keep the author's order. A missing or masked feature still has a
/// stable target for repair. Only a fresh, unambiguous clear ray passes.
pub(crate) fn required_visibility(
    project: &Project,
    art: ArtId,
    pose: ScenePose,
    surface: &SceneSurface,
    control: &TerrainReadControl,
) -> Result<Vec<VisibilityFailure>, SessionError> {
    control
        .check_cancelled()
        .map_err(|_| SessionError::Cancelled)?;
    let stale = || {
        problem(
            "/art_id",
            "source_changed",
            "Prepare the current frame and scene before checking landmarks.",
        )
    };
    let kind = &project.art(art).ok_or_else(stale)?.kind;
    let ArtKind::TerrainFrame {
        scene_id,
        w,
        h,
        required_features,
        labels,
        ..
    } = kind
    else {
        return Err(stale());
    };
    let scene = project.scene(*scene_id).ok_or_else(stale)?;
    if surface.scene_id != scene_id.to_string()
        || surface.revision != project.revision
        || surface.generation != scene.surface.generation
        || resolve(project, kind).ok() != Some(pose)
    {
        return Err(stale());
    }
    let mut rows = Vec::with_capacity(required_features.len());
    if required_features.is_empty() {
        return Ok(rows);
    }
    let clipped = check_frame_clip(project, art, *w, *h).is_err();
    for item in required_features {
        control
            .check_cancelled()
            .map_err(|_| SessionError::Cancelled)?;
        let feature = scene.features.iter().find(|f| item.matches(*scene_id, f));
        let label_id = labels
            .iter()
            .find(|l| {
                !l.suppressed
                    && l.scene_id == item.scene_id
                    && l.feature_id == item.feature_id
                    && l.layer_id == item.layer_id
                    && l.key_column == item.key_column
                    && l.key == item.key
                    && l.geometry_hash == item.geometry_hash
                    && l.source_version == item.source_version
            })
            .map(|l| l.id);
        // Reuse the exact marker or interior polygon anchor from lettering
        // and comparison. Never infer a location from a key or a nearby cell.
        let point = feature
            .filter(|f| {
                !clipped && TerrainRequirement::eligible(f) && project.layer(f.layer).is_some()
            })
            .and_then(|f| target(surface, f));
        let status = match point {
            Some(point) if surface.stride == 1 => {
                classify(surface, pose, [*w, *h], &[point], control)?[0].status
            }
            _ => Visibility::Unknown,
        };
        if status != Visibility::Clear {
            rows.push(VisibilityFailure {
                feature_id: item.feature_id,
                layer_id: item.layer_id,
                label_id,
                key: item.key.clone(),
                status,
            });
        }
    }
    control
        .check_cancelled()
        .map_err(|_| SessionError::Cancelled)?;
    Ok(rows)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        Session, scene_compare::tests::fixture, scene_feature::SceneFeatureEdit,
        terrain::test_support::read_control, terrain_frame::TerrainFrameInfo,
    };

    fn grid(s: &Session, frame: &TerrainFrameInfo) -> SceneSurface {
        let mut surface = s
            .inspect_scene_surface(&frame.scene_id, None, s.revision())
            .unwrap();
        // A controlled flat valley on the genuine projected fixture grid.
        // One full north-south ridge lies east of both landmarks.
        surface.heights_m.fill(Some(77.5));
        surface.rgba.fill(255);
        for row in surface.heights_m.chunks_exact_mut(surface.width as usize) {
            row[10] = Some(110.);
        }
        surface
    }

    fn check(
        s: &Session,
        frame: &TerrainFrameInfo,
        surface: &SceneSurface,
    ) -> Vec<VisibilityFailure> {
        required_visibility(
            s.project(),
            s.existing_art(&frame.art_id).unwrap(),
            frame.pose.unwrap(),
            surface,
            &read_control(),
        )
        .unwrap()
    }

    #[test]
    fn required_features_block_behind_a_ridge_and_recover_on_a_local_camera_edit() {
        let (_dir, mut s, frame, ids) = fixture();
        assert!(check(&s, &frame, &grid(&s, &frame)).is_empty());
        let chosen = s
            .set_terrain_requirements(&frame.art_id, &ids[..1], frame.revision)
            .unwrap();
        assert_eq!(chosen.required_feature_ids, ids[..1]);
        let old = grid(&s, &chosen);
        let blocked = check(&s, &chosen, &old);
        assert_eq!(blocked.len(), 1);
        assert_eq!(blocked[0].feature_id.to_string(), ids[0]);
        assert_eq!(blocked[0].key, "Point");
        assert_eq!(blocked[0].status, Visibility::Occluded);
        let mut camera = frame.pose.unwrap().camera;
        camera.heading_deg = 90.;
        let turned = s
            .set_terrain_frame(
                &frame.art_id,
                &frame.scene_id,
                &frame.view_id,
                Some(camera),
                chosen.revision,
            )
            .unwrap();
        assert_eq!(turned.required_feature_ids, chosen.required_feature_ids);
        let art = s.existing_art(&frame.art_id).unwrap();
        assert!(
            required_visibility(
                s.project(),
                art,
                turned.pose.unwrap(),
                &old,
                &read_control()
            )
            .is_err()
        );
        let mut fresh = grid(&s, &turned);
        assert!(check(&s, &turned, &fresh).is_empty());
        assert!(
            required_visibility(
                s.project(),
                art,
                frame.pose.unwrap(),
                &fresh,
                &read_control()
            )
            .is_err()
        );
        for pixel in fresh.rgba.chunks_exact_mut(4) {
            pixel[3] = 0;
        }
        assert_eq!(check(&s, &turned, &fresh)[0].status, Visibility::Outside);
        fresh.rgba.fill(255);
        fresh.heights_m.fill(None);
        assert_eq!(check(&s, &turned, &fresh)[0].status, Visibility::Unknown);
        let c = read_control();
        c.cancel();
        assert!(matches!(
            required_visibility(s.project(), art, turned.pose.unwrap(), &fresh, &c),
            Err(SessionError::Cancelled)
        ));
    }

    #[test]
    fn requirements_are_revision_checked_and_clear_without_a_live_target() {
        let (_dir, mut s, frame, ids) = fixture();
        let id = &frame.art_id;
        let revision = frame.revision;
        for invalid in [
            vec!["invalid".into()],
            vec![ids[0].clone(); 2],
            vec![ids[0].clone(); 9],
        ] {
            assert!(s.set_terrain_requirements(id, &invalid, revision).is_err());
        }
        assert_eq!(s.revision(), revision);
        let chosen = s.set_terrain_requirements(id, &ids, revision).unwrap();
        assert!(s.set_terrain_requirements(id, &[], revision).is_err());
        assert_eq!(
            s.set_terrain_requirements(id, &ids, chosen.revision)
                .unwrap(),
            chosen
        );
        s.edit_scene_feature(
            &frame.scene_id,
            SceneFeatureEdit::Visible {
                feature_id: ids[0].clone(),
                visible: false,
            },
            s.revision(),
        )
        .unwrap();
        let hidden = grid(&s, &frame);
        let rows = check(&s, &frame, &hidden);
        assert_eq!(rows[0].feature_id.to_string(), ids[0]);
        assert_eq!(rows[0].status, Visibility::Unknown);
        assert!(s.set_terrain_requirements(id, &ids, s.revision()).is_err());
        let cleared = s.set_terrain_requirements(id, &[], s.revision()).unwrap();
        assert!(cleared.required_feature_ids.is_empty());
        s.undo().unwrap();
        assert_eq!(s.terrain_frame(id).unwrap().required_feature_ids, ids);
        s.set_art_locked(id, true).unwrap();
        assert!(s.set_terrain_requirements(id, &[], s.revision()).is_err());
    }

    /// `art.terrain_frame.set_requirements` through dispatch is the session
    /// call: the same frame information at one reviewed revision, one Undo
    /// step, and no change to the camera or the link.
    #[test]
    fn requirements_row_matches_the_session_and_undoes_as_one_step() {
        use crate::invoke::{InvokeRequest, Outcome};
        use serde_json::json;
        let (_dir, mut s, frame, ids) = fixture();
        let revision = s.revision();
        let mut before = s.project().clone();
        let run = s.begin_agent_run(&s.document_id().to_string()).unwrap();
        let call = |feature_ids: &[String], expected: u64| {
            InvokeRequest::new(
                "art.terrain_frame.set_requirements",
                json!({"art_id":frame.art_id,"feature_ids":feature_ids,"expected_revision":expected}),
            )
        };
        let answer = s.invoke_agent_controlled(&run, call(&ids[..1], revision));
        let Outcome::Success {
            result,
            revision: after,
            ..
        } = answer
        else {
            panic!("{answer:?}")
        };
        assert_eq!(after, revision + 1);
        let chosen = s.terrain_frame(&frame.art_id).unwrap();
        assert_eq!(result, json!(chosen));
        assert_eq!(chosen.required_feature_ids, ids[..1]);
        assert_eq!(chosen.pose, frame.pose);
        assert_eq!(chosen.view_id, frame.view_id);
        // The reviewed revision is spent. A malformed brief, or more than
        // eight landmarks, is refused without another history step.
        let stale = s.invoke_agent_controlled(&run, call(&ids, revision));
        assert!(matches!(stale, Outcome::StaleRevision { .. }), "{stale:?}");
        for invalid in [vec!["invalid".to_owned()], vec![ids[0].clone(); 9]] {
            let refused = s.invoke_agent_controlled(&run, call(&invalid, after));
            let Outcome::ValidationError { errors } = refused else {
                panic!("{refused:?}")
            };
            assert_eq!(
                (errors[0].path.as_str(), errors[0].code.as_str()),
                ("/feature_ids", "invalid")
            );
        }
        // The same brief again commits nothing.
        let same = s.invoke_agent_controlled(&run, call(&ids[..1], after));
        assert!(
            matches!(same, Outcome::Unchanged { revision } if revision == after),
            "{same:?}"
        );
        assert_eq!(s.revision(), after);
        assert_eq!(
            s.terrain_frame(&frame.art_id).unwrap().required_feature_ids,
            ids[..1]
        );
        s.undo().unwrap();
        before.revision += 2;
        assert_eq!(s.project(), &before);
    }
}
