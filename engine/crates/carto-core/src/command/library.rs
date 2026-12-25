//! The document's reusable artwork and named appearances (#890).
//! Work on a candidate first. A single command publishes the changed
//! pages and definitions together, including references between them.
use super::{ChangeFacet, ChangeSet, Command, CommandError};
use crate::art::symbols::{
    GraphicStyle, InstanceOverrides, SymbolDefinition, fresh_items, tint, visit_mut,
};
use crate::art::{
    ArtId, ArtKind, ArtNode, DefinitionId, IDENTITY, Page, PageId, clipboard::ArtworkClipboard,
    group,
};
use crate::{Color, Project};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum LibraryEdit {
    /// Replace consecutive selected roots with a single placed instance.
    NewSymbol {
        name: String,
        art_ids: Vec<ArtId>,
    },
    /// Place by the definition's origin in page points, positive y down.
    Place {
        id: DefinitionId,
        page_id: PageId,
        at_pt: [f64; 2],
    },
    /// Replace drawing content from a selection, keeping the definition ID.
    Redefine {
        id: DefinitionId,
        art_ids: Vec<ArtId>,
    },
    /// Edit all instances while preserving their declared overrides.
    SetFill {
        id: DefinitionId,
        fill: Color,
    },
    /// Replace the local override set. An empty object resets the instance.
    Override {
        art_id: ArtId,
        overrides: InstanceOverrides,
    },
    Relink {
        art_id: ArtId,
        id: DefinitionId,
    },
    /// Expand a symbol into editable children or break a graphic style link.
    Detach {
        art_id: ArtId,
    },
    /// Link the original to a new named appearance.
    NewStyle {
        name: String,
        art_id: ArtId,
    },
    ApplyStyle {
        id: DefinitionId,
        art_ids: Vec<ArtId>,
        linked: bool,
    },
    Rename {
        id: DefinitionId,
        name: String,
    },
    Duplicate {
        id: DefinitionId,
        name: String,
    },
    /// With users, supply exactly one of replacement or detach. Omitting
    /// both refuses deletion and leaves the document unchanged.
    Remove {
        id: DefinitionId,
        replacement: Option<DefinitionId>,
        #[serde(default)]
        detach: bool,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, schemars::JsonSchema)]
pub struct LibraryResult {
    pub definition: Option<DefinitionId>,
    pub selection: Vec<ArtId>,
    pub affected_pages: Vec<PageId>,
}

impl LibraryEdit {
    pub fn title(&self) -> &'static str {
        match self {
            Self::NewSymbol { .. } => "New Symbol",
            Self::Place { .. } => "Place Symbol",
            Self::Redefine { .. } | Self::SetFill { .. } => "Edit Definition",
            Self::Override { .. } => "Override Symbol",
            Self::Relink { .. } => "Relink Symbol",
            Self::Detach { .. } => "Detach Artwork",
            Self::NewStyle { .. } => "New Graphic Style",
            Self::ApplyStyle { .. } => "Apply Graphic Style",
            Self::Rename { .. } => "Rename Definition",
            Self::Duplicate { .. } => "Duplicate Definition",
            Self::Remove { .. } => "Remove Definition",
        }
    }
}

#[derive(Debug)]
pub struct EditLibrary {
    label: String,
    pages: Vec<(usize, Page)>,
    symbols: Vec<SymbolDefinition>,
    styles: Vec<GraphicStyle>,
}

fn editable(p: &Project, id: ArtId) -> Result<&ArtNode, String> {
    let node = p
        .art(id)
        .ok_or_else(|| format!("Artwork {id} no longer exists."))?;
    if let Some(lock) = p.effective_lock(id).or_else(|| group::find_locked(node)) {
        return Err(format!("Artwork “{}” is locked.", lock.name));
    }
    Ok(node)
}

fn selection(p: &Project, ids: &[ArtId]) -> Result<ArtworkClipboard, String> {
    let first = ids.first().ok_or("Select artwork first.")?;
    let owner = p.art_location(*first).ok_or("Select existing artwork.")?;
    let page = p.page(owner.page).ok_or("The selected page is gone.")?;
    let mut selection = ArtworkClipboard::capture(p, page, ids, String::new())?;
    for root in &mut selection.items {
        root.transform[4] -= selection.origin_pt[0];
        root.transform[5] -= selection.origin_pt[1];
    }
    Ok(selection)
}

fn instance(def: &SymbolDefinition, [x, y]: [f64; 2]) -> ArtNode {
    let mut node = ArtNode::new(
        &def.name,
        ArtKind::SymbolInstance {
            symbol: def.id,
            overrides: InstanceOverrides::default(),
            bounds_pt: group::bounds(&def.items, &IDENTITY),
        },
    );
    node.transform[4] = x;
    node.transform[5] = y;
    node
}

fn bump(version: &mut u64) -> Result<(), String> {
    *version = version
        .checked_add(1)
        .ok_or("Definition version overflow.")?;
    Ok(())
}

fn detach(node: &mut ArtNode, symbols: &[SymbolDefinition]) -> Result<(), String> {
    if let ArtKind::SymbolInstance {
        symbol, overrides, ..
    } = &node.kind
    {
        let definition = symbols
            .iter()
            .find(|s| s.id == *symbol)
            .ok_or("Missing symbol definition.")?;
        node.kind = ArtKind::Group {
            children: definition.resolve(overrides, true)?,
            clip: None,
            mask: None,
        };
    } else if node.graphic_style.take().is_none() {
        return Err("Select a symbol instance or a linked graphic style.".into());
    }
    Ok(())
}

/// Transitive users matter for both the impact preview and locks. A symbol
/// placed on a page can depend on another symbol or a style several levels in.
pub fn library_users(p: &Project, id: DefinitionId) -> Vec<(PageId, ArtId)> {
    let mut used = HashSet::from([id]);
    let references = |n: &ArtNode, set: &HashSet<DefinitionId>| {
        n.graphic_style.is_some_and(|style| set.contains(&style))
            || matches!(n.kind,ArtKind::SymbolInstance{symbol,..} if set.contains(&symbol))
    };
    loop {
        let before = used.len();
        for s in &p.symbols {
            if !used.contains(&s.id)
                && group::all_nodes(&s.items)
                    .iter()
                    .any(|n| references(n, &used))
            {
                used.insert(s.id);
            }
        }
        if before == used.len() {
            break;
        }
    }
    p.pages
        .iter()
        .flat_map(|page| {
            group::all_nodes(&page.items)
                .into_iter()
                .filter(|n| references(n, &used))
                .map(|n| (page.id, n.id))
        })
        .collect()
}

fn rewrite_users(
    p: &mut Project,
    id: DefinitionId,
    replacement: Option<DefinitionId>,
    expand: bool,
) -> Result<(), String> {
    let source = p.symbol(id).cloned();
    let style = p.graphic_style(id).cloned();
    if source.is_none() && style.is_none() {
        return Err("The library entry is gone.".into());
    }
    if let Some(next) = replacement
        && (next == id
            || expand
            || (source.is_some() && p.symbol(next).is_none())
            || (style.is_some() && p.graphic_style(next).is_none()))
    {
        return Err("Choose a different definition of the same kind or detach its users.".into());
    }
    let target = replacement.and_then(|next| p.graphic_style(next)).cloned();
    let mut visit = |node: &mut ArtNode| -> Result<(), String> {
        let linked = node.graphic_style == Some(id);
        if !linked && !matches!(node.kind,ArtKind::SymbolInstance{symbol,..} if symbol==id) {
            return Ok(());
        }
        if expand {
            return detach(node, source.as_slice());
        }
        let next =
            replacement.ok_or("This definition is in use. Choose Replace, Detach or Cancel.")?;
        if linked {
            node.graphic_style = Some(next);
            node.appearance = target
                .as_ref()
                .ok_or("Choose a graphic style.")?
                .appearance
                .clone();
        } else if let ArtKind::SymbolInstance { symbol, .. } = &mut node.kind {
            *symbol = next;
        }
        Ok(())
    };
    for page in &mut p.pages {
        visit_mut(&mut page.items, &mut visit)?;
    }
    for s in &mut p.symbols {
        let before = s.items.clone();
        visit_mut(&mut s.items, &mut visit)?;
        if s.items != before {
            bump(&mut s.version)?;
        }
    }
    p.graphic_styles.retain(|s| s.id != id);
    p.symbols.retain(|s| s.id != id);
    Ok(())
}

impl EditLibrary {
    pub fn prepare(project: &Project, edit: LibraryEdit) -> Result<(Self, LibraryResult), String> {
        let mut p = project.clone();
        let label = edit.title().to_string();
        let mut result = LibraryResult {
            definition: None,
            selection: Vec::new(),
            affected_pages: Vec::new(),
        };
        if let LibraryEdit::Redefine { id, .. }
        | LibraryEdit::SetFill { id, .. }
        | LibraryEdit::Remove { id, .. } = &edit
        {
            for (page, node) in library_users(project, *id) {
                editable(project, node)?;
                if !result.affected_pages.contains(&page) {
                    result.affected_pages.push(page);
                }
            }
        }
        result.definition = match edit {
            LibraryEdit::NewSymbol { name, art_ids } => {
                let data = selection(project, &art_ids)?;
                data.check_cut(project)?;
                let page = p.page_mut(data.source_page).ok_or("No source page.")?;
                let ids: Vec<_> = data.items.iter().map(|n| n.id).collect();
                let start = page
                    .items
                    .iter()
                    .position(|n| n.id == ids[0])
                    .ok_or("Select top-level artwork.")?;
                if !page
                    .items
                    .iter()
                    .skip(start)
                    .take(ids.len())
                    .map(|n| n.id)
                    .eq(ids.iter().copied())
                {
                    return Err(
                        "Select neighbouring items at the top level to keep the drawing order."
                            .into(),
                    );
                }
                let id = DefinitionId::new();
                let def = SymbolDefinition {
                    id,
                    name,
                    items: data.items,
                    version: 1,
                };
                let placed = instance(&def, data.origin_pt);
                result.selection.push(placed.id);
                page.items.splice(start..start + ids.len(), [placed]);
                p.symbols.push(def);
                Some(id)
            }
            LibraryEdit::Place { id, page_id, at_pt } => {
                let placed = instance(
                    project.symbol(id).ok_or("Choose an existing symbol.")?,
                    at_pt,
                );
                result.selection.push(placed.id);
                p.page_mut(page_id)
                    .ok_or("Choose an existing page.")?
                    .items
                    .push(placed);
                Some(id)
            }
            LibraryEdit::Redefine { id, art_ids } => {
                if let Some(s) = p.symbols.iter_mut().find(|s| s.id == id) {
                    s.items = fresh_items(&selection(project, &art_ids)?.items)?;
                    bump(&mut s.version)?;
                } else {
                    let [art] = art_ids.as_slice() else {
                        return Err("Select one object to redefine a graphic style.".into());
                    };
                    let style = p
                        .graphic_styles
                        .iter_mut()
                        .find(|s| s.id == id)
                        .ok_or("Choose an existing style.")?;
                    style.appearance = style_source(project, *art)?;
                    bump(&mut style.version)?;
                    let mut replace = |node: &mut ArtNode| {
                        if node.graphic_style == Some(id) {
                            node.appearance = style.appearance.clone();
                        }
                        Ok(())
                    };
                    for page in &mut p.pages {
                        visit_mut(&mut page.items, &mut replace)?;
                    }
                    for s in &mut p.symbols {
                        visit_mut(&mut s.items, &mut replace)?;
                    }
                }
                Some(id)
            }
            LibraryEdit::SetFill { id, fill } => {
                let s = p
                    .symbols
                    .iter_mut()
                    .find(|s| s.id == id)
                    .ok_or("Choose an existing symbol.")?;
                if !tint(&mut s.items, fill) {
                    return Err("This symbol has no editable fill.".into());
                }
                bump(&mut s.version)?;
                Some(id)
            }
            LibraryEdit::Override { art_id, overrides } => {
                editable(project, art_id)?;
                let ArtKind::SymbolInstance {
                    symbol,
                    overrides: current,
                    ..
                } = &mut p.art_mut(art_id).unwrap().kind
                else {
                    return Err("Select a symbol instance.".into());
                };
                *current = overrides;
                Some(*symbol)
            }
            LibraryEdit::Relink { art_id, id } => {
                editable(project, art_id)?;
                let ArtKind::SymbolInstance { symbol, .. } = &mut p.art_mut(art_id).unwrap().kind
                else {
                    return Err("Select a symbol instance.".into());
                };
                *symbol = id;
                Some(id)
            }
            LibraryEdit::Detach { art_id } => {
                editable(project, art_id)?;
                detach(p.art_mut(art_id).unwrap(), &project.symbols)?;
                None
            }
            LibraryEdit::NewStyle { name, art_id } => {
                let appearance = style_source(project, art_id)?;
                let id = DefinitionId::new();
                p.graphic_styles.push(GraphicStyle {
                    id,
                    name,
                    version: 1,
                    appearance,
                });
                p.art_mut(art_id).unwrap().graphic_style = Some(id);
                Some(id)
            }
            LibraryEdit::ApplyStyle {
                id,
                art_ids,
                linked,
            } => {
                let style = project
                    .graphic_style(id)
                    .ok_or("Choose an existing graphic style.")?;
                if art_ids.is_empty() {
                    return Err("Select artwork to style.".into());
                }
                for art in art_ids {
                    editable(project, art)?;
                    let node = p.art_mut(art).unwrap();
                    node.appearance = style.appearance.clone();
                    node.graphic_style = linked.then_some(id);
                }
                Some(id)
            }
            LibraryEdit::Rename { id, name } => {
                if let Some(s) = p.symbols.iter_mut().find(|s| s.id == id) {
                    s.name = name;
                    bump(&mut s.version)?;
                } else {
                    let s = p
                        .graphic_styles
                        .iter_mut()
                        .find(|s| s.id == id)
                        .ok_or("Choose a library entry.")?;
                    s.name = name;
                    bump(&mut s.version)?;
                }
                Some(id)
            }
            LibraryEdit::Duplicate { id, name } => {
                let new = DefinitionId::new();
                if let Some(s) = project.symbol(id) {
                    p.symbols.push(SymbolDefinition {
                        id: new,
                        name,
                        version: 1,
                        items: fresh_items(&s.items)?,
                    });
                } else {
                    let s = project.graphic_style(id).ok_or("Choose a library entry.")?;
                    p.graphic_styles.push(GraphicStyle {
                        id: new,
                        name,
                        version: 1,
                        appearance: s.appearance.clone(),
                    });
                }
                Some(new)
            }
            LibraryEdit::Remove {
                id,
                replacement,
                detach,
            } => {
                rewrite_users(&mut p, id, replacement, detach)?;
                replacement
            }
        };
        p.refresh_instance_bounds()?;
        p.refresh_schema_version();
        p.validate_terrain_storage()?;
        let mut pages = Vec::new();
        for (i, page) in p.pages.into_iter().enumerate() {
            if page != project.pages[i] {
                if !result.affected_pages.contains(&page.id) {
                    result.affected_pages.push(page.id);
                }
                pages.push((i, page));
            }
        }
        if pages.is_empty()
            && p.symbols == project.symbols
            && p.graphic_styles == project.graphic_styles
        {
            return Err("This change is already applied.".into());
        }
        Ok((
            Self {
                label,
                pages,
                symbols: p.symbols,
                styles: p.graphic_styles,
            },
            result,
        ))
    }

    fn swap(&mut self, p: &mut Project) -> Result<(), CommandError> {
        if self
            .pages
            .iter()
            .any(|(i, page)| p.pages.get(*i).is_none_or(|current| current.id != page.id))
        {
            return Err(CommandError::Other("The affected pages changed.".into()));
        }
        std::mem::swap(&mut p.symbols, &mut self.symbols);
        std::mem::swap(&mut p.graphic_styles, &mut self.styles);
        for (i, page) in &mut self.pages {
            std::mem::swap(&mut p.pages[*i], page);
        }
        p.refresh_schema_version();
        Ok(())
    }
}

fn style_source(p: &Project, id: ArtId) -> Result<crate::art::Appearance, String> {
    let node = editable(p, id)?;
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
        return Err("Choose a shape, path or image as the graphic style source.".into());
    }
    Ok(node.appearance.clone())
}

impl Command for EditLibrary {
    fn label(&self) -> String {
        self.label.clone()
    }
    fn changes(&self) -> ChangeSet {
        let mut changes = ChangeSet::document(ChangeFacet::Page);
        changes.document.insert(ChangeFacet::Document);
        changes
    }
    fn apply(&mut self, p: &mut Project) -> Result<(), CommandError> {
        self.swap(p)
    }
    fn revert(&mut self, p: &mut Project) -> Result<(), CommandError> {
        self.swap(p)
    }
}

#[cfg(test)]
mod tests;
