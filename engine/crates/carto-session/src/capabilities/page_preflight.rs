//! Print preflight of one immutable document revision (#893).
use super::prelude::*;

pub(super) const ROWS: &[Capability] = &[PREFLIGHT, REQUIRED_NAMES];

const PREFLIGHT: Capability = Capability {
    id: "page.preflight.run",
    version: 1,
    domain: Domain::Page,
    kind: Kind::Inspect,
    summary: "Inspect visible page artwork at one document revision for bleed, fonts, overset, image PPI, RGB output intent conflicts with spot inks, managed image integrity and attribution. Returns stable page/artwork targets and revision-guarded remedies.",
    arguments: &[
        arg(
            "profile",
            ValueType::Enum {
                values: &["pdfx4", "proof"],
            },
            Unit::None,
            "Print profile. Both check 3 mm bleed at trim and 300 ppi effective resolution. PDF/X-4 checks the output intent.",
        ),
        opt(
            "scope",
            ValueType::Json {
                schema: "art.schema.json#/$defs/PreflightScope",
            },
            Unit::None,
            "The document by default, or one or more pages identified by UUID.",
        ),
        opt(
            "effect_dpi",
            ValueType::Number,
            Unit::Dpi,
            "Resolution of localized PDF effects in dots per inch. Default 300.",
        ),
        opt(
            "include_bleed",
            ValueType::Boolean,
            Unit::None,
            "Analyze PDF effect regions in the media box including bleed. Default is the trim box.",
        ),
        opt(
            "output_intent",
            ValueType::String,
            Unit::None,
            "PDF/X output profile reference. The document working CMYK profile when omitted.",
        ),
    ],
    result: ValueType::Json {
        schema: "art.schema.json#/$defs/PreflightReport",
    },
    availability: Availability::Implemented,
    effect: Effect::Inspect,
    prerequisites: &[Prerequisite::OpenDocument],
    cancellable: false,
    undoable: false,
    owner: "#893",
    tests: &[
        "preflight_fixture_reports_seven_targets_and_undoable_remedies",
        "preflight_snapshot_and_warning_acceptance_are_revision_bound",
    ],
    bindings: Bindings {
        session: &[
            "Session.preflight_run",
            "Session.preflight_snapshot",
            "Session.apply_preflight_remedy",
        ],
        ffi: &[
            "Engine.preflight_run",
            "Engine.preflight_accept_warning",
            "Engine.preflight_refresh",
            "Engine.preflight_prepare_remedy",
            "Engine.preflight_apply_remedy",
        ],
        cli: &["preflight"],
        native: &["LayoutPreflightInspector"],
    },
};

const REQUIRED_NAMES: Capability = Capability {
    id: "page.required_names.get",
    version: 1,
    domain: Domain::Page,
    kind: Kind::Inspect,
    summary: "Check a short list of names or stable label IDs against the offline proof of one frame at the expected revision. Placement boxes do not certify readability.",
    arguments: &[
        arg(
            "page_id",
            ValueType::String,
            Unit::None,
            "Page UUID from page.tree.list.",
        ),
        arg(
            "art_id",
            ValueType::String,
            Unit::None,
            "Map frame UUID on that page.",
        ),
        arg(
            "expected_revision",
            ValueType::Integer,
            Unit::Revision,
            "Reject a proof if this document revision changed.",
        ),
        arg(
            "names",
            ValueType::Array {
                of: &ValueType::String,
            },
            Unit::None,
            "1–12 exact display names (case insensitive) or id:layerUUID:feature:rule:symbol, each 1–128 characters.",
        ),
    ],
    result: ValueType::Object {
        doc: "Page, frame, revision, size in points, opacity, evidence availability, page warning count, unplaced and clipped totals, and names in request order with counts and up to three matches (ID, source, decision, pin, opacity and frame-local bounds).",
    },
    availability: Availability::Implemented,
    effect: Effect::Inspect,
    prerequisites: &[Prerequisite::OpenDocument],
    cancellable: false,
    undoable: false,
    owner: "#1461",
    tests: &[
        "required_names_checks_identity_limits_and_revision_without_edits",
        "proof_finds_required_names_beyond_both_diagnostic_limits",
    ],
    bindings: Bindings {
        session: &["Session.required_names"],
        ffi: &["Engine.invoke"],
        cli: &["capability invoke"],
        native: &["AgentChatModel"],
    },
};
