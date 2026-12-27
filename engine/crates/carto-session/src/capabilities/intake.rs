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
    "kml_layers_through_registry",
    "local_import_checks_sources_and_cancellation",
    "path_arguments_refuse_remote_locations",
];

pub(super) const ROWS: &[Capability] = &[
    Capability {
        id: "data.kml.list",
        version: 1,
        domain: Domain::Data,
        kind: Kind::Inspect,
        summary: "List current KML and KMZ import groups, prior digest, selected fields, folder paths, style mapping and recorded losses. Use the returned target for an explicit refresh.",
        arguments: &[],
        result: ValueType::Array {
            of: &ValueType::Json {
                schema: "intake.schema.json#/$defs/KmlBatch",
            },
        },
        availability: Availability::Implemented,
        effect: Effect::Inspect,
        prerequisites: &[Prerequisite::OpenDocument],
        cancellable: false,
        undoable: false,
        owner: "#436",
        tests: &[
            "kml_layers_through_registry",
            "refresh_preserves_prior_kml_groups_and_checks_locks",
        ],
        bindings: Bindings {
            session: &["Session.kml_imports"],
            ffi: &["Engine.kml_imports"],
            cli: &["capability invoke"],
            native: &["LocalIntakeModel.inspect"],
        },
    },
    Capability {
        id: "data.local.describe",
        version: 1,
        domain: Domain::Data,
        kind: Kind::Inspect,
        summary: "Inspect a bounded local vector, table, shapefile ZIP, KML, KMZ or GeoTIFF in isolation. KML descriptions remain text and links and icons are disabled. Review sublayers, fields, warnings, units and missing georeferencing before choosing.",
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
        summary: "Recheck the local file and reviewed choices, then add the selected layers as one undoable edit. Link GeoTIFF with its original bands. For KML refresh, archive the previous version as a hidden group and insert a new reviewed version.",
        arguments: &[
            PATH,
            arg(
                "selection",
                ValueType::Json {
                    schema: "intake.schema.json#/$defs/LocalSelection",
                },
                Unit::None,
                "Use version and digest from data.local.describe. For each index include ordered fields and conversions, optional missing CRS, optional X/Y table point columns and explicit warning acknowledgement. Keep kml_id and kml_key as text for KML. To refresh, set selection.refresh to the exact target from data.kml.list after reviewing the new hierarchy and schema.",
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
