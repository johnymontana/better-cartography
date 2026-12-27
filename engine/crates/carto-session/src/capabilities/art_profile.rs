//! Editable route profiles (#453). Stable layer keys and typed band choices
//! only, never a SQL expression, GDAL locator or caller-supplied artwork tree.
use super::prelude::*;
const TESTS: &[&str] = &[
    "linked_profile_preserves_gaps_edits_and_history",
    "route_profile_distances_preserve_track_breaks_nodata_and_units",
    "route_profile_operations_through_registry",
];
const ID: Parameter = arg(
    "art_id",
    ValueType::String,
    Unit::None,
    "Linked group UUID on this page.",
);
pub(super) const ROWS: &[Capability] = &[
    Capability {
        id: "art.route_profile.describe",
        version: 1,
        domain: Domain::Art,
        kind: Kind::Inspect,
        summary: "Inspect a linked profile's saved sampling policy, sources, units, totals and artwork edits. Use its request for a reviewed recomputation.",
        arguments: &[ID],
        result: ValueType::Json {
            schema: "route-profile.schema.json#/$defs/ProfileStatus",
        },
        availability: Availability::Implemented,
        effect: Effect::Inspect,
        prerequisites: &[Prerequisite::OpenDocument],
        cancellable: false,
        undoable: false,
        owner: "#453",
        tests: TESTS,
        bindings: Bindings {
            session: &["Session.profile_describe"],
            ffi: &["Engine.describe_route_profile"],
            cli: &["capability invoke"],
            native: &["RouteProfileModel.inspect"],
        },
    },
    Capability {
        id: "art.route_profile.preview",
        version: 1,
        domain: Domain::Art,
        kind: Kind::Inspect,
        summary: "Sample a keyed route or GPX track over a local DEM. Review horizontal geodesic length, part and gap counts, raw elevation range and optional ascent and descent before inserting or refreshing editable artwork.",
        arguments: &[arg(
            "request",
            ValueType::Json {
                schema: "route-profile.schema.json#/$defs/ProfileRequest",
            },
            Unit::None,
            "Page UUID and placement in points for new artwork or a target group to refresh. Choose a keyed line, DEM band, interval in metres, interpolation, missing height unit, title, chart size, stroke, fill, units and totals.",
        )],
        result: ValueType::Json {
            schema: "route-profile.schema.json#/$defs/ProfileReport",
        },
        availability: Availability::Implemented,
        effect: Effect::Inspect,
        prerequisites: &[Prerequisite::OpenDocument, Prerequisite::FileRead],
        cancellable: false,
        undoable: false,
        owner: "#453",
        tests: TESTS,
        bindings: Bindings {
            session: &["Session.capture_profile", "Session.profile_preview"],
            ffi: &[
                "Engine.prepare_route_profile",
                "RouteProfileJob.run",
                "RouteProfileJob.cancel",
            ],
            cli: &["capability invoke"],
            native: &["RouteProfileModel.preview"],
        },
    },
    Capability {
        id: "art.route_profile.apply",
        version: 1,
        domain: Domain::Art,
        kind: Kind::Action,
        summary: "Verify the reviewed route and elevation samples and insert or update the linked profile group as one edit. Preserve compatible appearance overrides and refuse changed paths, labels, locks and stale inputs.",
        arguments: &[arg(
            "report",
            ValueType::Json {
                schema: "route-profile.schema.json#/$defs/ProfileReport",
            },
            Unit::None,
            "The complete review returned by art.route_profile.preview.",
        )],
        result: ValueType::String,
        availability: Availability::Implemented,
        effect: Effect::ReversibleEdit,
        prerequisites: &[Prerequisite::OpenDocument, Prerequisite::FileRead],
        cancellable: false,
        undoable: true,
        owner: "#453",
        tests: TESTS,
        bindings: Bindings {
            session: &["Session.profile_apply", "Session.insert_profile"],
            ffi: &["Engine.apply_route_profile"],
            cli: &["capability invoke"],
            native: &["RouteProfileModel.apply"],
        },
    },
    Capability {
        id: "art.route_profile.remove_binding",
        version: 1,
        domain: Domain::Art,
        kind: Kind::Action,
        summary: "Detach a route profile at the reviewed revision, preserving the ordinary editable artwork and its current appearance. Undo restores the link.",
        arguments: &[
            ID,
            arg(
                "revision",
                ValueType::Integer,
                Unit::None,
                "Current revision from art.route_profile.describe.",
            ),
        ],
        result: ValueType::Boolean,
        availability: Availability::Implemented,
        effect: Effect::ReversibleEdit,
        prerequisites: &[Prerequisite::OpenDocument],
        cancellable: false,
        undoable: true,
        owner: "#453",
        tests: TESTS,
        bindings: Bindings {
            session: &["Session.detach_profile"],
            ffi: &["Engine.detach_route_profile"],
            cli: &["capability invoke"],
            native: &["RouteProfileModel.detach"],
        },
    },
];
