use super::prelude::*;

const REQUEST: Parameter = arg(
    "request",
    ValueType::Json {
        schema: "delivery.schema.json#/$defs/DataExportRequest",
    },
    Unit::None,
    "Choose a GeoPackage with up to 16 layers, a WGS 84 GeoJSON or CSV (attributes, point XY or WKT). Provide local layer IDs, output table names, optional row IDs, field mappings, optional EPSG target and explicit Z/M loss policy. Uses table geometry only, including when a derived table is chosen.",
);
const REPORT: ValueType = ValueType::Json {
    schema: "delivery.schema.json#/$defs/DataExportReport",
};
const TESTS: &[&str] = &[
    "geographic_export_through_registry",
    "source_coordinates_survive_display_edits",
    "geographic_export_refuses_stale_and_cancelled_writes",
];
pub(super) const ROWS: &[Capability] = &[
    Capability {
        id: "data.vector.preview",
        version: 1,
        domain: Domain::Data,
        kind: Kind::Inspect,
        summary: "Review geographic data export counts, geometry families, null and dimension loss, source and target CRS, pinned transformation, schema, encoding and precision before writing.",
        arguments: &[REQUEST],
        result: REPORT,
        availability: Availability::Implemented,
        effect: Effect::Inspect,
        prerequisites: &[Prerequisite::OpenDocument],
        cancellable: false,
        undoable: false,
        owner: "#452",
        tests: TESTS,
        bindings: Bindings {
            session: &[
                "Session.capture_data_export",
                "Session.describe_data_export",
            ],
            ffi: &[
                "Engine.prepare_data_export",
                "DataExportJob.preview",
                "DataExportJob.cancel",
            ],
            cli: &["capability invoke"],
            native: &[
                "MapDocument.exportGeographicData",
                "DataExportModel.preview",
            ],
        },
    },
    Capability {
        id: "data.vector.export",
        version: 1,
        domain: Domain::Data,
        kind: Kind::Action,
        summary: "Write the reviewed geographic data as one atomic external file. Never appends. Replacement removes all previous contents, including unrelated GeoPackage tables. Document Undo cannot reverse it.",
        arguments: &[
            REQUEST,
            arg(
                "review",
                ValueType::String,
                Unit::None,
                "Exact review digest from data.vector.preview for this request and source revision.",
            ),
            arg(
                "path",
                ValueType::Path,
                Unit::None,
                "Absolute path outside the document ending in .gpkg, .geojson or .csv.",
            ),
            arg(
                "replace",
                ValueType::Boolean,
                Unit::None,
                "Explicitly authorize full replacement of an existing regular file. False requires a new filename.",
            ),
        ],
        result: REPORT,
        availability: Availability::Implemented,
        effect: Effect::FileOverwrite,
        prerequisites: &[Prerequisite::OpenDocument, Prerequisite::FileWrite],
        cancellable: false,
        undoable: false,
        owner: "#452",
        tests: TESTS,
        bindings: Bindings {
            session: &["Session.publish_data_export", "Session.export_data_job"],
            ffi: &["DataExportJob.stage", "Engine.publish_data_export"],
            cli: &["capability invoke"],
            native: &["DataExportModel.export"],
        },
    },
];
