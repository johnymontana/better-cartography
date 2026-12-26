//! usvg's tree as art nodes (#907), and the report of what came through.
//!
//! - A usvg group is an `ArtKind::Group` with its transform (`[sx, ky, kx,
//!   sy, tx, ty]`, ADR 0015's `[a, b, c, d, e, f]`). A group usvg made only
//!   to carry one shape's transform or opacity, holding that one node, is
//!   folded into it.
//! - A usvg path is an `ArtKind::Path` in its parent's space: its segments
//!   written as SVG path data and read by `carto_core::art::path::parse_svg_d`
//!   (quadratics become their exact cubics, a closing anchor on the first
//!   merges, node modes are inferred). A subpath of fewer than two nodes is
//!   dropped and reported. A solid fill or stroke is a slot (`Paint::solid`)
//!   with its opacity; `paint-order: stroke` puts the stroke slot under the
//!   fill.
//! - Text spans retain their requested face and styling. Images and supported
//!   tile patterns stage their assets in memory. Gradients and unsupported
//!   pattern types retain the reported average-colour fallback.
//! - A clip-path of exactly one shape, not clipped itself, makes a clipping
//!   group whose clip child is that shape (its subpaths closed, as a clip
//!   fills them) under the clip's transform. A union of shapes becomes an
//!   alpha mask. See `mask` for SVG masks and their bounded regions.
//! - A group's opacity or blend mode moves onto the slots of its one path
//!   (exact for one slot, partial for a fill and a stroke, which then
//!   overlap); a group of more than one node has no opacity of its own yet,
//!   so it is reported.

use std::collections::{BTreeMap, HashMap, HashSet};

use carto_core::art::path::{parse_svg_d, validate_subpaths};
use carto_core::art::transform::compose;
use carto_core::art::{
    Appearance, AppearanceSlot, ArtField, ArtKind, ArtNode, FillRule, MAX_ART_EXTENT_PT,
    MAX_CLIP_DEPTH, MAX_DASH_LENGTHS, MAX_NAME_BYTES, Paint, SlotKind, StrokeAlign, Subpath, group,
};
use carto_core::art::{IDENTITY, SlotId};
use carto_core::display_list::{BlendMode, LineCap, LineJoin};
use carto_core::style::Color;
use usvg::tiny_skia_path::PathSegment;

use super::scan::{self, Refusal, Source};
use super::{SvgImportReport, SvgReportEntry, SvgStatus};
mod mask;
mod media;
mod text;

type Converted = (ArtNode, SvgImportReport, BTreeMap<String, Vec<u8>>);

/// Points per CSS pixel: usvg's user units are pixels at 96 per inch.
const PT_PER_PX: f64 = 0.75;

/// The stack the conversion runs on: usvg's conversion recurses per
/// nesting level and per reference.
const STACK_BYTES: usize = 64 << 20;

/// Why an import was refused: a `ValidationProblem` code, a message and
/// whether it is the name's fault.
#[derive(Debug)]
pub(super) struct ImportError {
    pub code: &'static str,
    pub message: String,
    pub at_name: bool,
}

impl From<Refusal> for ImportError {
    fn from(r: Refusal) -> Self {
        ImportError {
            code: r.code,
            message: r.message,
            at_name: false,
        }
    }
}

/// `text` as an artwork name: control characters dropped, at most
/// [`MAX_NAME_BYTES`] bytes, `fallback` when nothing is left.
pub(super) fn art_name(text: &str, fallback: &str) -> String {
    let clean: String = text.chars().filter(|c| !c.is_control()).collect();
    let clean = clean.trim();
    if clean.is_empty() {
        return fallback.to_string();
    }
    let mut end = clean.len().min(MAX_NAME_BYTES);
    while !clean.is_char_boundary(end) {
        end -= 1;
    }
    clean[..end].trim().to_string()
}

/// Read `bytes` and convert them into one group named `name` whose origin
/// is at `at` on the page, and its report (without the file's name and
/// hash). Runs on a thread of its own with a large stack; a panic in usvg
/// is a refusal.
pub(super) fn import(bytes: &[u8], name: &str, at: [f64; 2]) -> Result<Converted, ImportError> {
    std::thread::scope(|scope| {
        let worker = std::thread::Builder::new()
            .name("svg-import".into())
            .stack_size(STACK_BYTES)
            .spawn_scoped(scope, || convert(bytes, name, at))
            .map_err(|e| ImportError {
                code: "io",
                message: format!("the SVG could not be read: {e}"),
                at_name: false,
            })?;
        worker.join().unwrap_or_else(|_| {
            Err(ImportError {
                code: "format",
                message: "the SVG could not be converted".into(),
                at_name: false,
            })
        })
    })
}

fn convert(bytes: &[u8], name: &str, at: [f64; 2]) -> Result<Converted, ImportError> {
    let scanned = scan::scan(bytes)?;
    let doc =
        usvg::roxmltree::Document::parse_with_options(&scanned.annotated, scan::parsing_options())
            .map_err(scan::parse_refusal)?;
    let mut options = usvg::Options {
        resources_dir: None,
        // Never delegate to the default resolver, which reads local files
        // and can recursively parse SVG/SVGZ embedded inside a data URL.
        image_href_resolver: usvg::ImageHrefResolver {
            resolve_data: Box::new(|mime, bytes, _| match mime {
                "image/png" if bytes.starts_with(b"\x89PNG\r\n\x1a\n") => {
                    Some(usvg::ImageKind::PNG(bytes))
                }
                "image/jpeg" | "image/jpg" if bytes.starts_with(&[0xff, 0xd8, 0xff]) => {
                    Some(usvg::ImageKind::JPEG(bytes))
                }
                _ => None,
            }),
            resolve_string: Box::new(|_, _| None),
        },
        ..usvg::Options::default()
    };
    if scanned.sources.values().any(|s| s.tag == "text") {
        text::enable(&mut options);
    }
    let tree = usvg::Tree::from_xmltree(&doc, &options).map_err(|e| ImportError {
        code: "format",
        message: format!("the SVG could not be read: {e}"),
        at_name: false,
    })?;
    let place = [PT_PER_PX, 0.0, 0.0, PT_PER_PX, at[0], at[1]];
    let mut c = Converter {
        sources: &scanned.sources,
        supported: Vec::new(),
        unsupported: scanned.unsupported,
        reported: HashSet::new(),
        path_nodes: 0,
        seen: HashSet::new(),
        media: media::Media::default(),
        place,
        path_transform: place,
    };
    // The root's viewBox group, when usvg made one, folds into the import's
    // group.
    let root = tree.root();
    let (content, view_box) = match root.children() {
        [usvg::Node::Group(g)] if is_plain(g) && c.sources.get(g.id()).is_none() => {
            (g.as_ref(), affine(g.transform()))
        }
        _ => (root, IDENTITY),
    };
    let children = c.children(content, 0);
    let mut top = ArtNode::new(
        name,
        ArtKind::Group {
            children,
            clip: None,
            mask: None,
        },
    );
    c.report_omissions();
    top.transform = compose(&place, &view_box);
    top.validate().map_err(|e| ImportError {
        code: "range",
        at_name: e.field == ArtField::Name,
        message: if e.field == ArtField::Name {
            e.message
        } else {
            format!("the imported artwork cannot be placed: {}", e.message)
        },
    })?;
    let size = tree.size();
    let Converter {
        mut supported,
        mut unsupported,
        path_nodes,
        media,
        ..
    } = c;
    fold_copies(&mut unsupported);
    scan::truncate(&mut supported);
    scan::truncate(&mut unsupported);
    let report = SvgImportReport {
        file_name: String::new(),
        sha256: String::new(),
        size_pt: [
            f64::from(size.width()) * PT_PER_PX,
            f64::from(size.height()) * PT_PER_PX,
        ],
        view_box: scanned.view_box,
        unit: scanned.unit,
        supported,
        unsupported,
        external_refs: scanned.external_refs,
        art_nodes: group::count(std::slice::from_ref(&top)),
        path_nodes,
    };
    Ok((top, report, media.assets))
}

/// A group with nothing of its own but a transform.
fn is_plain(g: &usvg::Group) -> bool {
    g.clip_path().is_none()
        && g.mask().is_none()
        && g.filters().is_empty()
        && g.opacity().get() == 1.0
        && g.blend_mode() == usvg::BlendMode::Normal
}

fn affine(t: usvg::Transform) -> [f64; 6] {
    [t.sx, t.ky, t.kx, t.sy, t.tx, t.ty].map(f64::from)
}

fn blend(mode: usvg::BlendMode) -> Option<BlendMode> {
    Some(match mode {
        usvg::BlendMode::Normal => BlendMode::Normal,
        usvg::BlendMode::Multiply => BlendMode::Multiply,
        usvg::BlendMode::Screen => BlendMode::Screen,
        usvg::BlendMode::Overlay => BlendMode::Overlay,
        usvg::BlendMode::Darken => BlendMode::Darken,
        usvg::BlendMode::Lighten => BlendMode::Lighten,
        usvg::BlendMode::SoftLight => BlendMode::SoftLight,
        usvg::BlendMode::HardLight => BlendMode::HardLight,
        _ => return None,
    })
}

fn filter_name(kind: &usvg::filter::Kind) -> &'static str {
    use usvg::filter::Kind;
    match kind {
        Kind::Blend(_) => "feBlend",
        Kind::ColorMatrix(_) => "feColorMatrix",
        Kind::ComponentTransfer(_) => "feComponentTransfer",
        Kind::Composite(_) => "feComposite",
        Kind::ConvolveMatrix(_) => "feConvolveMatrix",
        Kind::DiffuseLighting(_) => "feDiffuseLighting",
        Kind::DisplacementMap(_) => "feDisplacementMap",
        Kind::DropShadow(_) => "feDropShadow",
        Kind::Flood(_) => "feFlood",
        Kind::GaussianBlur(_) => "feGaussianBlur",
        Kind::Image(_) => "feImage",
        Kind::Merge(_) => "feMerge",
        Kind::Morphology(_) => "feMorphology",
        Kind::Offset(_) => "feOffset",
        Kind::SpecularLighting(_) => "feSpecularLighting",
        Kind::Tile(_) => "feTile",
        Kind::Turbulence(_) => "feTurbulence",
    }
}

struct Converter<'a> {
    sources: &'a HashMap<String, Source>,
    supported: Vec<SvgReportEntry>,
    unsupported: Vec<SvgReportEntry>,
    /// Defs already reported (`code`, id): a gradient used by many paths
    /// is listed once.
    reported: HashSet<(&'static str, String)>,
    path_nodes: usize,
    seen: HashSet<String>,
    media: media::Media,
    place: [f64; 6],
    path_transform: [f64; 6],
}

/// What a path's or group's entry says beyond its counts.
#[derive(Default)]
struct Notes {
    partial: bool,
    notes: Vec<String>,
}

impl Notes {
    fn partial(&mut self, note: impl Into<String>) {
        self.partial = true;
        self.notes.push(note.into());
    }
}

impl Converter<'_> {
    fn source(&self, id: &str) -> Option<&Source> {
        self.sources.get(id)
    }

    /// An entry about element `id` (a def or a shape), as `tag` when the
    /// file has no such element.
    fn entry(
        &self,
        id: &str,
        tag: &str,
        status: SvgStatus,
        code: &str,
        message: String,
        owner: Option<&str>,
    ) -> SvgReportEntry {
        let source = self.source(id);
        SvgReportEntry {
            tag: source.map_or(tag, |s| s.tag.as_str()).to_string(),
            svg_id: source.and_then(|s| s.svg_id.clone()),
            line: source.map(|s| s.line),
            status,
            code: code.into(),
            message,
            owner: owner.map(str::to_string),
            converted_from: None,
        }
    }

    /// Report a def (gradient, pattern, clip, mask, filter) once per id.
    /// usvg copies a def it resolves per element (an `objectBoundingBox`
    /// gradient, for one) under an id the file does not have: such a copy
    /// is listed once per message, and [`fold_copies`] drops it when the
    /// file's own def says the same.
    fn report_def(
        &mut self,
        id: &str,
        tag: &str,
        status: SvgStatus,
        code: &'static str,
        message: String,
        owner: Option<&str>,
    ) {
        let key = match self.source(id) {
            Some(_) => id.to_string(),
            None => format!("\u{0}{message}"),
        };
        if !self.reported.insert((code, key)) {
            return;
        }
        let entry = self.entry(id, tag, status, code, message, owner);
        self.unsupported.push(entry);
    }

    fn report_omissions(&mut self) {
        // usvg can drop a whole element (e.g. a broken data URL, an
        // unresolved textPath or a face with no displayable characters).
        let mut missing = self
            .sources
            .iter()
            .filter(|(id, source)| {
                matches!(source.tag.as_str(), "image" | "text") && !self.seen.contains(*id)
            })
            .collect::<Vec<_>>();
        missing.sort_by_key(|(id, source)| (source.line, *id));
        for (id, source) in missing {
            let reason = match source.tag.as_str() {
                "image" if !source.embedded => {
                    "Linked image left unresolved. Embed the PNG or JPEG explicitly before import."
                }
                "image" => "Image is unused, hidden or unsupported. Embed a valid PNG or JPEG.",
                _ => {
                    "Text is unused or could not be laid out. Check its characters and local path reference."
                }
            };
            self.unsupported.push(self.entry(
                id,
                &source.tag,
                SvgStatus::Skipped,
                &source.tag,
                reason.into(),
                None,
            ));
        }
    }

    fn children(&mut self, g: &usvg::Group, clip_depth: usize) -> Vec<ArtNode> {
        g.children()
            .iter()
            .filter_map(|node| match node {
                usvg::Node::Group(g) => self.group(g, clip_depth),
                usvg::Node::Path(p) => self.path(p),
                usvg::Node::Text(t) => self.text(t),
                usvg::Node::Image(img) => self.image(img, g.id()),
            })
            .collect()
    }

    fn group(&mut self, g: &usvg::Group, clip_depth: usize) -> Option<ArtNode> {
        let mut notes = Notes::default();
        for filter in g.filters() {
            let names: Vec<&str> = filter
                .primitives()
                .iter()
                .map(|p| filter_name(p.kind()))
                .collect();
            let message = format!(
                "filter ({}) is left out; the content draws unfiltered",
                names.join(", ")
            );
            self.report_def(
                filter.id(),
                "filter",
                SvgStatus::Skipped,
                "filter",
                message,
                None,
            );
            notes.partial(format!("its filter ({}) is left out", names.join(", ")));
        }
        let mut union = None;
        let clip = match g.clip_path() {
            None => None,
            Some(_) if clip_depth >= MAX_CLIP_DEPTH => {
                self.report_def(
                    g.clip_path().map_or("", |c| c.id()),
                    "clipPath",
                    SvgStatus::Skipped,
                    "clip_path",
                    format!(
                        "clip-path is left out: clips nest more than {MAX_CLIP_DEPTH} deep; the \
                         content draws unclipped"
                    ),
                    None,
                );
                notes.partial("its clip is left out");
                None
            }
            Some(cp) => match self.clip(cp) {
                Ok(node) if matches!(node.kind, ArtKind::Group { .. }) && g.mask().is_none() => {
                    self.supported.push(self.entry(
                        cp.id(),
                        "clipPath",
                        SvgStatus::Editable,
                        "clip_path",
                        "Union of clip shapes kept as an editable alpha mask.".into(),
                        None,
                    ));
                    union = Some(node);
                    None
                }
                Ok(node) if matches!(node.kind, ArtKind::Group { .. }) => {
                    self.report_def(cp.id(), "clipPath", SvgStatus::Skipped, "clip_path",
                        "A multi-shape clip cannot share an opacity mask here. Combine its paths first.".into(), None);
                    notes.partial("multi-shape clip left off");
                    None
                }
                Ok(node) => Some(node),
                Err(why) => {
                    self.report_def(
                        cp.id(),
                        "clipPath",
                        SvgStatus::Skipped,
                        "clip_path",
                        format!("clip-path is left out: {why}; the content draws unclipped"),
                        None,
                    );
                    notes.partial("its clip is left out");
                    None
                }
            },
        };
        let depth = clip_depth + usize::from(clip.is_some());
        let mut children = self.children(
            g,
            depth + usize::from(g.mask().is_some() || union.is_some()),
        );
        let source = self.source(g.id()).cloned();
        let opacity = f64::from(g.opacity().get());
        let mode = blend(g.blend_mode());
        if opacity != 1.0 || g.blend_mode() != usvg::BlendMode::Normal {
            let what = match mode {
                Some(BlendMode::Normal) => format!("opacity {opacity}"),
                _ => format!("opacity {opacity} and blend {:?}", g.blend_mode()),
            };
            let single_path = clip.is_none()
                && matches!(children.as_slice(), [only] if matches!(only.kind, ArtKind::Path { .. }));
            match (single_path, mode) {
                (true, Some(mode)) => {
                    let only = &mut children[0];
                    let mut slots = only.appearance.slots().to_vec();
                    for slot in &mut slots {
                        slot.opacity = (slot.opacity * opacity).clamp(0.0, 1.0);
                        if slot.blend == BlendMode::Normal {
                            slot.blend = mode;
                        }
                    }
                    let overlapping = slots.len() > 1;
                    only.appearance = Appearance::from_slots(slots);
                    if overlapping {
                        let message = format!(
                            "its {what} is applied to each of the path's slots, which then \
                             show through each other"
                        );
                        let entry = self.entry(
                            g.id(),
                            "g",
                            SvgStatus::Partial,
                            "group_opacity",
                            message,
                            None,
                        );
                        self.unsupported.push(entry);
                        if let Some(last) = self.supported.last_mut() {
                            last.status = SvgStatus::Partial;
                            last.message
                                .push_str("; its group's opacity is on its slots");
                        }
                    }
                }
                _ => {
                    let message = format!(
                        "the group's {what} is left out: a group of several items has no \
                         opacity or blend of its own yet"
                    );
                    let entry = self.entry(
                        g.id(),
                        "g",
                        SvgStatus::Skipped,
                        "group_opacity",
                        message,
                        None,
                    );
                    self.unsupported.push(entry);
                    notes.partial(format!("its {what} is left out"));
                }
            }
        }
        let transform = affine(g.transform());
        // A group usvg made for one element's transform or opacity (no id
        // of its own) holding one node is that node.
        if source.as_ref().is_none_or(|s| s.tag == "image")
            && clip.is_none()
            && union.is_none()
            && g.mask().is_none()
            && children.len() == 1
        {
            let mut only = children.pop().expect("one child");
            only.transform = compose(&transform, &only.transform);
            // What the group could not carry is the element's: its entry,
            // the last one pushed (a child's entry follows its own
            // children's), says so.
            if notes.partial
                && let Some(entry) = self.supported.last_mut()
            {
                entry.status = SvgStatus::Partial;
                for note in &notes.notes {
                    entry.message.push_str("; ");
                    entry.message.push_str(note);
                }
            }
            return Some(only);
        }
        if children.is_empty() {
            return None;
        }
        let mask = if let Some(node) = union {
            let m =
                carto_core::art::GroupMask::new(node.id, carto_core::art::MaskKind::Alpha, false);
            children.push(node);
            Some(m)
        } else if let Some(mask) = g.mask() {
            match self.mask(mask, depth) {
                Some((node, m)) => {
                    children.push(node);
                    Some(m)
                }
                None => {
                    self.report_def(
                        mask.id(),
                        "mask",
                        SvgStatus::Skipped,
                        "mask",
                        "Empty, chained or over-depth mask omitted. The contents draw unmasked."
                            .into(),
                        None,
                    );
                    notes.partial("mask left off");
                    None
                }
            }
        } else {
            None
        };
        let tag = source.as_ref().map_or("g", |s| s.tag.as_str()).to_string();
        let name = source
            .as_ref()
            .and_then(|s| s.svg_id.as_deref())
            .map_or_else(|| tag.clone(), |id| art_name(id, &tag));
        let count = children.len();
        let (code, clip_id) = match clip {
            Some(by) => {
                let id = by.id;
                children.push(by);
                ("clipping_group", Some(id))
            }
            None if mask.is_some() => ("masked_group", None),
            None => ("group", None),
        };
        let mut node = ArtNode::new(
            name,
            ArtKind::Group {
                children,
                clip: clip_id,
                mask,
            },
        );
        node.transform = transform;
        let mut message = format!("{count} item(s)");
        if clip_id.is_some() {
            message.push_str(", clipped by its clip-path's shape");
        }
        for note in &notes.notes {
            message.push_str("; ");
            message.push_str(note);
        }
        let status = if notes.partial {
            SvgStatus::Partial
        } else {
            SvgStatus::Editable
        };
        let entry = SvgReportEntry {
            tag,
            svg_id: source.as_ref().and_then(|s| s.svg_id.clone()),
            line: source.as_ref().map(|s| s.line),
            status,
            code: code.into(),
            message,
            owner: None,
            converted_from: None,
        };
        self.supported.push(entry);
        Some(node)
    }

    /// Multiple shapes form a union, not a compound path (opposite
    /// windings must not cancel). Keep them as an editable alpha mask.
    fn clip(&mut self, cp: &usvg::ClipPath) -> Result<ArtNode, String> {
        if cp.clip_path().is_some() {
            return Err("it is clipped by another clip-path".into());
        }
        let mut found = Vec::new();
        collect_clip_paths(cp.root(), IDENTITY, &mut found)?;
        if found.len() > 1 {
            let mut children = Vec::new();
            for (path, transform) in found {
                let mut child = self.clip_shape(cp, path, transform)?;
                child.appearance = Appearance::fill(Paint::solid(Color::WHITE));
                children.push(child);
            }
            return Ok(ArtNode::new(
                "Clip shapes",
                ArtKind::Group {
                    children,
                    clip: None,
                    mask: None,
                },
            ));
        }
        let [(path, inner)] = found.as_slice() else {
            return Err(format!("it has {} shapes, not one", found.len()));
        };
        self.clip_shape(cp, path, *inner)
    }

    fn clip_shape(
        &mut self,
        cp: &usvg::ClipPath,
        path: &usvg::Path,
        inner: [f64; 6],
    ) -> Result<ArtNode, String> {
        let (mut subpaths, _) = subpaths_of(path.data())?;
        if subpaths.is_empty() {
            return Err("its shape draws nothing".into());
        }
        for subpath in &mut subpaths {
            subpath.closed = true;
        }
        let fill_rule = match path.fill().map(usvg::Fill::rule) {
            Some(usvg::FillRule::EvenOdd) => FillRule::Evenodd,
            _ => FillRule::Nonzero,
        };
        self.path_nodes += subpaths.iter().map(|s| s.nodes.len()).sum::<usize>();
        let source = self.source(cp.id());
        let name = source
            .and_then(|s| s.svg_id.as_deref())
            .map_or_else(|| "clip".to_string(), |id| art_name(id, "clip"));
        let mut node = ArtNode::new(
            name,
            ArtKind::Path {
                subpaths,
                fill_rule,
            },
        );
        node.transform = compose(&affine(cp.transform()), &inner);
        Ok(node)
    }

    /// A path node; `None`, reported, when none of its subpaths can be
    /// imported.
    fn path(&mut self, p: &usvg::Path) -> Option<ArtNode> {
        self.path_transform = compose(&self.place, &affine(p.abs_transform()));
        let source = self.source(p.id()).cloned();
        let tag = source
            .as_ref()
            .map_or("path", |s| s.tag.as_str())
            .to_string();
        let converted_from = match &source {
            Some(s) => s.converted_from.map(str::to_string),
            None => Some("marker".to_string()),
        };
        let mut notes = Notes::default();
        let (subpaths, dropped) = match subpaths_of(p.data()) {
            Ok(found) => found,
            Err(why) => {
                let entry = self.entry(p.id(), &tag, SvgStatus::Skipped, "out_of_range", why, None);
                self.unsupported.push(entry);
                return None;
            }
        };
        for _ in 0..dropped {
            let entry = self.entry(
                p.id(),
                &tag,
                SvgStatus::Skipped,
                "degenerate_subpath",
                "a subpath of fewer than two nodes draws nothing and is dropped".into(),
                None,
            );
            self.unsupported.push(entry);
        }
        if subpaths.is_empty() {
            return None;
        }
        let fill = p.fill().map(|f| {
            let (paint, alpha) = self.paint(f.paint(), &mut notes);
            let mut slot = AppearanceSlot::new(SlotId::new(), SlotKind::Fill, paint);
            slot.opacity = (f64::from(f.opacity().get()) * alpha).clamp(0.0, 1.0);
            slot
        });
        let stroke = p.stroke().map(|s| self.stroke(s, &mut notes));
        let slots: Vec<AppearanceSlot> = match p.paint_order() {
            usvg::PaintOrder::StrokeAndFill => stroke.into_iter().chain(fill).collect(),
            usvg::PaintOrder::FillAndStroke => fill.into_iter().chain(stroke).collect(),
        };
        let fill_rule = match p.fill().map(usvg::Fill::rule) {
            Some(usvg::FillRule::EvenOdd) => FillRule::Evenodd,
            _ => FillRule::Nonzero,
        };
        let nodes: usize = subpaths.iter().map(|s| s.nodes.len()).sum();
        self.path_nodes += nodes;
        let count = subpaths.len();
        let name = source
            .as_ref()
            .and_then(|s| s.svg_id.as_deref())
            .map_or_else(|| tag.clone(), |id| art_name(id, &tag));
        let mut node = ArtNode::new(
            name,
            ArtKind::Path {
                subpaths,
                fill_rule,
            },
        );
        node.visible = p.is_visible();
        node.appearance = Appearance::from_slots(slots);
        let mut message = format!("{count} subpath(s), {nodes} node(s)");
        if let Some(from) = &converted_from {
            message.push_str(&format!(", converted from {from} to cubic Bézier nodes"));
        }
        if node.appearance.slots().is_empty() {
            message.push_str("; no fill or stroke");
        }
        if !node.visible {
            message.push_str("; hidden");
        }
        for note in &notes.notes {
            message.push_str("; ");
            message.push_str(note);
        }
        let status = if notes.partial {
            SvgStatus::Partial
        } else {
            SvgStatus::Editable
        };
        self.supported.push(SvgReportEntry {
            tag,
            svg_id: source.as_ref().and_then(|s| s.svg_id.clone()),
            line: source.as_ref().map(|s| s.line),
            status,
            code: "path".into(),
            message,
            owner: None,
            converted_from,
        });
        Some(node)
    }

    fn stroke(&mut self, s: &usvg::Stroke, notes: &mut Notes) -> AppearanceSlot {
        let (paint, alpha) = self.paint(s.paint(), notes);
        let mut width_pt = f64::from(s.width().get());
        if width_pt > MAX_ART_EXTENT_PT {
            width_pt = MAX_ART_EXTENT_PT;
            notes.partial(format!("its stroke is narrowed to {MAX_ART_EXTENT_PT}"));
        }
        let cap = match s.linecap() {
            usvg::LineCap::Butt => LineCap::Butt,
            usvg::LineCap::Round => LineCap::Round,
            usvg::LineCap::Square => LineCap::Square,
        };
        let join = match s.linejoin() {
            usvg::LineJoin::Miter => LineJoin::Miter,
            usvg::LineJoin::MiterClip => {
                notes.partial("its miter-clip joins are drawn as miter joins");
                self.flag_stroke("stroke_miter_clip", "miter-clip joins are drawn as miters");
                LineJoin::Miter
            }
            usvg::LineJoin::Round => LineJoin::Round,
            usvg::LineJoin::Bevel => LineJoin::Bevel,
        };
        let miter = s.miterlimit().get();
        if join == LineJoin::Miter && miter != 4.0 {
            notes.partial(format!("its miter limit {miter} is drawn as 4"));
            self.flag_stroke(
                "stroke_miter_limit",
                "a miter limit other than 4 is drawn as 4",
            );
        }
        let dash = s.dasharray().and_then(|d| {
            let lengths: Vec<f64> = d.iter().map(|v| f64::from(*v)).collect();
            let ok = !lengths.is_empty()
                && lengths.len() <= MAX_DASH_LENGTHS
                && lengths.len().is_multiple_of(2)
                && lengths
                    .iter()
                    .all(|v| v.is_finite() && (0.0..=MAX_ART_EXTENT_PT).contains(v))
                && lengths.iter().any(|v| *v > 0.0);
            if !ok {
                notes.partial("its dash pattern is drawn solid");
                self.flag_stroke("stroke_dash", "a dash pattern out of range is drawn solid");
            }
            ok.then_some(lengths)
        });
        if dash.is_some() && s.dashoffset() != 0.0 {
            notes.partial(format!("its dash offset {} is drawn as 0", s.dashoffset()));
            self.flag_stroke("stroke_dash_offset", "a dash offset is drawn as 0");
        }
        let kind = SlotKind::Stroke {
            width_profile: Vec::new(),
            markers: Default::default(),
            width_pt,
            cap,
            join,
            dash,
            align: StrokeAlign::Center,
        };
        let mut slot = AppearanceSlot::new(SlotId::new(), kind, paint);
        slot.opacity = (f64::from(s.opacity().get()) * alpha).clamp(0.0, 1.0);
        slot
    }

    /// A stroke feature a slot cannot hold, listed once for the file.
    fn flag_stroke(&mut self, code: &'static str, message: &str) {
        if self.reported.insert((code, String::new())) {
            let entry = self.entry(
                "",
                "path",
                SvgStatus::Partial,
                code,
                format!("{message} (each path that has it says so)"),
                None,
            );
            self.unsupported.push(entry);
        }
    }

    /// The solid paint a usvg paint becomes and the opacity its colour
    /// carries: a gradient's or a pattern's average, reported.
    fn paint(&mut self, paint: &usvg::Paint, notes: &mut Notes) -> (Paint, f64) {
        let (mean, tag, code, id, owner) = match paint {
            usvg::Paint::Color(c) => {
                return (Paint::solid(Color::rgb(c.red, c.green, c.blue)), 1.0);
            }
            usvg::Paint::LinearGradient(g) => (
                stops_mean(g.stops()),
                "linearGradient",
                "gradient",
                g.id(),
                "#877",
            ),
            usvg::Paint::RadialGradient(g) => (
                stops_mean(g.stops()),
                "radialGradient",
                "gradient",
                g.id(),
                "#877",
            ),
            usvg::Paint::Pattern(p) => {
                if let Some(paint) = self.pattern(p) {
                    return (paint, 1.);
                }
                (group_mean(p.root()), "pattern", "pattern", p.id(), "")
            }
        };
        let color = mean.color().unwrap_or(Color::rgba(0, 0, 0, 0));
        let hex = format!("#{:02x}{:02x}{:02x}", color.r, color.g, color.b);
        self.report_def(
            id,
            tag,
            SvgStatus::Partial,
            code,
            format!("{tag} is drawn in its average colour {hex}"),
            (!owner.is_empty()).then_some(owner),
        );
        notes.partial(format!("its {tag} is drawn in its average colour {hex}"));
        (
            Paint::solid(Color::rgb(color.r, color.g, color.b)),
            f64::from(color.a) / 255.0,
        )
    }
}

/// Without the entries of usvg's copies of a def (no id or line of the
/// file's) that an entry of the file's own def repeats: the same code and
/// message.
fn fold_copies(entries: &mut Vec<SvgReportEntry>) {
    const DEFS: [&str; 5] = ["gradient", "pattern", "clip_path", "mask", "filter"];
    let known: HashSet<(String, String)> = entries
        .iter()
        .filter(|e| e.line.is_some() && DEFS.contains(&e.code.as_str()))
        .map(|e| (e.code.clone(), e.message.clone()))
        .collect();
    entries.retain(|e| {
        e.line.is_some()
            || !DEFS.contains(&e.code.as_str())
            || !known.contains(&(e.code.clone(), e.message.clone()))
    });
}

/// The paths of a clip-path's content with their transforms in the clip's
/// space; why it is not one plain shape otherwise.
fn collect_clip_paths<'a>(
    g: &'a usvg::Group,
    t: [f64; 6],
    out: &mut Vec<(&'a usvg::Path, [f64; 6])>,
) -> Result<(), String> {
    for node in g.children() {
        match node {
            usvg::Node::Path(p) if p.is_visible() => out.push((p, t)),
            usvg::Node::Path(_) => {}
            usvg::Node::Group(child) => {
                if child.clip_path().is_some() || !is_plain(child) {
                    return Err("a shape in it is clipped, masked or filtered".into());
                }
                collect_clip_paths(child, compose(&t, &affine(child.transform())), out)?;
            }
            usvg::Node::Text(_) => return Err("it clips with text".into()),
            usvg::Node::Image(_) => return Err("it clips with an image".into()),
        }
    }
    Ok(())
}

/// Subpaths of `data` and how many were dropped for having fewer than two
/// nodes; why not when a coordinate is out of range. Node ids run from 1
/// over all subpaths.
fn subpaths_of(data: &usvg::tiny_skia_path::Path) -> Result<(Vec<Subpath>, usize), String> {
    use std::fmt::Write;
    let mut runs: Vec<String> = Vec::new();
    let mut d = String::new();
    let mut start = (0.0_f32, 0.0_f32);
    let mut open = false;
    for segment in data.segments() {
        match segment {
            PathSegment::MoveTo(p) => {
                if !d.is_empty() {
                    runs.push(std::mem::take(&mut d));
                }
                let _ = write!(d, "M{} {}", p.x, p.y);
                start = (p.x, p.y);
                open = true;
            }
            PathSegment::LineTo(p) => {
                restart(&mut d, &mut open, start);
                let _ = write!(d, " L{} {}", p.x, p.y);
            }
            PathSegment::QuadTo(c, p) => {
                restart(&mut d, &mut open, start);
                let _ = write!(d, " Q{} {} {} {}", c.x, c.y, p.x, p.y);
            }
            PathSegment::CubicTo(c1, c2, p) => {
                restart(&mut d, &mut open, start);
                let _ = write!(d, " C{} {} {} {} {} {}", c1.x, c1.y, c2.x, c2.y, p.x, p.y);
            }
            PathSegment::Close => {
                if open {
                    d.push_str(" Z");
                    runs.push(std::mem::take(&mut d));
                    open = false;
                }
            }
        }
    }
    if !d.is_empty() {
        runs.push(d);
    }
    let mut subpaths = Vec::new();
    let mut dropped = 0;
    for run in &runs {
        match parse_svg_d(run) {
            Ok(found) => subpaths.extend(found),
            Err(e) => {
                let in_range = data.points().iter().all(|p| {
                    f64::from(p.x).abs() <= MAX_ART_EXTENT_PT
                        && f64::from(p.y).abs() <= MAX_ART_EXTENT_PT
                });
                if !in_range {
                    return Err(format!(
                        "its coordinates pass ±{MAX_ART_EXTENT_PT} user units: {}",
                        e.message
                    ));
                }
                dropped += 1;
            }
        }
    }
    let mut id = 1;
    for subpath in &mut subpaths {
        for node in &mut subpath.nodes {
            node.id = id;
            id += 1;
        }
    }
    if !subpaths.is_empty() {
        validate_subpaths(&subpaths).map_err(|e| e.message)?;
    }
    Ok((subpaths, dropped))
}

/// After a close, drawing goes on from the closed subpath's start.
fn restart(d: &mut String, open: &mut bool, start: (f32, f32)) {
    use std::fmt::Write;
    if !*open {
        let _ = write!(d, "M{} {}", start.0, start.1);
        *open = true;
    }
}

/// A colour as premultiplied RGBA sums with a weight, for averages (as
/// `carto_render::svg_symbol` averages a marker's gradients).
#[derive(Default, Clone, Copy)]
struct Mean {
    rgba: [f64; 4],
    weight: f64,
}

impl Mean {
    fn add(&mut self, c: Color, weight: f64) {
        let a = f64::from(c.a) / 255.0;
        for (sum, v) in self.rgba.iter_mut().zip([c.r, c.g, c.b]) {
            *sum += f64::from(v) * a * weight;
        }
        self.rgba[3] += a * weight;
        self.weight += weight;
    }

    fn color(&self) -> Option<Color> {
        if self.weight <= 0.0 {
            return None;
        }
        let a = self.rgba[3] / self.weight;
        if a <= 0.0 {
            return Some(Color::rgba(0, 0, 0, 0));
        }
        let channel = |v: f64| (v / self.rgba[3]).round().clamp(0.0, 255.0) as u8;
        Some(Color::rgba(
            channel(self.rgba[0]),
            channel(self.rgba[1]),
            channel(self.rgba[2]),
            (a * 255.0).round().clamp(0.0, 255.0) as u8,
        ))
    }
}

fn usvg_color(c: usvg::Color, opacity: f32) -> Color {
    Color::rgba(
        c.red,
        c.green,
        c.blue,
        (opacity.clamp(0.0, 1.0) * 255.0).round() as u8,
    )
}

/// The average colour along a gradient over 0..1, padded with its end
/// colours.
fn stops_mean(stops: &[usvg::Stop]) -> Mean {
    let mut mean = Mean::default();
    let points: Vec<(f32, Color)> = stops
        .iter()
        .map(|s| (s.offset().get(), usvg_color(s.color(), s.opacity().get())))
        .collect();
    let (Some(first), Some(last)) = (points.first(), points.last()) else {
        return mean;
    };
    mean.add(first.1, f64::from(first.0.max(0.0)));
    for pair in points.windows(2) {
        let span = f64::from((pair[1].0 - pair[0].0).max(0.0));
        mean.add(pair[0].1, span / 2.0);
        mean.add(pair[1].1, span / 2.0);
    }
    mean.add(last.1, f64::from((1.0 - last.0).max(0.0)));
    if mean.weight <= 0.0 {
        mean.add(first.1, 1.0);
    }
    mean
}

/// The average solid fill colour of a pattern's paths, by their bounding
/// boxes' areas.
fn group_mean(g: &usvg::Group) -> Mean {
    let mut mean = Mean::default();
    let mut stack = vec![g];
    while let Some(g) = stack.pop() {
        for node in g.children() {
            match node {
                usvg::Node::Group(child) => stack.push(child),
                usvg::Node::Path(p) if p.is_visible() => {
                    let b = p.abs_bounding_box();
                    let area = f64::from(b.width() * b.height()).max(1e-6);
                    let color = match p.fill().map(|f| (f.paint(), f.opacity().get())) {
                        Some((usvg::Paint::Color(c), opacity)) => Some(usvg_color(*c, opacity)),
                        Some((usvg::Paint::LinearGradient(g), _)) => stops_mean(g.stops()).color(),
                        Some((usvg::Paint::RadialGradient(g), _)) => stops_mean(g.stops()).color(),
                        _ => None,
                    };
                    if let Some(c) = color {
                        mean.add(c, area);
                    }
                }
                _ => {}
            }
        }
    }
    mean
}
