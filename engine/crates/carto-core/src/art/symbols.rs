//! Shared symbols and graphic styles (#890). A symbol owns its artwork
//! once. An instance stores only a stable reference, its own transform and
//! overrides, and a checked local box for selection without a Project.
use super::{
    Appearance, ArtId, ArtKind, ArtNode, DefinitionId, IDENTITY, MAX_ITEMS_PER_PAGE, Page, Paint,
    TextFrame, group,
};
use crate::{Color, Project};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

pub const MAX_SYMBOL_DEPTH: usize = 8;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SymbolDefinition {
    pub id: DefinitionId,
    pub name: String,
    pub version: u64,
    pub items: Vec<ArtNode>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GraphicStyle {
    pub id: DefinitionId,
    pub name: String,
    pub version: u64,
    pub appearance: Appearance,
}

#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct InstanceOverrides {
    /// Replace the first existing fill of each painted object, including
    /// nested symbols. Strokes, images, effects, clips and masks are kept.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fill: Option<Color>,
}

pub(crate) fn tint(nodes: &mut [ArtNode], color: Color) -> bool {
    let mut applied = false;
    for node in nodes {
        match &mut node.kind {
            ArtKind::Group {
                children,
                clip,
                mask,
            } => {
                for child in children {
                    if Some(child.id) != *clip && !mask.as_ref().is_some_and(|m| m.by == child.id) {
                        applied |= tint(std::slice::from_mut(child), color);
                    }
                }
            }
            ArtKind::SymbolInstance { overrides, .. } => {
                overrides.fill = Some(color);
                applied = true;
            }
            _ if node.appearance.fill_paint().is_some() => {
                node.appearance =
                    std::mem::take(&mut node.appearance).with_fill(Some(Paint::solid(color)));
                node.graphic_style = None;
                applied = true;
            }
            _ => {}
        }
    }
    applied
}

pub(crate) fn fresh_items(items: &[ArtNode]) -> Result<Vec<ArtNode>, String> {
    let mut page = Page::new("Definition", [100., 100.]);
    page.items = items.to_vec();
    Ok(page.duplicate_with_links("Copy".into())?.0.items)
}

impl SymbolDefinition {
    /// The renderer and Detach share the same override semantics. Only
    /// detached artwork needs new persistent IDs.
    pub fn resolve(
        &self,
        overrides: &InstanceOverrides,
        detach: bool,
    ) -> Result<Vec<ArtNode>, String> {
        let mut children = if detach {
            fresh_items(&self.items)?
        } else {
            self.items.clone()
        };
        if let Some(color) = overrides.fill
            && !tint(&mut children, color)
        {
            return Err(format!(
                "“{}” has no fill to override. Reset the instance fill first.",
                self.name
            ));
        }
        Ok(children)
    }
}

pub(crate) fn visit_mut(
    items: &mut [ArtNode],
    f: &mut impl FnMut(&mut ArtNode) -> Result<(), String>,
) -> Result<(), String> {
    for item in items {
        f(item)?;
        if let ArtKind::Group { children, .. } = &mut item.kind {
            visit_mut(children, f)?;
        }
    }
    Ok(())
}

#[derive(Clone, Copy)]
struct Metrics {
    bounds: [f64; 4],
    depth: usize,
    group_depth: usize,
    count: usize,
    has_fill: bool,
}

// Each placed instance draws as one group. Account for ordinary groups
// inside nested definitions too, independently of the page's own groups.
fn expanded_depth(nodes: &[ArtNode], metrics: &HashMap<DefinitionId, Metrics>) -> usize {
    nodes
        .iter()
        .map(|n| match &n.kind {
            ArtKind::Group { children, .. } => 1 + expanded_depth(children, metrics),
            ArtKind::SymbolInstance { symbol, .. } => metrics[symbol].group_depth,
            _ => 0,
        })
        .max()
        .unwrap_or(0)
}

fn check_instance(
    node: &ArtNode,
    metrics: &HashMap<DefinitionId, Metrics>,
) -> Result<usize, String> {
    if let ArtKind::SymbolInstance {
        symbol,
        bounds_pt,
        overrides,
    } = &node.kind
    {
        let m = metrics
            .get(symbol)
            .ok_or_else(|| format!("“{}” refers to a missing symbol.", node.name))?;
        if m.bounds != *bounds_pt {
            return Err(format!(
                "The bounds of symbol instance “{}” are out of date.",
                node.name
            ));
        }
        if overrides.fill.is_some() && !m.has_fill {
            return Err(format!(
                "“{}” has a fill override. Reset it before removing the last fill.",
                node.name
            ));
        }
        Ok(m.count)
    } else {
        Ok(0)
    }
}

/// Check the dependency graph before traversing any instances. Accumulate
/// expanded counts in dependency order so a tiny branching file cannot
/// force exponential allocation or an unbounded renderer recursion.
pub(crate) fn dependency_order(symbols: &[SymbolDefinition]) -> Result<Vec<usize>, String> {
    let indices: HashMap<_, _> = symbols.iter().enumerate().map(|(i, s)| (s.id, i)).collect();
    fn visit(
        i: usize,
        symbols: &[SymbolDefinition],
        indices: &HashMap<DefinitionId, usize>,
        chain: &mut Vec<usize>,
        done: &mut HashSet<usize>,
        order: &mut Vec<usize>,
    ) -> Result<(), String> {
        if done.contains(&i) {
            return Ok(());
        }
        if chain.contains(&i) {
            return Err(format!(
                "A symbol cannot contain itself. Check “{}”.",
                symbols[i].name
            ));
        }
        if chain.len() >= MAX_SYMBOL_DEPTH {
            return Err("Symbols may nest at most 8 levels.".into());
        }
        chain.push(i);
        for n in group::all_nodes(&symbols[i].items) {
            if let ArtKind::SymbolInstance { symbol, .. } = n.kind {
                let j = indices
                    .get(&symbol)
                    .ok_or_else(|| format!("“{}” refers to a missing symbol.", n.name))?;
                visit(*j, symbols, indices, chain, done, order)?;
            }
        }
        chain.pop();
        done.insert(i);
        order.push(i);
        Ok(())
    }
    let mut done = HashSet::new();
    let mut order = Vec::new();
    for i in 0..symbols.len() {
        visit(i, symbols, &indices, &mut Vec::new(), &mut done, &mut order)?;
    }
    Ok(order)
}

impl Project {
    pub fn symbol(&self, id: DefinitionId) -> Option<&SymbolDefinition> {
        self.symbols.iter().find(|s| s.id == id)
    }

    pub fn graphic_style(&self, id: DefinitionId) -> Option<&GraphicStyle> {
        self.graphic_styles.iter().find(|s| s.id == id)
    }

    /// Update geometry caches bottom up after a redefinition. The reader
    /// checks these values independently and never repairs a malformed file.
    pub(crate) fn refresh_instance_bounds(&mut self) -> Result<(), String> {
        let mut boxes = HashMap::new();
        fn refresh(
            items: &mut [ArtNode],
            boxes: &HashMap<DefinitionId, [f64; 4]>,
        ) -> Result<(), String> {
            visit_mut(items, &mut |node| {
                if let ArtKind::SymbolInstance {
                    symbol, bounds_pt, ..
                } = &mut node.kind
                {
                    *bounds_pt = *boxes.get(symbol).ok_or("This symbol no longer exists.")?;
                }
                Ok(())
            })
        }
        for i in dependency_order(&self.symbols)? {
            let symbol = &mut self.symbols[i];
            refresh(&mut symbol.items, &boxes)?;
            boxes.insert(symbol.id, group::bounds(&symbol.items, &IDENTITY));
        }
        for page in &mut self.pages {
            refresh(&mut page.items, &boxes)?;
        }
        Ok(())
    }

    pub fn validate_library(&self) -> Result<(), String> {
        if self.symbols.is_empty()
            && self.graphic_styles.is_empty()
            && !self.pages.iter().any(|p| {
                p.items
                    .iter()
                    .any(|n| n.required_reader() >= crate::project::LIBRARY_SCHEMA_VERSION)
            })
        {
            return Ok(());
        }
        let mut identities: HashSet<_> = self
            .pages
            .iter()
            .flat_map(|page| group::all_nodes(&page.items))
            .map(|n| n.id)
            .collect();
        let mut names = HashSet::new();
        for (id, name, version) in self
            .symbols
            .iter()
            .map(|s| (s.id, &s.name, s.version))
            .chain(
                self.graphic_styles
                    .iter()
                    .map(|s| (s.id, &s.name, s.version)),
            )
        {
            super::check_name("definition", name)?;
            if !identities.insert(ArtId(id.0))
                || !names.insert(name.trim().to_lowercase())
                || version == 0
            {
                return Err(format!(
                    "Give “{name}” a unique library name, ID and positive version."
                ));
            }
        }
        let check_links = |node: &ArtNode| -> Result<(), String> {
            if let Some(id) = node.graphic_style {
                let style = self
                    .graphic_style(id)
                    .ok_or_else(|| format!("“{}” refers to a missing graphic style.", node.name))?;
                if !matches!(
                    node.kind,
                    ArtKind::Ellipse { .. }
                        | ArtKind::Polygon { .. }
                        | ArtKind::Star { .. }
                        | ArtKind::Line { .. }
                        | ArtKind::Rect { .. }
                        | ArtKind::Path { .. }
                        | ArtKind::Image { .. }
                ) {
                    return Err("A linked graphic style needs a shape, path or image.".into());
                }
                if node.appearance != style.appearance {
                    return Err(format!(
                        "Detach “{}” from its graphic style before editing its appearance.",
                        node.name
                    ));
                }
            }
            Ok(())
        };
        let mut metrics = HashMap::new();
        let mut resources = Page::new("Library", [100., 100.]);
        for style in &self.graphic_styles {
            style.appearance.validate()?;
            let mut sample = ArtNode::new(
                &style.name,
                ArtKind::Rect {
                    w: 100.,
                    h: 100.,
                    corner: 0.,
                },
            );
            sample.appearance = style.appearance.clone();
            resources.items.push(sample);
        }
        for i in dependency_order(&self.symbols)? {
            let s = &self.symbols[i];
            if s.items.is_empty() {
                return Err(format!("“{}” is an empty symbol.", s.name));
            }
            let mut count = 0usize;
            let mut depth = 1;
            let mut has_fill = false;
            for item in &s.items {
                item.validate()?;
            }
            for node in group::all_nodes(&s.items) {
                if !identities.insert(node.id) {
                    return Err("Duplicate artwork ID in a symbol.".into());
                }
                check_links(node)?;
                count = count.saturating_add(1 + check_instance(node, &metrics)?);
                match &node.kind {
                    ArtKind::SymbolInstance { symbol, .. } => {
                        depth = depth.max(1 + metrics[symbol].depth);
                        has_fill |= metrics[symbol].has_fill;
                    }
                    ArtKind::Group { .. }
                    | ArtKind::Ellipse { .. }
                    | ArtKind::Polygon { .. }
                    | ArtKind::Star { .. }
                    | ArtKind::Line { .. }
                    | ArtKind::Rect { .. }
                    | ArtKind::Path { .. }
                    | ArtKind::Image { link: None, .. }
                    | ArtKind::Text {
                        frame: TextFrame::Point | TextFrame::Area { .. },
                        ..
                    } => {}
                    _ => {
                        return Err(format!(
                            "“{}” needs its page or a linked file. Embed the image or expand the artwork first.",
                            node.name
                        ));
                    }
                }
                has_fill |= node.appearance.fill_paint().is_some();
            }
            if depth > MAX_SYMBOL_DEPTH {
                return Err("Symbols may nest at most 8 levels.".into());
            }
            if count > MAX_ITEMS_PER_PAGE {
                return Err("The expanded symbol exceeds the page artwork limit.".into());
            }
            let group_depth = 1 + expanded_depth(&s.items, &metrics);
            if group_depth > group::MAX_GROUP_DEPTH {
                return Err(format!(
                    "“{}” would expand to more than {} nested groups.",
                    s.name,
                    group::MAX_GROUP_DEPTH
                ));
            }
            metrics.insert(
                s.id,
                Metrics {
                    depth,
                    group_depth,
                    count,
                    has_fill,
                    bounds: group::bounds(&s.items, &IDENTITY),
                },
            );
            resources.items.extend(s.items.iter().cloned());
        }
        crate::color::validate_links(std::slice::from_ref(&resources), &self.swatches)?;
        super::text_style::validate_text_style_links(
            std::slice::from_ref(&resources),
            &self.text_styles,
        )?;
        for page in &self.pages {
            // Page::validate already limits the stored nodes. Count only
            // additional nodes drawn through references here, so a later
            // ordinary shape edit can never invalidate this invariant.
            let mut count = 0usize;
            for node in group::all_nodes(&page.items) {
                check_links(node)?;
                count = count.saturating_add(check_instance(node, &metrics)?);
            }
            if count > MAX_ITEMS_PER_PAGE {
                return Err(format!(
                    "Expanded symbols exceed the artwork limit on “{}”.",
                    page.name
                ));
            }
        }
        Ok(())
    }
}

impl Project {
    /// Resource commands visit each definition exactly once. Their private
    /// artwork IDs do not become targets of ordinary page commands.
    pub(crate) fn resource_nodes(&self) -> impl Iterator<Item = &ArtNode> {
        self.pages
            .iter()
            .map(|p| &p.items)
            .chain(self.symbols.iter().map(|s| &s.items))
            .flat_map(|items| group::all_nodes(items))
    }
    pub(crate) fn resource_node(&self, id: ArtId) -> Option<&ArtNode> {
        self.art(id).or_else(|| {
            self.symbols
                .iter()
                .find_map(|s| group::find_placed(&s.items, id).map(|(n, _)| n))
        })
    }
    pub(crate) fn resource_node_mut(&mut self, id: ArtId) -> Option<&mut ArtNode> {
        fn get(items: &mut [ArtNode], id: ArtId) -> Option<&mut ArtNode> {
            for node in items {
                if node.id == id {
                    return Some(node);
                }
                if let ArtKind::Group { children, .. } = &mut node.kind
                    && let Some(n) = get(children, id)
                {
                    return Some(n);
                }
            }
            None
        }
        self.pages
            .iter_mut()
            .find_map(|p| p.art_mut(id))
            .or_else(|| self.symbols.iter_mut().find_map(|s| get(&mut s.items, id)))
    }
    pub(crate) fn resource_appearance(&self, id: ArtId) -> Option<&Appearance> {
        self.graphic_style(DefinitionId(id.0))
            .map(|s| &s.appearance)
            .or_else(|| self.resource_node(id).map(|n| &n.appearance))
    }
    pub(crate) fn resource_appearance_mut(&mut self, id: ArtId) -> Option<&mut Appearance> {
        if let Some(i) = self.graphic_styles.iter().position(|s| s.id.0 == id.0) {
            return Some(&mut self.graphic_styles[i].appearance);
        }
        self.resource_node_mut(id).map(|n| &mut n.appearance)
    }
}
