//! Print preflight of one immutable document revision (#893).
use super::prelude::*;

pub(super) const ROWS: &[Capability] = &[Capability {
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
}];
