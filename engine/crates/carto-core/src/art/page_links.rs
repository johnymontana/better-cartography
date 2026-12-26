//! References between page items. A path label or piece of furniture targets a
//! path or map frame; a group owns its clip and mask children directly.
use crate::feature_override::FeatureScope;
use crate::{Layer, LayerId, Project};
use serde::Serialize;
use std::collections::{BTreeMap, HashMap};

use super::{ArtId, ArtKind, ArtNode, AttributionScope, Page, PageId, TextFrame, group};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PageLinkKind {
    Frame,
    Path,
}

impl PageLinkKind {
    pub fn accepts(self, kind: &ArtKind) -> bool {
        matches!(
            (self, kind),
            (Self::Frame, ArtKind::Frame { .. }) | (Self::Path, ArtKind::Path { .. })
        )
    }
}

impl ArtKind {
    pub fn page_link(&self) -> Option<(PageLinkKind, ArtId)> {
        match self {
            Self::Text {
                frame: TextFrame::OnPath { path, .. },
                ..
            } => Some((PageLinkKind::Path, *path)),
            Self::Attribution {
                scope: AttributionScope::Frame { id },
                ..
            } => Some((PageLinkKind::Frame, *id)),
            _ => self.linked_frame().map(|id| (PageLinkKind::Frame, id)),
        }
    }

    /// Change only the reference, preserving the typography, ink and geometry.
    pub fn page_link_mut(&mut self) -> Option<&mut ArtId> {
        match self {
            Self::ScaleBar { frame, .. }
            | Self::Legend { frame, .. }
            | Self::NorthArrow { frame, .. } => Some(frame),
            Self::Attribution {
                scope: AttributionScope::Frame { id },
                ..
            } => Some(id),
            Self::Text {
                frame: TextFrame::OnPath { path, .. },
                ..
            } => Some(path),
            _ => None,
        }
    }
}

#[cfg(test)]
mod indicator_tests {
    use super::*;
    use crate::art::{FrameView, frame::ExtentIndicator};
    use crate::command::{ArtPatch, History, SetArt};

    fn link(to: ArtId) -> ArtPatch {
        ArtPatch {
            extent_indicators: Some(vec![ExtentIndicator {
                of: to,
                style: Default::default(),
            }]),
            ..Default::default()
        }
    }

    #[test]
    fn locator_links_are_local_acyclic_undoable_and_follow_page_copies() {
        let mut p = Project::new("Locator");
        let mut page = Page::new("Main", [600., 450.]);
        for name in ["Main", "Region", "World"] {
            page.items.push(ArtNode::new(
                name,
                ArtKind::Frame {
                    w: 180.,
                    h: 120.,
                    clip: true,
                    view: FrameView::fixed([0., 0.], 1e7),
                },
            ));
        }
        let [main, region, world] = [0, 1, 2].map(|n| page.items[n].id);
        p.pages.push(page);
        let mut h = History::new();
        h.execute(&mut p, Box::new(SetArt::new(region, link(main))))
            .unwrap();
        assert_eq!(p.schema_version, crate::project::INDICATOR_SCHEMA_VERSION);
        h.undo(&mut p).unwrap();
        assert_eq!(p.schema_version, crate::BASE_SCHEMA_VERSION);
        h.redo(&mut p).unwrap();
        h.execute(&mut p, Box::new(SetArt::new(world, link(region))))
            .unwrap();
        let before = p.clone();
        for target in [main, region, world, ArtId::new()] {
            assert!(
                h.execute(&mut p, Box::new(SetArt::new(main, link(target))))
                    .is_err()
            );
            assert_eq!(p, before);
        }
        let (copy, ids) = p.pages[0].duplicate_with_links("Copy".into()).unwrap();
        let ArtKind::Frame { view, .. } = &copy.art(ids[&world]).unwrap().kind else {
            panic!()
        };
        assert_eq!(view.extent_indicators[0].of, ids[&region]);
        p.pages.push(copy);
        assert!(
            h.execute(&mut p, Box::new(SetArt::new(main, link(ids[&world]))))
                .is_err()
        );
        assert_eq!(
            Project::from_json(&serde_json::to_string(&p).unwrap()).unwrap(),
            p
        );
    }
}

/// Old files can contain a frame reference whose target was removed. Path text
/// explicitly outlives its path (#851). Both remain inspectable and repairable.
#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
pub struct MissingPageTarget {
    pub page: PageId,
    pub item: ArtId,
    pub name: String,
    pub target: ArtId,
    pub on_another_page: bool,
}

/// Ordinary furniture links terminate at a leaf on the same page. A locator
/// can itself be a source, so also check the frame graph without recursion.
pub fn validate_references(pages: &[Page]) -> Result<Vec<MissingPageTarget>, String> {
    let mut nodes = HashMap::new();
    let mut links = Vec::new();
    for page in pages {
        check_indicators(group::all_nodes(&page.items).into_iter())?;
        for node in group::all_nodes(&page.items) {
            nodes.insert(node.id, (page.id, node));
            if let ArtKind::Frame { view, .. } = &node.kind {
                for i in &view.extent_indicators {
                    links.push((page, node, PageLinkKind::Frame, i.of));
                }
            }
            if let Some((kind, target)) = node.kind.page_link() {
                links.push((page, node, kind, target));
            }
        }
    }
    let mut missing = Vec::new();
    for (page, node, kind, target) in links {
        let found = nodes.get(&target);
        if let Some((owner, other)) = found {
            if !kind.accepts(&other.kind) {
                return Err(format!(
                    "“{}” needs a {:?} on page “{}” (target {target})",
                    node.name, kind, page.name
                ));
            }
            if *owner == page.id {
                continue;
            }
        }
        // An unresolved legacy link can be inspected, retargeted or removed.
        missing.push(MissingPageTarget {
            page: page.id,
            item: node.id,
            name: node.name.clone(),
            target,
            on_another_page: found.is_some(),
        });
    }
    Ok(missing)
}

fn check_indicators<'a>(nodes: impl Iterator<Item = &'a ArtNode>) -> Result<(), String> {
    let frames: HashMap<_, _> = nodes
        .filter_map(|n| match &n.kind {
            ArtKind::Frame { view, .. } => Some((n.id, &view.extent_indicators)),
            _ => None,
        })
        .collect();
    let mut incoming = HashMap::new();
    for list in frames.values() {
        for i in *list {
            if frames.contains_key(&i.of) {
                *incoming.entry(i.of).or_insert(0usize) += 1;
            }
        }
    }
    let mut stack: Vec<_> = frames
        .keys()
        .filter(|id| !incoming.contains_key(*id))
        .copied()
        .collect();
    let mut visited = 0;
    while let Some(id) = stack.pop() {
        visited += 1;
        for i in frames[&id] {
            if let Some(count) = incoming.get_mut(&i.of) {
                *count -= 1;
                if *count == 0 {
                    stack.push(i.of);
                }
            }
        }
    }
    if visited != frames.len() {
        return Err(
            "An extent indicator cannot point back to its own frame, even through other frames."
                .into(),
        );
    }
    Ok(())
}

impl Page {
    /// Validate new links before they become part of the published graph.
    /// A group may point to another item in the same incoming subtree.
    pub(crate) fn check_new_links(&self, incoming: &ArtNode) -> Result<(), String> {
        let nodes = group::all_nodes(std::slice::from_ref(incoming));
        if nodes.iter().any(
            |n| matches!(&n.kind, ArtKind::Frame{view,..} if !view.extent_indicators.is_empty()),
        ) {
            let existing = group::all_nodes(&self.items);
            let available: std::collections::HashSet<_> = existing
                .iter()
                .chain(&nodes)
                .filter(|n| matches!(n.kind, ArtKind::Frame { .. }))
                .map(|n| n.id)
                .collect();
            for n in &nodes {
                if let ArtKind::Frame { view, .. } = &n.kind
                    && view
                        .extent_indicators
                        .iter()
                        .any(|i| !available.contains(&i.of))
                {
                    return Err("Choose a source frame on this page.".into());
                }
            }
            check_indicators(existing.into_iter().chain(nodes.iter().copied()))?;
        }
        if nodes.iter().all(|n| n.kind.page_link().is_none()) {
            return Ok(());
        }
        let targets: HashMap<_, _> = group::all_nodes(&self.items)
            .into_iter()
            .chain(nodes.iter().copied())
            .map(|n| (n.id, &n.kind))
            .collect();
        for node in &nodes {
            if let Some((kind, target)) = node.kind.page_link()
                && !targets
                    .get(&target)
                    .is_some_and(|other| kind.accepts(other))
            {
                return Err(format!(
                    "“{}” needs a {:?} on page “{}” (target {target})",
                    node.name, kind, self.name
                ));
            }
        }
        Ok(())
    }

    /// The returned map also keys frame-scoped representation edits stored on layers.
    pub fn duplicate_with_links(
        &self,
        name: String,
    ) -> Result<(Page, BTreeMap<ArtId, ArtId>), String> {
        self.duplicate_with_targets(name, None)
    }

    /// A clipboard selection may reference a frame or path left on the
    /// destination page. Only references inside the selection get new IDs.
    pub(crate) fn duplicate_with_targets(
        &self,
        name: String,
        destination: Option<&Page>,
    ) -> Result<(Page, BTreeMap<ArtId, ArtId>), String> {
        let original: BTreeMap<_, _> = group::all_nodes(&self.items)
            .into_iter()
            .map(|n| (n.id, n))
            .collect();
        for n in original.values() {
            if let ArtKind::Frame { view, .. } = &n.kind {
                for indicator in &view.extent_indicators {
                    if !original
                        .get(&indicator.of)
                        .copied()
                        .or_else(|| destination?.art(indicator.of))
                        .is_some_and(|node| matches!(node.kind, ArtKind::Frame { .. }))
                    {
                        return Err(format!(
                            "Include the source of the locator on “{}”.",
                            n.name
                        ));
                    }
                }
            }
            if let Some((kind, target)) = n.kind.page_link()
                && !original
                    .get(&target)
                    .copied()
                    .or_else(|| destination?.art(target))
                    .is_some_and(|node| kind.accepts(&node.kind))
            {
                return Err(format!(
                    "“{}” needs a {:?} on page “{}” before duplication (target {target})",
                    n.name, kind, self.name
                ));
            }
        }
        let ids = original.keys().map(|id| (*id, ArtId::new())).collect();
        fn rewrite(node: &mut ArtNode, ids: &BTreeMap<ArtId, ArtId>) {
            node.id = ids[&node.id];
            if let ArtKind::Frame { view, .. } = &mut node.kind {
                for indicator in &mut view.extent_indicators {
                    if let Some(id) = ids.get(&indicator.of) {
                        indicator.of = *id;
                    }
                }
            }
            // A copied snapshot follows the copy of its frame, when present.
            // Layer id, snapshot digest and source key remain historical.
            if let Some(source) = &mut node.provenance
                && let Some(frame) = ids.get(&source.frame)
            {
                source.frame = *frame;
            }
            if let Some(link) = node.kind.page_link_mut()
                && let Some(replacement) = ids.get(link)
            {
                *link = *replacement;
            }
            if let ArtKind::Group {
                children,
                clip,
                mask,
            } = &mut node.kind
            {
                if let Some(clip) = clip {
                    *clip = ids[clip];
                }
                if let Some(mask) = mask {
                    mask.by = ids[&mask.by];
                }
                for child in children {
                    rewrite(child, ids);
                }
            }
        }
        // Group child references have already been checked by validate(), including
        // their type and depth. Never index into a map supplied by the caller.
        self.validate()?;
        let mut copy = self.clone();
        copy.id = PageId::new();
        copy.name = name;
        for item in &mut copy.items {
            rewrite(item, &ids);
        }
        copy.validate()?;
        Ok((copy, ids))
    }
}

#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
pub struct PageDependent {
    pub target: ArtId,
    pub assignment: String,
    pub target_name: String,
    pub name: String,
    pub artwork: Option<ArtId>,
    pub page: Option<PageId>,
    pub layer: Option<LayerId>,
    pub active: usize,
    pub held: usize,
}

pub fn all_layers(layers: &[Layer]) -> Vec<&Layer> {
    fn visit<'a>(layers: &'a [Layer], out: &mut Vec<&'a Layer>) {
        for layer in layers {
            out.push(layer);
            if let Some(children) = layer.children() {
                visit(children, out);
            }
        }
    }
    let mut out = Vec::new();
    visit(layers, &mut out);
    out
}

impl Project {
    /// Surviving artwork and layer-owned feature edits that use an item on this page.
    pub fn page_dependants(&self, source: &Page) -> Vec<PageDependent> {
        let removed: BTreeMap<_, _> = group::all_nodes(&source.items)
            .into_iter()
            .map(|n| (n.id, n))
            .collect();
        let mut dependants = Vec::new();
        for other in self.pages.iter().filter(|p| p.id != source.id) {
            for node in group::all_nodes(&other.items) {
                if let Some((_, target)) = node.kind.page_link()
                    && removed.contains_key(&target)
                {
                    dependants.push(PageDependent {
                        target,
                        assignment: format!("{target}@{}", other.id),
                        target_name: removed[&target].name.clone(),
                        name: node.name.clone(),
                        artwork: Some(node.id),
                        page: Some(other.id),
                        layer: None,
                        active: 0,
                        held: 0,
                    });
                }
            }
        }
        for layer in all_layers(&self.layers) {
            let o = &layer.feature_overrides;
            let mut counts = BTreeMap::<ArtId, (usize, usize)>::new();
            for (id, values) in &o.frames {
                if removed.contains_key(id) && !values.is_empty() {
                    counts.entry(*id).or_default().0 = values.len();
                }
            }
            for c in &o.conflicts {
                if let FeatureScope::Frame(id) = c.scope
                    && removed.contains_key(&id)
                {
                    counts.entry(id).or_default().1 += 1;
                }
            }
            for (target, (active, held)) in counts {
                dependants.push(PageDependent {
                    target,
                    target_name: removed[&target].name.clone(),
                    name: layer.name.clone(),
                    artwork: None,
                    page: None,
                    assignment: target.to_string(),
                    layer: Some(layer.id),
                    active,
                    held,
                });
            }
        }
        dependants
    }
}
