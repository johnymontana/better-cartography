//! Terrain frames link to an exact scene and view. Editing their contents
//! changes the artwork only. Saved view operations remain separate.
use super::prelude::*;

const ART: Parameter = arg(
    "art_id",
    ValueType::String,
    Unit::None,
    "Terrain frame UUID from art.tree.list.",
);
const SCENE: Parameter = arg(
    "scene_id",
    ValueType::String,
    Unit::None,
    "Scene UUID from terrain.scene.list.",
);
const VIEW: Parameter = arg(
    "view_id",
    ValueType::String,
    Unit::None,
    "Saved view UUID from terrain.scene_view.list for this scene.",
);
const REV: Parameter = arg(
    "expected_revision",
    ValueType::Integer,
    Unit::Revision,
    "Document revision reviewed before this edit.",
);
const RESULT: ValueType = ValueType::Object {
    doc: "Frame and page UUIDs, dimensions, revision, scene/view IDs, effective pose or repair reason, view lock and local camera state.",
};
const TESTS: &[&str] = &[
    "terrain_frame_rows_share_views_and_undo_one_gesture",
    "terrain_frame_rejects_stale_locked_and_missing_links",
];

pub(super) const ROWS: &[Capability] = &[
    Capability {
        id: "page.terrain_proof.export_png",
        domain: Domain::Page,
        kind: Kind::Job,
        version: 1,
        summary: "Export one terrain page at 300 ppi with embedded sRGB color. Requires author approval. Draft marks the page visibly. Final checks the reviewed page and all warning receipts against the current sources.",
        arguments: &[
            arg(
                "page_id",
                ValueType::String,
                Unit::None,
                "Reviewed sheet UUID.",
            ),
            REV,
            arg(
                "path",
                ValueType::Path,
                Unit::None,
                "Absolute destination for the PNG.",
            ),
            arg(
                "draft",
                ValueType::Boolean,
                Unit::None,
                "Stamp DRAFT on the page. Final requires a matching approved review.",
            ),
            opt(
                "transparent",
                ValueType::Boolean,
                Unit::None,
                "Leave unpainted pixels transparent. The default background is white.",
            ),
            opt(
                "replace",
                ValueType::Boolean,
                Unit::None,
                "Replace a previously reviewed file only after publication succeeds. Defaults to false.",
            ),
            opt(
                "review",
                ValueType::Object {
                    doc: "A current one-page Proof report with accepted warnings.",
                },
                Unit::None,
                "Required for Final. Use the report from page terrain-png --preflight.",
            ),
        ],
        result: ValueType::Object {
            doc: "Job, dimensions, peak usage, revision, warnings, profile, byte count and SHA-256 of the published file. Replays return the job record.",
        },
        availability: Availability::Implemented,
        effect: Effect::FileOverwrite,
        prerequisites: &[
            Prerequisite::OpenDocument,
            Prerequisite::FileRead,
            Prerequisite::FileWrite,
        ],
        cancellable: true,
        undoable: false,
        owner: "#1317",
        tests: &[
            "signed_off_native_plate_is_not_a_preview_or_a_reusable_draft",
            "short_writes_during_final_idat_iend_or_flush_refuse_and_release",
        ],
        bindings: Bindings {
            session: &[
                "Session.snapshot_terrain_png",
                "Session.finish_terrain_png",
                "terrain_png_preflight",
                "parse_terrain_png_review",
            ],
            ffi: &["Engine.export_terrain_png"],
            cli: &["page terrain-png"],
            native: &["StudioTerrainExport.export"],
        },
    },
    Capability {
        id: "page.terrain_proof.export_svg",
        domain: Domain::Page,
        kind: Kind::Job,
        version: 1,
        summary: "Export an offline SVG with an embedded 300 ppi terrain image, clipped vector overlays and editable text or outlines. Requires author approval. Draft marks the page visibly. Final checks the reviewed page and all warning receipts against the current sources.",
        arguments: &[
            arg(
                "page_id",
                ValueType::String,
                Unit::None,
                "Reviewed sheet UUID.",
            ),
            REV,
            arg(
                "path",
                ValueType::Path,
                Unit::None,
                "Absolute destination for the SVG.",
            ),
            arg(
                "draft",
                ValueType::Boolean,
                Unit::None,
                "Stamp DRAFT on the page. Final requires a matching approved review.",
            ),
            opt(
                "transparent",
                ValueType::Boolean,
                Unit::None,
                "Leave unpainted pixels transparent. The default background is white.",
            ),
            opt(
                "outline_text",
                ValueType::Boolean,
                Unit::None,
                "Convert type to paths. By default, text remains editable and the reader needs the same installed fonts.",
            ),
            opt(
                "replace",
                ValueType::Boolean,
                Unit::None,
                "Replace a previously reviewed file only after publication succeeds. Defaults to false.",
            ),
            opt(
                "review",
                ValueType::Object {
                    doc: "A current one-page Proof report with accepted warnings.",
                },
                Unit::None,
                "Required for Final. Use the report from page terrain-svg --preflight.",
            ),
        ],
        result: ValueType::Object {
            doc: "Job, dimensions, peak usage, revision, warnings, profile, byte count and SHA-256 of the published file. Replays return the job record.",
        },
        availability: Availability::Implemented,
        effect: Effect::FileOverwrite,
        prerequisites: &[
            Prerequisite::OpenDocument,
            Prerequisite::FileRead,
            Prerequisite::FileWrite,
        ],
        cancellable: true,
        undoable: false,
        owner: "#1318",
        tests: &[
            "standalone_svg_keeps_page_coordinates_and_a_single_embedded_frame",
            "final_requires_matching_svg_review_and_keeps_all_existing_findings",
        ],
        bindings: Bindings {
            session: &[
                "Session.snapshot_terrain_svg",
                "Session.finish_terrain_svg",
                "terrain_svg_preflight",
                "parse_terrain_svg_review",
            ],
            ffi: &["Engine.export_terrain_svg"],
            cli: &["page terrain-svg"],
            native: &["StudioTerrainExport.export"],
        },
    },
    Capability {
        id: "page.terrain_proof.preview",
        domain: Domain::Page,
        kind: Kind::Job,
        version: 1,
        summary: "Prepare a local draft proof and report usage at the requested print resolution. No files are published. The native viewer can inspect individual pixels.",
        arguments: &[
            arg("page_id", ValueType::String, Unit::None, "Sheet UUID."),
            REV,
            arg(
                "dpi",
                ValueType::Integer,
                Unit::Dpi,
                "Proof resolution, 72 to 450 pixels per inch.",
            ),
            arg(
                "tile_side",
                ValueType::Integer,
                Unit::Pixels,
                "Tile side in pixels. Choose 256, 512 or 1024.",
            ),
        ],
        result: ValueType::Object {
            doc: "Job ID and private draft proof usage, dimensions, tile count, revision and warnings. Idempotent retries return the job record.",
        },
        availability: Availability::Implemented,
        effect: Effect::Inspect,
        prerequisites: &[Prerequisite::OpenDocument, Prerequisite::FileRead],
        cancellable: true,
        undoable: false,
        owner: "#1316",
        tests: &[
            "proof_reads_stay_in_bounds_and_stale_pages_cannot_publish",
            "terrain_plate_full_size_boundary_crops",
        ],
        bindings: Bindings {
            session: &[
                "Session.snapshot_terrain_proof",
                "Session.finish_terrain_proof",
            ],
            ffi: &[
                "Engine.prepare_terrain_proof",
                "Engine.read_terrain_proof",
                "TerrainPageProof.usage",
            ],
            cli: &["page terrain-proof"],
            native: &["StudioTerrainProof.prepare", "StudioTerrainProof.read"],
        },
    },
    Capability {
        id: "art.terrain_frame.add",
        version: 1,
        domain: Domain::Art,
        kind: Kind::Action,
        summary: "Insert a terrain frame linked to a saved view. Optionally fit a map frame's current footprint once, as a local camera.",
        arguments: &[
            arg(
                "page_id",
                ValueType::String,
                Unit::None,
                "Page UUID from page.tree.list.",
            ),
            arg(
                "at_pt",
                ValueType::Array {
                    of: &ValueType::Number,
                },
                Unit::Points,
                "Top-left [x, y] in trim-relative page points, y down.",
            ),
            arg(
                "size_pt",
                ValueType::Array {
                    of: &ValueType::Number,
                },
                Unit::Points,
                "Positive [width, height] in points.",
            ),
            SCENE,
            VIEW,
            REV,
            opt(
                "copy_map_id",
                ValueType::String,
                Unit::None,
                "Map frame UUID on this page. The saved view still controls crop and colours.",
            ),
        ],
        result: RESULT,
        availability: Availability::Implemented,
        effect: Effect::ReversibleEdit,
        prerequisites: &[Prerequisite::OpenDocument, Prerequisite::TerrainWritable],
        cancellable: false,
        undoable: true,
        owner: "#1311",
        tests: TESTS,
        bindings: Bindings {
            session: &["Session.add_terrain_frame"],
            ffi: &["Engine.art_add_terrain_frame"],
            cli: &["art terrain-frame add"],
            native: &[
                "MapWindowController.insertTerrainFrame",
                "LayoutWorkspaceModel.addTerrainFrame",
                "TerrainFrameSheet",
            ],
        },
    },
    Capability {
        id: "art.terrain_frame.preview_cameras",
        version: 1,
        domain: Domain::Art,
        kind: Kind::Job,
        summary: "Compare provisional cameras against required landmarks. Report visibility at each anchor separately from sampled area coverage. Apply a choice separately with art.terrain_frame.set at the reviewed revision.",
        arguments: &[
            ART,
            arg(
                "feature_ids",
                ValueType::Array {
                    of: &ValueType::String,
                },
                Unit::None,
                "One to eight distinct scene feature UUIDs for visible ground points or polygons.",
            ),
            REV,
        ],
        result: ValueType::Object {
            doc: "Job ID and comparison with frame ID, revision, raster size, sample pitch, cameras, projected anchors and separate counts of clear, occluded, borderline, unknown and outside samples. Images stay in the app. Replays return the original job record.",
        },
        availability: Availability::Implemented,
        effect: Effect::Inspect,
        prerequisites: &[Prerequisite::OpenDocument, Prerequisite::FileRead],
        cancellable: true,
        undoable: false,
        owner: "#1312",
        tests: &[
            "comparison_is_provisional_and_shares_the_agent_result",
            "tetons_reference",
        ],
        bindings: Bindings {
            session: &[
                "Session.compare_terrain_frame",
                "Session.snapshot_scene_comparison",
                "Session.finish_scene_comparison",
            ],
            ffi: &["Engine.compare_terrain_frame"],
            cli: &["art terrain-frame compare"],
            native: &[
                "MapWindowController.requireTerrainFeatures",
                "TerrainFrameReview.compare",
                "TerrainReviewSheet",
            ],
        },
    },
    Capability {
        id: "art.terrain_frame.check_routes",
        version: 1,
        domain: Domain::Art,
        kind: Kind::Job,
        summary: "Inspect visible runs and gaps for required ground routes in this Terrain Frame. Source geometry stays unchanged.",
        arguments: &[
            ART,
            arg(
                "feature_ids",
                ValueType::Array {
                    of: &ValueType::String,
                },
                Unit::None,
                "One to eight distinct scene feature UUIDs for visible ground routes.",
            ),
            REV,
        ],
        result: ValueType::Object {
            doc: "Job ID and report with frame ID, revision, sample spacing, measurement method, original ground lengths, visible, hidden, clipped and unknown lengths, required gaps and visible run offsets. Replays return the original job record.",
        },
        availability: Availability::Implemented,
        effect: Effect::Inspect,
        prerequisites: &[Prerequisite::OpenDocument, Prerequisite::FileRead],
        cancellable: true,
        undoable: false,
        owner: "#1313",
        tests: &[
            "route_inspection_preserves_original_lengths_and_reports_clipped_required_gaps",
            "route_dash_phase_survives_a_hidden_join_and_never_spans_a_gap",
        ],
        bindings: Bindings {
            session: &[
                "Session.inspect_terrain_routes",
                "Session.snapshot_scene_routes",
                "Session.finish_scene_routes",
            ],
            ffi: &["Engine.inspect_terrain_routes"],
            cli: &["art terrain-frame routes"],
            native: &[
                "MapWindowController.reviewTerrainRoutes",
                "TerrainFrameReview.compare",
                "TerrainRouteReview",
            ],
        },
    },
    Capability {
        id: "art.terrain_frame.check_labels",
        version: 1,
        domain: Domain::Art,
        kind: Kind::Job,
        summary: "Review terrain lettering, visible anchors and proposed leader endpoints. Preserve pinned text and orphaned labels during review.",
        arguments: &[ART, REV],
        result: ValueType::Object {
            doc: "Job ID and frame label report with text, local baseline, ink bounds and bends in points, visibility, approved and proposed anchors and repair reasons. Replays return the original job record.",
        },
        availability: Availability::Implemented,
        effect: Effect::Inspect,
        prerequisites: &[Prerequisite::OpenDocument, Prerequisite::FileRead],
        cancellable: true,
        undoable: false,
        owner: "#1314",
        tests: &["terrain_label_solver_keeps_pins_upright_and_holds_unapproved_leaders"],
        bindings: Bindings {
            session: &[
                "Session.review_terrain_labels",
                "Session.snapshot_scene_labels",
                "Session.finish_scene_labels",
            ],
            ffi: &["Engine.review_terrain_labels", "TerrainLabelRead.report"],
            cli: &["art terrain-frame labels"],
            native: &[
                "MapWindowController.reviewTerrainLabels",
                "LayoutWorkspaceModel.reviewLettering",
                "TerrainLetteringSheet",
            ],
        },
    },
    Capability {
        id: "art.terrain_frame.set_requirements",
        version: 1,
        domain: Domain::Art,
        kind: Kind::Action,
        summary: "Set the required landmarks for Final on this frame. Comparing views alone leaves these requirements unchanged.",
        arguments: &[
            ART,
            REV,
            arg(
                "feature_ids",
                ValueType::Array {
                    of: &ValueType::String,
                },
                Unit::None,
                "One to eight distinct visible ground point or area feature IDs, or an empty list to clear.",
            ),
        ],
        result: ValueType::Object {
            doc: "Current frame information, required feature IDs and resulting document revision.",
        },
        availability: Availability::Implemented,
        effect: Effect::ReversibleEdit,
        prerequisites: &[
            Prerequisite::OpenDocument,
            Prerequisite::TerrainWritable,
            Prerequisite::Unlocked,
        ],
        cancellable: false,
        undoable: true,
        owner: "#1315",
        tests: &[
            "required_features_block_behind_a_ridge_and_recover_on_a_local_camera_edit",
            "requirements_are_revision_checked_and_clear_without_a_live_target",
        ],
        bindings: Bindings {
            session: &["Session.set_terrain_requirements"],
            ffi: &["Engine.art_terrain_frame_set_requirements"],
            cli: &["art terrain-frame set-requirements"],
            native: &["TerrainFrameReview"],
        },
    },
    Capability {
        id: "art.terrain_frame.set_label",
        version: 1,
        domain: Domain::Art,
        kind: Kind::Action,
        summary: "Edit one Terrain Frame label. Pin the wording and baseline, reset to automatic placement, suppress, relink explicitly or detach as ordinary text. Only the author can approve the presented leader endpoint.",
        arguments: &[
            ART,
            REV,
            arg(
                "edit",
                ValueType::Object {
                    doc: "action=pin with feature_id, text, priority, baseline_pt, leader, optional id and bend_pt. Other actions take id. Use reset, detach, suppress with suppressed, relink with feature_id or author-only approve with anchor_pt. Coordinates are in frame-local points.",
                },
                Unit::None,
                "One label edit for the reviewed frame and revision.",
            ),
        ],
        result: ValueType::Object {
            doc: "Whether the label changed and the resulting document revision.",
        },
        availability: Availability::Implemented,
        effect: Effect::ReversibleEdit,
        prerequisites: &[
            Prerequisite::OpenDocument,
            Prerequisite::TerrainWritable,
            Prerequisite::Unlocked,
            Prerequisite::FileRead,
        ],
        cancellable: false,
        undoable: true,
        owner: "#1314",
        tests: &["terrain_label_solver_keeps_pins_upright_and_holds_unapproved_leaders"],
        bindings: Bindings {
            session: &[
                "Session.set_terrain_label",
                "Session.set_terrain_label_from_review",
            ],
            ffi: &["Engine.art_terrain_label_set"],
            cli: &["art terrain-frame set-label"],
            native: &["TerrainLettering.commit"],
        },
    },
    Capability {
        id: "art.terrain_frame.get",
        version: 1,
        domain: Domain::Art,
        kind: Kind::Inspect,
        summary: "Read a terrain frame's current camera, source IDs, lock and any missing link without changing its page or saved view.",
        arguments: &[ART],
        result: RESULT,
        availability: Availability::Implemented,
        effect: Effect::Inspect,
        prerequisites: &[Prerequisite::OpenDocument],
        cancellable: false,
        undoable: false,
        owner: "#1311",
        tests: TESTS,
        bindings: Bindings {
            session: &["Session.terrain_frame"],
            ffi: &["Engine.art_terrain_frame_get"],
            cli: &["art terrain-frame get"],
            native: &[
                "LayoutWorkspaceModel.enterTerrainFrame",
                "LayoutTerrainFrameInspector",
            ],
        },
    },
    Capability {
        id: "art.terrain_frame.set",
        version: 1,
        domain: Domain::Art,
        kind: Kind::Action,
        summary: "Apply one local terrain camera gesture, reset to the saved camera or relink this frame. Supply a complete camera override or explicitly inherit.",
        arguments: &[
            ART,
            SCENE,
            VIEW,
            REV,
            opt(
                "camera_override",
                ValueType::Object {
                    doc: "SceneCamera with target, heading, depression, width, pivot and exaggeration.",
                },
                Unit::None,
                "Complete local camera in the terrain grid.",
            ),
            opt(
                "inherit",
                ValueType::Boolean,
                Unit::None,
                "True to clear the local camera and follow the saved view.",
            ),
        ],
        result: RESULT,
        availability: Availability::Implemented,
        effect: Effect::ReversibleEdit,
        prerequisites: &[
            Prerequisite::OpenDocument,
            Prerequisite::TerrainWritable,
            Prerequisite::Unlocked,
        ],
        cancellable: false,
        undoable: true,
        owner: "#1311",
        tests: TESTS,
        bindings: Bindings {
            session: &["Session.set_terrain_frame"],
            ffi: &[
                "Engine.art_terrain_frame_set",
                "Engine.art_terrain_frame_navigate",
            ],
            cli: &["art terrain-frame set"],
            native: &[
                "LayoutWorkspaceModel.setTerrainFrame",
                "LayoutWorkspaceModel.resetTerrainFrame",
            ],
        },
    },
];
