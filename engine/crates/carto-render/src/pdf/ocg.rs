//! Optional content (#863): one optional content group (OCG, PDF 1.5
//! §8.11) per source layer per map frame, so the Layers panel of Acrobat,
//! Illustrator or Preview can hide a frame's layer.
//!
//! A page's frames are the [`PdfPageLayers`] its caller names, in page
//! order: the visible map frames, by identity and name. The writer matches
//! them, in order and by name, to the groups of the page's display list
//! that hold a group named `"map"` (`page::frame`: the frame's fill, its
//! map, its neatline), at the top or in a group of artwork (#855); a frame
//! without a map (no map data open) has no layers. In a frame's map, each group with an id is a drawn layer
//! (a turned frame's, #895, are in its [`TURNED_MAP_GROUP`](crate::TURNED_MAP_GROUP))
//! (`scene::assemble_layer`: id the layer id, name the layer name), a group
//! layer's children nested in it; the `"labels"` group holds a group per
//! labelled layer, id `"<layer id>-labels"`, whose text carries the
//! layer's features.
//!
//! Each layer gets one OCG named `"<frame name> / <layer name>"`, in
//! document order: page by page, frame by frame, layers in drawing order,
//! a group layer before its children; its objects are numbered in that
//! order right after the page objects, and its content resource is
//! `/oc<n>`, `n` its 1-based place in that order. The bytes are the same
//! for the same input. A layer's group is wrapped in `/OC /oc<n> BDC … EMC`;
//! its labels' group in the OCGs of the layer and of every group layer it
//! is in, outermost first, so hiding a layer, or a group layer, hides its
//! labels too.
//!
//! The catalog's `/OCProperties` lists every OCG, all of them `/ON` in the
//! default configuration: the document's visibility, since a hidden layer,
//! a layer outside its scale range or one a frame leaves out is not drawn
//! and gets no OCG. Its `/Order` has one array per frame, labelled with the
//! frame's name, its layers in drawing order and a group layer's children
//! in the array after it.

use std::collections::HashMap;

use carto_core::art::ArtId;
use carto_core::display_list::{DisplayList, Group, Item};
use pdf_writer::writers::Catalog;
use pdf_writer::{Content, Finish, Name, Pdf, Ref, TextStr};

use super::{PdfPage, Res, Writer};

/// A map frame on a page, as the page's caller knows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PdfFrame {
    pub id: ArtId,
    pub name: String,
}

/// The map frames of a page, in page order, that its OCGs are made for
/// (see the module documentation). The default has none: the page has no
/// optional content.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PdfPageLayers {
    pub frames: Vec<PdfFrame>,
}

/// A layer in a frame's `/Order`: its OCG and, for a group layer, its
/// children.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Entry {
    ocg: usize,
    children: Vec<Entry>,
}

/// One frame's labelled entry of `/Order`.
#[derive(Debug, Clone, PartialEq, Eq)]
struct FrameOrder {
    label: String,
    layers: Vec<Entry>,
}

/// Every OCG of a document and where each page's content is wrapped in
/// them.
#[derive(Debug, Default)]
pub(super) struct Plan {
    /// The OCG names, in document order.
    pub names: Vec<String>,
    frames: Vec<FrameOrder>,
    /// Per page: the groups wrapped in OCGs (by address in the page's
    /// display list, which the writer borrows unchanged), each with the
    /// OCGs it is wrapped in, outermost first.
    pub wraps: Vec<HashMap<*const Group, Vec<usize>>>,
}

/// The `"map"` child of `g`, when `g` is a map frame's group.
fn map_of(g: &Group) -> Option<&Group> {
    g.items.iter().find_map(|child| match child {
        Item::Group(map) if map.name.as_deref() == Some("map") => Some(map),
        _ => None,
    })
}

/// The groups under `g` that are frames with a map, a group of artwork's
/// (#855) included: (the frame group's name, its `"map"` group), in
/// drawing order.
fn framed_maps<'a>(g: &'a Group, out: &mut Vec<(&'a str, &'a Group)>) {
    for item in &g.items {
        if let Item::Group(child) = item {
            match map_of(child) {
                Some(map) => out.push((child.name.as_deref().unwrap_or(""), map)),
                None => framed_maps(child, out),
            }
        }
    }
}

impl Plan {
    pub(super) fn new(pages: &[(&DisplayList, PdfPage, PdfPageLayers)]) -> Plan {
        let mut plan = Plan::default();
        for (dl, _, layers) in pages {
            let mut wraps = HashMap::new();
            let mut frames = layers.frames.iter();
            let mut maps = Vec::new();
            framed_maps(&dl.root, &mut maps);
            for (name, map) in maps {
                // The next frame of that name: a frame before it has no map.
                let Some(frame) = frames.by_ref().find(|f| f.name == name) else {
                    break;
                };
                plan.frame(frame, map, &mut wraps);
            }
            plan.wraps.push(wraps);
        }
        plan
    }

    fn frame(
        &mut self,
        frame: &PdfFrame,
        map: &Group,
        wraps: &mut HashMap<*const Group, Vec<usize>>,
    ) {
        // Layer id → the OCGs a label of it is wrapped in.
        let mut chains = HashMap::new();
        let mut layers = Vec::new();
        // A turned frame's layers are in one group under its turn (#895).
        let drawn = map.items.iter().flat_map(|item| match item {
            Item::Group(g)
                if g.id.is_none() && g.name.as_deref() == Some(crate::TURNED_MAP_GROUP) =>
            {
                g.items.iter()
            }
            item => std::slice::from_ref(item).iter(),
        });
        for item in drawn {
            if let Item::Group(g) = item
                && g.id.is_some()
            {
                layers.push(self.layer(&frame.name, g, &[], wraps, &mut chains));
            }
        }
        for item in &map.items {
            if let Item::Group(g) = item
                && g.name.as_deref() == Some("labels")
                && g.id.is_none()
            {
                label_wraps(g, &chains, wraps);
            }
        }
        self.frames.push(FrameOrder {
            label: frame.name.clone(),
            layers,
        });
    }

    fn layer(
        &mut self,
        frame: &str,
        g: &Group,
        outer: &[usize],
        wraps: &mut HashMap<*const Group, Vec<usize>>,
        chains: &mut HashMap<String, Vec<usize>>,
    ) -> Entry {
        let ocg = self.names.len();
        let layer = g.name.as_deref().unwrap_or("Layer");
        self.names.push(format!("{frame} / {layer}"));
        wraps.insert(g as *const Group, vec![ocg]);
        let mut chain = outer.to_vec();
        chain.push(ocg);
        let mut children = Vec::new();
        for item in &g.items {
            if let Item::Group(child) = item
                && child.id.is_some()
            {
                children.push(self.layer(frame, child, &chain, wraps, chains));
            }
        }
        if let Some(id) = &g.id {
            chains.insert(id.clone(), chain);
        }
        Entry { ocg, children }
    }

    /// Write the OCG dictionaries, `refs[i]` the `i`-th.
    pub(super) fn write_groups(&self, pdf: &mut Pdf, refs: &[Ref]) {
        for (name, r) in self.names.iter().zip(refs) {
            pdf.indirect(*r)
                .dict()
                .pair(Name(b"Type"), Name(b"OCG"))
                .pair(Name(b"Name"), TextStr(name));
        }
    }

    /// The catalog's `/OCProperties`, when there is any OCG; its default
    /// configuration named `name` when there is one (PDF/X-4, #899).
    pub(super) fn write_properties(
        &self,
        catalog: &mut Catalog<'_>,
        refs: &[Ref],
        name: Option<&str>,
    ) {
        if refs.is_empty() {
            return;
        }
        let mut props = catalog.insert(Name(b"OCProperties")).dict();
        props
            .insert(Name(b"OCGs"))
            .array()
            .items(refs.iter().copied());
        let mut config = props.insert(Name(b"D")).dict();
        if let Some(name) = name {
            config.pair(Name(b"Name"), TextStr(name));
        }
        config
            .insert(Name(b"ON"))
            .array()
            .items(refs.iter().copied());
        let mut order = config.insert(Name(b"Order")).array();
        for frame in &self.frames {
            let mut array = order.push().array();
            array.item(TextStr(&frame.label));
            write_entries(&mut array, &frame.layers, refs);
            array.finish();
        }
        order.finish();
        config.finish();
        props.finish();
    }
}

fn write_entries(array: &mut pdf_writer::Array<'_>, entries: &[Entry], refs: &[Ref]) {
    for entry in entries {
        array.item(refs[entry.ocg]);
        if !entry.children.is_empty() {
            let mut children = array.push().array();
            write_entries(&mut children, &entry.children, refs);
            children.finish();
        }
    }
}

/// Wrap each `"<layer id>-labels"` group under `labels` in its layer's
/// chain of OCGs.
fn label_wraps(
    labels: &Group,
    chains: &HashMap<String, Vec<usize>>,
    wraps: &mut HashMap<*const Group, Vec<usize>>,
) {
    for item in &labels.items {
        if let Item::Group(g) = item {
            match g
                .id
                .as_deref()
                .and_then(|id| id.strip_suffix("-labels"))
                .and_then(|layer| chains.get(layer))
            {
                Some(chain) => {
                    wraps.insert(g as *const Group, chain.clone());
                }
                None => label_wraps(g, chains, wraps),
            }
        }
    }
}

/// The OCG names of a page of `dl` with `layers` (see the module
/// documentation), in order: what the PDF's Layers panel lists for it.
pub fn optional_content_names(dl: &DisplayList, layers: &PdfPageLayers) -> Vec<String> {
    let page = PdfPage::trimmed([1.0, 1.0]);
    Plan::new(&[(dl, page, layers.clone())]).names
}

impl Writer<'_> {
    /// Open the marked content of `g`'s OCGs, if it has any; how many were
    /// opened, each to be closed with `EMC`.
    pub(super) fn begin_optional(
        &mut self,
        g: &Group,
        content: &mut Content,
        res: &mut Res,
    ) -> usize {
        let Some(chain) = self.wraps.get(&(g as *const Group)) else {
            return 0;
        };
        for &ocg in chain {
            let name = res.property(ocg, self.ocgs[ocg]);
            content
                .begin_marked_content_with_properties(Name(b"OC"))
                .properties_named(Name(name.as_bytes()));
        }
        chain.len()
    }
}

#[cfg(test)]
mod tests;
