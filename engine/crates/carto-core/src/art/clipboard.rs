//! Editable artwork transfer (#908, #910). Roots are snapshots in page
//! coordinates, bottom first. A selected group carries its children once.
//! Native hosts own the pasteboard and the session checks resource identity.
use super::symbols::{GraphicStyle, SymbolDefinition};
use super::{ArtId, ArtKind, ArtNode, IDENTITY, Page, PageId, TextStyle, group, text_style};
use crate::Project;
use crate::color::Swatch;
use crate::color_profile::DocumentColor;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};

pub const VERSION: u32 = 2;
pub const MAX_BYTES: usize = 16 * 1024 * 1024;

/// Editable artwork captured by a session. File grants are never transferred.
#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ArtworkClipboard {
    pub version: u32,
    pub document_id: String,
    pub incarnation: String,
    pub revision: u64,
    pub source_page: PageId,
    /// Top-left of the selection's bounds, in page points (y down).
    pub origin_pt: [f64; 2],
    pub items: Vec<ArtNode>,
    pub color: DocumentColor,
    pub swatches: Vec<Swatch>,
    pub text_styles: Vec<TextStyle>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub symbols: Vec<SymbolDefinition>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub graphic_styles: Vec<GraphicStyle>,
    /// Referenced package assets by name and SHA-256.
    pub assets: BTreeMap<String, String>,
    /// Base64 image and pattern bytes, stored once per SHA-256.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub bundle: BTreeMap<String, String>,
    /// SHA-256 of the ICC resources interpreting these colours. Profile
    /// files themselves never leave the source document.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub profile_hashes: BTreeMap<String, String>,
}

impl ArtworkClipboard {
    pub fn capture(
        project: &Project,
        page: &Page,
        selected: &[ArtId],
        incarnation: String,
    ) -> Result<Self, String> {
        if selected.is_empty() {
            return Err("Select artwork to copy.".into());
        }
        let mut requested: HashSet<_> = selected.iter().copied().collect();
        let mut items = Vec::new();
        fn collect(
            nodes: &[ArtNode],
            parent: &[f64; 6],
            visible: bool,
            requested: &mut HashSet<ArtId>,
            items: &mut Vec<ArtNode>,
        ) {
            for node in nodes {
                let world = super::transform::compose(parent, &node.transform);
                if requested.remove(&node.id) {
                    group::walk(node, &mut |n| {
                        requested.remove(&n.id);
                    });
                    let mut copy = node.clone();
                    copy.transform = world;
                    copy.visible &= visible;
                    items.push(copy);
                } else if let ArtKind::Group { children, .. } = &node.kind {
                    collect(children, &world, visible && node.visible, requested, items);
                }
            }
        }
        collect(&page.items, &IDENTITY, true, &mut requested, &mut items);
        if !requested.is_empty() {
            return Err("Select existing artwork on one page.".into());
        }
        let [x, y, ..] = group::bounds(&items, &IDENTITY);
        let mut swatches = HashSet::new();
        let mut styles = HashSet::new();
        // Keep the transitive definitions once. Pasting within this
        // document preserves their identities, never duplicates a library.
        let mut symbols = Vec::new();
        let mut graphic_styles = Vec::new();
        let mut seen = HashSet::new();
        let mut pending = group::all_nodes(&items);
        while let Some(node) = pending.pop() {
            if let ArtKind::SymbolInstance { symbol, .. } = node.kind
                && seen.insert(symbol)
            {
                let source = project.symbol(symbol).ok_or("Missing symbol definition.")?;
                pending.extend(group::all_nodes(&source.items));
                symbols.push(source.clone());
            }
            if let Some(id) = node.graphic_style
                && seen.insert(id)
            {
                graphic_styles.push(
                    project
                        .graphic_style(id)
                        .ok_or("Missing graphic style.")?
                        .clone(),
                );
            }
            swatches.extend(
                node.appearance
                    .paints()
                    .flat_map(|paint| paint.swatch_links()),
            );
            if let ArtKind::Text {
                paragraph_style,
                runs,
                ..
            } = &node.kind
            {
                for id in paragraph_style
                    .iter()
                    .copied()
                    .chain(runs.iter().filter_map(|r| r.char_style))
                {
                    if !styles.contains(&id) {
                        styles.extend(
                            text_style::chain(&project.text_styles, id)
                                .map_err(|e| e.to_string())?
                                .into_iter()
                                .map(|s| s.id),
                        );
                    }
                }
            }
        }
        Ok(Self {
            version: VERSION,
            document_id: project.document_id.to_string(),
            incarnation,
            revision: project.revision,
            source_page: page.id,
            origin_pt: [x, y],
            items,
            color: project.color.clone(),
            swatches: project
                .swatches
                .iter()
                .filter(|s| swatches.contains(&s.id))
                .cloned()
                .collect(),
            text_styles: project
                .text_styles
                .iter()
                .filter(|s| styles.contains(&s.id))
                .cloned()
                .collect(),
            symbols,
            graphic_styles,
            assets: BTreeMap::new(),
            bundle: BTreeMap::new(),
            profile_hashes: BTreeMap::new(),
        })
    }

    /// Refuse a silent change of colour or typography while the artwork
    /// was on the clipboard. An unrelated page edit need not invalidate it.
    pub fn check_document(&self, project: &Project, incarnation: &str) -> Result<(), String> {
        if self.version != VERSION || self.items.is_empty() {
            return Err("Unsupported or empty artwork clipboard.".into());
        }
        if self.document_id != project.document_id.to_string() || self.incarnation != incarnation {
            return Err("Paste this artwork in the document it was copied from.".into());
        }
        if self.symbols.iter().any(|s| project.symbol(s.id) != Some(s))
            || self
                .graphic_styles
                .iter()
                .any(|s| project.graphic_style(s.id) != Some(s))
        {
            return Err("A symbol or graphic style changed. Copy the artwork again.".into());
        }
        if self.color != project.color
            || self.swatches.iter().any(|s| !project.swatches.contains(s))
            || self
                .text_styles
                .iter()
                .any(|s| !project.text_styles.contains(s))
        {
            return Err(
                "A colour profile, swatch or text style changed. Copy the artwork again.".into(),
            );
        }
        Ok(())
    }

    /// Check before publishing a cut and again before removing anything.
    pub fn check_cut(&self, project: &Project) -> Result<(), String> {
        if self.revision != project.revision {
            return Err("The document changed. Select the artwork again before cutting.".into());
        }
        let selected: HashSet<_> = group::all_nodes(&self.items)
            .into_iter()
            .map(|n| n.id)
            .collect();
        for root in &self.items {
            if let Some(locked) = project
                .effective_lock(root.id)
                .or_else(|| group::find_locked(root))
            {
                return Err(format!("Artwork “{}” is locked.", locked.name));
            }
            project.check_not_clipping(root.id)?;
        }
        for page in &project.pages {
            for n in group::all_nodes(&page.items) {
                if !selected.contains(&n.id)
                    && (matches!(&n.kind, ArtKind::Frame{view,..} if view.extent_indicators.iter().any(|i|selected.contains(&i.of)))
                        || n.kind
                            .page_link()
                            .is_some_and(|(_, target)| selected.contains(&target)))
                {
                    return Err(format!("Include linked artwork “{}” in the cut.", n.name));
                }
            }
        }
        Ok(())
    }
}
