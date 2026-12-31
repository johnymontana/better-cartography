//! Compatibility inspection never authorizes the creation of another package.
use super::prelude::*;

const DOCUMENT: Parameter = arg(
    "document_id",
    ValueType::String,
    Unit::None,
    "Open document UUID.",
);
const REV: Parameter = arg(
    "expected_revision",
    ValueType::Integer,
    Unit::Revision,
    "Revision of the reviewed document.",
);
const RESULT: ValueType = ValueType::Object {
    doc: "Reader requirement, current and parent ID, scene identities, views, profiles, asset hashes and repair diagnostics.",
};
pub(super) const ROWS: &[Capability] = &[
    Capability {
        id: "terrain.scene.check_compatibility",
        version: 1,
        domain: Domain::Terrain,
        kind: Kind::Inspect,
        summary: "Check reader compatibility and the open project’s managed assets offline. Reports missing sources and repair steps.",
        arguments: &[DOCUMENT, REV],
        result: RESULT,
        availability: Availability::Implemented,
        effect: Effect::Inspect,
        prerequisites: &[Prerequisite::OpenDocument],
        cancellable: false,
        undoable: false,
        owner: "#1343",
        tests: &["compatibility_check_is_read_only"],
        bindings: Bindings {
            session: &["Session.scene_compatibility"],
            ffi: &["Engine.scene_compatibility"],
            cli: &["scene compatibility check"],
            native: &["StudioSceneCompatibility"],
        },
    },
    Capability {
        id: "terrain.scene.save_copy",
        version: 1,
        domain: Domain::Terrain,
        kind: Kind::Action,
        summary: "Save or recover a protected editable copy with its own document ID. Reopen it offline before publication. Never replace the selected backup.",
        arguments: &[
            DOCUMENT,
            REV,
            arg(
                "destination",
                ValueType::Path,
                Unit::None,
                "New .bcarto destination outside an existing package.",
            ),
        ],
        result: RESULT,
        availability: Availability::HostOnly,
        effect: Effect::FileOverwrite,
        prerequisites: &[
            Prerequisite::OpenDocument,
            Prerequisite::FileRead,
            Prerequisite::FileWrite,
            Prerequisite::UserConsent,
        ],
        cancellable: false,
        undoable: false,
        owner: "#1343",
        tests: &[
            "protected_copy_reopens_without_caches_and_refuses_missing_assets",
            "interrupted_upgrade_preserves_legacy_bytes_and_recovery_never_replaces",
        ],
        bindings: Bindings {
            session: &["Session.snapshot_protected_scene_copy"],
            ffi: &["Engine.save_protected_scene_copy"],
            cli: &["scene compatibility protect", "scene compatibility recover"],
            native: &["StudioSceneCompatibility"],
        },
    },
];
