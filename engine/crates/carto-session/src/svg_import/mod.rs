//! Editable SVG import (#907, #909) produces one page group and a
//! per-element compatibility report. File → Import Editable SVG… reviews
//! a prepared import before committing it. File → Import Symbol… stores
//! an asset for use by a style.
//!
//! # Supported subset
//!
//! | SVG input | Result and limits |
//! | --- | --- |
//! | Paths, shapes, groups and transforms | Editable cubic paths with fill rules and stroke slots. Gradient paints use a reported average. |
//! | `text`, `tspan` | Editable point text with UTF-8 runs for named family, weight, italic, size, tracking and solid fill. Absolute chunks become separate nodes. Missing fonts retain the request with a warning. Complex character placement and paint can be approximate. |
//! | `textPath` on a local shape | Editable path text on a fresh unpainted baseline, with start offset. Mixed path styles use the first style and produce a warning. |
//! | `clipPath` | One shape becomes a clip. Multiple plain shapes form an alpha mask so overlapping shapes still form a union. Chained clips and a multi-shape clip with another mask are reported. |
//! | `mask` | Luminance or alpha group with editable children. A finite region clips the mask. Includes the writer's alpha-to-white matrix. Chained masks and other filter effects are reported. |
//! | `pattern` | A full PNG tile or plain solid-filled vector paths become a managed tile with editable page scale, origin and rotation. Unsupported content or shear uses the reported average. Vector tiles share the 16 megapixel decoding budget with images. |
//! | `image` | Embedded 8-bit PNG and JPEG data become managed, croppable images. Links require explicit embedding by the user. Nested SVG, other formats and bad pixel data are skipped. |
//!
//! # Reading the file
//!
//! The file is untrusted, so it is read in bounded steps before usvg sees
//! it (`scan`):
//!
//! 1. At most [`MAX_SVG_BYTES`] bytes of UTF-8; gzip (SVGZ) is refused, not
//!    decompressed.
//! 2. Internal DTD entities are measured first: their expansion over the
//!    whole document is at most [`MAX_ENTITY_EXPANSION_BYTES`]
//!    (billion laughs and quadratic blow-ups are refused before roxmltree
//!    expands anything), and an external entity is reported, never read.
//! 3. roxmltree (usvg's own 0.21, with a DTD allowed, as Illustrator writes
//!    one, and at most [`MAX_XML_NODES`] nodes) parses it.
//! 4. A scan of the XML refuses elements nested deeper than
//!    [`MAX_ELEMENT_DEPTH`] and a document whose `<use>`, pattern, marker,
//!    clip, mask and filter references would expand to more than
//!    [`MAX_EXPANDED_ELEMENTS`] elements (a use-bomb), counted with each
//!    referenced element's size memoized. It reports every `href` and
//!    `url()` that is not a fragment (`#…`) or a `data:` URL as an external
//!    reference that is never resolved, and scripts, `on…` handlers,
//!    `foreignObject` and animation as skipped. Text bytes cost eight
//!    expansion units. An image costs 1,024 units plus one per 64 bytes.
//! 5. Each element without an `id` is given one (`bc-import-<n>`) in a copy
//!    of the text, which is parsed again, so every path and group usvg
//!    returns can be traced to its element, tag and line for the report.
//! 6. usvg converts the tree with local system fonts and no resource
//!    directory, on a worker with a bounded stack. Only PNG and JPEG data
//!    URLs reach the raster decoder. The import budgets 16,777,216 source
//!    pixels in total and 1 MiB per generated SVG tile.
//!
//! No link or stylesheet in the SVG can open a file or socket.
//!
//! # The art tree
//!
//! The import is one group named after the file (its stem), whose transform
//! is `translate(at_pt) · px→pt · viewBox`: usvg's user units are CSS pixels
//! at 96 per inch, a point is 0.75 of one, and the root's viewBox transform
//! is folded in. Inside it every node keeps SVG user units: a usvg group is a
//! group with its transform, a usvg path (shapes, arcs and markers arrive as
//! cubic paths) is a path whose nodes are in its parent's space. Every node
//! gets a fresh id, so importing a file twice collides with nothing.
//! `convert` has the mapping of paint, clips, masks, filters and opacity.
//!
//! [`Session::import_svg`] inserts the whole tree with one `AddArt`: one
//! undo step, and a refused import changes nothing. Staged bytes attach
//! only after successful admission. Undo retains them for Redo in memory
//! and removes unreferenced imported assets from subsequent saves.

use std::collections::BTreeMap;
use std::path::Path;

use carto_core::art::{
    ArtId, ArtKind, ArtNode, MAX_ART_EXTENT_PT, MAX_ITEMS_PER_PAGE, PageId, group,
};
use carto_core::command::{AddArt, Command};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::{Session, SessionError, ValidationProblem};

mod convert;
mod scan;
#[cfg(test)]
mod tests;

/// The largest SVG file read: 16 MiB.
pub const MAX_SVG_BYTES: usize = 16 << 20;
/// The most bytes internal DTD entities may expand to over a document.
pub const MAX_ENTITY_EXPANSION_BYTES: u64 = 4 << 20;
/// The most XML nodes (elements, text, comments) a document may have.
pub const MAX_XML_NODES: u32 = 1_000_000;
/// The deepest elements may nest.
pub const MAX_ELEMENT_DEPTH: usize = 128;
/// The most elements a document may expand to once its `<use>`, pattern,
/// marker, clip, mask and filter references are counted.
pub const MAX_EXPANDED_ELEMENTS: u64 = 500_000;
/// The most entries each list of a report holds; the rest are counted in a
/// last `truncated` entry.
pub const MAX_REPORT_ENTRIES: usize = 2_000;

/// What to import and where: an SVG file, and optionally where the import's
/// origin (the SVG's top-left corner) goes on the page, its name and its
/// position among the page's items.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SvgImportSpec {
    /// An absolute path to an SVG file of at most 16 MiB.
    pub path: String,
    /// `[x, y]` on the page of the SVG's top-left corner, in points, from
    /// the trim box's top-left, y down; `[0, 0]` when absent.
    #[serde(default)]
    pub at_pt: Option<[f64; 2]>,
    /// The group's name; the file's stem when absent.
    #[serde(default)]
    pub name: Option<String>,
    /// Zero-based position among the page's items (bottom first); on top
    /// when absent.
    #[serde(default)]
    pub index: Option<usize>,
}

/// How an element came through the import.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SvgStatus {
    /// Imported as editable artwork using the supported SVG subset.
    Editable,
    /// Imported, but drawn differently: the message says how (a gradient in
    /// its average colour, an opacity moved onto the paths' slots, a clip or
    /// mask left off).
    Partial,
    /// Not imported.
    Skipped,
}

/// One element, or one feature of an element, in an import's report.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct SvgReportEntry {
    /// The element's tag (`path`, `circle`, `g`, `linearGradient`, `filter`,
    /// `text`, …).
    pub tag: String,
    /// The element's `id` in the file, when it has one.
    pub svg_id: Option<String>,
    /// The 1-based line of the element's start tag, when known.
    pub line: Option<u32>,
    pub status: SvgStatus,
    /// Feature or diagnostic code, such as `text`, `missing_font`,
    /// `masked_group`, `clip_path`, `pattern` or `image`. Status indicates
    /// whether the feature was editable, partial or skipped.
    pub code: String,
    pub message: String,
    /// The issue that will import it, when one is planned.
    pub owner: Option<String>,
    /// For a path, the element it was converted from when that is not a
    /// `path` (`rect`, `circle`, `ellipse`, `line`, `polyline`, `polygon`),
    /// `arc` for a path with arcs (now cubics) and `marker` for a marker's
    /// shapes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub converted_from: Option<String>,
}

/// A reference to something outside the file: reported, never read.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct SvgExternalRef {
    /// The element's tag (`!ENTITY` for an external entity).
    pub tag: String,
    /// The attribute (`href`, `fill`, `style`, …) or `@import`.
    pub attribute: String,
    /// What it points at, at most 512 bytes of it.
    pub href: String,
    pub line: Option<u32>,
}

/// What an SVG import makes of a file: its size, what was imported and
/// what was not, and the external references it did not follow.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct SvgImportReport {
    /// The file's name, as given.
    pub file_name: String,
    /// The file's sha256, 64 lowercase hex digits.
    pub sha256: String,
    /// `[width, height]` of the SVG's canvas in points (CSS pixels at 96
    /// per inch, 0.75 pt each).
    pub size_pt: [f64; 2],
    /// The root's `viewBox`, `[min_x, min_y, width, height]` in user units,
    /// when it has one.
    pub view_box: Option<[f64; 4]>,
    /// The unit of the root's `width` (`px` when it has none or no width).
    pub unit: String,
    /// The artwork imported, each entry `editable` or `partial`.
    pub supported: Vec<SvgReportEntry>,
    /// What was imported differently (`partial`) or not at all (`skipped`).
    pub unsupported: Vec<SvgReportEntry>,
    /// Every reference to outside the file; none was read or fetched.
    pub external_refs: Vec<SvgExternalRef>,
    /// The art nodes the import makes, its group included.
    pub art_nodes: usize,
    /// The path nodes over all its paths.
    pub path_nodes: usize,
}

/// A committed import: the page, the import's group and its report.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct SvgImportResult {
    pub page_id: PageId,
    /// The id of the group that holds the import.
    pub art_id: ArtId,
    pub report: SvgImportReport,
}

/// An SVG file read and converted, ready to insert with
/// [`Session::insert_svg`]: what a caller holding a lock prepares before
/// taking it, since it needs nothing of the session.
#[derive(Debug, Clone)]
pub struct PreparedSvg {
    node: ArtNode,
    assets: BTreeMap<String, Vec<u8>>,
    report: SvgImportReport,
    index: Option<usize>,
}

/// The `$defs` of `schemas/art-svg.schema.json`.
#[derive(schemars::JsonSchema)]
#[allow(dead_code)]
struct SvgSchemas {
    svg_import_spec: SvgImportSpec,
    svg_import_report: SvgImportReport,
    svg_import_result: SvgImportResult,
}

/// `schemas/art-svg.schema.json`: the draft 2020-12 JSON Schema whose
/// `$defs` hold `SvgImportSpec`, `SvgImportReport` (with `SvgReportEntry`,
/// `SvgStatus` and `SvgExternalRef`) and `SvgImportResult`, as the
/// `art.svg.*` rows, `carto art import-svg --json` and `Engine.art_svg_*`
/// use them.
pub(crate) fn schema_file_contents() -> String {
    let schema = schemars::generate::SchemaSettings::draft2020_12()
        .into_generator()
        .into_root_schema_for::<SvgSchemas>();
    let mut s = serde_json::to_string_pretty(&schema).expect("a schema serializes");
    s.push('\n');
    s
}

fn problem(path: &str, code: &str, message: impl Into<String>) -> SessionError {
    SessionError::Validation(vec![ValidationProblem {
        path: path.into(),
        code: code.into(),
        message: message.into(),
    }])
}

/// The lowercase hex sha256 of `bytes`.
fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// The bytes of the SVG at `path`: absolute, at most [`MAX_SVG_BYTES`].
fn read_file(path: &str) -> Result<(String, Vec<u8>), SessionError> {
    let file = Path::new(path);
    if !file.is_absolute() {
        return Err(problem("/path", "range", "an SVG's path must be absolute"));
    }
    let io = |e: std::io::Error| problem("/path", "io", format!("reading {path}: {e}"));
    let metadata = std::fs::metadata(file).map_err(io)?;
    if !metadata.is_file() {
        return Err(problem("/path", "io", "Choose a regular SVG file."));
    }
    let size = metadata.len();
    if size > MAX_SVG_BYTES as u64 {
        return Err(too_big(path, size));
    }
    use std::io::Read;
    let mut bytes = Vec::with_capacity(size as usize);
    std::fs::File::open(file)
        .map_err(io)?
        .take(MAX_SVG_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(io)?;
    let name = file
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("import.svg")
        .to_string();
    Ok((name, bytes))
}

fn too_big(name: &str, size: u64) -> SessionError {
    problem(
        "/path",
        "range",
        format!("{name} is {size} bytes; an SVG imported is at most {MAX_SVG_BYTES} bytes"),
    )
}

/// The default name of an import of `file_name`: its stem.
fn stem(file_name: &str) -> String {
    let stem = file_name
        .rsplit_once('.')
        .map_or(file_name, |(stem, _)| stem)
        .trim();
    if stem.is_empty() {
        "SVG".into()
    } else {
        stem.into()
    }
}

impl PreparedSvg {
    /// Read and convert the SVG at `spec.path`; see the module
    /// documentation. A file that cannot be read, is too big, is not an SVG
    /// or would expand beyond the bounds is refused at `/path`.
    pub fn read(spec: &SvgImportSpec) -> Result<PreparedSvg, SessionError> {
        let (name, bytes) = read_file(&spec.path)?;
        PreparedSvg::from_bytes(&name, &bytes, spec)
    }

    /// [`read`](Self::read) of `bytes` read from a file named `file_name`;
    /// `spec.path` is not read.
    pub fn from_bytes(
        file_name: &str,
        bytes: &[u8],
        spec: &SvgImportSpec,
    ) -> Result<PreparedSvg, SessionError> {
        if bytes.len() > MAX_SVG_BYTES {
            return Err(too_big(file_name, bytes.len() as u64));
        }
        let name = match spec.name.as_deref().map(str::trim) {
            Some(name) => name.to_string(),
            None => convert::art_name(&stem(file_name), "SVG"),
        };
        let at = spec.at_pt.unwrap_or([0.0, 0.0]);
        if !at
            .iter()
            .all(|v| v.is_finite() && v.abs() <= MAX_ART_EXTENT_PT)
        {
            return Err(problem(
                "/at_pt",
                "range",
                format!("at_pt must be two finite numbers within ±{MAX_ART_EXTENT_PT} pt"),
            ));
        }
        let (node, mut report, assets) = convert::import(bytes, &name, at).map_err(|e| {
            problem(
                if e.at_name { "/name" } else { "/path" },
                e.code,
                format!("{file_name}: {}", e.message),
            )
        })?;
        report.file_name = file_name.to_string();
        report.sha256 = sha256_hex(bytes);
        Ok(PreparedSvg {
            node,
            assets,
            report,
            index: spec.index,
        })
    }

    /// The report of what the import makes.
    pub fn report(&self) -> &SvgImportReport {
        &self.report
    }

    /// The group the import inserts.
    pub fn node(&self) -> &ArtNode {
        &self.node
    }
}

impl Session {
    /// What importing the SVG at `path` would make: its report, with
    /// nothing inserted (see [`PreparedSvg::read`]).
    pub fn svg_import_preview(&self, path: &str) -> Result<SvgImportReport, SessionError> {
        let spec = SvgImportSpec {
            path: path.to_string(),
            at_pt: None,
            name: None,
            index: None,
        };
        Ok(PreparedSvg::read(&spec)?.report)
    }

    /// [`svg_import_preview`](Self::svg_import_preview) of `bytes` read
    /// from a file named `file_name`.
    pub fn svg_import_preview_bytes(
        &self,
        file_name: &str,
        bytes: &[u8],
    ) -> Result<SvgImportReport, SessionError> {
        let spec = SvgImportSpec {
            path: String::new(),
            at_pt: None,
            name: None,
            index: None,
        };
        Ok(PreparedSvg::from_bytes(file_name, bytes, &spec)?.report)
    }

    /// Import the SVG at `spec.path` onto a page as one group, one undo
    /// step, and return the group's id and the report. A refused file, page
    /// or tree changes nothing.
    pub fn import_svg(
        &mut self,
        page_id: &str,
        spec: SvgImportSpec,
    ) -> Result<SvgImportResult, SessionError> {
        // The page is checked before the file is read.
        self.existing_page(page_id)?;
        let prepared = PreparedSvg::read(&spec)?;
        self.insert_svg(page_id, prepared)
    }

    /// [`import_svg`](Self::import_svg) of `bytes` read from a file named
    /// `file_name`; `spec.path` is not read.
    pub fn import_svg_bytes(
        &mut self,
        page_id: &str,
        file_name: &str,
        bytes: &[u8],
        spec: SvgImportSpec,
    ) -> Result<SvgImportResult, SessionError> {
        self.existing_page(page_id)?;
        let prepared = PreparedSvg::from_bytes(file_name, bytes, &spec)?;
        self.insert_svg(page_id, prepared)
    }

    /// Insert a prepared import onto a page with one `AddArt`: one undo
    /// step. Refused, with nothing changed, when the page is missing, would
    /// hold more than its items allow, an id is already used, or the resulting
    /// project metadata would exceed the package limit.
    pub fn insert_svg(
        &mut self,
        page_id: &str,
        prepared: PreparedSvg,
    ) -> Result<SvgImportResult, SessionError> {
        let page = self.existing_page(page_id)?;
        let p = self
            .project
            .page(page)
            .ok_or_else(|| SessionError::PageNotFound(page_id.to_string()))?;
        if matches!(&prepared.node.kind, ArtKind::Group { children, .. } if children.is_empty()) {
            return Err(problem(
                "/path",
                "unsupported",
                format!(
                    "{} has no artwork that can be imported. See the compatibility report.",
                    prepared.report.file_name
                ),
            ));
        }
        let held = group::count(&p.items);
        let adding = prepared.report.art_nodes;
        if held + adding > MAX_ITEMS_PER_PAGE {
            return Err(problem(
                "/page_id",
                "range",
                format!(
                    "page “{}” holds {held} items; the import's {adding} would pass its \
                     {MAX_ITEMS_PER_PAGE}",
                    p.name
                ),
            ));
        }
        let mut taken = None;
        group::walk(&prepared.node, &mut |n| {
            if taken.is_none() && self.project.art(n.id).is_some() {
                taken = Some(n.id);
            }
        });
        if let Some(id) = taken {
            return Err(problem(
                "/path",
                "conflict",
                format!("artwork id {id} is already in the document"),
            ));
        }
        let id = prepared.node.id;
        let mut command = AddArt {
            page,
            node: prepared.node,
            index: prepared.index,
        };
        // Resolve names against the *current* package. These cheap clones
        // own staged bytes only, never write through to the package, and are
        // dropped if any check or history admission fails.
        let mut assets = self.assets.clone();
        if !prepared.assets.is_empty() {
            let mut names = BTreeMap::new();
            for (name, bytes) in prepared.assets {
                let installed = assets
                    .embed_artwork_asset(&name, bytes)
                    .map_err(|e| problem("/path", "asset", e.to_string()))?;
                names.insert(name, installed);
            }
            bind_assets(&mut command.node, &names);
        }
        // SVG bytes and item count cannot predict the size of expanded paths.
        // Check the actual destination at insertion, even for a prepared import.
        // The candidate is dropped before we touch history or notify observers.
        let mut candidate = self.project.clone();
        command.apply(&mut candidate)?;
        crate::art::image_links::check_package_images(&candidate, &assets)?;
        if !crate::package_io::fits_after_import(candidate)? {
            return Err(problem(
                "/path",
                "range",
                "This SVG would exceed the 32 MiB project metadata limit. Simplify the artwork or import fewer paths.",
            ));
        }
        self.execute_art_command(Box::new(command))?;
        self.assets = assets;
        Ok(SvgImportResult {
            page_id: page,
            art_id: id,
            report: prepared.report,
        })
    }
}

fn bind_assets(node: &mut ArtNode, names: &BTreeMap<String, String>) {
    use carto_core::art::{Paint, surface_paint::SurfacePaint};
    match &mut node.kind {
        ArtKind::Group { children, .. } => {
            for child in children {
                bind_assets(child, names);
            }
        }
        ArtKind::Image { asset, .. } => *asset = names[asset].clone(),
        _ => {}
    }
    let slots = node
        .appearance
        .slots()
        .iter()
        .filter_map(|slot| {
            let mut pattern = slot.paint.pattern()?.clone();
            pattern.asset = names[&pattern.asset].clone();
            Some((slot.id, Paint::from_surface(SurfacePaint::Pattern(pattern))))
        })
        .collect::<Vec<_>>();
    for (id, paint) in slots {
        node.appearance.set_slot_paint(id, paint);
    }
}
