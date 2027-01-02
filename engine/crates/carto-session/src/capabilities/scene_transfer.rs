//! Only the human host can supply a grant. Inspection is local and read-only.
use super::prelude::*;
const SCENE: Parameter = arg(
    "scene_id",
    ValueType::String,
    Unit::None,
    "Scene UUID from terrain.scene.list.",
);
const PROFILE: Parameter = arg(
    "profile_id",
    ValueType::String,
    Unit::None,
    "Saved profile UUID from terrain.scene_profile.list.",
);
const REV: Parameter = arg(
    "expected_revision",
    ValueType::Integer,
    Unit::Revision,
    "Document revision from terrain.scene_profile.list.",
);

pub(super) const ROWS: &[Capability] = &[
    Capability {
        id: "terrain.scene_transfer.list_material",
        version: 1,
        domain: Domain::Terrain,
        kind: Kind::Inspect,
        summary: "Inspect GLB material choices, required rights, omitted layers and proposed credits. Creates no grants.",
        arguments: &[SCENE, PROFILE, REV, super::scene_build::MATERIAL],
        result: ValueType::Object {
            doc: "Content fingerprint, layers, exclusions and empty approval template.",
        },
        availability: Availability::Implemented,
        effect: Effect::Inspect,
        prerequisites: &[Prerequisite::OpenDocument],
        cancellable: false,
        undoable: false,
        owner: "#1302",
        tests: &["material_review_binds_mode_and_requires_author_consent"],
        bindings: Bindings {
            session: &["Session.scene_material_plan"],
            ffi: &["Engine.scene_material_plan"],
            cli: &["scene transfer plan"],
            native: &["SceneTransferReview"],
        },
    },
    Capability {
        id: "terrain.scene_transfer.check_material",
        version: 1,
        domain: Domain::Terrain,
        kind: Kind::Action,
        summary: "Check a human review against the exact GLB material and selected layers. No approval is saved and no file is written.",
        arguments: &[
            SCENE,
            PROFILE,
            REV,
            super::scene_build::MATERIAL,
            arg(
                "approval",
                ValueType::Object {
                    doc: "Fingerprint and ordered layers with public credits, rights, loss and site confirmations.",
                },
                Unit::None,
                "Reviewed template from the local host.",
            ),
        ],
        result: ValueType::Object {
            doc: "Only approved public attribution.",
        },
        availability: Availability::HostOnly,
        effect: Effect::HostMediated,
        prerequisites: &[Prerequisite::OpenDocument, Prerequisite::UserConsent],
        cancellable: false,
        undoable: false,
        owner: "#1302",
        tests: &["material_review_binds_mode_and_requires_author_consent"],
        bindings: Bindings {
            session: &["Session.authorize_scene_material"],
            ffi: &["Engine.check_scene_material_transfer"],
            cli: &["scene transfer check"],
            native: &["SceneTransferReview"],
        },
    },
    Capability {
        id: "terrain.scene_transfer.list",
        version: 1,
        domain: Domain::Terrain,
        kind: Kind::Inspect,
        summary: "Review private layer choices, rights blockers, omissions, proposed credits and required author confirmations. Creates no grants.",
        arguments: &[SCENE, PROFILE, REV],
        result: ValueType::Object {
            doc: "Content fingerprint, layers, exclusions and empty approval template.",
        },
        availability: Availability::Implemented,
        effect: Effect::Inspect,
        prerequisites: &[Prerequisite::OpenDocument],
        cancellable: false,
        undoable: false,
        owner: "#1299",
        tests: &["transfer_review_is_local_and_requires_author_consent"],
        bindings: Bindings {
            session: &["Session.scene_transfer_plan"],
            ffi: &["Engine.scene_transfer_plan"],
            cli: &["scene transfer plan"],
            native: &["SceneTransferReview"],
        },
    },
    Capability {
        id: "terrain.scene_transfer.check",
        version: 1,
        domain: Domain::Terrain,
        kind: Kind::Action,
        summary: "Check one author-reviewed transfer against current content. No approval is saved and no file is written.",
        arguments: &[
            SCENE,
            PROFILE,
            REV,
            arg(
                "approval",
                ValueType::Object {
                    doc: "Fingerprint and ordered layers with public credits, rights, loss and site confirmations.",
                },
                Unit::None,
                "Reviewed template from the local host.",
            ),
        ],
        result: ValueType::Object {
            doc: "Only approved public attribution.",
        },
        availability: Availability::HostOnly,
        effect: Effect::HostMediated,
        prerequisites: &[Prerequisite::OpenDocument, Prerequisite::UserConsent],
        cancellable: false,
        undoable: false,
        owner: "#1299",
        tests: &["transfer_review_is_local_and_requires_author_consent"],
        bindings: Bindings {
            session: &["Session.authorize_scene_transfer"],
            ffi: &["Engine.check_scene_transfer"],
            cli: &["scene transfer check"],
            native: &["SceneTransferReview"],
        },
    },
];
