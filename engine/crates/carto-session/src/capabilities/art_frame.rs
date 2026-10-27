//! Map frames on pages (#844): add a frame that shows the project's layers
//! at its own centre and fixed scale, read it with the map extent it
//! shows, and change its view. Positions and sizes are page points, y down;
//! centres are project-CRS units. A frame never changes the project's map
//! view. Rotation is #895's: any non-zero rotation, of the view or of the
//! frame's box, is refused as `unavailable`, naming it.

use super::prelude::*;

const CENTER: Parameter = arg(
    "center",
    ValueType::Array {
        of: &ValueType::Number,
    },
    Unit::MapUnits,
    "[x, y] in the project CRS of the map point at the frame's centre.",
);

const SCALE: Parameter = arg(
    "scale_denominator",
    ValueType::Number,
    Unit::ScaleDenominator,
    "The N of the frame's fixed scale 1 : N, 1 to 1e10; nominal, in CRS units (ADR 0015).",
);

const ROTATION: Parameter = opt(
    "rotation_deg",
    ValueType::Number,
    Unit::Degrees,
    "The map's rotation in the frame; only 0 until #895, and any other value is refused as unavailable.",
);

const CLIP: Parameter = opt(
    "clip",
    ValueType::Boolean,
    Unit::None,
    "Clip the map to the frame's box; true when a new frame omits it.",
);

const TESTS: &[&str] = &[
    "art_frame_adapters_match_session_and_one_history_step",
    "art_frame_rows_refuse_rotation_and_bad_values_without_a_change",
];

pub(super) const ROWS: &[Capability] = &[
    Capability {
        id: "art.frame.add",
        version: 1,
        domain: Domain::Art,
        kind: Kind::Action,
        summary: "Put a map frame on a page: a box that shows the project's layers in the project CRS at its own centre and fixed scale, clipped to the box, its fill under the map and its stroke (the neatline) over it. Labels and strokes keep their point sizes at any export DPI. The project's map view is unchanged. A non-zero rotation is unavailable until #895.",
        arguments: &[
            arg(
                "page_id",
                ValueType::String,
                Unit::None,
                "The page's id (a UUID), as page.tree.list reports it.",
            ),
            arg(
                "at_pt",
                ValueType::Array {
                    of: &ValueType::Number,
                },
                Unit::Points,
                "[x, y] of the frame's top-left corner from the trim box's top-left, y down.",
            ),
            arg(
                "size_pt",
                ValueType::Array {
                    of: &ValueType::Number,
                },
                Unit::Points,
                "[width, height] of the frame's box, each more than 0 and at most 57600.",
            ),
            CENTER,
            SCALE,
            ROTATION,
            CLIP,
            opt(
                "name",
                ValueType::String,
                Unit::None,
                "The node's name; \"Map <n>\" when omitted.",
            ),
            opt(
                "fill",
                ValueType::Color,
                Unit::None,
                "Solid fill under the map; none when omitted.",
            ),
            opt(
                "stroke",
                ValueType::Color,
                Unit::None,
                "The neatline's colour, drawn over the map; none when omitted.",
            ),
            opt(
                "stroke_width_pt",
                ValueType::Number,
                Unit::Points,
                "The neatline's width; 1 pt when a stroke is given without it. Needs stroke.",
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
        owner: "#844",
        tests: TESTS,
        bindings: Bindings {
            session: &["Session.add_frame"],
            ffi: &["Engine.art_add_frame"],
            cli: &["art add frame"],
            native: &[],
        },
    },
    Capability {
        id: "art.frame.get",
        version: 1,
        domain: Domain::Art,
        kind: Kind::Inspect,
        summary: "One map frame: its record (box, view centre, scale, rotation, clip, transform, appearance, page and index, page bounds), the CRS its map is drawn in, the extent of the map it shows and the CRS units one point of its box spans.",
        arguments: &[arg(
            "art_id",
            ValueType::String,
            Unit::None,
            "The frame's id (a UUID), as art.tree.list reports it.",
        )],
        result: ValueType::Json {
            schema: "art.schema.json#/$defs/FrameRecord",
        },
        availability: Availability::Implemented,
        effect: Effect::Inspect,
        prerequisites: &[Prerequisite::OpenDocument],
        cancellable: false,
        undoable: false,
        owner: "#844",
        tests: TESTS,
        bindings: Bindings {
            session: &["Session.frame_get"],
            ffi: &["Engine.art_frame_get"],
            cli: &["art get"],
            native: &[],
        },
    },
    Capability {
        id: "art.frame.set",
        version: 1,
        domain: Domain::Art,
        kind: Kind::Action,
        summary: "Change a map frame's centre, scale, rotation (0 only, until #895) or clip as one undo step; its size, position, fill and neatline are art.node.set's. The project's map view and other frames are unchanged. Unchanged when nothing changes; refused while the node is locked and for a node that is not a frame.",
        arguments: &[
            arg(
                "art_id",
                ValueType::String,
                Unit::None,
                "The frame's id (a UUID), as art.tree.list reports it.",
            ),
            Parameter {
                required: false,
                ..CENTER
            },
            Parameter {
                required: false,
                ..SCALE
            },
            ROTATION,
            Parameter {
                doc: "Clip the map to the frame's box.",
                ..CLIP
            },
        ],
        result: ValueType::Boolean,
        availability: Availability::Implemented,
        effect: Effect::ReversibleEdit,
        prerequisites: &[Prerequisite::OpenDocument, Prerequisite::Unlocked],
        cancellable: false,
        undoable: true,
        owner: "#844",
        tests: TESTS,
        bindings: Bindings {
            session: &["Session.set_frame"],
            ffi: &["Engine.art_frame_set"],
            cli: &["art set"],
            native: &[],
        },
    },
];
