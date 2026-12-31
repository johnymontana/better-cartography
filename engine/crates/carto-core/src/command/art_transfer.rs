//! Cross-document artwork (#910). Merge dependencies before remapping
//! the forest. The destination's existing definitions are never overwritten.
//! This command and PasteArtwork run in the same history transaction.
use super::{ChangeFacet, ChangeSet, Command, CommandError};
use crate::Project;
use crate::art::{
    Appearance, ArtId, ArtKind, ArtNode, DefinitionId, MAX_NAME_BYTES, Page, Paint, TextStyle,
    TextStyleId,
    clipboard::ArtworkClipboard,
    group,
    surface_paint::SurfacePaint,
    symbols::{GraphicStyle, SymbolDefinition, dependency_order, fresh_items, visit_mut},
};
use crate::color::{ColorValue, Swatch, SwatchId};
use std::collections::{BTreeMap, HashMap, HashSet};

/// "Cabin", "Cabin 2", "Cabin 3" (even at the printable byte limit).
fn numbered(base: &str, n: usize) -> String {
    if n == 1 {
        return base.to_owned();
    }
    let suffix = format!(" {n}");
    let end = base.floor_char_boundary(MAX_NAME_BYTES - suffix.len());
    format!("{}{suffix}", base[..end].trim_end())
}

fn available(base: &str, names: impl Iterator<Item = String>) -> String {
    let used: HashSet<_> = names.map(|s| s.trim().to_lowercase()).collect();
    // At the byte limit, the unsuffixed base may itself end in " 2"
    // and coincide with one of its truncated numbered alternatives.
    for n in 1..=used.len() + 2 {
        let candidate = numbered(base, n);
        if !used.contains(&candidate.trim().to_lowercase()) {
            return candidate;
        }
    }
    unreachable!("more choices than reserved names")
}

// Repeating a paste can meet a definition renamed during the first paste.
// Only reuse numbered aliases when the content also matches exactly.
fn alias(name: &str, base: &str) -> bool {
    let name = name.trim().to_lowercase();
    name == base.trim().to_lowercase()
        || name
            .rsplit_once(' ')
            .and_then(|(_, n)| n.parse::<usize>().ok())
            .is_some_and(|n| n > 1 && name == numbered(base, n).to_lowercase())
}

// Prefer a stable identity over an equally good name match. A name like
// "Hut 2" on its own must not claim "Hut" when the base name is free.
fn candidates<'a, T>(
    entries: &'a [T],
    base: &str,
    occupied: bool,
    identify: impl Fn(&T) -> (bool, &str),
) -> Vec<&'a T> {
    let mut result = Vec::new();
    let exact = base.trim().to_lowercase();
    for entry in entries {
        let (same_id, name) = identify(entry);
        let rank = if same_id {
            0
        } else if name.trim().to_lowercase() == exact {
            1
        } else if occupied && alias(name, base) {
            2
        } else {
            continue;
        };
        result.push((rank, entry));
    }
    result.sort_by_key(|&(rank, _)| rank);
    result.into_iter().map(|(_, entry)| entry).collect()
}

fn same_swatch(existing: &Swatch, source: &Swatch, plate_taken: bool) -> bool {
    if existing.global != source.global {
        return false;
    }
    let mut value = source.value.clone();
    if plate_taken
        && let ColorValue::Spot { name, .. } = &mut value
        && let Some(plate) = existing.value.spot_name()
        && alias(plate, name)
    {
        *name = plate.into();
    }
    value == existing.value
}

fn remap<K: Eq + std::hash::Hash + Copy>(map: &HashMap<K, K>, key: K) -> Result<K, String> {
    map.get(&key)
        .copied()
        .ok_or_else(|| "The clipboard is missing a required definition.".into())
}

#[derive(Default)]
struct Remapping {
    swatches: HashMap<SwatchId, SwatchId>,
    inks: HashMap<String, String>,
    text: HashMap<TextStyleId, TextStyleId>,
    library: HashMap<DefinitionId, DefinitionId>,
}

impl Remapping {
    fn ink(&self, value: &mut ColorValue) {
        if let ColorValue::Spot { name, .. } = value
            && let Some(next) = self.inks.get(name)
        {
            name.clone_from(next);
        }
    }
    fn appearance(
        &self,
        appearance: &mut Appearance,
        assets: &BTreeMap<String, String>,
    ) -> Result<(), String> {
        let mut slots = appearance.slots().to_vec();
        for slot in &mut slots {
            if let Some(source) = slot.paint.pattern() {
                let mut pattern = source.clone();
                pattern.asset = assets
                    .get(&source.asset)
                    .ok_or("A pattern is missing from the clipboard.")?
                    .clone();
                slot.paint = Paint::from_surface(SurfacePaint::Pattern(pattern));
            } else if let Some(source) = slot.paint.gradient() {
                let mut gradient = source.clone();
                for stop in &mut gradient.stops {
                    if let Some(id) = stop.swatch {
                        // As in ordinary edits, Project validation requires
                        // the stop to match a global sRGB swatch exactly.
                        stop.swatch = Some(remap(&self.swatches, id)?);
                    }
                }
                slot.paint = Paint::from_surface(SurfacePaint::Gradient(gradient));
            } else {
                let mut color = slot.paint.value().clone();
                self.ink(&mut color);
                slot.paint = match slot.paint.swatch() {
                    Some(id) => Paint::linked(color, remap(&self.swatches, id)?),
                    None => Paint::from_value(color),
                };
            }
        }
        *appearance = std::mem::take(appearance).with_slots(slots);
        for effect in appearance.effects().to_vec() {
            if let Some(mut color) = effect.color().cloned() {
                self.ink(&mut color);
                appearance.set_effect_color(effect.id(), color);
            }
        }
        Ok(())
    }
    fn items(
        &self,
        items: &mut [ArtNode],
        assets: &BTreeMap<String, String>,
    ) -> Result<(), String> {
        visit_mut(items, &mut |node| {
            // A cross-document paste has no authority over the original
            // layers. Keep all editable marks and detach the data link.
            node.route_profile = None;
            if let Some(source) = &mut node.provenance {
                // Credits and historical lineage survive. Movement of an
                // unrelated frame in another document must never move it.
                source.bound = false;
            }
            if let Some(style) = node.graphic_style {
                node.graphic_style = Some(remap(&self.library, style)?);
            }
            self.appearance(&mut node.appearance, assets)?;
            match &mut node.kind {
                ArtKind::TerrainFrame { .. } => {
                    return Err("A terrain frame needs a saved view in its source document. Place a view from the destination project instead.".into());
                }
                ArtKind::Frame { .. }
                | ArtKind::ScaleBar { .. }
                | ArtKind::NorthArrow { .. }
                | ArtKind::Legend { .. }
                | ArtKind::Attribution { .. } => {
                    return Err("Live maps and page furniture depend on the source document. Freeze the map layers to artwork first.".into());
                }
                ArtKind::Image { asset, link, .. } => {
                    let source = match link.take() {
                        Some(link) => format!("linked:{}", link.bookmark),
                        None => asset.clone(),
                    };
                    *asset = assets
                        .get(&source)
                        .ok_or("An image is missing from the clipboard.")?
                        .clone();
                }
                ArtKind::Text {
                    paragraph_style,
                    runs,
                    ..
                } => {
                    if let Some(id) = paragraph_style {
                        *id = remap(&self.text, *id)?;
                    }
                    for run in runs {
                        if let Some(id) = &mut run.char_style {
                            *id = remap(&self.text, *id)?;
                        }
                        if let Some(fill) = &mut run.props.fill {
                            self.ink(fill);
                        }
                    }
                }
                ArtKind::SymbolInstance { symbol, .. } => {
                    *symbol = remap(&self.library, *symbol)?;
                }
                _ => {}
            }
            Ok(())
        })
    }
}

fn normalized(items: &[ArtNode]) -> Result<Vec<ArtNode>, String> {
    // Ignore per-copy node IDs when comparing symbols. Clip/mask links
    // still distinguish otherwise identical artwork with different masks.
    let ids: HashMap<_, _> = group::all_nodes(items)
        .iter()
        .enumerate()
        .map(|(i, n)| (n.id, ArtId(uuid::Uuid::from_u128(i as u128 + 1))))
        .collect();
    let mut items = items.to_vec();
    visit_mut(&mut items, &mut |n| {
        n.id = ids[&n.id];
        if let ArtKind::Group { clip, mask, .. } = &mut n.kind {
            if let Some(id) = clip {
                *id = remap(&ids, *id)?;
            }
            if let Some(m) = mask {
                m.by = remap(&ids, m.by)?;
            }
        }
        Ok(())
    })?;
    Ok(items)
}

fn library_name(p: &Project, name: &str) -> String {
    available(
        name,
        p.graphic_styles
            .iter()
            .map(|s| s.name.clone())
            .chain(p.symbols.iter().map(|s| s.name.clone())),
    )
}

fn definition_id(p: &Project, id: DefinitionId) -> DefinitionId {
    if p.symbol(id).is_some()
        || p.graphic_style(id).is_some()
        || p.resource_node(ArtId(id.0)).is_some()
    {
        DefinitionId::new()
    } else {
        id
    }
}

#[derive(Debug)]
pub struct TransferDefinitions {
    swatches: Vec<Swatch>,
    text_styles: Vec<TextStyle>,
    graphic_styles: Vec<GraphicStyle>,
    symbols: Vec<SymbolDefinition>,
}

impl TransferDefinitions {
    pub fn prepare(
        project: &Project,
        data: &mut ArtworkClipboard,
        assets: &BTreeMap<String, String>,
    ) -> Result<Self, String> {
        let mut p = project.clone();
        let mut map = Remapping::default();
        for swatch in &data.swatches {
            let source = swatch.id;
            let name = available(&swatch.name, p.swatches.iter().map(|s| s.name.clone()));
            let plate = swatch
                .value
                .spot_name()
                .and_then(|n| p.swatches.iter().find(|s| s.value.spot_name() == Some(n)));
            let existing = candidates(&p.swatches, &swatch.name, name != swatch.name, |s| {
                (s.id == source, &s.name)
            })
            .into_iter()
            .find(|s| same_swatch(s, swatch, plate.is_some()))
            .or_else(|| plate.filter(|s| s.value == swatch.value));
            if let Some(existing) = existing {
                map.swatches.insert(source, existing.id);
                if let (Some(from), Some(to)) =
                    (swatch.value.spot_name(), existing.value.spot_name())
                {
                    map.inks.insert(from.into(), to.into());
                }
                continue;
            }
            let mut next = swatch.clone();
            if p.swatch(source).is_some() {
                next.id = SwatchId::new();
            }
            next.name = name;
            if let ColorValue::Spot { name, .. } = &mut next.value {
                let fresh = available(
                    name,
                    p.swatches
                        .iter()
                        .filter_map(|s| s.value.spot_name().map(str::to_owned)),
                );
                map.inks.insert(name.clone(), fresh.clone());
                *name = fresh;
            }
            map.swatches.insert(source, next.id);
            p.swatches.push(next);
        }

        // Parents precede derived text styles, regardless of source list order.
        for text in &data.text_styles {
            let chain = crate::art::text_style::chain(&data.text_styles, text.id)
                .map_err(|e| e.to_string())?;
            for source in chain.into_iter().rev() {
                if map.text.contains_key(&source.id) {
                    continue;
                }
                let mut next = source.clone();
                if let Some(parent) = next.based_on {
                    next.based_on = Some(remap(&map.text, parent)?);
                }
                if let Some(fill) = &mut next.fill {
                    map.ink(fill);
                }
                let name = available(&next.name, p.text_styles.iter().map(|s| s.name.clone()));
                if let Some(existing) =
                    candidates(&p.text_styles, &next.name, name != next.name, |s| {
                        (s.id == source.id, &s.name)
                    })
                    .into_iter()
                    .find(|s| {
                        **s == TextStyle {
                            id: s.id,
                            name: s.name.clone(),
                            ..next.clone()
                        }
                    })
                {
                    map.text.insert(source.id, existing.id);
                } else {
                    if p.text_styles.iter().any(|s| s.id == source.id) {
                        next.id = TextStyleId::new();
                    }
                    next.name = name;
                    map.text.insert(source.id, next.id);
                    p.text_styles.push(next);
                }
            }
        }
        for source in &data.graphic_styles {
            let mut style = source.clone();
            map.appearance(&mut style.appearance, assets)?;
            let name = library_name(&p, &source.name);
            if let Some(existing) =
                candidates(&p.graphic_styles, &source.name, name != source.name, |s| {
                    (s.id == source.id, &s.name)
                })
                .into_iter()
                .find(|s| s.appearance == style.appearance)
            {
                map.library.insert(source.id, existing.id);
            } else {
                style.id = definition_id(&p, source.id);
                style.name = name;
                map.library.insert(source.id, style.id);
                p.graphic_styles.push(style);
            }
        }
        for i in dependency_order(&data.symbols)? {
            let source = &data.symbols[i];
            let mut symbol = source.clone();
            map.items(&mut symbol.items, assets)?;
            let canonical = normalized(&symbol.items)?;
            let mut matching = None;
            let name = library_name(&p, &source.name);
            for s in candidates(&p.symbols, &source.name, name != source.name, |s| {
                (s.id == source.id, &s.name)
            }) {
                if normalized(&s.items)? == canonical {
                    matching = Some(s.id);
                    break;
                }
            }
            if let Some(existing) = matching {
                map.library.insert(source.id, existing);
            } else {
                symbol.items = fresh_items(&symbol.items)?;
                symbol.id = definition_id(&p, source.id);
                symbol.name = name;
                map.library.insert(source.id, symbol.id);
                p.symbols.push(symbol);
            }
        }
        map.items(&mut data.items, assets)?;
        // A path outside the selected forest must not silently bind to an
        // unrelated path that happens to have the same ID in the destination.
        let mut page = Page::new("Transfer", [1., 1.]);
        page.items = data.items.clone();
        let missing = crate::art::page_links::validate_references(&[page])?;
        if !missing.is_empty() {
            return Err("Copy the path together with its text.".into());
        }
        p.refresh_schema_version();
        p.validate_terrain_storage()?;
        Ok(Self {
            swatches: p.swatches.split_off(project.swatches.len()),
            text_styles: p.text_styles.split_off(project.text_styles.len()),
            graphic_styles: p.graphic_styles.split_off(project.graphic_styles.len()),
            symbols: p.symbols.split_off(project.symbols.len()),
        })
    }

    pub fn is_empty(&self) -> bool {
        self.swatches.is_empty()
            && self.text_styles.is_empty()
            && self.graphic_styles.is_empty()
            && self.symbols.is_empty()
    }
}

impl Command for TransferDefinitions {
    fn changes(&self) -> ChangeSet {
        ChangeSet::document(ChangeFacet::Document)
    }
    fn label(&self) -> String {
        "Import Artwork Definitions".into()
    }
    fn apply(&mut self, p: &mut Project) -> Result<(), CommandError> {
        p.swatches.extend(self.swatches.iter().cloned());
        p.text_styles.extend(self.text_styles.iter().cloned());
        p.graphic_styles.extend(self.graphic_styles.iter().cloned());
        p.symbols.extend(self.symbols.iter().cloned());
        p.refresh_schema_version();
        Ok(())
    }
    fn revert(&mut self, p: &mut Project) -> Result<(), CommandError> {
        if !p.swatches.ends_with(&self.swatches)
            || !p.text_styles.ends_with(&self.text_styles)
            || !p.graphic_styles.ends_with(&self.graphic_styles)
            || !p.symbols.ends_with(&self.symbols)
        {
            return Err(CommandError::Other(
                "Imported artwork definitions changed.".into(),
            ));
        }
        p.swatches.truncate(p.swatches.len() - self.swatches.len());
        p.text_styles
            .truncate(p.text_styles.len() - self.text_styles.len());
        p.graphic_styles
            .truncate(p.graphic_styles.len() - self.graphic_styles.len());
        p.symbols.truncate(p.symbols.len() - self.symbols.len());
        p.refresh_schema_version();
        Ok(())
    }
}

#[cfg(test)]
mod tests;
