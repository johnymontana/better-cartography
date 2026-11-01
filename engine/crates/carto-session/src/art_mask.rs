//! Opacity and luminance masks of page artwork (#882): make a group a
//! masked group, its other children drawn through one child's luminance or
//! alpha (inverted, or not clipping, on request), change the mask's kind,
//! inversion or clipping, and
//! release it, each one undo step through
//! `carto_core::command::SetGroupMask`. One engine model for the CLI
//! (`carto art mask make|set|release`), the FFI (`Engine.art_mask_make`,
//! `art_mask_set`, `art_mask_release`) and the `art.mask.add`,
//! `art.mask.set` and `art.mask.remove` rows; the rules are
//! `carto_core::art::mask`'s.
//!
//! The mask child stays in the group, editable (in isolation it is hit as
//! any child), with its appearance kept: a release draws it again as it
//! was. While it masks it cannot be removed, taken out of the group or be
//! the group's clip; ungrouping keeps it, drawn again, with the others.

use carto_core::art::mask::{MAX_CLIP_DEPTH, MaskKind, can_mask, clip_depth};
use carto_core::art::{ArtId, ArtKind, ArtNode, GroupMask};
use carto_core::command::SetGroupMask;

use crate::{ArtRecord, Session, SessionError, ValidationProblem};

fn range(path: &str, message: impl Into<String>) -> SessionError {
    SessionError::Validation(vec![ValidationProblem {
        path: path.into(),
        code: "range".into(),
        message: message.into(),
    }])
}

/// A group of artwork as a mask edit sees it.
struct MaskGroup<'a> {
    id: ArtId,
    name: &'a str,
    children: &'a [ArtNode],
    clip: Option<ArtId>,
    mask: Option<GroupMask>,
}

/// Refuse an alpha mask that does not clip, at `/clip`: over an opaque
/// backdrop it would keep everything (`carto_core::art::mask`).
fn check_clips(mask: &GroupMask) -> Result<(), SessionError> {
    if mask.kind == MaskKind::Alpha && !mask.clip {
        return Err(range(
            "/clip",
            "an alpha mask always clips: over an opaque backdrop it would keep everything; \
             use a luminance mask",
        ));
    }
    Ok(())
}

impl Session {
    /// The group `art_id` names, refused at `/art_id` for another kind.
    fn mask_group(&self, art_id: &str) -> Result<MaskGroup<'_>, SessionError> {
        let id = self.art_get(art_id)?.node.id;
        let node = self
            .project
            .art(id)
            .ok_or_else(|| SessionError::ArtNotFound(art_id.to_string()))?;
        match &node.kind {
            ArtKind::Group {
                children,
                clip,
                mask,
            } => Ok(MaskGroup {
                id,
                name: &node.name,
                children,
                clip: *clip,
                mask: *mask,
            }),
            kind => Err(range(
                "/art_id",
                format!(
                    "artwork “{}” is a {}, not a group; group the artwork to mask first",
                    node.name,
                    kind.noun()
                ),
            )),
        }
    }

    /// How many clip and mask layers the groups artwork `id` is in add up
    /// to (#879, #882): what nests above a group's own.
    pub(crate) fn layers_above(&self, id: ArtId) -> usize {
        self.project.art_chain(id).map_or(0, |chain| {
            chain[..chain.len() - 1]
                .iter()
                .map(|n| match &n.kind {
                    ArtKind::Group { clip, mask, .. } => {
                        usize::from(clip.is_some()) + usize::from(mask.is_some())
                    }
                    _ => 0,
                })
                .sum()
        })
    }

    /// Mask group `art_id` by its child `by` (any item directly in it but a
    /// map frame, a scale bar or a group holding one; the topmost child
    /// when `None`):
    /// its `kind` (luminance: white keeps, black hides; or alpha), inverted
    /// when `invert`, modulates the group's other children, and the child
    /// itself is not drawn. With `clip` (Illustrator's “Clip”) what the
    /// mask does not cover is hidden; without, a luminance mask keeps it
    /// (an alpha mask always clips). One undo step ("Mask “Group 1”");
    /// returns the group's record. No step when the group already has that
    /// mask; a group masked otherwise is masked this way instead ("Change
    /// mask of …"). Refused, with nothing changed, when a node is missing,
    /// the group is locked or in a locked group, `by` is not directly in
    /// the group (the group itself, an ancestor or a node elsewhere: no
    /// mask contains the group it masks), is or holds a map frame or a
    /// scale bar, or is the group's clip, an alpha mask does not clip, or
    /// clipping and masked groups would nest more than `MAX_CLIP_DEPTH`
    /// deep.
    pub fn art_mask_make(
        &mut self,
        art_id: &str,
        by: Option<&str>,
        kind: MaskKind,
        invert: bool,
        clip: bool,
    ) -> Result<ArtRecord, SessionError> {
        let group = self.mask_group(art_id)?;
        let (id, current) = (group.id, group.mask);
        self.check_art_unlocked(id)?;
        let by_node = match by {
            Some(by) => {
                let by_id = self.art_get(by)?.node.id;
                group
                    .children
                    .iter()
                    .find(|c| c.id == by_id)
                    .ok_or_else(|| {
                        let name = self.project.art(by_id).map_or("", |n| n.name.as_str());
                        range(
                            "/by",
                            format!(
                                "“{name}” is not directly in “{}”; only an item of the group \
                                 masks it",
                                group.name
                            ),
                        )
                    })?
            }
            None => group.children.last().ok_or_else(|| {
                range(
                    "/art_id",
                    format!("“{}” is empty; there is nothing to mask", group.name),
                )
            })?,
        };
        let which = match by {
            Some(_) => format!("“{}”", by_node.name),
            None => format!("the topmost item, “{}”,", by_node.name),
        };
        if !can_mask(by_node) {
            return Err(range(
                "/by",
                format!(
                    "{which} is or holds a map frame or a scale bar; a map frame cannot mask, \
                     nor a scale bar"
                ),
            ));
        }
        if group.clip == Some(by_node.id) {
            return Err(range(
                "/by",
                format!(
                    "{which} clips “{}”; release the clip or mask by another item",
                    group.name
                ),
            ));
        }
        let mask = GroupMask {
            clip,
            ..GroupMask::new(by_node.id, kind, invert)
        };
        check_clips(&mask)?;
        if current == Some(mask) {
            return self.art_record(id);
        }
        // Clipping and masked groups nest at most MAX_CLIP_DEPTH deep,
        // counting the layers of the groups this one is in.
        let below = group.children.iter().map(clip_depth).max().unwrap_or(0);
        let depth = self.layers_above(id) + usize::from(group.clip.is_some()) + 1 + below;
        if depth > MAX_CLIP_DEPTH {
            return Err(range(
                "/art_id",
                format!(
                    "clipping and masked groups would nest {depth} deep; at most \
                     {MAX_CLIP_DEPTH} may be inside one another"
                ),
            ));
        }
        self.execute_art_command(Box::new(SetGroupMask::new(id, current, Some(mask))))?;
        self.art_record(id)
    }

    /// Change group `art_id`'s mask: its `kind`, whether it is inverted and
    /// whether it clips, each kept when `None`, as one undo step ("Change
    /// mask of “Group 1”"). Returns the group's record. No step when
    /// nothing changes. Refused, with nothing changed, when the node is
    /// missing or not a group, it is locked or in a locked group, it has no
    /// mask, or the result is an alpha mask that does not clip.
    pub fn art_mask_set(
        &mut self,
        art_id: &str,
        kind: Option<MaskKind>,
        invert: Option<bool>,
        clip: Option<bool>,
    ) -> Result<ArtRecord, SessionError> {
        let group = self.mask_group(art_id)?;
        let (id, current) = (group.id, group.mask);
        self.check_art_unlocked(id)?;
        let Some(before) = current else {
            return Err(range(
                "/art_id",
                format!("“{}” has no mask; make one first", group.name),
            ));
        };
        let after = GroupMask {
            kind: kind.unwrap_or(before.kind),
            invert: invert.unwrap_or(before.invert),
            clip: clip.unwrap_or(before.clip),
            ..before
        };
        check_clips(&after)?;
        if after == before {
            return self.art_record(id);
        }
        self.execute_art_command(Box::new(SetGroupMask::new(id, current, Some(after))))?;
        self.art_record(id)
    }

    /// Release group `art_id`'s mask as one undo step ("Release mask of
    /// “Group 1”"): every child draws again, the mask child with its own
    /// appearance, as before the mask. Returns the group's record. No step
    /// when it has no mask. Refused, with nothing changed, when the node is
    /// missing or not a group, or the group is locked or in a locked group.
    pub fn art_mask_release(&mut self, art_id: &str) -> Result<ArtRecord, SessionError> {
        let group = self.mask_group(art_id)?;
        let (id, current) = (group.id, group.mask);
        self.check_art_unlocked(id)?;
        if current.is_none() {
            return self.art_record(id);
        }
        self.execute_art_command(Box::new(SetGroupMask::new(id, current, None)))?;
        self.art_record(id)
    }
}

#[cfg(test)]
mod tests;
