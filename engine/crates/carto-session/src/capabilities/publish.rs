//! Reader profile operations (#1548). The Mac publish sheet (#1552) owns the
//! adapter handoff. Listing a binding does not authorize agent dispatch.
use super::prelude::*;

const OWNER: &str = "#1552";
const PROFILE_TESTS: &[&str] = &["publish_profile_edits_undo_and_redo"];
const PROFILE: ValueType = ValueType::Json {
    schema: "project.schema.json#/$defs/ReaderPublishProfile",
};
const PROFILE_ID: Parameter = arg(
    "profile_id",
    ValueType::String,
    Unit::None,
    "Profile UUID or exact name from publish.profile.list.",
);
const OPEN: &[Prerequisite] = &[Prerequisite::OpenDocument];
const EDIT: &[Prerequisite] = &[Prerequisite::OpenDocument, Prerequisite::TerrainWritable];

pub(super) const ROWS: &[Capability] = &[
    Capability {
        id: "publish.profile.list",
        version: 1,
        domain: Domain::Publish,
        kind: Kind::Inspect,
        summary: "List saved Reader map profiles with their IDs, names and publication settings.",
        arguments: &[],
        result: ValueType::Array { of: &PROFILE },
        availability: pending(OWNER),
        effect: Effect::Inspect,
        prerequisites: OPEN,
        cancellable: false,
        undoable: false,
        owner: OWNER,
        tests: PROFILE_TESTS,
        bindings: Bindings {
            session: &["Session.publish_profiles"],
            ffi: &["Engine.publish_profiles"],
            cli: &["publish profiles"],
            native: &[],
        },
    },
    Capability {
        id: "publish.profile.set",
        version: 1,
        domain: Domain::Publish,
        kind: Kind::Action,
        summary: "Save a Reader map profile in the document as one undoable edit. Return the stored profile.",
        arguments: &[arg(
            "profile",
            PROFILE,
            Unit::None,
            "Reader map profile. Keep the same ID to update an existing profile.",
        )],
        result: PROFILE,
        availability: pending(OWNER),
        effect: Effect::ReversibleEdit,
        prerequisites: EDIT,
        cancellable: false,
        undoable: true,
        owner: OWNER,
        tests: PROFILE_TESTS,
        bindings: Bindings {
            session: &[
                "Session.set_publish_profile",
                "Session.set_publish_profile_json",
            ],
            ffi: &["Engine.set_publish_profile"],
            cli: &["publish profiles set"],
            native: &[],
        },
    },
    Capability {
        id: "publish.profile.remove",
        version: 1,
        domain: Domain::Publish,
        kind: Kind::Action,
        summary: "Remove a saved Reader map profile as one undoable edit. Published files remain intact.",
        arguments: &[PROFILE_ID],
        result: ValueType::Object {
            doc: "No value on success.",
        },
        availability: pending(OWNER),
        effect: Effect::ReversibleEdit,
        prerequisites: EDIT,
        cancellable: false,
        undoable: true,
        owner: OWNER,
        tests: PROFILE_TESTS,
        bindings: Bindings {
            session: &["Session.remove_publish_profile"],
            ffi: &["Engine.remove_publish_profile"],
            cli: &["publish profiles remove"],
            native: &[],
        },
    },
    Capability {
        id: "publish.profile.check",
        version: 1,
        domain: Domain::Publish,
        kind: Kind::Inspect,
        summary: "Check a saved profile for rights, publication limits, estimated file sizes and Reader compatibility without publishing.",
        arguments: &[PROFILE_ID],
        result: ValueType::Object {
            doc: "Profile ID and name, findings, byte estimates by sheet, density and quality, minimum Reader, release status, review digest, blocked and requires_acceptance flags.",
        },
        availability: pending(OWNER),
        effect: Effect::Inspect,
        prerequisites: OPEN,
        cancellable: false,
        undoable: false,
        owner: OWNER,
        tests: &["publish_profile_check_tracks_finding_changes"],
        bindings: Bindings {
            session: &["Session.check_publish"],
            ffi: &["Engine.check_publish"],
            cli: &["publish check"],
            native: &[],
        },
    },
];

#[cfg(test)]
mod tests {
    use crate::capabilities::{self, Effect, registry};
    use crate::{InvokeRequest, Outcome, Session};
    use serde_json::json;

    #[test]
    fn publish_profile_rows_are_discoverable_but_not_dispatchable() {
        let mut session = Session::new("Publish profiles");
        let listing = registry::listing(Some("publish"), Some("pending-adapter"));
        for (id, cli, effect) in [
            ("publish.profile.list", "publish profiles", Effect::Inspect),
            (
                "publish.profile.set",
                "publish profiles set",
                Effect::ReversibleEdit,
            ),
            (
                "publish.profile.remove",
                "publish profiles remove",
                Effect::ReversibleEdit,
            ),
            ("publish.profile.check", "publish check", Effect::Inspect),
        ] {
            let row = capabilities::find(id).unwrap();
            assert!(
                listing["operations"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|op| op["id"] == id)
            );
            assert_eq!(row.bindings.cli, [cli]);
            assert_eq!(row.effect, effect);
            assert_eq!(row.undoable, effect == Effect::ReversibleEdit);
            assert!(registry::handler(id).is_none());
            assert_eq!(
                session.invoke(InvokeRequest::new(id, json!({}))),
                Outcome::Unavailable {
                    state: "pending-adapter".into(),
                    owner: Some("#1552".into()),
                    milestone: None,
                },
                "{id}"
            );
        }
    }
}
