//! Attribution blocks on pages (#884): add a text item that lists the
//! credits of the sources the page's map frames draw, read it with the
//! credits its scope gives now and the diagnostics preflight (#893) reads,
//! change its scope, typography and manual prefix and suffix, and apply
//! (regenerate) its credits. Positions are page points, y down from the
//! trim box's top-left corner.

use super::prelude::*;

/// The `art_id` argument of the block rows.
const ART: Parameter = arg(
    "art_id",
    ValueType::String,
    Unit::None,
    "The attribution block's id (a UUID), as art.tree.list reports it.",
);

const SCOPE: Parameter = opt(
    "scope",
    ValueType::Json {
        schema: "art.schema.json#/$defs/AttributionScope",
    },
    Unit::None,
    "{type: page} credits the layers of every visible map frame on the block's page; {type: frame, id} one map frame's on that page. The page when a new block omits it; a new scope regenerates the credits in the same step.",
);

const ALIGN: Parameter = opt(
    "align",
    ValueType::Enum {
        values: &["left", "center", "right"],
    },
    Unit::None,
    "Which end of each line sits at the anchor; left when a new block omits it.",
);

const TRACKING: Parameter = opt(
    "tracking_pt",
    ValueType::Number,
    Unit::Points,
    "Extra advance after each character (negative tightens), within ±57600; 0 when a new block omits it.",
);

const SEPARATOR: Parameter = opt(
    "separator",
    ValueType::String,
    Unit::None,
    "What goes between two credits, 1 to 64 bytes (\"\\n\" one credit a line, \" · \" one paragraph); a line break when a new block omits it.",
);

const PREFIX: Parameter = opt(
    "prefix",
    ValueType::String,
    Unit::None,
    "Manual text before the credits (\"Sources: \"), at most 1024 bytes, kept on regeneration; empty when a new block omits it.",
);

const SUFFIX: Parameter = opt(
    "suffix",
    ValueType::String,
    Unit::None,
    "Manual text after the credits, at most 1024 bytes, kept on regeneration; empty when a new block omits it.",
);

const TESTS: &[&str] = &[
    "page_attribution_adapters_match_session_and_one_history_step",
    "page_attribution_rows_refuse_bad_blocks_without_a_change",
    "three_overture_layers_give_one_line_and_natural_earth_adds_one_on_regeneration",
];

pub(super) const ROWS: &[Capability] = &[
    Capability {
        id: "page.attribution.add",
        version: 1,
        domain: Domain::Page,
        kind: Kind::Action,
        summary: "Put an attribution block on a page as one undo step: point text whose content is a manual prefix, the credits of the sources its scope's map frames draw (catalog source records, terrain and terrain-derived provenance, tile sources), joined by a separator, then a manual suffix. A layer counts when it and its groups are visible and its scale range includes the frame's resolved scale. Exact repeats are listed once; no credit is rewritten. Unknown or restricted licences are diagnostics (page.attribution.get), never dropped. Frozen artwork is not credited until #905.",
        arguments: &[
            arg(
                "page_id",
                ValueType::String,
                Unit::None,
                "The page's id (a UUID), as page.tree.list reports it.",
            ),
            arg(
                "at_pt",
                ValueType::Array {
                    of: &ValueType::Number,
                },
                Unit::Points,
                "[x, y] on the page of the anchor: the first line's baseline at its left end, centre or right end as align says.",
            ),
            arg(
                "font",
                ValueType::Json {
                    schema: "art.schema.json#/$defs/FontSpec",
                },
                Unit::None,
                "{family, size_pt, weight?, italic?}, as art.text.add takes it.",
            ),
            SCOPE,
            ALIGN,
            TRACKING,
            SEPARATOR,
            PREFIX,
            SUFFIX,
            opt(
                "name",
                ValueType::String,
                Unit::None,
                "The node's name; \"Attribution <n>\" when omitted.",
            ),
            opt(
                "fill",
                ValueType::Color,
                Unit::None,
                "The glyphs' colour; black when omitted.",
            ),
            opt(
                "index",
                ValueType::Integer,
                Unit::None,
                "Zero-based position among the page's items, bottom first; on top when omitted.",
            ),
        ],
        result: ValueType::Json {
            schema: "art.schema.json#/$defs/ArtRecord",
        },
        availability: Availability::Implemented,
        effect: Effect::ReversibleEdit,
        prerequisites: &[Prerequisite::OpenDocument],
        cancellable: false,
        undoable: true,
        owner: "#884",
        tests: TESTS,
        bindings: Bindings {
            session: &["Session.add_attribution"],
            ffi: &["Engine.page_attribution_add"],
            cli: &["page attribution add"],
            native: &[],
        },
    },
    Capability {
        id: "page.attribution.get",
        version: 1,
        domain: Domain::Page,
        kind: Kind::Inspect,
        summary: "One attribution block: its record (scope, typography, separator, prefix, suffix and the credits it stores), its layout by the label shaper (none while it has nothing to say), the credits its scope gives now and whether the stored ones are stale, every credit's layer, dataset and origin, and the diagnostics preflight reads: licence_check, licence_varies, restricted, unreadable_source, missing_credit, frame_missing, frame_hidden and unusable_credit.",
        arguments: &[ART],
        result: ValueType::Json {
            schema: "art.schema.json#/$defs/AttributionRecord",
        },
        availability: Availability::Implemented,
        effect: Effect::Inspect,
        prerequisites: &[Prerequisite::OpenDocument],
        cancellable: false,
        undoable: false,
        owner: "#884",
        tests: TESTS,
        bindings: Bindings {
            session: &["Session.attribution_get"],
            ffi: &["Engine.page_attribution_get"],
            cli: &["page attribution get"],
            native: &[],
        },
    },
    Capability {
        id: "page.attribution.set",
        version: 1,
        domain: Domain::Page,
        kind: Kind::Action,
        summary: "Change an attribution block's scope, font fields, alignment, tracking, separator, prefix or suffix as one undo step; a new scope regenerates the credits in the same step. Unchanged when nothing changes; refused while the node is locked, for a node that is not an attribution block and for a frame scope that is not a map frame on the block's page. Name, visibility, position and fill are art.node.set's.",
        arguments: &[
            ART,
            SCOPE,
            opt(
                "font",
                ValueType::Json {
                    schema: "art.schema.json#/$defs/FontPatch",
                },
                Unit::None,
                "{family?, size_pt?, weight?, italic?}: the fields given replace the font's own.",
            ),
            ALIGN,
            TRACKING,
            SEPARATOR,
            PREFIX,
            SUFFIX,
        ],
        result: ValueType::Boolean,
        availability: Availability::Implemented,
        effect: Effect::ReversibleEdit,
        prerequisites: &[Prerequisite::OpenDocument, Prerequisite::Unlocked],
        cancellable: false,
        undoable: true,
        owner: "#884",
        tests: TESTS,
        bindings: Bindings {
            session: &["Session.set_attribution"],
            ffi: &["Engine.page_attribution_set"],
            cli: &["page attribution set"],
            native: &[],
        },
    },
    Capability {
        id: "page.attribution.apply",
        version: 1,
        domain: Domain::Page,
        kind: Kind::Action,
        summary: "Regenerate an attribution block: replace its stored credits with the ones its scope gives now, as one undo step, keeping its font, anchor, transform, separator, prefix and suffix. Reports the credits before and after and the sources' diagnostics. Unchanged when the credits are current; refused while the node is locked and for a node that is not an attribution block.",
        arguments: &[ART],
        result: ValueType::Json {
            schema: "art.schema.json#/$defs/AttributionRegeneration",
        },
        availability: Availability::Implemented,
        effect: Effect::ReversibleEdit,
        prerequisites: &[Prerequisite::OpenDocument, Prerequisite::Unlocked],
        cancellable: false,
        undoable: true,
        owner: "#884",
        tests: TESTS,
        bindings: Bindings {
            session: &["Session.regenerate_attribution"],
            ffi: &["Engine.page_attribution_apply"],
            cli: &["page attribution apply"],
            native: &[],
        },
    },
];
