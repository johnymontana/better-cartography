//! User-reviewed print delivery (#903).
use super::prelude::*;
const NAME: Parameter = arg(
    "name",
    ValueType::String,
    Unit::None,
    "Exact name of the document preset or built-in template.",
);
const REVIEW: ValueType = ValueType::Json {
    schema: "art.schema.json#/$defs/PrintReview",
};
const NAMED: ValueType = ValueType::Json {
    schema: "art.schema.json#/$defs/NamedExportPreset",
};
const SPEC: ValueType = ValueType::Json {
    schema: "art.schema.json#/$defs/ExportPreset",
};
const TESTS: &[&str] = &["export_preset_adapters_store_review_and_publish_one_manifest"];
const OPEN: &[Prerequisite] = &[Prerequisite::OpenDocument];
pub(super) const ROWS: &[Capability] = &[
    Capability {
        id: "export.preset.list",
        version: 1,
        domain: Domain::Export,
        kind: Kind::Inspect,
        summary: "List document export presets and built-in templates, with resolved settings and whether each is saved.",
        arguments: &[],
        result: ValueType::Array { of: &NAMED },
        availability: Availability::Implemented,
        effect: Effect::Inspect,
        prerequisites: OPEN,
        cancellable: false,
        undoable: false,
        owner: "#903",
        tests: TESTS,
        bindings: Bindings {
            session: &["Session.export_preset_list"],
            ffi: &["Engine.export_preset_list"],
            cli: &["page preset list"],
            native: &["PrintDeliveryPanel"],
        },
    },
    Capability {
        id: "export.preset.set",
        version: 1,
        domain: Domain::Export,
        kind: Kind::Action,
        summary: "Store a complete reusable print preset as one revision-checked undoable edit. Omit the settings to remove a saved preset and restore any built-in default.",
        arguments: &[
            NAME,
            arg(
                "expected_revision",
                ValueType::Integer,
                Unit::None,
                "Document revision observed before editing.",
            ),
            opt(
                "preset",
                SPEC,
                Unit::None,
                "A complete ExportPreset. Omit to remove the stored settings.",
            ),
        ],
        result: ValueType::Boolean,
        availability: Availability::Implemented,
        effect: Effect::ReversibleEdit,
        prerequisites: &[Prerequisite::OpenDocument, Prerequisite::TerrainWritable],
        cancellable: false,
        undoable: true,
        owner: "#903",
        tests: TESTS,
        bindings: Bindings {
            session: &["Session.set_export_preset"],
            ffi: &["Engine.set_export_preset"],
            cli: &["page preset set", "page preset remove"],
            native: &["PrintDeliveryPanel"],
        },
    },
    Capability {
        id: "export.preset.check",
        version: 1,
        domain: Domain::Export,
        kind: Kind::Inspect,
        summary: "Prepare a print review of the exact preset, page order, revision, resources, attribution and preflight findings. Review decisions are returned to the caller.",
        arguments: &[NAME],
        result: REVIEW,
        availability: Availability::Implemented,
        effect: Effect::Inspect,
        prerequisites: OPEN,
        cancellable: false,
        undoable: false,
        owner: "#903",
        tests: TESTS,
        bindings: Bindings {
            session: &[
                "Session.review_export_preset",
                "Session.review_draft_export",
                "Session.capture_print_inspection",
                "Session.finish_print_inspection",
            ],
            ffi: &[
                "Engine.inspect_print_preset",
                "Engine.accept_print_warning",
                "Engine.prepare_print_remedy",
            ],
            cli: &["page preset review", "page preset accept"],
            native: &["PrintDeliveryPanel"],
        },
    },
    Capability {
        id: "export.preset.run",
        version: 1,
        domain: Domain::Export,
        kind: Kind::Job,
        summary: "Revalidate a reviewed export, reject open errors, stale resources or unaccepted warnings, then publish the selected pages and a companion manifest with their source, resource and artifact hashes. Both absolute destinations must be explicit.",
        arguments: &[
            NAME,
            arg(
                "path",
                ValueType::Path,
                Unit::None,
                "Absolute destination with the preset's extension.",
            ),
            arg(
                "manifest_path",
                ValueType::Path,
                Unit::None,
                "The exact destination with .manifest.json appended.",
            ),
            opt(
                "review",
                REVIEW,
                Unit::None,
                "The review carrying the operator's accepted warnings. Absent only for a clean report.",
            ),
        ],
        result: ValueType::Json {
            schema: "art.schema.json#/$defs/ReviewedPrintResult",
        },
        availability: Availability::Implemented,
        effect: Effect::FileOverwrite,
        prerequisites: &[Prerequisite::OpenDocument, Prerequisite::FileWrite],
        cancellable: true,
        undoable: false,
        owner: "#903",
        tests: TESTS,
        bindings: Bindings {
            session: &[
                "Session.prepare_reviewed_export",
                "Session.prepare_reviewed_draft",
                "manifest_path",
            ],
            ffi: &["Engine.prepare_reviewed_print", "ReviewedPrintJob.run"],
            cli: &["page export"],
            native: &["PageExportRunner"],
        },
    },
];
