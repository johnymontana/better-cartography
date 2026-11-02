//! Clipping groups of page artwork (#879): make a group a clipping group,
//! its other children drawn only inside one child's outline, and release
//! it, each one undo step through `carto_core::command::SetGroupClip`. One
//! engine model for the CLI (`carto art clip make|release`), the FFI
//! (`Engine.art_clip_make`, `art_clip_release`) and the `art.clip.add` and
//! `art.clip.remove` rows; the rules are `carto_core::art::mask`'s.
//!
//! The clip child stays in the group, editable, with its appearance kept:
//! a release draws it again as it was. While it clips it cannot be removed
//! or taken out of the group (`check_not_clipping`); ungrouping keeps it,
//! drawn again, with the others.

use carto_core::art::mask::{MAX_CLIP_DEPTH, can_clip, clip_depth};
use carto_core::art::{ArtId, ArtKind, ArtNode};
use carto_core::command::SetGroupClip;

use crate::{ArtRecord, Session, SessionError, ValidationProblem};

fn range(path: &str, message: impl Into<String>) -> SessionError {
    SessionError::Validation(vec![ValidationProblem {
        path: path.into(),
        code: "range".into(),
        message: message.into(),
    }])
}

impl Session {
    /// The group `art_id` names: its id, children and clip, refused at
    /// `/art_id` for another kind.
    fn clip_group(&self, art_id: &str) -> Result<(ArtId, &[ArtNode], Option<ArtId>), SessionError> {
        let id = self.art_get(art_id)?.node.id;
        let node = self
            .project
            .art(id)
            .ok_or_else(|| SessionError::ArtNotFound(art_id.to_string()))?;
        match &node.kind {
            ArtKind::Group { children, clip, .. } => Ok((id, children, *clip)),
            kind => Err(range(
                "/art_id",
                format!(
                    "artwork “{}” is a {}, not a group; group the artwork to clip first",
                    node.name,
                    kind.noun()
                ),
            )),
        }
    }

    /// Clip group `art_id` by its child `by` (a rectangle or path directly
    /// in it; the topmost child when `None`), as one undo step ("Clip
    /// “Group 1”"): the group's other children draw only inside that
    /// child's outline, which itself is not drawn. Returns the group's
    /// record, whose bounds are the clip's. No step when it is already
    /// clipped by that child; a group clipped by another child is clipped
    /// by this one instead. Refused, with nothing changed, when a node is
    /// missing, the group is locked or in a locked group, `by` is not a
    /// rectangle or path directly in the group, or clipping groups would
    /// nest more than `MAX_CLIP_DEPTH` deep.
    pub fn art_clip_make(
        &mut self,
        art_id: &str,
        by: Option<&str>,
    ) -> Result<ArtRecord, SessionError> {
        let (id, children, clip) = self.clip_group(art_id)?;
        self.check_art_unlocked(id)?;
        let group_name = self
            .project
            .art(id)
            .map_or(String::new(), |n| n.name.clone());
        let by_node = match by {
            Some(by) => {
                let by_id = self.art_get(by)?.node.id;
                children.iter().find(|c| c.id == by_id).ok_or_else(|| {
                    let name = self.project.art(by_id).map_or("", |n| n.name.as_str());
                    let message = format!(
                        "“{name}” is not directly in “{group_name}”; only an item of the \
                         group clips it"
                    );
                    range("/by", message)
                })?
            }
            None => children.last().ok_or_else(|| {
                range(
                    "/art_id",
                    format!("“{group_name}” is empty; there is nothing to clip"),
                )
            })?,
        };
        if !can_clip(by_node) {
            let which = match by {
                Some(_) => format!("“{}”", by_node.name),
                None => format!("the topmost item, “{}”,", by_node.name),
            };
            return Err(range(
                "/by",
                format!(
                    "{which} is a {}; only a closed parametric shape or a path clips",
                    by_node.kind.noun()
                ),
            ));
        }
        let by_id = by_node.id;
        if clip == Some(by_id) {
            return self.art_record(id);
        }
        // The mask child (#882) masks; it cannot clip too.
        let masked = self
            .project
            .art(id)
            .and_then(carto_core::art::mask::mask_of);
        if masked.map(|m| m.by) == Some(by_id) {
            return Err(range(
                "/by",
                format!(
                    "“{}” is the mask of “{group_name}”; release the mask first",
                    by_node.name
                ),
            ));
        }
        // Clipping and masked groups nest at most MAX_CLIP_DEPTH deep,
        // counting the clip and mask layers of the groups this one is in
        // and its own mask (#882).
        let above = self.layers_above(id);
        let below = children.iter().map(clip_depth).max().unwrap_or(0);
        let depth = above + 1 + usize::from(masked.is_some()) + below;
        if depth > MAX_CLIP_DEPTH {
            return Err(range(
                "/art_id",
                format!(
                    "clipping and masked groups would nest {depth} deep; at most \
                     {MAX_CLIP_DEPTH} may be inside one another"
                ),
            ));
        }
        self.execute_art_command(Box::new(SetGroupClip::new(id, clip, Some(by_id))))?;
        self.art_record(id)
    }

    /// Release group `art_id`'s clip as one undo step ("Release clip of
    /// “Group 1”"): every child draws again, the clip child with its own
    /// appearance, as before the clip. Returns the group's record. No step
    /// when it has no clip. Refused, with nothing changed, when the node is
    /// missing or not a group, or the group is locked or in a locked group.
    pub fn art_clip_release(&mut self, art_id: &str) -> Result<ArtRecord, SessionError> {
        let (id, _, clip) = self.clip_group(art_id)?;
        self.check_art_unlocked(id)?;
        if clip.is_none() {
            return self.art_record(id);
        }
        self.execute_art_command(Box::new(SetGroupClip::new(id, clip, None)))?;
        self.art_record(id)
    }

    /// Refuse taking artwork `id` out of the group it clips, reported at
    /// `path` (#879): "“Ellipse” is the clipping path of “Group 1”; release
    /// the clip first".
    pub(crate) fn check_not_clipping(&self, id: ArtId, path: &str) -> Result<(), SessionError> {
        self.project
            .check_not_clipping(id)
            .map_err(|message| range(path, message))
    }
}

#[cfg(test)]
mod tests;
