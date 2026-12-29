//! Prepare a catalog layer for offline use (#359, CAT-06, ADR 0014): read
//! which layers render with the network denied, and pin a catalog layer's
//! acquired source files into the package. Readiness is an inspection; the
//! preparation is a `job` row with the `download` effect and the `network`
//! prerequisite, so the policy asks first (`policy.download`). Remote
//! terrain stays `terrain.offline.run` (#318); this domain never claims it.
//!
//! The issue's working name "Prepare Offline" is `catalog.offline.run`:
//! `prepare` is not in ADR 0012's verb vocabulary.

use super::prelude::*;

pub(super) const ROWS: &[Capability] = &[
    Capability {
        id: "catalog.offline.describe",
        version: 1,
        domain: Domain::Catalog,
        kind: Kind::Inspect,
        summary: "Offline readiness, sending nothing: per layer (groups by their layers) whether it renders with the network denied (offline, needs_network with the reason and the issue that adds its preparation, or unknown), the area its own data covers in lon/lat (a catalog layer's delivered area; never visited tiles), a catalog layer's frozen requested area, local files outside the package, and whether its acquired source files are pinned in the package, with every gap and why.",
        arguments: &[opt(
            "layer_id",
            ValueType::LayerId,
            Unit::None,
            "One layer (a group: its layers), as layer.tree.list reports it; omitted means every layer.",
        )],
        result: ValueType::Object {
            doc: "OfflineReadinessReport: ready (every listed layer offline) and layers[] ({layer_id, layer_name, kind, state: {state: offline|needs_network|unknown, reason, owner, bytes_estimate: {value, reason}}, covered_area (GeographicBounds|null), requested_area (Area|null), linked_files[], source_pinning: {state: not_applicable|pinned|partial|not_pinned, files, bytes, pinnable, bytes_estimate, gaps[{location, code: no_digest|missing_in_package|host_not_allowed|not_found|changed|over_cap|transport|live_service, reason}]}}).",
        },
        availability: Availability::Implemented,
        effect: Effect::Inspect,
        prerequisites: &[Prerequisite::OpenDocument],
        cancellable: false,
        undoable: false,
        owner: "#359",
        tests: &[
            "catalog_offline_describe_matches_session",
            "offline_readiness_classifies_every_layer_kind",
            "overture_assets_report_no_digest_and_the_layer_stays_offline",
            "pinned_paths_keep_a_safe_extension",
            "catalog_offline_ffi_runs_off_lock",
            "catalog_cli_prepare_offline_saves_once_on_loopback",
        ],
        bindings: Bindings {
            session: &["Session.offline_readiness"],
            ffi: &["Engine.catalog_offline_readiness"],
            cli: &["catalog offline"],
            native: &["LayerOfflineSection"],
        },
    },
    Capability {
        id: "catalog.offline.run",
        version: 1,
        domain: Domain::Catalog,
        kind: Kind::Job,
        summary: "Prepare Offline: pin the exact source files a catalog layer's source record lists into the project package as one cancellable network job (stages resolve_assets, download, verify, pin), each verified against its recorded SHA-256 and size, fetched only from the catalog dataset's declared host. Verify stored WMS and WMTS images locally without fetching any tiles. Files without a recorded digest or on another host are reported as gaps, never fetched. Publishes the pinned files and the updated source record as one Undo step; nothing new to pin adds no Undo step; Cancel or any failure (404, changed digest, size cap, timeout) pins nothing. Remote terrain is terrain.offline.run (#318).",
        arguments: &[arg(
            "layer_id",
            ValueType::LayerId,
            Unit::None,
            "A layer added from the catalog, as layer.tree.list reports it; any other layer is refused (unsupported) with its readiness.",
        )],
        result: ValueType::Object {
            doc: "job_id, layer_id, pinned[] ({location, path (assets/sources/<sha256>.<ext>), sha256, bytes}), already_pinned (files pinned before), gaps[] ({location, code, reason}) and covered_area (the delivered lon/lat area); a replayed idempotency key returns the recorded job and pins nothing.",
        },
        availability: Availability::Implemented,
        effect: Effect::Download,
        prerequisites: &[Prerequisite::OpenDocument, Prerequisite::Network],
        cancellable: true,
        undoable: true,
        owner: "#359",
        tests: &[
            "catalog_offline_run_matches_session",
            "catalog_offline_run_is_a_download_job_the_policy_gates",
            "prepare_offline_pins_natural_earth_as_one_undo_step",
            "network_denied_reopen_renders_prepared_layers",
            "prepare_offline_changed_digest_404_and_size_cap_publish_nothing",
            "foreign_host_location_is_never_requested",
            "cancel_at_each_offline_stage_commits_nothing",
            "undo_then_save_omits_pinned_sources_and_save_as_keeps_them",
            "an_unrelated_edit_during_preparation_survives_the_commit",
            "an_unconnected_profile_refuses_preparation_before_any_request",
            "set_layer_provenance_applies_reverts_and_refuses_a_stale_record",
            "catalog_offline_ffi_runs_off_lock",
            "catalog_cli_prepare_offline_saves_once_on_loopback",
        ],
        bindings: Bindings {
            session: &[
                "Session.begin_offline_preparation",
                "Session.commit_offline_preparation",
                "Session.run_offline_preparation",
                "Session.cancel_offline_preparations",
            ],
            ffi: &["Engine.catalog_offline_run", "Engine.job_layer_id"],
            cli: &["catalog prepare-offline"],
            native: &["LayerOfflineSection", "LayerOfflineModel"],
        },
    },
];
