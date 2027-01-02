//! The capability manifest (#321, ADR 0012): every operation the app
//! supports, as data, with one stable id each.
//!
//! This module is the source of truth for what a user can do with Better
//! Cartography and how the agent, the CLI and the app reach it. Each row
//! ([`Capability`]) names one user-visible operation, not one function: the
//! CLI's `carto layer --opacity`, the app's layer inspector,
//! `Engine.set_layer_opacity` and [`Session::set_layer_opacity`] are all the
//! row `layer.opacity.set`. A sheet that calls several engine functions
//! (prepare, then commit) is one row citing all of them.
//!
//! The manifest is static: rows are `const` data in the per-domain files next
//! to this one. `cargo run -p carto-session --example capabilities` writes it
//! to `schemas/capabilities.json` (with its JSON Schema beside it), and the
//! tests here, in `carto-ffi` and in `carto-cli` fail when an engine method,
//! an FFI export, a CLI subcommand or an app menu action has no row, or when
//! a row cites a binding that does not exist. No dispatch lives here: the
//! typed `invoke` entry is #43's, built on these rows.
//!
//! Ids are `domain.object.verb` ([`ID_PATTERN`]): three lowercase segments,
//! the first equal to the row's [`Domain`], the last starting with a verb
//! from [`VERBS`]. An id never changes meaning; an incompatible change to a row's
//! arguments bumps its `version`, anything else is additive.
//!
//! [`Session::set_layer_opacity`]: crate::Session::set_layer_opacity

use std::sync::OnceLock;

use schemars::JsonSchema;
use serde::Serialize;

mod adapters;
pub(crate) use adapters::output::{
    OutputOptions, extent as output_extent, layout_value as output_layout_value,
    options as output_options,
};
pub(crate) use adapters::{
    RenderInput, complete_render_output, prepare_registry_target, prepare_render_input,
};
mod art;
mod art_appearance;
// Compound paths and path booleans (#873).
mod art_boolean;
// Offset path and outline stroke (#889).
mod art_offset;
// Clipping groups of page artwork (#879).
mod art_clip;
mod art_clipboard;
mod art_library;
// Drop shadows and blurs of page artwork (#885).
mod art_effect;
// Opacity and luminance masks of page artwork (#882).
mod art_frame;
mod art_mask;
mod art_terrain_frame;
// Groups of page artwork (#855).
mod art_frame_override;
mod art_group;
mod art_image;
mod art_path;
// Node editing of page paths (#861).
mod art_path_edit;
mod art_select;
// Editable SVG import with a compatibility report (#907).
mod art_freeze;
mod art_profile;
mod art_svg;
mod art_text;
// Paragraph and character styles (#867).
mod art_text_style;
mod asset;
mod catalog;
mod catalog_compare;
mod catalog_natural_earth;
mod catalog_proposal;
mod changeset;
mod color;
#[cfg(test)]
pub(crate) mod conformance;
mod context;
mod data;
mod delivery;
mod derived;
mod document;
mod elevation;
mod eval;
mod export;
#[cfg(test)]
pub(crate) mod fake;
mod feature_override;
mod feature_override_conflict;
mod fonts;
mod gpx;
mod host;
mod intake;
mod label;
mod layer;
mod layer_source;
mod meta;
mod model;
mod offline;
mod page;
mod page_attribution;
mod page_export;
mod page_furniture;
mod page_preflight;
mod print_delivery;
mod raster_prepare;
// Graticules and projected grids of a map frame (#872).
mod measurement;
mod page_frame_grid;
mod page_legend;
mod proposal;
mod publish;
mod recipe;
mod refresh;
pub mod registry;
mod render;
mod scene_appearance;
mod scene_build;
mod scene_compat;
mod scene_feature;
mod scene_handoff;
mod scene_kit;
mod scene_links;
mod scene_profile;
mod scene_repair;
mod scene_transfer;
mod scene_view;
mod service;
mod stac;
mod style;
mod terrain;
mod terrain_scene;
mod thematic;
mod tile;
mod view;
mod visibility;

/// The version of the `schemas/capabilities.json` document's shape (not of
/// any row): bumped when a field of [`ManifestDocument`] or [`Capability`]
/// changes incompatibly.
pub const MANIFEST_SCHEMA_VERSION: u32 = 1;

/// Every row id matches this: three dot-separated segments, lowercase ASCII
/// letters, digits and (after the first character of the second and third
/// segment) underscores, e.g. `layer.opacity.set`,
/// `terrain.node.set_parameter`. [`validate`] checks it without a regex
/// engine.
pub const ID_PATTERN: &str = r"^[a-z][a-z0-9]*\.[a-z][a-z0-9_]*\.[a-z][a-z0-9_]*$";

/// The verbs an id's last segment starts with: the segment is a verb, or a
/// verb and an underscore-separated qualifier (`set_parameter`,
/// `set_to_data`, `open_blank`). This is the fixed vocabulary of ADR 0012's
/// operation contract; extending it is a change to that contract, recorded
/// in the ADR, not a per-row choice.
pub const VERBS: &[&str] = &[
    "get", "list", "set", "add", "remove", "move", "rename", "group", "ungroup", "import",
    "export", "render", "preview", "check", "apply", "save", "open", "close", "revert", "undo",
    "redo", "cancel", "retry", "verify", "begin", "commit", "query", "describe", "observe", "run",
    "pick", "toggle", "expand",
];

/// Action rows whose `effect` is a placeholder because each run takes the
/// effect class of another row: `capability.registry.run` dispatches a
/// target row, and #322 classifies and gates the run by that target.
pub const EFFECT_OF_TARGET: &[&str] = &["capability.registry.run"];

/// `pending-adapter` rows that name an operation their owner has yet to
/// add, so they cite no binding; every other pending row cites at least
/// one. A reserved row that gains a binding leaves this list in the same
/// change. Empty since every former reserved row gained bindings (#496,
/// #43, #497, #324, #502).
pub const RESERVED: &[&str] = &[];

/// The generator named in `schemas/capabilities.json`.
pub const GENERATED_BY: &str = "cargo run -p carto-session --example capabilities";

/// What part of the app a row belongs to; the first segment of its id.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Domain {
    Document,
    Layer,
    View,
    Projection,
    Data,
    Table,
    Style,
    Label,
    Asset,
    Render,
    Export,
    Terrain,
    Tile,
    Host,
    Model,
    Agent,
    Job,
    Capability,
    /// The data catalog (#51): search, describe and plan acquisitions.
    Catalog,
    /// Pages: their setup and order (#837).
    Page,
    /// Artwork on pages (#837).
    Art,
    /// Tagged colour and document swatches (#854).
    Color,
    /// Per-feature overrides of vector layers (#876).
    Feature,
    /// Published maps and Reader profiles (#1548).
    Publish,
}

impl Domain {
    /// The name as serialized, and as an id's first segment.
    pub const fn name(self) -> &'static str {
        match self {
            Domain::Document => "document",
            Domain::Layer => "layer",
            Domain::View => "view",
            Domain::Projection => "projection",
            Domain::Data => "data",
            Domain::Table => "table",
            Domain::Style => "style",
            Domain::Label => "label",
            Domain::Asset => "asset",
            Domain::Render => "render",
            Domain::Export => "export",
            Domain::Terrain => "terrain",
            Domain::Tile => "tile",
            Domain::Host => "host",
            Domain::Model => "model",
            Domain::Agent => "agent",
            Domain::Job => "job",
            Domain::Capability => "capability",
            Domain::Catalog => "catalog",
            Domain::Page => "page",
            Domain::Art => "art",
            Domain::Color => "color",
            Domain::Feature => "feature",
            Domain::Publish => "publish",
        }
    }
}

/// How a row is used: read state, change it (or start a host flow), or
/// start work that reports progress and can outlive the call.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Inspect,
    Action,
    Job,
}

/// Whether the agent can call a row today, and who makes it callable.
///
/// `Implemented` means an agent path through #43's `invoke` exists and is
/// covered by conformance tests; no row is `Implemented` until #43 and the
/// domain adapters land. #50 requires zero `PendingAdapter` rows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(tag = "state", rename_all = "kebab-case")]
pub enum Availability {
    /// Callable through `invoke`, with conformance tests (#43).
    Implemented,
    /// The operation exists in the engine, CLI or app, or is reserved
    /// ([`RESERVED`], no bindings yet) for the M3 issue `owner` that adds
    /// it; `owner` (an issue such as `#326`) owes the agent path.
    PendingAdapter { owner: &'static str },
    /// Exists only through the native host (a file picker, a window toggle): reached
    /// through the narrow native-host adapter (#326), never by simulated
    /// clicks, and reported to the user as a host step.
    HostOnly,
    /// Not implemented in this build; `milestone` names where it ships. The
    /// agent reports it as unavailable and never fabricates it.
    Unavailable { milestone: &'static str },
}

impl Availability {
    /// The serialized `state` names, in declaration order.
    pub const STATES: &[&str] = &["implemented", "pending-adapter", "host-only", "unavailable"];
}

/// What a row does to the user's work and machine: the policy classes #322
/// enforces inside `invoke`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Effect {
    /// Reads only; no document, file or setting changes.
    Inspect,
    /// A `Command` on the document's history: one undo step.
    ReversibleEdit,
    /// Removes or replaces user work, staged for approval under #322's
    /// policy: an undoable edit that removes layers, columns or presets, or a
    /// session replacement (open a package, start a blank project) that
    /// discards unsaved edits and history and is not undoable.
    StagedDestructiveEdit,
    /// Writes or replaces files outside the document's history (save,
    /// export, package assets, deleting downloaded models).
    FileOverwrite,
    /// Contacts the network (tiles, remote rasters, PMTiles, model weights).
    Download,
    /// Changes session or app state outside the document's history and
    /// writes no file: a setting, the selection, the comparison the canvas
    /// shows, or a running job or render (cancel, retry). Never undoable.
    SettingsChange,
    /// Needs the user in an AppKit flow: a picker, a panel, OS consent.
    HostMediated,
}

impl Effect {
    pub const ALL: &[Effect] = &[
        Effect::Inspect,
        Effect::ReversibleEdit,
        Effect::StagedDestructiveEdit,
        Effect::FileOverwrite,
        Effect::Download,
        Effect::SettingsChange,
        Effect::HostMediated,
    ];
}

/// The unit of a numeric argument or result. Ambiguous units are split into
/// separate arguments (`interval_m`, `interval_ft`) rather than a unit flag.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Unit {
    None,
    /// Device pixels of an image.
    Pixels,
    /// Typographic points (1/72 inch): style lengths, canvas coordinates.
    Points,
    Millimetres,
    Dpi,
    /// Units of the map CRS (metres for most projected CRSs).
    MapUnits,
    Degrees,
    Metres,
    InternationalFeet,
    UsSurveyFeet,
    /// The N of a scale 1 : N.
    ScaleDenominator,
    /// 0 to 1.
    Fraction,
    Bytes,
    Seconds,
    /// A web-map tile zoom level.
    ZoomLevel,
    /// A document or preset revision: a non-negative integer (#43).
    Revision,
}

impl Unit {
    pub const ALL: &[Unit] = &[
        Unit::None,
        Unit::Pixels,
        Unit::Points,
        Unit::Millimetres,
        Unit::Dpi,
        Unit::MapUnits,
        Unit::Degrees,
        Unit::Metres,
        Unit::InternationalFeet,
        Unit::UsSurveyFeet,
        Unit::ScaleDenominator,
        Unit::Fraction,
        Unit::Bytes,
        Unit::Seconds,
        Unit::ZoomLevel,
        Unit::Revision,
    ];
}

/// The type of an argument or result.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ValueType {
    String,
    Integer,
    Number,
    Boolean,
    /// `#rrggbb` or `#rrggbbaa`.
    Color,
    /// An absolute local file path.
    Path,
    /// An `http(s)://` URL or URL template.
    Url,
    /// A CRS definition: `EPSG:8857`, `ESRI:54030`, a PROJ string or WKT.
    Crs,
    /// A layer's UUID, as `layer.tree.list` reports it.
    LayerId,
    /// A vector feature's id (its `rowid`), as `table.page.query` reports it.
    FeatureId,
    /// A terrain pipeline node's stable id.
    NodeId,
    /// A style or terrain preset id or name.
    PresetId,
    /// DuckDB SQL: an expression or condition, never a statement.
    Sql,
    Bytes,
    /// JSON valid against `schema`: a file under `schemas/`, optionally with
    /// a `#/$defs/<Name>` fragment.
    Json {
        schema: &'static str,
    },
    Enum {
        values: &'static [&'static str],
    },
    Array {
        of: &'static ValueType,
    },
    /// A record without a published schema yet; `doc` describes its fields.
    /// Serialized as `shape` so that it never collides with a parameter's
    /// own `doc`.
    Object {
        #[serde(rename = "shape")]
        doc: &'static str,
    },
}

/// What must hold before a row can run; `invoke` (#43) reports an unmet one
/// as `unavailable` or `needs_input`, never by trying.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Prerequisite {
    OpenDocument,
    /// The document has a vector database (a vector layer was imported).
    Database,
    VectorLayer,
    RasterLayer,
    TerrainLayer,
    /// The target layer, and every group it is in, is unlocked; or the
    /// target artwork node (and every node on a page being removed) is
    /// unlocked (#837).
    Unlocked,
    /// The document permits terrain authoring (not read-only or locked).
    TerrainWritable,
    MetalDevice,
    Network,
    FileRead,
    FileWrite,
    /// An explicit user decision in the app (a picker, a consent prompt).
    UserConsent,
}

/// One argument of a row.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, JsonSchema)]
pub struct Parameter {
    pub name: &'static str,
    #[serde(flatten)]
    pub value: ValueType,
    pub unit: Unit,
    pub required: bool,
    pub doc: &'static str,
    /// Inclusive integer bounds carried into runtime tool schemas and validation.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub minimum: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub maximum: Option<u64>,
}
impl Parameter {
    const fn integer_range(mut self, minimum: u64, maximum: u64) -> Self {
        self.minimum = Some(minimum);
        self.maximum = Some(maximum);
        self
    }
}

/// Where a row is reachable today, as strings the completeness tests check:
///
/// - `session`: `"Session.set_layer_opacity"` or a free function
///   `"search_crs"` of `carto_session`;
/// - `ffi`: `"Engine.set_layer_opacity"`, `"PreparedClasses.feature_count"`
///   or a free export `"fit_view_extent"` of `carto-ffi`;
/// - `cli`: the space-joined `carto` subcommand path, `"layer move"`;
/// - `native`: an app selector `"MapDocument.importData"`, a view/sheet
///   type `"ExportSheet"`, or for top-level code a Swift file `"main.swift"`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, JsonSchema)]
pub struct Bindings {
    pub session: &'static [&'static str],
    pub ffi: &'static [&'static str],
    pub cli: &'static [&'static str],
    pub native: &'static [&'static str],
}

impl Bindings {
    /// No binding: a reserved or unavailable row.
    pub const NONE: Bindings = Bindings {
        session: &[],
        ffi: &[],
        cli: &[],
        native: &[],
    };
}

/// One user-visible operation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, JsonSchema)]
pub struct Capability {
    /// `domain.object.verb`; see [`ID_PATTERN`].
    pub id: &'static str,
    /// Bumped only on an incompatible change of `arguments` or `result`.
    pub version: u16,
    pub domain: Domain,
    pub kind: Kind,
    pub summary: &'static str,
    pub arguments: &'static [Parameter],
    pub result: ValueType,
    pub availability: Availability,
    pub effect: Effect,
    pub prerequisites: &'static [Prerequisite],
    /// Whether a started run can be cancelled (only `Job` rows).
    pub cancellable: bool,
    /// Whether a successful run is one undo step of the document.
    pub undoable: bool,
    /// The issue that owns this row's agent path (`#326`).
    pub owner: &'static str,
    /// Names of existing Rust tests that exercise the operation's engine
    /// path; empty where none is known. Conformance tests (#43) add to it.
    pub tests: &'static [&'static str],
    pub bindings: Bindings,
}

/// The `schemas/capabilities.json` document.
#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct ManifestDocument {
    pub schema_version: u32,
    pub generated_by: &'static str,
    pub units: &'static [Unit],
    pub effects: &'static [Effect],
    pub availability_states: &'static [&'static str],
    /// Sorted by id.
    pub operations: &'static [Capability],
}

/// Shorthands for the per-domain row files.
pub(crate) mod prelude {
    pub(super) use super::{
        Availability, Bindings, Capability, Domain, Effect, Kind, Parameter, Prerequisite, Unit,
        ValueType,
    };

    /// A required argument.
    pub(super) const fn arg(
        name: &'static str,
        value: ValueType,
        unit: Unit,
        doc: &'static str,
    ) -> Parameter {
        Parameter {
            name,
            value,
            unit,
            required: true,
            doc,
            minimum: None,
            maximum: None,
        }
    }

    /// An optional argument.
    pub(super) const fn opt(
        name: &'static str,
        value: ValueType,
        unit: Unit,
        doc: &'static str,
    ) -> Parameter {
        Parameter {
            name,
            value,
            unit,
            required: false,
            doc,
            minimum: None,
            maximum: None,
        }
    }

    /// The `layer_id` argument most rows take.
    pub(super) const LAYER: Parameter = arg(
        "layer_id",
        ValueType::LayerId,
        Unit::None,
        "The layer's id, as layer.tree.list reports it.",
    );

    pub(super) const fn pending(owner: &'static str) -> Availability {
        Availability::PendingAdapter { owner }
    }

    pub(super) const OBJECT_SUMMARY: ValueType = ValueType::Object {
        doc: "The new layer's row of layer.tree.list: id, parent_id, name, kind, visibility, opacity, blend, lock and scale range.",
    };
}

/// Every row, sorted by id.
pub fn manifest() -> &'static [Capability] {
    static ROWS: OnceLock<Vec<Capability>> = OnceLock::new();
    ROWS.get_or_init(|| {
        let mut rows: Vec<Capability> = [
            asset::ROWS,
            changeset::ROWS,
            proposal::ROWS,
            context::ROWS,
            data::ROWS,
            delivery::ROWS,
            derived::ROWS,
            raster_prepare::ROWS,
            intake::ROWS,
            gpx::ROWS,
            document::ROWS,
            eval::ROWS,
            export::ROWS,
            host::ROWS,
            label::ROWS,
            layer::ROWS,
            meta::ROWS,
            model::ROWS,
            render::ROWS,
            style::ROWS,
            terrain::ROWS,
            scene_appearance::ROWS,
            scene_feature::ROWS,
            scene_build::ROWS,
            scene_kit::ROWS,
            terrain_scene::ROWS,
            scene_links::ROWS,
            scene_repair::ROWS,
            scene_profile::ROWS,
            scene_view::ROWS,
            scene_transfer::ROWS,
            scene_compat::ROWS,
            scene_handoff::ROWS,
            tile::ROWS,
            view::ROWS,
            visibility::ROWS,
            catalog::ROWS,
            layer_source::ROWS,
            offline::ROWS,
            refresh::ROWS,
            recipe::ROWS,
            service::ROWS,
            stac::ROWS,
            elevation::ROWS,
            catalog_compare::ROWS,
            catalog_natural_earth::ROWS,
            catalog_proposal::ROWS,
            page::ROWS,
            art::ROWS,
            art_path::ROWS,
            art_frame::ROWS,
            art_terrain_frame::ROWS,
            page_export::ROWS,
            print_delivery::ROWS,
            publish::ROWS,
            art_select::ROWS,
            art_text::ROWS,
            art_text_style::ROWS,
            color::ROWS,
            art_appearance::ROWS,
            art_group::ROWS,
            art_frame_override::ROWS,
            art_clip::ROWS,
            art_clipboard::ROWS,
            art_library::ROWS,
            feature_override::ROWS,
            feature_override_conflict::ROWS,
            fonts::ROWS,
            page_attribution::ROWS,
            page_preflight::ROWS,
            art_image::ROWS,
            page_furniture::ROWS,
            art_effect::ROWS,
            art_mask::ROWS,
            page_legend::ROWS,
            measurement::ROWS,
            thematic::ROWS,
            page_furniture::NORTH_ROWS,
            art_boolean::ROWS,
            art_svg::ROWS,
            art_freeze::ROWS,
            art_profile::ROWS,
            page_frame_grid::ROWS,
            art_path_edit::ROWS,
            art_offset::ROWS,
        ]
        .concat();
        rows.sort_by(|a, b| a.id.cmp(b.id));
        rows
    })
}

/// The row with this id.
pub fn find(id: &str) -> Option<&'static Capability> {
    let rows = manifest();
    rows.binary_search_by(|row| row.id.cmp(id))
        .ok()
        .map(|i| &rows[i])
}

/// Whether `id` matches [`ID_PATTERN`].
pub fn is_valid_id(id: &str) -> bool {
    let segments: Vec<&str> = id.split('.').collect();
    segments.len() == 3
        && segments.iter().enumerate().all(|(i, s)| {
            let mut chars = s.chars();
            chars.next().is_some_and(|c| c.is_ascii_lowercase())
                && chars
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || (i > 0 && c == '_'))
        })
}

fn is_ident(s: &str) -> bool {
    let mut chars = s.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// `Type.method` or `function` (a Rust or Swift identifier).
fn is_qualified(s: &str) -> bool {
    match s.split_once('.') {
        Some((ty, member)) => {
            ty.starts_with(|c: char| c.is_ascii_uppercase())
                && is_ident(ty)
                && is_ident(member)
                && !member.starts_with(|c: char| c.is_ascii_uppercase())
        }
        None => is_ident(s),
    }
}

fn is_cli_path(s: &str) -> bool {
    !s.is_empty()
        && s.split(' ').all(|word| {
            // A word may start with a digit: `carto catalog 3dep query` (#354).
            word.starts_with(|c: char| c.is_ascii_lowercase() || c.is_ascii_digit())
                && word
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        })
}

fn is_schema_ref(s: &str) -> bool {
    let (file, fragment) = s.split_once('#').unwrap_or((s, ""));
    file.ends_with(".schema.json")
        && !file.contains('/')
        && (fragment.is_empty() || fragment.strip_prefix("/$defs/").is_some_and(is_ident))
}

fn value_type_problems(value: &ValueType, at: &str, problems: &mut Vec<String>) {
    match value {
        ValueType::Json { schema } if !is_schema_ref(schema) => problems.push(format!(
            "{at}: schema {schema:?} is not file.schema.json[#/$defs/Name]"
        )),
        ValueType::Enum { values: [] } => problems.push(format!("{at}: an enum without values")),
        ValueType::Object { doc } if doc.trim().is_empty() => {
            problems.push(format!("{at}: an object without a description"))
        }
        ValueType::Array { of } => value_type_problems(of, at, problems),
        _ => {}
    }
}

/// Every problem of one row that needs no file system: the id, owner,
/// availability, effect and binding rules of ADR 0012.
fn row_problems(row: &Capability, problems: &mut Vec<String>) {
    let id = row.id;
    let mut found: Vec<String> = Vec::new();
    if !is_valid_id(id) {
        found.push(format!("id does not match {ID_PATTERN}"));
    } else {
        let mut segments = id.split('.');
        let domain = segments.next().unwrap_or_default();
        if domain != row.domain.name() {
            found.push(format!(
                "first segment {domain:?} is not its domain {:?}",
                row.domain.name()
            ));
        }
        let last = segments.nth(1).unwrap_or_default();
        let verb = last.split('_').next().unwrap_or_default();
        if !VERBS.contains(&verb) {
            found.push(format!(
                "last segment {last:?} does not start with a verb of VERBS"
            ));
        }
    }
    if row.version == 0 {
        found.push("version 0; versions start at 1".into());
    }
    if row.summary.trim().is_empty() {
        found.push("empty summary".into());
    }
    let is_issue = |s: &str| {
        s.strip_prefix('#')
            .is_some_and(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()))
    };
    if !is_issue(row.owner) {
        found.push(format!("owner {:?} is not an issue like #326", row.owner));
    }
    match row.availability {
        Availability::PendingAdapter { owner } if owner != row.owner => found.push(format!(
            "pending adapter owner {owner} differs from the row's owner {}",
            row.owner
        )),
        Availability::HostOnly if row.bindings.native.is_empty() => {
            found.push("host-only without a native binding".into())
        }
        Availability::Unavailable { milestone } => {
            if milestone.trim().is_empty() {
                found.push("unavailable without a milestone".into());
            }
            if row.bindings != Bindings::NONE {
                found.push("unavailable but cites bindings".into());
            }
        }
        Availability::Implemented if row.tests.is_empty() => {
            found.push("implemented without conformance tests".into())
        }
        _ => {}
    }
    // A pending row without bindings is reserved for an operation its owner
    // has yet to add; any other one lost the bindings it should cite.
    let pending = matches!(row.availability, Availability::PendingAdapter { .. });
    let reserved = RESERVED.contains(&row.id);
    if pending && row.bindings == Bindings::NONE && !reserved {
        found.push("pending with no bindings and not in RESERVED".into());
    }
    if reserved && !pending {
        found.push("reserved but not pending".into());
    }
    if reserved && row.bindings != Bindings::NONE {
        found.push("reserved but cites bindings; remove it from RESERVED".into());
    }
    // A lock or the terrain permission is never changed without the user's
    // decision (#322); the manifest says so to every caller.
    if crate::policy::PROTECTION_ROWS.contains(&row.id)
        && !row.prerequisites.contains(&Prerequisite::UserConsent)
    {
        found.push(
            "a protection change (policy::PROTECTION_ROWS) without the user_consent prerequisite"
                .into(),
        );
    }
    if row.kind == Kind::Inspect && row.effect != Effect::Inspect {
        found.push(format!("an inspect row with effect {:?}", row.effect));
    }
    // A reversible edit is always one undo step. A destructive one is too,
    // unless it replaces the session. A download that adds a layer (a tile
    // source) is one too, but is classed by its network contact.
    if row.effect == Effect::ReversibleEdit && !row.undoable {
        found.push(format!("effect {:?} but not undoable", row.effect));
    }
    let may_undo = matches!(
        row.effect,
        Effect::ReversibleEdit | Effect::StagedDestructiveEdit | Effect::Download
    );
    if row.undoable && !may_undo {
        found.push(format!("undoable with effect {:?}", row.effect));
    }
    // #322 lets inspect rows run without approval, so an action row needs
    // the class of what it changes, unless each run takes another row's.
    if row.kind == Kind::Action
        && row.effect == Effect::Inspect
        && !EFFECT_OF_TARGET.contains(&row.id)
    {
        found
            .push("an action row with effect Inspect; give it the class of what it changes".into());
    }
    if row.cancellable && row.kind != Kind::Job {
        found.push("cancellable but not a job".into());
    }
    for (i, p) in row.arguments.iter().enumerate() {
        if !is_ident(p.name) || p.name.chars().any(|c| c.is_ascii_uppercase()) {
            found.push(format!("argument {:?} is not snake_case", p.name));
        }
        if row.arguments[..i].iter().any(|q| q.name == p.name) {
            found.push(format!("argument {:?} repeated", p.name));
        }
        if p.doc.trim().is_empty() {
            found.push(format!("argument {:?} has no doc", p.name));
        }
        if (p.minimum.is_some() || p.maximum.is_some()) && p.value != ValueType::Integer {
            found.push(format!(
                "argument {:?} has integer bounds on a non-integer",
                p.name
            ));
        }
        if p.minimum
            .zip(p.maximum)
            .is_some_and(|(minimum, maximum)| minimum > maximum)
        {
            found.push(format!("argument {:?} has reversed integer bounds", p.name));
        }
        value_type_problems(&p.value, &format!("argument {}", p.name), &mut found);
    }
    value_type_problems(&row.result, "result", &mut found);
    let b = &row.bindings;
    for s in b.session {
        if !is_qualified(s) || s.split_once('.').is_some_and(|(ty, _)| ty != "Session") {
            found.push(format!(
                "session binding {s:?} is not Session.method or function"
            ));
        }
    }
    for s in b.ffi {
        if !is_qualified(s) {
            found.push(format!("ffi binding {s:?} is not Type.method or function"));
        }
    }
    for s in b.cli {
        if !is_cli_path(s) {
            found.push(format!("cli binding {s:?} is not a subcommand path"));
        }
    }
    for s in b.native {
        let ok = if let Some(stem) = s.strip_suffix(".swift") {
            is_ident(stem)
        } else {
            match s.split_once('.') {
                Some(_) => is_qualified(s),
                None => is_ident(s) && s.starts_with(|c: char| c.is_ascii_uppercase()),
            }
        };
        if !ok {
            found.push(format!(
                "native binding {s:?} is not Type.selector, Type or file.swift"
            ));
        }
    }
    for list in [b.session, b.ffi, b.cli, b.native, row.tests] {
        for (i, s) in list.iter().enumerate() {
            if list[..i].contains(s) {
                found.push(format!("{s:?} repeated"));
            }
        }
    }
    problems.extend(found.into_iter().map(|m| format!("{id}: {m}")));
}

/// Checks every row: unique ids matching [`ID_PATTERN`] and naming their
/// domain, a last segment starting with a verb from [`VERBS`], non-empty summaries and owners, consistent
/// availability, effect and undo flags, and well-formed bindings. Bindings
/// are checked against the source tree by the tests, not here.
pub fn validate() -> Result<(), Vec<String>> {
    let mut problems = Vec::new();
    let rows = manifest();
    for (i, row) in rows.iter().enumerate() {
        if i > 0 && rows[i - 1].id == row.id {
            problems.push(format!("{}: id repeated", row.id));
        }
        row_problems(row, &mut problems);
    }
    for id in RESERVED {
        if find(id).is_none() {
            problems.push(format!("{id}: in RESERVED but not a row"));
        }
    }
    if problems.is_empty() {
        Ok(())
    } else {
        Err(problems)
    }
}

/// How many rows are in each availability state, in [`Availability::STATES`]
/// order: the capability matrix of `docs/m3-status.md`. #50 needs the
/// `pending-adapter` count at zero.
pub fn counts_by_state() -> Vec<(&'static str, usize)> {
    Availability::STATES
        .iter()
        .map(|state| {
            let n = manifest()
                .iter()
                .filter(|row| {
                    let s = match row.availability {
                        Availability::Implemented => "implemented",
                        Availability::PendingAdapter { .. } => "pending-adapter",
                        Availability::HostOnly => "host-only",
                        Availability::Unavailable { .. } => "unavailable",
                    };
                    s == *state
                })
                .count();
            (*state, n)
        })
        .collect()
}

/// The manifest document, as `schemas/capabilities.json` holds it.
pub fn document() -> ManifestDocument {
    ManifestDocument {
        schema_version: MANIFEST_SCHEMA_VERSION,
        generated_by: GENERATED_BY,
        units: Unit::ALL,
        effects: Effect::ALL,
        availability_states: Availability::STATES,
        operations: manifest(),
    }
}

/// Immutable process-wide metadata, independent of documents, providers and policy.
/// Keep owned return values separate: callers may filter/change their JSON without
/// changing another document's view of the compiled manifest.
struct ManifestCache {
    value: OnceLock<serde_json::Value>,
    text: OnceLock<String>,
}

impl ManifestCache {
    const fn new() -> Self {
        Self {
            value: OnceLock::new(),
            text: OnceLock::new(),
        }
    }

    fn value(&self) -> &serde_json::Value {
        self.value
            .get_or_init(|| serde_json::to_value(document()).expect("the manifest serializes"))
    }

    fn text(&self) -> &str {
        self.text
            .get_or_init(|| serde_json::to_string(self.value()).expect("the manifest serializes"))
    }
}

static MANIFEST_CACHE: ManifestCache = ManifestCache::new();

/// The manifest as owned JSON; mutation cannot affect the cached production value.
pub fn to_json() -> serde_json::Value {
    MANIFEST_CACHE.value().clone()
}

/// The compiled immutable manifest's JSON text, built once and reused across FFI
/// and CLI readers. A new engine binary gets a new cache; no disk/runtime state is cached.
pub fn to_json_text() -> &'static str {
    MANIFEST_CACHE.text()
}

/// `schemas/capabilities.json`: pretty JSON and a final newline, as
/// `carto_core::schema::to_file_contents` writes schemas.
pub fn to_file_contents() -> String {
    let mut s = serde_json::to_string_pretty(&to_json()).expect("the manifest serializes");
    s.push('\n');
    s
}

/// `schemas/capabilities.schema.json`: the draft 2020-12 JSON Schema of
/// [`ManifestDocument`].
pub fn schema_file_contents() -> String {
    let schema = schemars::generate::SchemaSettings::draft2020_12()
        .into_generator()
        .into_root_schema_for::<ManifestDocument>();
    let mut s = serde_json::to_string_pretty(&schema).expect("a schema serializes");
    s.push('\n');
    s
}

/// `schemas/context.schema.json`: the draft 2020-12 JSON Schema whose
/// `$defs` hold the shared document context's types (#323): `HostContext`,
/// `ContextSnapshot`, `ProjectCard`, `ContextPage`, `ConstraintRecord`,
/// `ConstraintPatch`, `ReferenceQuery`, `ReferenceTarget`,
/// `ConversationRef`, `StaleRef` and the rest.
pub fn context_schema_file_contents() -> String {
    let schema = schemars::generate::SchemaSettings::draft2020_12()
        .into_generator()
        .into_root_schema_for::<crate::host_context::ContextSchemas>();
    let mut s = serde_json::to_string_pretty(&schema).expect("a schema serializes");
    s.push('\n');
    s
}

/// `schemas/changeset.schema.json`: the draft 2020-12 JSON Schema whose
/// `$defs` hold the agent change-set types (#44): `ChangeSetSpec`,
/// `ChangeStep`, `ReadScope`, `Precondition`, `Conflict`,
/// `ChangeSetRecord` and `ChangeSetState`.
pub fn changeset_schema_file_contents() -> String {
    let schema = schemars::generate::SchemaSettings::draft2020_12()
        .into_generator()
        .into_root_schema_for::<crate::changeset::ChangeSetSchemas>();
    let mut s = serde_json::to_string_pretty(&schema).expect("a schema serializes");
    s.push('\n');
    s
}

/// The files the example writes under `schemas/`, with their contents.
pub fn files() -> [(&'static str, String); 26] {
    let [published_map, field_data] = carto_core::published::schema::files();
    [
        ("capabilities.json", to_file_contents()),
        (
            "route-profile.schema.json",
            crate::profile::schema_file_contents(),
        ),
        (
            "delivery.schema.json",
            carto_data::delivery::schema_file_contents(),
        ),
        (
            "gpx.schema.json",
            carto_data::local::gpx::schema_file_contents(),
        ),
        (
            "intake.schema.json",
            carto_data::local::schema_file_contents(),
        ),
        (
            "raster-preparation.schema.json",
            crate::raster_prepare::schema_file_contents(),
        ),
        (
            "derived.schema.json",
            crate::derived::schema_file_contents(),
        ),
        (
            "representation.schema.json",
            crate::feature_override::schema_file_contents(),
        ),
        (
            "visibility.schema.json",
            crate::visibility::schema_file_contents(),
        ),
        (
            "label-visual.schema.json",
            crate::label_visual::schema_file_contents(),
        ),
        (
            "output.schema.json",
            adapters::output::schema_file_contents(),
        ),
        ("capabilities.schema.json", schema_file_contents()),
        // The job records `job.registry.*` return (#497).
        (
            "jobs.schema.json",
            crate::JobRegistry::schema_file_contents(),
        ),
        ("context.schema.json", context_schema_file_contents()),
        (
            "render-preview.schema.json",
            crate::map_export::preview_schema_file_contents(),
        ),
        ("changeset.schema.json", changeset_schema_file_contents()),
        (
            "proposal.schema.json",
            crate::proposal::schema_file_contents(),
        ),
        // `layer.style.set_patch`'s operations (#327).
        (
            "style-patch.schema.json",
            crate::style_patch::schema_file_contents(),
        ),
        // The catalog's descriptors, plans and snapshots (#51, ADR 0014).
        ("catalog.schema.json", carto_catalog::schema_file_contents()),
        // Pages and artwork as the page.* and art.* rows use them (#837).
        ("art.schema.json", crate::art::schema_file_contents()),
        (
            "art-library.schema.json",
            crate::art_library::schema_file_contents(),
        ),
        // Hit tests, transforms, alignment and stacking order (#846).
        (
            "art-select.schema.json",
            crate::art_select::schema_file_contents(),
        ),
        (
            "art-freeze.schema.json",
            crate::freeze::schema_file_contents(),
        ),
        // SVG import's spec, report and result (#907).
        (
            "art-svg.schema.json",
            crate::svg_import::schema_file_contents(),
        ),
        published_map,
        field_data,
    ]
}

#[cfg(test)]
mod tests;
