//! The author alone can confirm losses and choose the output location.
use super::prelude::*;

pub(super) const ROWS: &[Capability] = &[Capability {
    id: "terrain.scene.export_handoff",
    version: 1,
    domain: Domain::Terrain,
    kind: Kind::Job,
    summary: "Write a flattened 960 × 640 scene image with approved credits and a loss report in a new folder. The editable project remains intact.",
    arguments: &[
        arg("scene_id", ValueType::String, Unit::None, "Scene UUID."),
        arg(
            "profile_id",
            ValueType::String,
            Unit::None,
            "Reviewed page profile UUID.",
        ),
        arg(
            "expected_revision",
            ValueType::Integer,
            Unit::Revision,
            "Current reviewed document revision.",
        ),
        arg(
            "approval",
            ValueType::Object {
                doc: "Ordered layer decisions, approved credits and transfer fingerprint.",
            },
            Unit::None,
            "Completed host review.",
        ),
        arg(
            "accept_losses",
            ValueType::Boolean,
            Unit::None,
            "Explicit author consent for pixels only, with no editable data, labels or print resolution.",
        ),
        arg(
            "folder",
            ValueType::Path,
            Unit::None,
            "New handoff folder chosen by the author.",
        ),
    ],
    result: ValueType::Object {
        doc: "Image SHA-256, byte length, losses and attribution.",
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
    owner: "#1343",
    tests: &[
        "static_handoff_keeps_original_and_excludes_live_inputs",
        "static_handoff_denies_unreviewed_and_stale_outputs",
    ],
    bindings: Bindings {
        session: &[
            "Session.capture_scene_handoff",
            "Session.finish_scene_handoff",
        ],
        ffi: &["Engine.export_scene_handoff"],
        cli: &["scene handoff"],
        native: &["StudioSceneBuild"],
    },
}];
