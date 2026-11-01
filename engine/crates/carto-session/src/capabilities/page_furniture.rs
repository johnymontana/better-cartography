//! Frame-linked map furniture on pages (#853): a scale bar that measures a
//! map frame on its page at the frame's centre (geodesic in a geographic
//! frame CRS, projected with the scale factor k otherwise) and says where
//! it measures. Its lengths and labels are derived from the frame whenever
//! it is drawn or read, never stored, so a change to the frame's scale,
//! centre, CRS or size changes the bar. Positions and lengths are page
//! points, y down. Removing a frame a bar is linked to is `art.tree.remove`'s
//! `linked` choice.

use super::prelude::*;

const UNITS: Parameter = opt(
    "units",
    ValueType::Enum {
        values: &["metric", "imperial"],
    },
    Unit::None,
    "metric (m and km) or imperial (ft and mi); metric when a new bar omits it.",
);

const SEGMENTS: Parameter = opt(
    "segments",
    ValueType::Integer,
    Unit::None,
    "The bar's divisions, 1 to 10, each labelled; 4 when a new bar omits it.",
);

const LENGTH_HINT: Parameter = opt(
    "length_hint_pt",
    ValueType::Number,
    Unit::Points,
    "The longest the bar may be, more than 0 and at most 57600; the bar is the largest 1, 2 or 5 × 10^n ground length that fits. 50 mm (141.73 pt) when a new bar omits it.",
);

const STYLE: Parameter = opt(
    "style",
    ValueType::Enum {
        values: &["alternating", "ticks"],
    },
    Unit::None,
    "alternating (blocks in the ink and white) or ticks (a line with a tick at each division); alternating when a new bar omits it.",
);

const SHOW_NOTE: Parameter = opt(
    "show_note",
    ValueType::Boolean,
    Unit::None,
    "Draw the note saying where the bar measures (\"measured at frame centre\" or \"scale varies; measured at centre\") under it; true when a new bar omits it.",
);

const TESTS: &[&str] = &[
    "page_scale_bar_adapters_match_session_and_one_history_step",
    "page_scale_bar_rows_refuse_bad_links_and_values_without_a_change",
    "a_bar_follows_its_frames_scale_and_says_where_it_measures",
    "a_link_must_be_a_map_frame_on_the_same_page",
    "a_utm_frame_on_its_central_meridian_reads_one_km_at_forty_mm",
    "a_world_equal_earth_frame_reports_that_its_scale_varies",
    "a_scale_bar_is_added_read_and_follows_its_frame_from_the_cli",
];

pub(super) const ROWS: &[Capability] = &[
    Capability {
        id: "page.scale_bar.add",
        version: 1,
        domain: Domain::Page,
        kind: Kind::Action,
        summary: "Put a scale bar on a page, linked to a map frame on the same page, as one undo step, and return what it measures. The bar measures the frame at its resolved centre along its x axis: by the geodesic in a geographic frame CRS, by the projected distance and the scale factor k in a projected one. It is the largest 1, 2 or 5 × 10^n ground length (m or km, ft or mi) at most length_hint_pt long, drawn in its fill with a number at each division and the unit after the last, and a note: \"measured at frame centre\", or \"scale varies; measured at centre\" when the scale differs by more than 1 % over the frame. Its lengths are derived from the frame whenever it is drawn, never stored. A frame that is not a map frame on the page is refused at frame.",
        arguments: &[
            arg(
                "page_id",
                ValueType::String,
                Unit::None,
                "The page's id (a UUID), as page.tree.list reports it.",
            ),
            arg(
                "frame",
                ValueType::String,
                Unit::None,
                "The id of the map frame it measures, on the same page, as art.tree.list reports it.",
            ),
            arg(
                "at_pt",
                ValueType::Array {
                    of: &ValueType::Number,
                },
                Unit::Points,
                "[x, y] of the bar's top-left corner (its labels' top) from the trim box's top-left, y down.",
            ),
            LENGTH_HINT,
            UNITS,
            SEGMENTS,
            STYLE,
            opt(
                "font",
                ValueType::Json {
                    schema: "art.schema.json#/$defs/FontSpec",
                },
                Unit::None,
                "The labels' {family, size_pt, weight?, italic?}; Helvetica 8 pt when omitted. A family that is not installed is kept and reported when the page is exported.",
            ),
            SHOW_NOTE,
            opt(
                "name",
                ValueType::String,
                Unit::None,
                "The node's name; \"Scale bar <n>\" when omitted.",
            ),
            opt(
                "fill",
                ValueType::Color,
                Unit::None,
                "The ink of the bar and its labels; black when omitted. A scale bar takes no stroke.",
            ),
            opt(
                "index",
                ValueType::Integer,
                Unit::None,
                "Zero-based position among the page's items, bottom first; on top when omitted.",
            ),
        ],
        result: ValueType::Json {
            schema: "art.schema.json#/$defs/ScaleBarRecord",
        },
        availability: Availability::Implemented,
        effect: Effect::ReversibleEdit,
        prerequisites: &[Prerequisite::OpenDocument],
        cancellable: false,
        undoable: true,
        owner: "#853",
        tests: TESTS,
        bindings: Bindings {
            session: &["Session.add_scale_bar"],
            ffi: &["Engine.page_scale_bar_add"],
            cli: &["art add scale-bar"],
            native: &[],
        },
    },
    Capability {
        id: "page.scale_bar.get",
        version: 1,
        domain: Domain::Page,
        kind: Kind::Inspect,
        summary: "One scale bar: its record (frame, units, segments, length hint, style, label format, transform, fill, page and index, page bounds) and what it measures on its frame now: the frame CRS and centre, the method (geodesic or projected), the ground metres a point spans, k (projected), whether the scale varies over the frame, the bar's ground length in metres and its length in points, the unit, the label at each division and the note. Without a measurement (its frame is gone, or its centre has no place on the globe) warning says why and the measured fields are absent.",
        arguments: &[arg(
            "art_id",
            ValueType::String,
            Unit::None,
            "The scale bar's id (a UUID), as art.tree.list reports it.",
        )],
        result: ValueType::Json {
            schema: "art.schema.json#/$defs/ScaleBarRecord",
        },
        availability: Availability::Implemented,
        effect: Effect::Inspect,
        prerequisites: &[Prerequisite::OpenDocument],
        cancellable: false,
        undoable: false,
        owner: "#853",
        tests: TESTS,
        bindings: Bindings {
            session: &["Session.scale_bar_get"],
            ffi: &["Engine.page_scale_bar_get"],
            cli: &["art get"],
            native: &[],
        },
    },
    Capability {
        id: "page.scale_bar.set",
        version: 1,
        domain: Domain::Page,
        kind: Kind::Action,
        summary: "Change a scale bar's frame, units, segments, length hint, style, label font or note as one undo step; its position, name and ink are art.node.set's. A scale bar may be moved and turned but not scaled (art.transform.apply refuses a scale): its length_hint_pt resizes it. A frame that is not a map frame on its page, or a value out of range, is refused with nothing changed. Unchanged when nothing changes; refused while the node is locked and for a node that is not a scale bar.",
        arguments: &[
            arg(
                "art_id",
                ValueType::String,
                Unit::None,
                "The scale bar's id (a UUID), as art.tree.list reports it.",
            ),
            opt(
                "frame",
                ValueType::String,
                Unit::None,
                "Another map frame on the bar's page to measure.",
            ),
            Parameter {
                doc: "metric (m and km) or imperial (ft and mi).",
                ..UNITS
            },
            Parameter {
                doc: "The bar's divisions, 1 to 10.",
                ..SEGMENTS
            },
            Parameter {
                doc: "The longest the bar may be, more than 0 and at most 57600.",
                ..LENGTH_HINT
            },
            Parameter {
                doc: "alternating or ticks.",
                ..STYLE
            },
            opt(
                "font",
                ValueType::Json {
                    schema: "art.schema.json#/$defs/FontPatch",
                },
                Unit::None,
                "{family?, size_pt?, weight?, italic?}: the fields given replace the label font's own.",
            ),
            Parameter {
                doc: "Draw the note saying where the bar measures.",
                ..SHOW_NOTE
            },
        ],
        result: ValueType::Boolean,
        availability: Availability::Implemented,
        effect: Effect::ReversibleEdit,
        prerequisites: &[Prerequisite::OpenDocument, Prerequisite::Unlocked],
        cancellable: false,
        undoable: true,
        owner: "#853",
        tests: TESTS,
        bindings: Bindings {
            session: &["Session.set_scale_bar"],
            ffi: &["Engine.page_scale_bar_set"],
            cli: &["art set"],
            native: &[],
        },
    },
];
