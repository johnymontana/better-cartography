//! Every catalog layer shows its source (#57, CAT-06A): read the source
//! record an acquisition stored with its layer, and the project's credits.
//! Both are inspections over the open document; neither reaches the network
//! or commits, so the policy allows them without approval.

use super::prelude::*;

pub(super) const ROWS: &[Capability] = &[
    Capability {
        id: "catalog.gebco.describe",
        version: 1,
        domain: Domain::Catalog,
        kind: Kind::Inspect,
        summary: "Which depths here are measured? Count native GEBCO source categories and edition for exactly one selected layer, offline. Unknown without matching evidence. Never infer safe navigation, water or shoreline from elevation.",
        arguments: &[],
        result: ValueType::Json {
            schema: "catalog.schema.json#/$defs/GebcoEvidence",
        },
        availability: Availability::Implemented,
        effect: Effect::Inspect,
        prerequisites: &[Prerequisite::OpenDocument],
        cancellable: false,
        undoable: false,
        owner: "#357",
        tests: &[
            "catalog_gebco_inspection_uses_selection_and_export_is_host_only",
            "gebco_refuses_mismatched_or_absent_source_types_and_redacts_evidence",
            "catalog_gebco_ffi_and_export",
            "catalog_gebco_cli_and_export",
        ],
        bindings: Bindings {
            session: &["Session.gebco_evidence", "Session.selected_gebco_evidence"],
            ffi: &["Engine.catalog_gebco_evidence"],
            cli: &["catalog gebco-evidence"],
            native: &["LayerSourceSection"],
        },
    },
    Capability {
        id: "catalog.gebco.export",
        version: 1,
        domain: Domain::Catalog,
        kind: Kind::Action,
        summary: "Copy the selected native elevation window and its optional categorical band to a new local GeoTIFF. Only the user chooses the destination.",
        arguments: &[
            LAYER,
            arg(
                "path",
                ValueType::Path,
                Unit::None,
                "A new local GeoTIFF path.",
            ),
        ],
        result: ValueType::Object {
            doc: "Successful creation of the numeric GeoTIFF.",
        },
        availability: Availability::HostOnly,
        effect: Effect::FileOverwrite,
        prerequisites: &[Prerequisite::OpenDocument, Prerequisite::UserConsent],
        cancellable: false,
        undoable: false,
        owner: "#357",
        tests: &[
            "catalog_gebco_inspection_uses_selection_and_export_is_host_only",
            "gebco_preserves_native_signed_cells_types_and_credits_after_reopen",
            "catalog_gebco_ffi_and_export",
            "catalog_gebco_cli_and_export",
        ],
        bindings: Bindings {
            session: &["Session.export_gebco"],
            ffi: &["Engine.catalog_export_gebco"],
            cli: &["catalog export-gebco"],
            native: &["LayerSourceSection"],
        },
    },
    Capability {
        id: "catalog.source.describe",
        version: 1,
        domain: Domain::Catalog,
        kind: Kind::Inspect,
        summary: "The source record of a layer added from the catalog: provider, dataset, release, the plan, requested and delivered area and detail, features delivered, completeness, transformations, licence, the attribution to copy, retrieval date and the files read. A layer without a catalog source returns null.",
        arguments: &[
            LAYER,
            opt(
                "selected_rights_only",
                ValueType::Boolean,
                Unit::None,
                "For a rights question, set true and pass the single current layer_id from host.selection.get. Return compact edition rights without the file inventory. Refuse a stale, ambiguous or changed selection.",
            ),
            opt(
                "selected_s1m_only",
                ValueType::Boolean,
                Unit::None,
                "For this grid’s saved USGS Seamless 1 m footprints, pass true and the one current layer_id from host.selection.get. Return counts and example regions offline. Incompatible with selected_rights_only.",
            ),
        ],
        result: ValueType::Object {
            doc: "LayerSourceReport: layer_id, layer_name, provider_name (null when the dataset is not bundled), attribution_text (the exact credit to copy; null when none is given), rights (catalog.schema.json#/$defs/EditionRights, including the host action for unresolved uses), optional release_review (catalog.schema.json#/$defs/OvertureReleaseReview) and snapshot (catalog.schema.json#/$defs/SourceSnapshot); null for a layer without a catalog source. With selected_rights_only, return layer_id, dataset_id, release_id, attribution_text and rights only. With selected_s1m_only, return layer_id, dataset_id, release_id, completeness and seamless_evidence.",
        },
        availability: Availability::Implemented,
        effect: Effect::Inspect,
        prerequisites: &[Prerequisite::OpenDocument],
        cancellable: false,
        undoable: false,
        owner: "#57",
        tests: &[
            "catalog_source_describe_matches_session",
            "selected_s1m_refuses_unrelated_and_ambiguous_sources",
            "s1m_footprints_and_native_seam_survive_offline_reopen",
            "overture_retired_source_reopens_and_draws_offline_without_replacement",
            "catalog_source_rows_are_inspections_the_policy_allows_without_network",
            "an_added_catalog_layer_carries_its_source_through_undo_save_and_reopen",
            "a_layer_without_a_source_reports_none",
            "a_layer_without_a_source_loads_and_a_catalog_source_round_trips",
            "attribution_text_prefers_the_snapshot_then_the_licence",
            "layer_source_ffi_round_trips_engine_json",
            "catalog_cli_source_prints_the_snapshot_and_credits",
        ],
        bindings: Bindings {
            session: &["Session.layer_source"],
            ffi: &["Engine.layer_source"],
            cli: &["catalog source", "catalog 3dep cell"],
            native: &["LayerSourceSection"],
        },
    },
    Capability {
        id: "catalog.source.list",
        version: 1,
        domain: Domain::Catalog,
        kind: Kind::Inspect,
        summary: "Every layer added from the catalog, depth first in drawing order, with provider, dataset, release, retrieval date, attribution and completeness, and the project's credit lines: each distinct attribution once, in layer order.",
        arguments: &[],
        result: ValueType::Object {
            doc: "LayerSourcesReport: sources[] ({layer_id, layer_name, source: {provider_id, provider_name, dataset_id, release_id, retrieved_on, attribution, completeness}}) credits[] (strings) and unreadable[] ({layer_id, layer_name, reason}: a source record this build cannot read, whose credit is therefore missing from credits).",
        },
        availability: Availability::Implemented,
        effect: Effect::Inspect,
        prerequisites: &[Prerequisite::OpenDocument],
        cancellable: false,
        undoable: false,
        owner: "#57",
        tests: &[
            "catalog_source_list_matches_session",
            "catalog_source_rows_are_inspections_the_policy_allows_without_network",
            "project_credits_are_distinct_in_layer_order",
            "catalog_cli_source_prints_the_snapshot_and_credits",
        ],
        bindings: Bindings {
            session: &["Session.list_layer_sources", "project_credits"],
            ffi: &[],
            cli: &["catalog sources"],
            native: &["LayerSourcesList"],
        },
    },
];
