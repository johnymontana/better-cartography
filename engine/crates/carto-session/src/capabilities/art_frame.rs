//! Map frames on pages (#844): add a frame that shows the project's layers
//! at its own centre and scale, read it with the map extent it shows, and
//! change its view, CRS and scale policy (#850). Positions and sizes are
//! page points, y down; centres and extents are frame-CRS units (the
//! project CRS until a frame has its own). A frame never changes the
//! project's map view. A frame turns (#895) by its view's rotation, which
//! turns the map in the box (labels stay upright), or by a rigid transform
//! of its box (`art.node.set`, `art.transform`).

use super::prelude::*;

const CENTER: Parameter = arg(
    "center",
    ValueType::Array {
        of: &ValueType::Number,
    },
    Unit::MapUnits,
    "[x, y] in the frame CRS (the project CRS until the frame has its own) of the map point at the frame's centre.",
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
    "Degrees clockwise the map turns in the frame's box (#895): point and area labels stay upright, line labels follow the turned lines, and a linked north arrow turns with it. Kept as given and used modulo 360 (390 draws as 30); 0 when a new frame omits it. A non-finite value is refused.",
);

const CLIP: Parameter = opt(
    "clip",
    ValueType::Boolean,
    Unit::None,
    "Clip the map to the frame's box; true when a new frame omits it.",
);

const TESTS: &[&str] = &[
    "art_frame_adapters_match_session_and_one_history_step",
    "art_frame_rows_turn_the_map_and_refuse_bad_values_without_a_change",
    "art_frame_set_takes_a_crs_and_fit_extent_and_null_clears_them",
    "art_frame_add_without_a_box_or_view_takes_the_defaults",
    "a_frame_without_a_view_takes_the_map_view_once_in_a_projected_crs",
    "a_frame_without_a_view_fits_a_geographic_view_and_explicit_values_win",
    "a_frame_is_added_without_a_box_or_view_from_the_cli",
];

pub(super) const ROWS: &[Capability] = &[
    Capability {
        id: "art.frame.add",
        version: 1,
        domain: Domain::Art,
        kind: Kind::Action,
        summary: "Put a map frame on a page: a box that shows the project's layers in the project CRS (art.frame.set gives it a CRS of its own or a fit-to-extent scale) at its own centre and fixed scale, clipped to the box, its fill under the map and its stroke (the neatline) over it. Labels and strokes keep their point sizes at any export DPI. Without a box it fills the page's margin box; without a centre or scale it shows the map view's centre at a round scale that fits the view's extent (#847). The project's map view is unchanged. rotation_deg turns the map in the box (#895).",
        arguments: &[
            arg(
                "page_id",
                ValueType::String,
                Unit::None,
                "The page's id (a UUID), as page.tree.list reports it.",
            ),
            opt(
                "at_pt",
                ValueType::Array {
                    of: &ValueType::Number,
                },
                Unit::Points,
                "[x, y] of the frame's top-left corner from the trim box's top-left, y down; the page's margin box's top-left when omitted.",
            ),
            opt(
                "size_pt",
                ValueType::Array {
                    of: &ValueType::Number,
                },
                Unit::Points,
                "[width, height] of the frame's box, each more than 0 and at most 57600; the page's margin box when omitted.",
            ),
            Parameter {
                required: false,
                doc: "[x, y] in the project CRS of the map point at the frame's centre; the map view's centre when omitted (read once, at creation; the view is never changed).",
                ..CENTER
            },
            Parameter {
                required: false,
                doc: "The N of the frame's fixed scale 1 : N, 1 to 1e10; nominal, in CRS units (ADR 0015). When omitted, the smallest round scale (1, 2, 2.5 or 5 × 10^n) at which the map view's whole extent fits the box.",
                ..SCALE
            },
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
            native: &[
                "LayoutWorkspaceModel.addMapFrame",
                "MapWindowController.addMapFrame",
            ],
        },
    },
    Capability {
        id: "art.frame.get",
        version: 1,
        domain: Domain::Art,
        kind: Kind::Inspect,
        summary: "One map frame: its record (box, view, rotation, clip, transform, appearance, page and index, page bounds), the CRS its map is drawn in (its own, or the project's), its scale policy (fixed or fit_extent) with the centre and scale it resolves to and the extent it fits, the extent of the map it shows (the bounding box of the box turned by its view's rotation, #895), its rotation as stored, and the CRS units one point of its box spans.",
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
            native: &["LayoutWorkspaceModel.frameRecord", "LayoutFrameInspector"],
        },
    },
    Capability {
        id: "art.frame.set",
        version: 1,
        domain: Domain::Art,
        kind: Kind::Action,
        summary: "Change a map frame's centre, scale, CRS, scale policy, rotation (#895: the map turns in the box, labels stay upright) or clip as one undo step; its size, position, fill and neatline are art.node.set's. fit_extent fits an extent in the box (its aspect wins: the extent widens, never crops, and a resize refits it) and is not given with center or scale_denominator; scale_denominator returns to a fixed scale. A new CRS without a centre or fit extent keeps the same place in view, reprojected. An unknown CRS, a degenerate or non-finite extent, or a fit outside 1:1 to 1:1e10 is refused with nothing changed. The project's map view and other frames are unchanged. Unchanged when nothing changes; refused while the node is locked and for a node that is not a frame.",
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
            opt(
                "crs",
                ValueType::Json {
                    schema: "art.schema.json#/$defs/CrsOrNone",
                },
                Unit::None,
                "The frame's own CRS (EPSG:3035, ESRI:54030, a PROJ string or WKT), or null for the project CRS. Checked as crs.set checks the project's; without center or fit_extent the view's place is reprojected into it.",
            ),
            opt(
                "fit_extent",
                ValueType::Json {
                    schema: "art.schema.json#/$defs/ExtentOrNone",
                },
                Unit::MapUnits,
                "[min_x, min_y, max_x, max_y] in the frame CRS to fit in the box (min < max on both axes), or null for a fixed scale again at the stored scale_denominator. Not given with center or scale_denominator.",
            ),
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
            native: &[
                "LayoutWorkspaceModel.setFrame",
                "LayoutFrameInspector",
                "LayoutFrameContents",
                "LayoutWorkspaceModel.commitContentsPan",
                "LayoutWorkspaceModel.commitContentsZoom",
                "LayoutWorkspaceModel.panContents",
                "MapWindowController.editMapContents",
            ],
        },
    },
];
