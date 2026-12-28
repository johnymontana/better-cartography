//! GPX intake is part of data.local.*. Export uses the same explicit mapping
//! for review and publication. File-write approval sees the destination.
use super::prelude::*;

const TESTS: &[&str] = &[
    "gpx_tracks_round_trip_and_reopen",
    "gpx_stale_cancelled_and_existing_destinations",
    "gpx_export_through_the_registry",
];
const LAYER: Parameter = arg(
    "layer_id",
    ValueType::LayerId,
    Unit::None,
    "Local vector table layer UUID.",
);
const MAPPING: Parameter = arg(
    "mapping",
    ValueType::Json {
        schema: "gpx.schema.json#/$defs/GpxMapping",
    },
    Unit::None,
    "Waypoint, route or track. Optionally choose row IDs, integer order and text name. Map waypoint elevation (metres) and RFC 3339 time, line gpx_vertices, or Z as metres. Omit extensions or reject a known loss.",
);
pub(super) const ROWS: &[Capability] = &[
    Capability {
        id: "data.gpx.describe",
        version: 1,
        domain: Domain::Data,
        kind: Kind::Inspect,
        summary: "Review bounded GPX 1.1 output in WGS84. Reports segment and position counts, unmapped attributes, dimension loss, the horizontal operation and a review digest.",
        arguments: &[LAYER, MAPPING],
        result: ValueType::Json {
            schema: "gpx.schema.json#/$defs/GpxReport",
        },
        availability: Availability::Implemented,
        effect: Effect::Inspect,
        prerequisites: &[Prerequisite::OpenDocument],
        cancellable: false,
        undoable: false,
        owner: "#435",
        tests: TESTS,
        bindings: Bindings {
            session: &["Session.capture_gpx", "Session.prepare_gpx"],
            ffi: &[
                "Engine.prepare_gpx",
                "GpxExportJob.preview",
                "GpxExportJob.cancel",
            ],
            cli: &["capability invoke"],
            native: &["MapDocument.exportGPX", "GpxExportModel.preview"],
        },
    },
    Capability {
        id: "data.gpx.export",
        version: 1,
        domain: Domain::Data,
        kind: Kind::Action,
        summary: "Write reviewed WGS84 points, routes or segmented tracks to a new .gpx file. Refuses changes since review and never replaces an existing file.",
        arguments: &[
            LAYER,
            MAPPING,
            arg(
                "review",
                ValueType::String,
                Unit::None,
                "Exact review digest from data.gpx.describe for this layer and mapping.",
            ),
            arg(
                "path",
                ValueType::Path,
                Unit::None,
                "New absolute .gpx path outside the document.",
            ),
        ],
        result: ValueType::Boolean,
        availability: Availability::Implemented,
        effect: Effect::FileOverwrite,
        prerequisites: &[Prerequisite::OpenDocument, Prerequisite::FileWrite],
        cancellable: false,
        undoable: false,
        owner: "#435",
        tests: TESTS,
        bindings: Bindings {
            session: &["Session.publish_gpx"],
            ffi: &["Engine.export_gpx"],
            cli: &["capability invoke"],
            native: &["GpxExportModel.export"],
        },
    },
];
