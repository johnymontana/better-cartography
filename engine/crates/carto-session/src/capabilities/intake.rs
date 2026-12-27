//! Local datasets (#433), one typed choice for each included layer.
use super::prelude::*;

const PATH: Parameter = arg(
    "path",
    ValueType::Path,
    Unit::None,
    "Absolute local file path.",
);
const TESTS: &[&str] = &[
    "local_selection_through_registry",
    "gpx_tracks_round_trip_and_reopen",
    "local_import_checks_sources_and_cancellation",
    "path_arguments_refuse_remote_locations",
];

pub(super) const ROWS: &[Capability] = &[
    Capability {
        id: "data.local.describe",
        version: 1,
        domain: Domain::Data,
        kind: Kind::Inspect,
        summary: "Inspect a bounded local vector, table, GPX, shapefile ZIP or GeoTIFF in isolation. Review sublayers, fields, warnings, units and missing georeferencing before choosing.",
        arguments: &[PATH],
        result: ValueType::Json {
            schema: "intake.schema.json#/$defs/LocalReport",
        },
        availability: Availability::Implemented,
        effect: Effect::Inspect,
        prerequisites: &[Prerequisite::FileRead],
        cancellable: false,
        undoable: false,
        owner: "#433",
        tests: TESTS,
        bindings: Bindings {
            session: &["Session.inspect_local"],
            ffi: &[
                "Engine.local_inspector",
                "LocalIntakeJob.inspect",
                "LocalIntakeJob.cancel",
            ],
            cli: &["capability invoke"],
            native: &["MapDocument.inspectLocalData", "LocalIntakeModel.inspect"],
        },
    },
    Capability {
        id: "data.local.import",
        version: 1,
        domain: Domain::Data,
        kind: Kind::Action,
        summary: "Recheck the local file and reviewed choices, then add the selected layers as one undoable edit. Link GeoTIFF with its original bands. GPX requires identity/order fields and the suggested types. It archives the complete original, including unselected locations.",
        arguments: &[
            PATH,
            arg(
                "selection",
                ValueType::Json {
                    schema: "intake.schema.json#/$defs/LocalSelection",
                },
                Unit::None,
                "Use version and digest from data.local.describe. For each index include ordered fields and conversions, optional missing CRS, optional X/Y table point columns and explicit warning acknowledgement.",
            ),
        ],
        result: ValueType::Object {
            doc: "LayerSummary of the added layer or group.",
        },
        availability: Availability::Implemented,
        effect: Effect::ReversibleEdit,
        prerequisites: &[Prerequisite::OpenDocument, Prerequisite::FileRead],
        cancellable: false,
        undoable: true,
        owner: "#433",
        tests: TESTS,
        bindings: Bindings {
            session: &[
                "Session.import_local_job",
                "Session.capture_local",
                "Session.publish_local",
            ],
            ffi: &[
                "Engine.local_import",
                "LocalIntakeJob.prepare",
                "LocalIntakeJob.cancel",
                "Engine.publish_local_native",
            ],
            cli: &["capability invoke"],
            native: &["LocalIntakeModel.add"],
        },
    },
];
