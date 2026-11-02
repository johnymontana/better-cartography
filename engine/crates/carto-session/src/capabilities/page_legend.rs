//! Dynamic legends on pages (#856): a legend linked to a map frame on its
//! page that lists the style rules of the layers the frame shows, each with
//! a sample of its symbol drawn by the map's own symbol drawer, in columns.
//! Its entries are derived from the frame's layers and styles whenever it
//! is drawn or read, never stored, so a rule added to a style is listed by
//! the next export. Positions and lengths are page points, y down.
//! #886's working prefix `page.legend.override.*` is `page.legend_override.*`
//! in ADR 0012's three-segment registry, as for `page.frame_grid.*`.
//! Removing a frame a legend is linked to is `art.tree.remove`'s `linked`
//! choice.

use super::prelude::*;

const ART: Parameter = arg(
    "art_id",
    ValueType::String,
    Unit::None,
    "The legend's id (a UUID), as art.tree.list reports it.",
);

const POLICY: Parameter = opt(
    "entries_policy",
    ValueType::Enum {
        values: &["all_rules", "visible_in_frame"],
    },
    Unit::None,
    "all_rules lists every rule of every vector layer the frame shows (and each single-band raster's ramp), whatever its visibility and scale range; visible_in_frame only the layers drawn at the frame's scale and visibility and the rules whose scale range holds the frame's scale (whether a rule's filter matches a feature in view is not counted). all_rules when a new legend omits it.",
);

const COLUMNS: Parameter = opt(
    "columns",
    ValueType::Integer,
    Unit::None,
    "1 to 6 columns; entries flow down a column and into the next, ceil(n / columns) to a column. 1 when a new legend omits it.",
);

const ALIGN: Parameter = opt(
    "align",
    ValueType::Enum {
        values: &["left", "center", "right"],
    },
    Unit::None,
    "Where the heading sits over the entries; left when a new legend omits it.",
);

const TRACKING: Parameter = opt(
    "tracking_pt",
    ValueType::Number,
    Unit::Points,
    "Extra advance after each character of the labels and heading (negative tightens), within ±57600; 0 when a new legend omits it.",
);

const TESTS: &[&str] = &[
    "page_legend_adapters_match_session_and_one_history_step",
    "page_legend_rows_refuse_bad_links_and_values_without_a_change",
    "a_three_rule_style_gives_three_samples_and_a_fourth_rule_a_fourth",
    "a_color_ramp_rule_becomes_a_gradient_bar",
    "overflow_is_reported_not_dropped",
    "a_legend_follows_its_frames_styles_and_is_one_step_each",
    "natural_earth_countries_list_three_rules_then_four",
    "a_legend_is_added_read_and_follows_a_new_rule_from_the_cli",
];

const OVERRIDE_TESTS: &[&str] = &[
    "manual_legend_entries_follow_their_rule_or_require_reconciliation",
    "a_legend_is_added_read_and_follows_a_new_rule_from_the_cli",
    "every_page_and_art_row_is_reachable_from_the_selection",
];

pub(super) const ROWS: &[Capability] = &[
    Capability {
        id: "page.legend.add",
        version: 1,
        domain: Domain::Page,
        kind: Kind::Action,
        summary: "Put a legend on a page, linked to a map frame on the same page, as one undo step, and return it with its entries. It lists the style rules of the layers the frame shows (entries_policy), each entry a sample of the rule's symbol drawn by the map's own symbol drawer (a patch for a fill, a line for a stroke, a point for a marker; a fill or marker coloured by color_ramp('<name>', …), and a single-band raster's ramp, as a gradient bar; any other SQL colour shows the default and a diagnostic says so) and its label, the rule's name. Entries flow into columns; a column at most max_height_pt tall leaves the rest over, listed in overflow and named in a page warning, never dropped silently. Each entry's id is its layer's id, the rule's index and the rule's name. Entries are derived from the frame whenever the legend is drawn or read, never stored. A frame that is not a map frame on the page is refused at frame.",
        arguments: &[
            arg(
                "page_id",
                ValueType::String,
                Unit::None,
                "The page's id (a UUID), as page.tree.list reports it.",
            ),
            arg(
                "frame",
                ValueType::String,
                Unit::None,
                "The id of the map frame it lists, on the same page, as art.tree.list reports it.",
            ),
            arg(
                "at_pt",
                ValueType::Array {
                    of: &ValueType::Number,
                },
                Unit::Points,
                "[x, y] of the legend's top-left corner from the trim box's top-left, y down.",
            ),
            POLICY,
            COLUMNS,
            opt(
                "max_height_pt",
                ValueType::Number,
                Unit::Points,
                "The tallest a column may be, heading included, more than 0 and at most 57600; no limit when omitted.",
            ),
            opt(
                "heading",
                ValueType::String,
                Unit::None,
                "The heading over the entries, lines separated by \\n, at 1.2 × the font size and bold; none when omitted or blank.",
            ),
            opt(
                "font",
                ValueType::Json {
                    schema: "art.schema.json#/$defs/FontSpec",
                },
                Unit::None,
                "The labels' {family, size_pt, weight?, italic?}; Helvetica 8 pt when omitted. Every size in the legend follows its size_pt. A family that is not installed is kept and reported when the page is exported.",
            ),
            ALIGN,
            TRACKING,
            opt(
                "name",
                ValueType::String,
                Unit::None,
                "The node's name; \"Legend <n>\" when omitted.",
            ),
            opt(
                "fill",
                ValueType::Color,
                Unit::None,
                "The ink of the labels and heading; black when omitted. The samples keep their symbols' paints; a legend takes no stroke.",
            ),
            opt(
                "index",
                ValueType::Integer,
                Unit::None,
                "Zero-based position among the page's items, bottom first; on top when omitted.",
            ),
        ],
        result: ValueType::Json {
            schema: "art.schema.json#/$defs/LegendRecord",
        },
        availability: Availability::Implemented,
        effect: Effect::ReversibleEdit,
        prerequisites: &[Prerequisite::OpenDocument],
        cancellable: false,
        undoable: true,
        owner: "#856",
        tests: TESTS,
        bindings: Bindings {
            session: &["Session.add_legend"],
            ffi: &["Engine.page_legend_add", "Engine.page_legend_add_native"],
            cli: &["art add legend"],
            native: &[
                "MapWindowController.addLegend",
                "LayoutWorkspaceModel.addLegend",
            ],
        },
    },
    Capability {
        id: "page.legend.get",
        version: 1,
        domain: Domain::Page,
        kind: Kind::Inspect,
        summary: "One legend: its record (frame, entries policy, columns, maximum height, heading, typography, transform, fill, page and index, page bounds) and its entries as laid out from its frame now: each entry's id (layer_id, rule_index, rule_name), layer name, label, sample kind (fill, line, marker or ramp), column, row and sample box; how many entries the policy lists, the ids that do not fit (overflow), the columns and rows used, the laid-out box in the legend's own space, and diagnostics (a colour given by SQL that a sample does not evaluate, a rule that only labels, entries that do not fit). Without its frame warning says why and the layout's fields are absent.",
        arguments: &[ART],
        result: ValueType::Json {
            schema: "art.schema.json#/$defs/LegendRecord",
        },
        availability: Availability::Implemented,
        effect: Effect::Inspect,
        prerequisites: &[Prerequisite::OpenDocument],
        cancellable: false,
        undoable: false,
        owner: "#856",
        tests: TESTS,
        bindings: Bindings {
            session: &["Session.legend_get"],
            ffi: &["Engine.page_legend_get"],
            cli: &["art get"],
            native: &["LayoutLegendInspector"],
        },
    },
    Capability {
        id: "page.legend.set",
        version: 1,
        domain: Domain::Page,
        kind: Kind::Action,
        summary: "Change a legend's frame, entries policy, columns, maximum column height, heading or typography as one undo step; its position, name and ink are art.node.set's, which refuses these fields. A legend may be moved and turned but not scaled (art.transform.apply refuses a scale): its font size and columns resize it. A frame that is not a map frame on its page, or a value out of range, is refused with nothing changed. Unchanged when nothing changes; refused while the node is locked and for a node that is not a legend.",
        arguments: &[
            ART,
            opt(
                "frame",
                ValueType::String,
                Unit::None,
                "Another map frame on the legend's page to list.",
            ),
            Parameter {
                doc: "all_rules or visible_in_frame.",
                ..POLICY
            },
            Parameter {
                doc: "1 to 6 columns.",
                ..COLUMNS
            },
            opt(
                "max_height_pt",
                ValueType::Json {
                    schema: "art.schema.json#/$defs/LengthOrNone",
                },
                Unit::Points,
                "The tallest a column may be, more than 0 and at most 57600, or null for no limit.",
            ),
            opt(
                "heading",
                ValueType::Json {
                    schema: "art.schema.json#/$defs/HeadingOrNone",
                },
                Unit::None,
                "The heading, lines separated by \\n, or null (or a blank string) for none.",
            ),
            opt(
                "font",
                ValueType::Json {
                    schema: "art.schema.json#/$defs/FontPatch",
                },
                Unit::None,
                "{family?, size_pt?, weight?, italic?}: the fields given replace the font's own.",
            ),
            Parameter {
                doc: "Where the heading sits over the entries.",
                ..ALIGN
            },
            Parameter {
                doc: "Extra advance after each character, within ±57600.",
                ..TRACKING
            },
        ],
        result: ValueType::Boolean,
        availability: Availability::Implemented,
        effect: Effect::ReversibleEdit,
        prerequisites: &[Prerequisite::OpenDocument, Prerequisite::Unlocked],
        cancellable: false,
        undoable: true,
        owner: "#856",
        tests: TESTS,
        bindings: Bindings {
            session: &["Session.set_legend"],
            ffi: &["Engine.page_legend_set", "Engine.page_legend_set_native"],
            cli: &["art set"],
            native: &["LayoutLegendInspector"],
        },
    },
    Capability {
        id: "page.legend_override.list",
        version: 1,
        domain: Domain::Page,
        kind: Kind::Inspect,
        summary: "Inspect all configured legend samples, including hidden and overflow entries, and manual edits whose source rule disappeared. Each row reports its source label, effective label, sample kind and manual state. Returns the revision required to edit.",
        arguments: &[ART],
        result: ValueType::Json {
            schema: "art.schema.json#/$defs/LegendOverridesRecord",
        },
        availability: Availability::Implemented,
        effect: Effect::Inspect,
        prerequisites: &[Prerequisite::OpenDocument],
        cancellable: false,
        undoable: false,
        owner: "#886",
        tests: OVERRIDE_TESTS,
        bindings: Bindings {
            session: &["Session.legend_overrides"],
            ffi: &["Engine.page_legend_overrides"],
            cli: &["capability invoke"],
            native: &["LayoutLegendInspector"],
        },
    },
    Capability {
        id: "page.legend_override.apply",
        version: 1,
        domain: Domain::Page,
        kind: Kind::Action,
        summary: "Edit one legend entry's label or visibility, reorder all configured entries, or explicitly reconcile one orphan by assigning it to an unedited entry or discarding it. One reversible change. A stale revision, locked legend or ambiguous target is refused.",
        arguments: &[
            ART,
            arg(
                "expected_revision",
                ValueType::Integer,
                Unit::None,
                "Map revision from page.legend_override.list.",
            ),
            arg(
                "action",
                ValueType::Json {
                    schema: "art.schema.json#/$defs/LegendOverrideAction",
                },
                Unit::None,
                "A set, reorder or reconcile operation. In set, null restores the source label. In reconcile, entry_id null discards only the named orphan.",
            ),
        ],
        result: ValueType::Boolean,
        availability: Availability::Implemented,
        effect: Effect::ReversibleEdit,
        prerequisites: &[Prerequisite::OpenDocument, Prerequisite::Unlocked],
        cancellable: false,
        undoable: true,
        owner: "#886",
        tests: OVERRIDE_TESTS,
        bindings: Bindings {
            session: &["Session.edit_legend_override"],
            ffi: &["Engine.page_legend_edit_override"],
            cli: &["capability invoke"],
            native: &["LayoutLegendInspector"],
        },
    },
];
