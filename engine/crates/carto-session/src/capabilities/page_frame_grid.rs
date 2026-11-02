//! Frame grids (#872): list a map frame's graticules and projected grids
//! with what each draws, and replace them as one undo step. Grids are
//! drawn over the frame's map, under its neatline, clipped to its box.

use super::prelude::*;

const ART_ID: Parameter = arg(
    "art_id",
    ValueType::String,
    Unit::None,
    "The map frame's id (a UUID), as art.tree.list reports it.",
);

const GRID: ValueType = ValueType::Json {
    schema: "art.schema.json#/$defs/FrameGrid",
};

const TESTS: &[&str] = &[
    "page_frame_grid_adapters_match_session_and_one_history_step",
    "page_frame_grid_rows_refuse_bad_input_without_a_change",
    "grids_are_set_listed_and_undone_one_step_each",
    "bad_grids_locked_frames_and_other_kinds_change_nothing",
    "equal_earth_graticule_matches_the_analytic_projection",
    "a_utm_grid_draws_two_point_lines_at_exact_metres",
    "a_frame_grid_is_set_listed_and_exported_from_the_cli",
];

pub(super) const ROWS: &[Capability] = &[
    Capability {
        id: "page.frame_grid.list",
        version: 1,
        domain: Domain::Page,
        kind: Kind::Inspect,
        summary: "A map frame's grids, bottom first, with what each draws: its kind (a WGS 84 graticule, or a projected grid in its own CRS or the frame's), its interval (auto or a value) and the interval it resolves to with its unit (degree, metre), its stroke and optional edge labels, how many labels were placed or suppressed, how many lines cross the frame, the portions of lines that do not project into the frame CRS (which are not drawn, e.g. Web Mercator's polar parallels), and why a grid draws nothing (a projected grid without a CRS in a geographic frame).",
        arguments: &[ART_ID],
        result: ValueType::Json {
            schema: "art.schema.json#/$defs/FrameGrids",
        },
        availability: Availability::Implemented,
        effect: Effect::Inspect,
        prerequisites: &[Prerequisite::OpenDocument],
        cancellable: false,
        undoable: false,
        owner: "#872",
        tests: TESTS,
        bindings: Bindings {
            session: &["Session.frame_grids"],
            ffi: &["Engine.art_frame_grids"],
            cli: &["art grid"],
            native: &["FrameGridLabelsSection"],
        },
    },
    Capability {
        id: "page.frame_grid.set",
        version: 1,
        domain: Domain::Page,
        kind: Kind::Action,
        summary: "Replace a map frame's graticules and projected grids as one undo step (an empty list removes them): each {kind: {type: graticule} | {type: projected, crs?}, interval: \"auto\" | {value}, style, labels?}. Edge labels specify sides, format, precision, inside, offset_pt, font and color. A graticule draws WGS 84 meridians and parallels every interval degrees as curves densified to 0.01 pt in the frame CRS, split where they do not project or jump across the antimeridian; a projected grid draws straight lines of constant x and y every interval units of its CRS (the frame's when absent). auto takes 3 to 12 lines an axis where the frame's aspect allows. The style takes stroke slots only (dash, CMYK and spot paints reach every output); a new grid is a 0.25 pt grey line. Unchanged when the grids are the same; refused while the frame is locked, for a node that is not a frame, an interval not more than 0 or making more than 1000 lines in the frame, and a grid CRS that is unreadable or geographic.",
        arguments: &[
            ART_ID,
            arg(
                "grids",
                ValueType::Array { of: &GRID },
                Unit::None,
                "The frame's grids, bottom first, at most 8; [] removes them all. A grid's interval is degrees for a graticule and grid-CRS units for a projected grid; its style is an appearance of stroke slots.",
            ),
        ],
        result: ValueType::Boolean,
        availability: Availability::Implemented,
        effect: Effect::ReversibleEdit,
        prerequisites: &[Prerequisite::OpenDocument, Prerequisite::Unlocked],
        cancellable: false,
        undoable: true,
        owner: "#872",
        tests: TESTS,
        bindings: Bindings {
            session: &[
                "Session.set_frame_grids",
                "Session.set_frame_grids_if_current",
            ],
            ffi: &[
                "Engine.art_frame_grid_set",
                "Engine.art_frame_grid_set_native",
            ],
            cli: &["art grid"],
            native: &["FrameGridLabelsSection"],
        },
    },
];
