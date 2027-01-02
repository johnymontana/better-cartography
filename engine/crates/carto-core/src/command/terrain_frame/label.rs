//! Exactly one page command for a label edit or detachment. Neither the
//! source feature nor another placement of its view is a write target.
use super::{
    ArtId, ArtKind, ChangeFacet, ChangeSet, Command, CommandError, Project, check_lock,
    terrain_frame,
};
use crate::{
    art::{
        Appearance, ArtNode, FontSpec, PageId, Paint, TextAlign, TextFrame, apply_transform,
        terrain_frame::{LABEL_INK, LABEL_SIZE_PT, LABEL_WEIGHT, TerrainLabel},
    },
    command::AddArt,
    scene_feature::{SceneHeight, SceneRole},
};
use uuid::Uuid;

#[derive(Debug)]
pub struct SetTerrainLabel {
    id: ArtId,
    before: ArtKind,
    after: ArtKind,
    context: Context,
    detached: Option<AddArt>,
    label: &'static str,
}

#[derive(Debug, PartialEq)]
struct Context {
    page: PageId,
    world: [f64; 6],
    scene_revision: Option<u64>,
}

fn frame(project: &Project, id: ArtId) -> Result<(&ArtKind, Context), String> {
    check_lock(project, id)?;
    let missing = "Choose a terrain frame.";
    let kind = &project.art(id).ok_or(missing)?.kind;
    let ArtKind::TerrainFrame {
        scene_id, view_id, ..
    } = kind
    else {
        return Err(missing.into());
    };
    let scene = project.scene(*scene_id);
    if let Some(view) = scene
        .and_then(|s| s.views.as_ref())
        .and_then(|v| v.get(*view_id))
        && view.locked
    {
        return Err(format!(
            "Unlock saved view “{}” before editing terrain lettering.",
            view.name
        ));
    }
    Ok((
        kind,
        Context {
            page: project.art_location(id).ok_or(missing)?.page,
            world: project.world_transform(id).ok_or(missing)?,
            scene_revision: scene.map(|s| s.revision),
        },
    ))
}

fn check_binding(
    project: &Project,
    kind: &ArtKind,
    old: Option<&TerrainLabel>,
    next: &TerrainLabel,
) -> Result<(), String> {
    let ArtKind::TerrainFrame { scene_id, w, h, .. } = kind else {
        return Err("Choose a terrain frame.".into());
    };
    let relinked = old.is_none_or(|prior| {
        prior.scene_id != next.scene_id
            || prior.feature_id != next.feature_id
            || prior.layer_id != next.layer_id
            || prior.key != next.key
            || prior.key_column != next.key_column
            || prior.geometry_hash != next.geometry_hash
            || prior.source_version != next.source_version
            || prior.anchor_m != next.anchor_m
    });
    let approval = next.reviewed_pose.is_some()
        && old.is_none_or(|prior| {
            prior.reviewed_pose != next.reviewed_pose
                || prior.approved_anchor_pt != next.approved_anchor_pt
                || prior.reviewed_size_pt != next.reviewed_size_pt
                || prior.reviewed_generation != next.reviewed_generation
        });
    // Reset, suppress or edit the existing text even if the target is
    // unavailable. Never silently turn an old approval into a new one.
    if !relinked && !approval {
        return Ok(());
    }
    if relinked && old.is_some() && next.reviewed_pose.is_some() {
        return Err("Relink the label first, then review its new leader endpoint.".into());
    }
    let pose = terrain_frame::resolve(project, kind)?;
    let scene = project.scene(*scene_id).ok_or("The scene is missing.")?;
    if next.scene_id != *scene_id
        || !scene.features.iter().any(|f| {
            next.matches_feature(f)
                && f.visible
                && !f.suppressed
                && f.height == SceneHeight::Ground
                && matches!(f.role, SceneRole::Marker | SceneRole::Area)
        })
        || project.layer(next.layer_id).is_none()
    {
        return Err("Choose the exact visible ground point or area in this scene.".into());
    }
    if next.reviewed_generation != scene.surface.generation
        || (approval && !next.approved(*scene_id, pose, [*w, *h], &scene.surface.generation))
    {
        return Err("The terrain or camera changed. Review the new label endpoint.".into());
    }
    Ok(())
}

impl SetTerrainLabel {
    /// A session provides a geometry-checked anchor. Updating a label keeps
    /// its frame-local UUID, including through an explicit feature relink.
    pub fn prepare(
        project: &Project,
        id: ArtId,
        label: TerrainLabel,
    ) -> Result<Option<Self>, String> {
        let (before, context) = frame(project, id)?;
        let mut after = before.clone();
        let ArtKind::TerrainFrame { labels, .. } = &mut after else {
            return Err("Choose a terrain frame.".into());
        };
        let existing = labels.iter_mut().find(|l| l.id == label.id);
        if existing.as_deref() == Some(&label) {
            return Ok(None);
        }
        check_binding(project, before, existing.as_deref(), &label)?;
        let name = if let Some(old) = existing {
            *old = label;
            "Edit Terrain Label"
        } else {
            labels.push(label);
            "Add Terrain Label"
        };
        after.validate()?;
        Ok(Some(Self {
            id,
            before: before.clone(),
            after,
            context,
            detached: None,
            label: name,
        }))
    }

    /// Keep an upright, editable point-text object at the composed page
    /// baseline. Point text supports one ink; the frame's leader and halo
    /// are not independent source artwork.
    pub fn detach(
        project: &Project,
        id: ArtId,
        label_id: Uuid,
        baseline_pt: [f64; 2],
    ) -> Result<Self, String> {
        let (before, context) = frame(project, id)?;
        let mut after = before.clone();
        let ArtKind::TerrainFrame { labels, .. } = &mut after else {
            return Err("Choose a terrain frame.".into());
        };
        let i = labels
            .iter()
            .position(|l| l.id == label_id)
            .ok_or("Terrain label not found.")?;
        let label = labels.remove(i);
        let baseline = if label.pinned {
            label.baseline_pt.ok_or("Missing pinned baseline.")?
        } else {
            baseline_pt
        };
        let mut font = FontSpec::new("Helvetica", LABEL_SIZE_PT);
        font.weight = LABEL_WEIGHT;
        let mut node = ArtNode::new(
            "Detached Terrain Label",
            ArtKind::Text {
                content: label.text,
                font,
                align: TextAlign::Left,
                tracking_pt: 0.,
                anchor: apply_transform(&context.world, baseline),
                frame: TextFrame::Point,
                paragraph_style: None,
                overrides: vec![],
                runs: vec![],
                leading_pt: None,
                space_before_pt: 0.,
                space_after_pt: 0.,
                indent_pt: 0.,
            },
        );
        node.appearance = Appearance::fill(Paint::solid(LABEL_INK));
        node.validate()?;
        let detached = Some(AddArt {
            page: context.page,
            node,
            index: None,
        });
        Ok(Self {
            id,
            before: before.clone(),
            after,
            context,
            detached,
            label: "Detach Terrain Label",
        })
    }

    pub fn detached_id(&self) -> Option<ArtId> {
        self.detached.as_ref().map(|add| add.node.id)
    }
}

impl Command for SetTerrainLabel {
    fn changes(&self) -> ChangeSet {
        ChangeSet::document(ChangeFacet::Page)
    }
    fn label(&self) -> String {
        self.label.into()
    }
    fn apply(&mut self, project: &mut Project) -> Result<(), CommandError> {
        let (current, context) = frame(project, self.id).map_err(CommandError::Other)?;
        if current != &self.before || context != self.context {
            return Err(CommandError::Other(
                "The frame or scene changed. Review the label again.".into(),
            ));
        }
        if let Some(add) = &mut self.detached {
            add.apply(project)?;
        }
        // Adding a distinct top-level node cannot remove the checked frame.
        project
            .art_mut(self.id)
            .expect("checked frame")
            .kind
            .clone_from(&self.after);
        project.refresh_schema_version();
        Ok(())
    }
    fn revert(&mut self, project: &mut Project) -> Result<(), CommandError> {
        if project.art(self.id).map(|n| &n.kind) != Some(&self.after)
            || self
                .detached
                .as_ref()
                .is_some_and(|add| project.art(add.node.id) != Some(&add.node))
        {
            return Err(CommandError::Other(
                "The terrain label or detached text changed.".into(),
            ));
        }
        if let Some(add) = &mut self.detached {
            add.revert(project)?;
        }
        project
            .art_mut(self.id)
            .expect("checked frame")
            .kind
            .clone_from(&self.before);
        project.refresh_schema_version();
        Ok(())
    }
}
