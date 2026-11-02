//! Parametric artwork geometry and explicit path expansion (#871).
use super::prelude::*;

const ART: Parameter = arg(
    "art_id",
    ValueType::String,
    Unit::None,
    "Parametric artwork ID from art.tree.list.",
);
const GEOMETRY: Parameter = arg(
    "geometry",
    ValueType::Json {
        schema: "art.schema.json#/$defs/ShapeGeometry",
    },
    Unit::None,
    "Complete local geometry of the existing shape type, in points. A line uses a signed endpoint offset.",
);
const TESTS: &[&str] = &["controlled_parametric_shape_edits_preserve_identity_and_history"];

pub(super) const ROWS: &[Capability] = &[
    Capability {
        id: "art.shape.add",
        version: 1,
        domain: Domain::Art,
        kind: Kind::Action,
        summary: "Draw a parametric rectangle, ellipse, polygon, star or line on a page.",
        arguments: &[
            arg(
                "page_id",
                ValueType::String,
                Unit::None,
                "Page ID from page.tree.list.",
            ),
            arg(
                "spec",
                ValueType::Json {
                    schema: "art.schema.json#/$defs/ShapeSpec",
                },
                Unit::None,
                "Page anchor, typed local geometry and optional name, paint and stacking position.",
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
        owner: "#871",
        tests: TESTS,
        bindings: Bindings {
            session: &["Session.add_shape"],
            ffi: &["Engine.art_shape_add_native"],
            cli: &[
                "art shape add rect",
                "art shape add ellipse",
                "art shape add polygon",
                "art shape add star",
                "art shape add line",
            ],
            native: &["LayoutWorkspaceModel.commitShape"],
        },
    },
    Capability {
        id: "art.shape.set",
        version: 1,
        domain: Domain::Art,
        kind: Kind::Action,
        summary: "Change the dimensions, corners, vertices or inner radius of a parametric artwork shape.",
        arguments: &[ART, GEOMETRY],
        result: ValueType::Boolean,
        availability: Availability::Implemented,
        effect: Effect::ReversibleEdit,
        prerequisites: &[Prerequisite::OpenDocument, Prerequisite::Unlocked],
        cancellable: false,
        undoable: true,
        owner: "#871",
        tests: TESTS,
        bindings: Bindings {
            session: &["Session.set_shape"],
            ffi: &["Engine.art_shape_set_native"],
            cli: &[
                "art shape set rect",
                "art shape set ellipse",
                "art shape set polygon",
                "art shape set star",
                "art shape set line",
            ],
            native: &[
                "LayoutWorkspaceModel.setShapeGeometry",
                "LayoutShapeInspector",
            ],
        },
    },
    Capability {
        id: "art.shape.expand",
        version: 1,
        domain: Domain::Art,
        kind: Kind::Action,
        summary: "Expand a parametric artwork shape into its editable Bézier path, keeping its identity, transform and appearance.",
        arguments: &[ART],
        result: ValueType::Boolean,
        availability: Availability::Implemented,
        effect: Effect::ReversibleEdit,
        prerequisites: &[Prerequisite::OpenDocument, Prerequisite::Unlocked],
        cancellable: false,
        undoable: true,
        owner: "#871",
        tests: TESTS,
        bindings: Bindings {
            session: &["Session.expand_shape"],
            ffi: &["Engine.art_shape_expand_native"],
            cli: &["art shape expand"],
            native: &["LayoutWorkspaceModel.expandShape"],
        },
    },
];
