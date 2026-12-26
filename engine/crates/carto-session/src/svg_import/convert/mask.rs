//! Keep the mask artwork in the imported group. SVG's mask region clips
//! the mask itself, independently of a clip-path on the painted content.
use super::{ArtKind, ArtNode, Converter, MAX_CLIP_DEPTH, SvgStatus, art_name};
use carto_core::art::{GroupMask, MaskKind};

/// The page writer implements an alpha mask as a luminance mask whose
/// single filter turns all source RGB white, preserving alpha. Look for the
/// actual operation, not an id prefix supplied by an arbitrary file.
fn alpha_source(root: &usvg::Group) -> Option<&usvg::Group> {
    let [usvg::Node::Group(group)] = root.children() else {
        return None;
    };
    if !group.transform().is_identity()
        || group.opacity().get() != 1.
        || group.mask().is_some()
        || group.clip_path().is_some()
        || group.blend_mode() != usvg::BlendMode::Normal
    {
        return None;
    }
    let [filter] = group.filters() else {
        return None;
    };
    let [primitive] = filter.primitives() else {
        return None;
    };
    let usvg::filter::Kind::ColorMatrix(matrix) = primitive.kind() else {
        return None;
    };
    let usvg::filter::ColorMatrixKind::Matrix(values) = matrix.kind() else {
        return None;
    };
    let white = [
        0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0., 0., 0., 1., 0.,
    ];
    (values.as_slice() == white).then_some(group)
}

impl Converter<'_> {
    pub(super) fn mask(&mut self, mask: &usvg::Mask, depth: usize) -> Option<(ArtNode, GroupMask)> {
        if mask.mask().is_some() {
            return None;
        }
        let (root, kind) = match mask.kind() {
            usvg::MaskType::Alpha => (mask.root(), MaskKind::Alpha),
            usvg::MaskType::Luminance => match alpha_source(mask.root()) {
                Some(group) => (group, MaskKind::Alpha),
                None => (mask.root(), MaskKind::Luminance),
            },
        };
        let rect = mask.rect();
        let ink = root.stroke_bounding_box();
        let crop = rect.left() > ink.left()
            || rect.top() > ink.top()
            || rect.right() < ink.right()
            || rect.bottom() < ink.bottom();
        let inner_depth = depth + 1 + usize::from(crop);
        if inner_depth > MAX_CLIP_DEPTH {
            return None;
        }
        let before = self.unsupported.len();
        let mut children = self.children(root, inner_depth);
        if children.is_empty() {
            return None;
        }
        let clip = crop.then(|| {
            let mut region = ArtNode::new(
                "Mask region",
                ArtKind::Rect {
                    w: rect.width().into(),
                    h: rect.height().into(),
                    corner: 0.,
                },
            );
            region.transform[4] = rect.x().into();
            region.transform[5] = rect.y().into();
            let id = region.id;
            children.push(region);
            id
        });
        let name = self
            .source(mask.id())
            .and_then(|s| s.svg_id.as_deref())
            .map_or_else(|| "Mask".to_owned(), |s| art_name(s, "Mask"));
        let node = ArtNode::new(
            name,
            ArtKind::Group {
                children,
                clip,
                mask: None,
            },
        );
        let status = if self.unsupported.len() == before {
            SvgStatus::Editable
        } else {
            SvgStatus::Partial
        };
        self.supported.push(self.entry(
            mask.id(),
            "mask",
            status,
            "mask",
            format!("{kind:?} mask, editable with its contents."),
            None,
        ));
        let binding = GroupMask::new(node.id, kind, false);
        Some((node, binding))
    }
}
