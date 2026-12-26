//! The bounded read of an SVG's XML before usvg sees it (#907): byte and
//! entity bounds, the parse, the depth and reference-expansion bounds, the
//! external references and skipped elements, and the ids every element is
//! given so the converted tree can be traced to the file. See the parent
//! module's documentation for the order of the steps.

use std::collections::{HashMap, HashSet};

use usvg::roxmltree::{self, Document, Node, NodeId, ParsingOptions};

use super::{
    MAX_ELEMENT_DEPTH, MAX_ENTITY_EXPANSION_BYTES, MAX_EXPANDED_ELEMENTS, MAX_REPORT_ENTRIES,
    MAX_XML_NODES, SvgExternalRef, SvgReportEntry, SvgStatus,
};

const SVG_NS: &str = "http://www.w3.org/2000/svg";

/// The deepest the reference count recurses: elements nested
/// [`MAX_ELEMENT_DEPTH`] deep, through references to elements nested as
/// deep, a few times over.
const MAX_REFERENCE_LEVEL: usize = 8 * MAX_ELEMENT_DEPTH;

/// The longest `href` kept in a report.
const MAX_HREF_BYTES: usize = 512;

/// Why a file was refused: a `ValidationProblem` code and a message.
#[derive(Debug)]
pub(super) struct Refusal {
    pub code: &'static str,
    pub message: String,
}

fn refuse<T>(code: &'static str, message: impl Into<String>) -> Result<T, Refusal> {
    Err(Refusal {
        code,
        message: message.into(),
    })
}

/// Where an element of the file is, for the report.
#[derive(Debug, Clone)]
pub(super) struct Source {
    pub tag: String,
    pub line: u32,
    /// Its `id` in the file; `None` when the import gave it one.
    pub svg_id: Option<String>,
    /// For a shape, what it is converted from (`rect`, …, `arc`).
    pub converted_from: Option<&'static str>,
    pub embedded: bool,
}

/// What the scan found.
pub(super) struct Scanned {
    /// The file's text with an `id` on every SVG element that had none.
    pub annotated: String,
    /// Every element id in `annotated` (the file's and the given ones) and
    /// where its element is.
    pub sources: HashMap<String, Source>,
    pub unsupported: Vec<SvgReportEntry>,
    pub external_refs: Vec<SvgExternalRef>,
    pub view_box: Option<[f64; 4]>,
    pub unit: String,
}

/// The options both parses use: a DTD allowed (Illustrator writes one;
/// its entities were measured first), the node count bounded.
pub(super) fn parsing_options<'a>() -> ParsingOptions<'a> {
    ParsingOptions {
        allow_dtd: true,
        nodes_limit: MAX_XML_NODES,
        ..ParsingOptions::default()
    }
}

/// A roxmltree error as a refusal.
pub(super) fn parse_refusal(e: roxmltree::Error) -> Refusal {
    match e {
        roxmltree::Error::NodesLimitReached => Refusal {
            code: "range",
            message: format!("the SVG has more than {MAX_XML_NODES} XML nodes"),
        },
        roxmltree::Error::EntityReferenceLoop(_) => Refusal {
            code: "range",
            message: format!("the SVG's entities expand too far: {e}"),
        },
        e => Refusal {
            code: "format",
            message: format!("the SVG is not well-formed XML: {e}"),
        },
    }
}

/// Scan `bytes`; see the module documentation.
pub(super) fn scan(bytes: &[u8]) -> Result<Scanned, Refusal> {
    if bytes.starts_with(&[0x1f, 0x8b]) {
        return refuse(
            "format",
            "the file is gzip-compressed (SVGZ), which is not read; decompress it to an .svg first",
        );
    }
    let text =
        std::str::from_utf8(bytes).or_else(|_| refuse("format", "the SVG is not UTF-8 text"))?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let lines = Lines::new(text);
    let mut external_refs = Vec::new();
    external_dtd(text, &lines, &mut external_refs);
    check_entities(text, &lines, &mut external_refs)?;
    let doc = Document::parse_with_options(text, parsing_options()).map_err(parse_refusal)?;
    // `<?xml-stylesheet href="…"?>`: a style sheet outside the file.
    for (node, pi) in doc
        .root()
        .children()
        .filter_map(|n| n.pi().map(|pi| (n, pi)))
    {
        if pi.target == "xml-stylesheet"
            && let Some(href) = pi.value.and_then(pseudo_href)
            && !is_internal(href)
        {
            external_refs.push(SvgExternalRef {
                tag: "?xml-stylesheet".into(),
                attribute: "href".into(),
                href: shorten(href.trim()),
                line: Some(lines.at(node.range().start)),
            });
        }
    }
    let root = doc.root_element();
    if root.tag_name().name() != "svg" || root.tag_name().namespace() != Some(SVG_NS) {
        return refuse(
            "format",
            format!(
                "the document's root is <{}>, not an SVG <svg> element",
                root.tag_name().name()
            ),
        );
    }
    let mut walk = Walk::new(&doc, &lines);
    walk.run(root)?;
    walk.check_expansion(root)?;
    let view_box = root.attribute("viewBox").and_then(parse_view_box);
    let unit = root
        .attribute("width")
        .map(|w| {
            let unit = w.trim().trim_start_matches(|c: char| {
                c.is_ascii_digit() || matches!(c, '.' | '-' | '+' | 'e' | 'E')
            });
            if unit.is_empty() { "px" } else { unit }.to_string()
        })
        .unwrap_or_else(|| "px".into());
    let (annotated, sources) = walk.annotate(text);
    external_refs.append(&mut walk.external_refs);
    let mut unsupported = walk.unsupported;
    truncate(&mut unsupported);
    truncate_refs(&mut external_refs);
    Ok(Scanned {
        annotated,
        sources,
        unsupported,
        external_refs,
        view_box,
        unit,
    })
}

/// At most [`MAX_REPORT_ENTRIES`] entries, the rest counted in a last one.
pub(super) fn truncate(entries: &mut Vec<SvgReportEntry>) {
    if entries.len() > MAX_REPORT_ENTRIES {
        let more = entries.len() - MAX_REPORT_ENTRIES;
        entries.truncate(MAX_REPORT_ENTRIES);
        entries.push(SvgReportEntry {
            tag: "svg".into(),
            svg_id: None,
            line: None,
            status: SvgStatus::Partial,
            code: "truncated".into(),
            message: format!("{more} more entries are not listed"),
            owner: None,
            converted_from: None,
        });
    }
}

fn truncate_refs(refs: &mut Vec<SvgExternalRef>) {
    if refs.len() > MAX_REPORT_ENTRIES {
        let more = refs.len() - MAX_REPORT_ENTRIES;
        refs.truncate(MAX_REPORT_ENTRIES);
        refs.push(SvgExternalRef {
            tag: "svg".into(),
            attribute: "truncated".into(),
            href: format!("{more} more references are not listed"),
            line: None,
        });
    }
}

fn parse_view_box(text: &str) -> Option<[f64; 4]> {
    let values: Vec<f64> = text
        .split(|c: char| c.is_ascii_whitespace() || c == ',')
        .filter(|s| !s.is_empty())
        .map(|s| s.parse::<f64>().ok().filter(|v| v.is_finite()))
        .collect::<Option<_>>()?;
    values.try_into().ok()
}

/// The line numbers of a text: its newlines' byte offsets, found in one
/// pass, so a line is a binary search rather than a count from the start
/// (roxmltree's `text_pos_at` counts from byte 0 every time, which made
/// the scan quadratic in the file's size).
pub(super) struct Lines(Vec<usize>);

impl Lines {
    pub(super) fn new(text: &str) -> Self {
        Lines(
            text.bytes()
                .enumerate()
                .filter_map(|(i, b)| (b == b'\n').then_some(i))
                .collect(),
        )
    }

    /// The 1-based line of byte `at`.
    pub(super) fn at(&self, at: usize) -> u32 {
        let before = self.0.partition_point(|&newline| newline < at);
        u32::try_from(before).map_or(u32::MAX, |n| n.saturating_add(1))
    }
}

fn shorten(href: &str) -> String {
    if href.len() <= MAX_HREF_BYTES {
        return href.to_string();
    }
    let mut end = MAX_HREF_BYTES;
    while !href.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}…", &href[..end])
}

/// Whether a reference stays inside the file: a fragment or a `data:` URL.
fn is_internal(target: &str) -> bool {
    let t = target.trim();
    t.starts_with('#') || t.get(..5).is_some_and(|s| s.eq_ignore_ascii_case("data:"))
}

/// The targets of every `url(…)` in `value`, unquoted.
pub(super) fn url_targets(value: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut rest = value;
    while let Some(at) = find_ascii_ci(rest, "url(") {
        let after = &rest[at + 4..];
        let end = after.find(')').unwrap_or(after.len());
        let target = after[..end].trim().trim_matches(|c| c == '"' || c == '\'');
        out.push(target.trim());
        rest = &after[end..];
    }
    out
}

fn find_ascii_ci(haystack: &str, needle: &str) -> Option<usize> {
    let n = needle.len();
    haystack
        .as_bytes()
        .windows(n)
        .position(|w| w.eq_ignore_ascii_case(needle.as_bytes()))
}

/// Refuse internal entities whose expansion over the document would pass
/// [`MAX_ENTITY_EXPANSION_BYTES`], parameter entities and entity loops;
/// report external entities (never read). Every reference anywhere in the
/// text is counted, those in the DTD too: an upper bound.
fn check_entities(
    text: &str,
    lines: &Lines,
    external: &mut Vec<SvgExternalRef>,
) -> Result<(), Refusal> {
    if !text.contains("<!ENTITY") {
        return Ok(());
    }
    let mut values: HashMap<&str, &str> = HashMap::new();
    let mut search = 0;
    while let Some(found) = text[search..].find("<!ENTITY") {
        let start = search + found;
        let mut rest = text[start + 8..].trim_start();
        if rest.starts_with('%') {
            return refuse(
                "format",
                "the SVG's DTD declares a parameter entity, which is not read",
            );
        }
        let name_end = rest
            .find(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '>' | '<' | '&'))
            .unwrap_or(rest.len());
        let name = &rest[..name_end];
        rest = rest[name_end..].trim_start();
        let consumed;
        if let Some(quote) = rest.chars().next().filter(|c| *c == '"' || *c == '\'') {
            let body = &rest[1..];
            let Some(close) = body.find(quote) else {
                return refuse("format", format!("entity {name:?} is not closed"));
            };
            values.entry(name).or_insert(&body[..close]);
            consumed = text.len() - body.len() + close;
        } else {
            // SYSTEM or PUBLIC: an external entity, never read.
            let decl_end = rest.find('>').unwrap_or(rest.len());
            let decl = &rest[..decl_end];
            // The system literal is the last quoted one (a public id, when
            // there is one, comes first; NDATA follows unquoted).
            let uri = last_literal(decl).unwrap_or(decl).trim();
            external.push(SvgExternalRef {
                tag: "!ENTITY".into(),
                attribute: name.to_string(),
                href: shorten(uri),
                line: Some(lines.at(start)),
            });
            consumed = text.len() - rest.len() + decl_end;
        }
        search = consumed.max(start + 8);
    }
    let mut memo: HashMap<&str, u64> = HashMap::new();
    let mut total: u64 = 0;
    for name in references(text) {
        total = total.saturating_add(expansion(name, &values, &mut memo, &mut Vec::new())?);
        if total > MAX_ENTITY_EXPANSION_BYTES {
            return refuse(
                "range",
                format!(
                    "the SVG's entities would expand to more than {MAX_ENTITY_EXPANSION_BYTES} \
                     bytes"
                ),
            );
        }
    }
    Ok(())
}

/// A document type's external subset (`<!DOCTYPE svg PUBLIC "…" "…">`, as
/// Illustrator writes it), reported and never read.
fn external_dtd(text: &str, lines: &Lines, external: &mut Vec<SvgExternalRef>) {
    let Some(start) = text.find("<!DOCTYPE") else {
        return;
    };
    let rest = &text[start + 9..];
    let end = rest.find(['[', '>']).unwrap_or(rest.len());
    let decl = &rest[..end];
    if !(decl.contains("SYSTEM") || decl.contains("PUBLIC")) {
        return;
    }
    if let Some(uri) = last_literal(decl) {
        external.push(SvgExternalRef {
            tag: "!DOCTYPE".into(),
            attribute: "system".into(),
            href: shorten(uri.trim()),
            line: Some(lines.at(start)),
        });
    }
}

/// The `href` pseudo-attribute of a processing instruction's value.
fn pseudo_href(value: &str) -> Option<&str> {
    let at = value.find("href")?;
    let rest = value[at + 4..].trim_start().strip_prefix('=')?.trim_start();
    let quote = rest.chars().next().filter(|c| *c == '"' || *c == '\'')?;
    let body = &rest[1..];
    body.find(quote).map(|end| &body[..end])
}

/// The last quoted literal of a declaration, `"…"` or `'…'`.
fn last_literal(decl: &str) -> Option<&str> {
    let mut rest = decl;
    let mut last = None;
    while let Some(open) = rest.find(['"', '\'']) {
        let quote = &rest[open..open + 1];
        let body = &rest[open + 1..];
        let close = body.find(quote)?;
        last = Some(&body[..close]);
        rest = &body[close + 1..];
    }
    last
}

/// The names of the entity references `&name;` in `text`, character
/// references and the five predefined entities left out. A name ends at
/// the first character that cannot be in one, so every byte is looked at
/// once whatever the text holds (a `;` searched for from every `&` made a
/// text of `&`s without one quadratic).
fn references(text: &str) -> impl Iterator<Item = &str> {
    text.match_indices('&').filter_map(move |(at, _)| {
        let rest = &text[at + 1..];
        let end = rest
            .find(|c: char| !(c.is_alphanumeric() || matches!(c, '_' | '-' | '.' | ':')))
            .unwrap_or(rest.len());
        let name = &rest[..end];
        let plain = !name.is_empty() && rest[end..].starts_with(';');
        (plain && !matches!(name, "lt" | "gt" | "amp" | "apos" | "quot")).then_some(name)
    })
}

/// How many bytes entity `name` expands to; 0 for one not declared here.
fn expansion<'a>(
    name: &'a str,
    values: &HashMap<&'a str, &'a str>,
    memo: &mut HashMap<&'a str, u64>,
    open: &mut Vec<&'a str>,
) -> Result<u64, Refusal> {
    if let Some(n) = memo.get(name) {
        return Ok(*n);
    }
    let Some(value) = values.get(name) else {
        return Ok(0);
    };
    if open.contains(&name) || open.len() > 32 {
        return refuse(
            "range",
            format!("entity {name:?} refers to itself or nests too deep"),
        );
    }
    open.push(name);
    let mut n = value.len() as u64;
    for inner in references(value) {
        n = n.saturating_add(expansion(inner, values, memo, open)?);
        if n > MAX_ENTITY_EXPANSION_BYTES {
            break;
        }
    }
    open.pop();
    memo.insert(name, n);
    Ok(n)
}

/// What an element that is not imported is reported as: its code, issue
/// and message.
fn skipped(tag: &str) -> Option<(&'static str, Option<&'static str>, &'static str)> {
    Some(match tag {
        "script" => ("script", None, "scripts are never run or imported"),
        "foreignObject" | "iframe" | "video" | "audio" | "canvas" => (
            "foreign_object",
            None,
            "foreign (HTML) content is not imported",
        ),
        "animate" | "animateTransform" | "animateMotion" | "animateColor" | "set" => (
            "animation",
            None,
            "animation is not imported; the file's static drawing is",
        ),
        "tref" => (
            "text",
            None,
            "text references are not supported. Expand them to text before importing.",
        ),
        _ => return None,
    })
}

/// Presentation attributes and properties whose `url(#…)` adds the
/// referenced element's size to the referencing one's.
fn is_marker_property(name: &str) -> bool {
    name.starts_with("marker")
}

struct Walk<'a, 'input> {
    doc: &'a Document<'input>,
    lines: &'a Lines,
    /// The SVG elements, document order.
    elements: Vec<Node<'a, 'input>>,
    ids: HashMap<&'a str, Node<'a, 'input>>,
    unsupported: Vec<SvgReportEntry>,
    external_refs: Vec<SvgExternalRef>,
    /// Path elements whose data has arcs.
    arcs: HashSet<NodeId>,
}

impl<'a, 'input> Walk<'a, 'input> {
    fn new(doc: &'a Document<'input>, lines: &'a Lines) -> Self {
        Walk {
            doc,
            lines,
            elements: Vec::new(),
            ids: HashMap::new(),
            unsupported: Vec::new(),
            external_refs: Vec::new(),
            arcs: HashSet::new(),
        }
    }

    fn line(&self, node: Node) -> u32 {
        self.lines.at(node.range().start)
    }

    fn external(&mut self, node: Node, attribute: &str, href: &str) {
        self.external_refs.push(SvgExternalRef {
            tag: node.tag_name().name().to_string(),
            attribute: attribute.to_string(),
            href: shorten(href.trim()),
            line: Some(self.line(node)),
        });
    }

    fn skip(&mut self, node: Node, code: &str, owner: Option<&str>, message: String) {
        self.unsupported.push(SvgReportEntry {
            tag: node.tag_name().name().to_string(),
            svg_id: node.attribute("id").map(str::to_string),
            line: Some(self.line(node)),
            status: SvgStatus::Skipped,
            code: code.into(),
            message,
            owner: owner.map(str::to_string),
            converted_from: None,
        });
    }

    /// Every element, depth first without recursion: depth bounded, ids
    /// collected, external references and skipped content reported.
    fn run(&mut self, root: Node<'a, 'input>) -> Result<(), Refusal> {
        let mut stack = vec![(root, 1usize, false)];
        while let Some((node, depth, in_skipped)) = stack.pop() {
            if depth > MAX_ELEMENT_DEPTH {
                return refuse(
                    "range",
                    format!(
                        "the SVG's elements nest more than {MAX_ELEMENT_DEPTH} deep (line {})",
                        self.line(node)
                    ),
                );
            }
            let svg = node.tag_name().namespace() == Some(SVG_NS);
            let tag = node.tag_name().name();
            let mut skipping = in_skipped;
            if svg {
                self.elements.push(node);
                if let Some(id) = node.attribute("id") {
                    self.ids.entry(id).or_insert(node);
                }
                if !in_skipped && let Some((code, owner, message)) = skipped(tag) {
                    self.skip(node, code, owner, message.into());
                    skipping = true;
                }
                if tag == "path" && node.attribute("d").is_some_and(|d| d.contains(['A', 'a'])) {
                    self.arcs.insert(node.id());
                }
            }
            let handlers: Vec<&str> = node
                .attributes()
                .map(|a| a.name())
                .filter(|n| n.len() > 2 && n.starts_with("on"))
                .collect();
            if !handlers.is_empty() && !in_skipped {
                let message = format!("event handlers ({}) are never run", handlers.join(", "));
                self.skip(node, "event_handler", None, message);
            }
            for a in node.attributes() {
                let value = a.value();
                if a.name() == "href" && !value.trim().is_empty() && !is_internal(value) {
                    self.external(node, a.name(), value);
                }
                for target in url_targets(value) {
                    if !is_internal(target) {
                        self.external(node, a.name(), target);
                    }
                }
            }
            if svg && tag == "style" {
                let css: String = node.children().filter_map(|c| c.text()).collect();
                for target in url_targets(&css) {
                    if !is_internal(target) {
                        self.external(node, "style", target);
                    }
                }
                let mut rest = css.as_str();
                while let Some(at) = find_ascii_ci(rest, "@import") {
                    let after = rest[at + 7..].trim_start();
                    let end = after.find(';').unwrap_or(after.len());
                    let target = after[..end].trim();
                    if url_targets(target).is_empty() && !is_internal(target) {
                        let quoted = target.trim_matches(|c| c == '"' || c == '\'');
                        self.external(node, "@import", quoted);
                    }
                    rest = &after[end..];
                }
            }
            let children: Vec<_> = node.children().filter(|c| c.is_element()).collect();
            for child in children.into_iter().rev() {
                stack.push((child, depth + 1, skipping));
            }
        }
        Ok(())
    }

    /// Refuse a document that would expand, through its references, to
    /// more than [`MAX_EXPANDED_ELEMENTS`] elements.
    fn check_expansion(&self, root: Node<'a, 'input>) -> Result<(), Refusal> {
        let mut memo = HashMap::new();
        let mut open = HashSet::new();
        let total = self.expanded(root, 0, &mut memo, &mut open)?;
        if total > MAX_EXPANDED_ELEMENTS {
            return refuse(
                "range",
                format!(
                    "the SVG's references, text and embedded images would exceed \
                     the {MAX_EXPANDED_ELEMENTS} unit expansion budget"
                ),
            );
        }
        Ok(())
    }

    /// The elements `node` stands for once its references are expanded:
    /// itself, its children's and its references' (memoized; a reference
    /// back to an element being counted adds nothing, as usvg drops it).
    fn expanded(
        &self,
        node: Node<'a, 'input>,
        level: usize,
        memo: &mut HashMap<NodeId, u64>,
        open: &mut HashSet<NodeId>,
    ) -> Result<u64, Refusal> {
        if let Some(n) = memo.get(&node.id()) {
            return Ok(*n);
        }
        if open.contains(&node.id()) {
            return Ok(0);
        }
        if level > MAX_REFERENCE_LEVEL {
            return refuse(
                "range",
                "the SVG's references nest too deep to import".to_string(),
            );
        }
        open.insert(node.id());
        // Count resources before usvg decodes, shapes or copies them through
        // <use>. A tiny DOM can otherwise contain gigabytes of repeated data.
        // A text byte costs eight units. An image costs one per 64 encoded
        // bytes plus a fixed decoding cost. Preserve the ordinary shape cap.
        let mut n: u64 = match node.tag_name().name() {
            "text" | "tspan" | "textPath" => {
                1 + node
                    .children()
                    .filter(|n| n.is_text())
                    .map(|n| n.text().unwrap_or_default().len() as u64 * 8)
                    .sum::<u64>()
            }
            "image" | "feImage" => {
                1024 + node
                    .attributes()
                    .filter(|a| a.name() == "href")
                    .map(|a| (a.value().len() as u64).div_ceil(64))
                    .sum::<u64>()
            }
            _ => 1,
        };
        for child in node.children().filter(|c| c.is_element()) {
            n = n.saturating_add(self.expanded(child, level + 1, memo, open)?);
            if n > MAX_EXPANDED_ELEMENTS {
                break;
            }
        }
        if n <= MAX_EXPANDED_ELEMENTS {
            let vertices = vertex_estimate(node);
            for a in node.attributes() {
                let mut targets: Vec<(&str, u64)> = Vec::new();
                if a.name() == "href" {
                    targets.push((a.value(), 1));
                }
                if a.name() == "style" {
                    for declaration in a.value().split(';') {
                        let (property, value) = declaration.split_once(':').unwrap_or(("", ""));
                        let times = if is_marker_property(property.trim()) {
                            vertices
                        } else {
                            1
                        };
                        targets.extend(url_targets(value).into_iter().map(|t| (t, times)));
                    }
                } else {
                    let times = if is_marker_property(a.name()) {
                        vertices
                    } else {
                        1
                    };
                    targets.extend(url_targets(a.value()).into_iter().map(|t| (t, times)));
                }
                for (target, times) in targets {
                    let Some(id) = target.trim().strip_prefix('#') else {
                        continue;
                    };
                    let Some(referenced) = self.ids.get(id).copied() else {
                        continue;
                    };
                    let size = self.expanded(referenced, level + 1, memo, open)?;
                    n = n.saturating_add(size.saturating_mul(times));
                    if n > MAX_EXPANDED_ELEMENTS {
                        break;
                    }
                }
            }
        }
        open.remove(&node.id());
        memo.insert(node.id(), n);
        Ok(n)
    }

    /// The text with ` id="<prefix><n>"` after the tag name of every SVG
    /// element without an `id`, and where each id's element is.
    fn annotate(&self, text: &str) -> (String, HashMap<String, Source>) {
        let real: HashSet<&str> = self.ids.keys().copied().collect();
        let mut prefix = String::from("bc-import-");
        while real.iter().any(|id| id.starts_with(prefix.as_str())) {
            prefix.push('x');
        }
        let root_start = self.doc.root_element().range().start;
        let mut sources = HashMap::new();
        let mut inserts: Vec<(usize, String)> = Vec::new();
        let mut seen = HashSet::new();
        for (n, node) in self.elements.iter().enumerate() {
            let tag = node.tag_name().name();
            let converted_from = match tag {
                "rect" | "circle" | "ellipse" | "line" | "polyline" | "polygon" => {
                    Some(match tag {
                        "rect" => "rect",
                        "circle" => "circle",
                        "ellipse" => "ellipse",
                        "line" => "line",
                        "polyline" => "polyline",
                        _ => "polygon",
                    })
                }
                "path" if self.arcs.contains(&node.id()) => Some("arc"),
                _ => None,
            };
            let start = node.range().start;
            let source = Source {
                tag: tag.to_string(),
                line: self.lines.at(start),
                svg_id: node.attribute("id").map(str::to_string),
                converted_from,
                embedded: tag == "image"
                    && node.attributes().any(|a| {
                        a.name() == "href"
                            && a.value()
                                .trim_start()
                                .get(..5)
                                .is_some_and(|prefix| prefix.eq_ignore_ascii_case("data:"))
                    }),
            };
            if let Some(id) = node.attribute("id") {
                sources.entry(id.to_string()).or_insert(source);
                continue;
            }
            // An element an entity expands to lies in the DTD: left as it is.
            if start < root_start
                || text.as_bytes().get(start) != Some(&b'<')
                || !seen.insert(start)
            {
                continue;
            }
            let name_end = text[start + 1..]
                .find(|c: char| c.is_whitespace() || c == '/' || c == '>')
                .map_or(text.len(), |i| start + 1 + i);
            let id = format!("{prefix}{n}");
            inserts.push((name_end, format!(" id=\"{id}\"")));
            sources.insert(id, source);
        }
        inserts.sort_by_key(|(at, _)| *at);
        let mut out = String::with_capacity(text.len() + inserts.len() * 24);
        let mut from = 0;
        for (at, insert) in &inserts {
            out.push_str(&text[from..*at]);
            out.push_str(insert);
            from = *at;
        }
        out.push_str(&text[from..]);
        (out, sources)
    }
}

/// About how many vertices a shape has, for the markers drawn at them: half
/// the numbers in its `d` or `points`, at least 2.
fn vertex_estimate(node: Node) -> u64 {
    let data = node
        .attribute("d")
        .or_else(|| node.attribute("points"))
        .unwrap_or("");
    let mut numbers: u64 = 0;
    let mut in_number = false;
    for c in data.chars() {
        let digit = c.is_ascii_digit() || c == '.';
        if digit && !in_number {
            numbers += 1;
        }
        in_number = digit;
    }
    (numbers / 2).max(2)
}
