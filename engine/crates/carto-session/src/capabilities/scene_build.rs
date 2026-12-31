//! The local assistant can inspect the profile and explain a refusal.
//! A path-bearing trial needs an explicit host choice, never agent text.
use super::prelude::*;
const SCENE: Parameter = arg("scene_id", ValueType::String, Unit::None, "Scene UUID.");
const PROFILE: Parameter = arg(
    "profile_id",
    ValueType::String,
    Unit::None,
    "Publishing profile UUID from this scene.",
);
const REVISION: Parameter = arg(
    "expected_revision",
    ValueType::Integer,
    Unit::Revision,
    "Revision of the reviewed profile.",
);
pub(super) const ROWS: &[Capability] = &[
    Capability {
        id: "terrain.scene.check_build",
        version: 1,
        domain: Domain::Terrain,
        kind: Kind::Inspect,
        summary: "Check the profile revision and dependency fingerprint before a private test build. Does not read terrain files or authorize output.",
        arguments: &[SCENE, PROFILE, REVISION],
        result: ValueType::Object {
            doc: "Revision, dependency count, current fingerprint and artifact byte limit.",
        },
        availability: Availability::Implemented,
        effect: Effect::Inspect,
        prerequisites: &[Prerequisite::OpenDocument],
        cancellable: false,
        undoable: false,
        owner: "#1298",
        tests: &["private_build_validates_and_rejects_agent_write"],
        bindings: Bindings {
            session: &["Session.validate_scene_build"],
            ffi: &["Engine.validate_scene_build"],
            cli: &["scene test-build", "capability invoke"],
            native: &["StudioSceneBuild"],
        },
    },
    Capability {
        id: "terrain.scene.run_guide_probe",
        version: 1,
        domain: Domain::Terrain,
        kind: Kind::Job,
        summary: "Run the private CPU proof and model experiment with reviewed terrain and water in a new folder.",
        arguments: &[
            SCENE,
            PROFILE,
            REVISION,
            arg(
                "approval",
                ValueType::Object {
                    doc: "Reviewed layer decisions, credits and transfer fingerprint.",
                },
                Unit::None,
                "The completed local transfer template.",
            ),
            arg(
                "folder",
                ValueType::Path,
                Unit::None,
                "New private folder selected by the author.",
            ),
        ],
        result: ValueType::Object {
            doc: "Private test receipt with artifact sizes and hashes.",
        },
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
        owner: "#1300",
        tests: &[
            "glb_preserves_scale_winding_texel_centres_and_gaps",
            "probe_refuses_invalid_inputs_limits_and_stop",
        ],
        bindings: Bindings {
            session: &["Session.capture_guide_probe", "Session.finish_scene_build"],
            ffi: &["Engine.run_guide_probe"],
            cli: &["scene probe"],
            native: &["StudioSceneBuild"],
        },
    },
    Capability {
        id: "terrain.scene.run_test_build",
        version: 1,
        domain: Domain::Terrain,
        kind: Kind::Job,
        summary: "Write a new private scene trial folder and verify its receipt. The author selects a local destination. Never a production export.",
        arguments: &[
            SCENE,
            PROFILE,
            REVISION,
            arg(
                "folder",
                ValueType::Path,
                Unit::None,
                "New private folder selected by the author.",
            ),
        ],
        result: ValueType::Object {
            doc: "Private build receipt and verified artifact sizes and hashes.",
        },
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
        owner: "#1298",
        tests: &["private_build_validates_and_rejects_agent_write"],
        bindings: Bindings {
            session: &[
                "Session.capture_scene_build",
                "Session.finish_scene_build",
                "verify_scene_build",
            ],
            ffi: &["Engine.test_scene_build", "Engine.verify_scene_build"],
            cli: &["scene test-build", "scene verify-build"],
            native: &["StudioSceneBuild"],
        },
    },
];
