//! The assistant may inspect proposed disclosures. Only a host may approve
//! them, choose files or export. Standalone verification needs no document.
use super::prelude::*;
const SCENE: Parameter = arg("scene_id", ValueType::String, Unit::None, "Scene UUID.");
const PROFILE: Parameter = arg(
    "profile_id",
    ValueType::String,
    Unit::None,
    "Model profile UUID.",
);
const REV: Parameter = arg(
    "expected_revision",
    ValueType::Integer,
    Unit::Revision,
    "Reviewed document revision.",
);
const OPTIONS: Parameter = arg(
    "options",
    ValueType::Object {
        doc: "Optional booleans geographic, height, normals, occlusion, camera, annotations. All default to false.",
    },
    Unit::None,
    "Artist kit options. Height requires geographic sharing.",
);
const APPROVAL: Parameter = arg(
    "approval",
    ValueType::Object {
        doc: "Review fingerprint and ordered layers with approved credits, rights and confirmed losses.",
    },
    Unit::None,
    "The author's completed review for these options.",
);
const FOLDER: Parameter = arg(
    "folder",
    ValueType::Path,
    Unit::None,
    "Artist kit folder selected by the author.",
);
const REPORT: ValueType = ValueType::Object {
    doc: "Dimensions, scale, components, omissions and named file checksums.",
};
const INSPECTION: &[&str] = &["artist_kit_review_requires_separate_geographic_consent"];
const HANDOFF: &[&str] = &["artist_kit_verifies_standalone_and_names_modified_files"];
const UI: &[&str] = &["SceneKitModel", "SceneKitSheet"];

pub(super) const ROWS: &[Capability] = &[
    Capability {
        id: "terrain.scene.check_kit",
        version: 1,
        domain: Domain::Terrain,
        kind: Kind::Inspect,
        summary: "Check model profile, kit options and restrictions before requesting a review. Grants no permissions.",
        arguments: &[SCENE, PROFILE, REV, OPTIONS],
        result: ValueType::Object {
            doc: "Revision, dependency count, profile fingerprint and artifact byte limit.",
        },
        availability: Availability::Implemented,
        effect: Effect::Inspect,
        prerequisites: &[Prerequisite::OpenDocument],
        cancellable: false,
        undoable: false,
        owner: "#1303",
        tests: INSPECTION,
        bindings: Bindings {
            session: &["Session.validate_scene_kit"],
            ffi: &["Engine.validate_scene_kit"],
            cli: &["scene export-kit", "capability invoke"],
            native: UI,
        },
    },
    Capability {
        id: "terrain.scene_transfer.list_kit",
        version: 1,
        domain: Domain::Terrain,
        kind: Kind::Inspect,
        summary: "Inspect the artist kit disclosures, layers, losses, exclusions and proposed credits. Creates no grants.",
        arguments: &[SCENE, PROFILE, REV, OPTIONS],
        result: ValueType::Object {
            doc: "Review fingerprint, layers, exclusions and blank approval template.",
        },
        availability: Availability::Implemented,
        effect: Effect::Inspect,
        prerequisites: &[Prerequisite::OpenDocument],
        cancellable: false,
        undoable: false,
        owner: "#1303",
        tests: INSPECTION,
        bindings: Bindings {
            session: &["Session.scene_kit_plan"],
            ffi: &["Engine.scene_kit_plan"],
            cli: &["scene transfer plan"],
            native: UI,
        },
    },
    Capability {
        id: "terrain.scene_transfer.check_kit",
        version: 1,
        domain: Domain::Terrain,
        kind: Kind::Action,
        summary: "Check a human review against the exact artist kit including geographic consent. No approval is saved.",
        arguments: &[SCENE, PROFILE, REV, OPTIONS, APPROVAL],
        result: ValueType::Object {
            doc: "Only approved public attribution.",
        },
        availability: Availability::HostOnly,
        effect: Effect::HostMediated,
        prerequisites: &[Prerequisite::OpenDocument, Prerequisite::UserConsent],
        cancellable: false,
        undoable: false,
        owner: "#1303",
        tests: INSPECTION,
        bindings: Bindings {
            session: &["Session.authorize_scene_kit"],
            ffi: &["Engine.check_scene_kit_transfer"],
            cli: &["scene transfer check"],
            native: UI,
        },
    },
    Capability {
        id: "terrain.scene.export_kit",
        version: 1,
        domain: Domain::Terrain,
        kind: Kind::Job,
        summary: "Write a reviewed relightable GLB, registered sidecars and public manifest into a new artist kit folder.",
        arguments: &[SCENE, PROFILE, REV, OPTIONS, APPROVAL, FOLDER],
        result: REPORT,
        availability: Availability::HostOnly,
        effect: Effect::FileOverwrite,
        prerequisites: &[
            Prerequisite::OpenDocument,
            Prerequisite::FileRead,
            Prerequisite::FileWrite,
            Prerequisite::UserConsent,
        ],
        cancellable: true,
        undoable: false,
        owner: "#1303",
        tests: HANDOFF,
        bindings: Bindings {
            session: &["Session.capture_scene_kit", "Session.finish_scene_kit"],
            ffi: &["Engine.export_scene_kit"],
            cli: &["scene export-kit"],
            native: UI,
        },
    },
    Capability {
        id: "terrain.scene.verify_kit",
        version: 1,
        domain: Domain::Terrain,
        kind: Kind::Action,
        summary: "Choose a local folder and compare the artist kit contents and every file checksum to the public manifest without a source project.",
        arguments: &[FOLDER],
        result: REPORT,
        availability: Availability::HostOnly,
        effect: Effect::HostMediated,
        prerequisites: &[Prerequisite::FileRead, Prerequisite::UserConsent],
        cancellable: false,
        undoable: false,
        owner: "#1303",
        tests: HANDOFF,
        bindings: Bindings {
            session: &["verify_scene_kit"],
            ffi: &["Engine.verify_scene_kit"],
            cli: &["scene verify-kit"],
            native: UI,
        },
    },
];
