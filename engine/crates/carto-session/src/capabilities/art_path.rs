//! Bézier paths on pages (#842): add a path, read its nodes, path data and
//! exact bounds, and replace its nodes. Coordinates are page points, y down;
//! a path's nodes are in its own space, its handles absolute there
//! (`carto_core::art::path`).

use super::prelude::*;

const NODES: Parameter = opt(
    "subpaths",
    ValueType::Array {
        of: &ValueType::Json {
            schema: "art.schema.json#/$defs/Subpath",
        },
    },
    Unit::Points,
    "The nodes: [{closed, nodes: [{id, p: [x, y], in?: [x, y], out?: [x, y], mode?}]}], handles absolute in the path's own space, a cubic segment from each node's out to the next one's in; give this or svg_d.",
);

const SVG_D: Parameter = opt(
    "svg_d",
    ValueType::String,
    Unit::Points,
    "The nodes as SVG path data (M, L, H, V, C, S, Q, T, Z, absolute or relative; no arcs), node ids from 1; give this or subpaths.",
);

const FILL_RULE: Parameter = opt(
    "fill_rule",
    ValueType::Enum {
        values: &["nonzero", "evenodd"],
    },
    Unit::None,
    "Which areas the fill paints; nonzero when a new path omits it, unchanged when an edit does.",
);

const TESTS: &[&str] = &[
    "art_path_adapters_match_session_and_one_history_step",
    "art_path_rows_refuse_bad_nodes_without_a_change",
];

pub(super) const ROWS: &[Capability] = &[
    Capability {
        id: "art.path.add",
        version: 1,
        domain: Domain::Art,
        kind: Kind::Action,
        summary: "Put a Bézier path on a page: open or closed subpaths of nodes with in and out handles, given as nodes or as SVG path data, with optional page position of its origin, name, fill rule, solid fill and stroke, and position among the page's items (on top when omitted).",
        arguments: &[
            arg(
                "page_id",
                ValueType::String,
                Unit::None,
                "The page's id (a UUID), as page.tree.list reports it.",
            ),
            NODES,
            SVG_D,
            opt(
                "at_pt",
                ValueType::Array {
                    of: &ValueType::Number,
                },
                Unit::Points,
                "[x, y] on the page of the path's local origin; [0, 0] when omitted, so the nodes are page points.",
            ),
            FILL_RULE,
            opt(
                "name",
                ValueType::String,
                Unit::None,
                "The node's name; \"Path <n>\" when omitted.",
            ),
            opt(
                "fill",
                ValueType::Color,
                Unit::None,
                "Solid fill colour; no fill when omitted.",
            ),
            opt(
                "stroke",
                ValueType::Color,
                Unit::None,
                "Solid stroke colour; no stroke when omitted.",
            ),
            opt(
                "stroke_width_pt",
                ValueType::Number,
                Unit::Points,
                "Stroke width; 1 pt when a stroke is given without it. Needs stroke.",
            ),
            opt(
                "index",
                ValueType::Integer,
                Unit::None,
                "Zero-based position among the page's items, bottom first; on top when omitted.",
            ),
        ],
        result: ValueType::Json {
            schema: "art.schema.json#/$defs/ArtRecord",
        },
        availability: Availability::Implemented,
        effect: Effect::ReversibleEdit,
        prerequisites: &[Prerequisite::OpenDocument],
        cancellable: false,
        undoable: true,
        owner: "#842",
        tests: TESTS,
        bindings: Bindings {
            session: &["Session.add_path"],
            ffi: &["Engine.art_add_path", "Engine.art_add_path_native"],
            cli: &["art add path"],
            native: &["LayoutWorkspaceModel.commitPen", "LayoutPenOverlay"],
        },
    },
    Capability {
        id: "art.path.get",
        version: 1,
        domain: Domain::Art,
        kind: Kind::Inspect,
        summary: "One path: its record (nodes with handles and modes, fill rule, transform, appearance, page and index, exact page bounds), its geometry as absolute SVG path data, its exact bounds in its own space, its node count, which subpaths are closed, and every node on the page (page_nodes: id, subpath, mode and anchor and handles in page points through the path's transform), as node edits take them.",
        arguments: &[arg(
            "art_id",
            ValueType::String,
            Unit::None,
            "The path's id (a UUID), as art.tree.list reports it.",
        )],
        result: ValueType::Json {
            schema: "art.schema.json#/$defs/PathRecord",
        },
        availability: Availability::Implemented,
        effect: Effect::Inspect,
        prerequisites: &[Prerequisite::OpenDocument],
        cancellable: false,
        undoable: false,
        owner: "#842",
        tests: TESTS,
        bindings: Bindings {
            session: &["Session.path_get"],
            ffi: &["Engine.art_path_get"],
            cli: &["art get"],
            // The anchor tool's path and its readout (#861).
            native: &["LayoutAnchorPath.decode", "LayoutAnchorReadout"],
        },
    },
    Capability {
        id: "art.path.set_nodes",
        version: 1,
        domain: Domain::Art,
        kind: Kind::Action,
        summary: "Replace every node of a path, given as nodes or as SVG path data, and optionally its fill rule, as one undo step. Unchanged when nothing changes; refused while the node is locked and for a node that is not a path.",
        arguments: &[
            arg(
                "art_id",
                ValueType::String,
                Unit::None,
                "The path's id (a UUID), as art.tree.list reports it.",
            ),
            NODES,
            SVG_D,
            FILL_RULE,
        ],
        result: ValueType::Boolean,
        availability: Availability::Implemented,
        effect: Effect::ReversibleEdit,
        prerequisites: &[Prerequisite::OpenDocument, Prerequisite::Unlocked],
        cancellable: false,
        undoable: true,
        owner: "#842",
        tests: TESTS,
        bindings: Bindings {
            session: &["Session.set_path_nodes"],
            ffi: &["Engine.art_path_set_nodes"],
            cli: &["art set"],
            native: &[],
        },
    },
];
