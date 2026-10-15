# #682 checkpoint06: measured fit and proposed next experiment

The actual installed Qwen processor matches the installed tokenizer token for
token on all11 populated-map requests below and both separate clean ordinary
prefixes. These are scripted SDK/engine requests and offline processor preparation,
with no selected-model forward pass or generated-model response. Exact requests,
schema/instruction/history values, hashes, component counts and failed compile
are in [682-schema-checkpoint06.json](682-schema-checkpoint06.json).

The unchanged default allows **3584 input tokens** (4096 context minus512 reserved
output). Every captured request has an actual512-token maximum response cap.
Other actual options were not materialized in this receipt; the source authors
the cap with other initializer defaults, and the typed counter/processor helper
qualifies only its supported text/template path. No claim covers private System
framing, vision, reasoning, model quality, actual16GB or fullCI/native acceptance.

| Request | Input | Headroom |
|---|---:|---:|
| Read: initial | 3626 | -42 |
| Read: SDK read-result continuation, before plan | 3905 | -321 |
| Read: admitted plan, before answer/finish | 2820 | 764 |
| Rename: initial inspection | 3209 | 375 |
| Rename: SDK read-result continuation, before plan | 3490 | 94 |
| Rename: admitted plan, before edit | 3159 | 425 |
| Rename: SDK post-edit, before verification | 3314 | 270 |
| Rename: SDK post-verification, before finish | 3595 | -11 |
| Explicit next user run: full retained history, before read | 4522 | -938 |
| Same run: SDK read-result continuation, before plan | 4803 | -1219 |
| Same run: admitted plan, before answer/finish | 4228 | -644 |

The fresh read and internal read/rename failures are real default admission
problems. The last three rows are complete retained-prefix projections from
100000-token fake mechanism limits: they do **not** prove that the actual default
whole-turn/tool-pair compactor cannot fit. The first tokenizer-only trial at the
same source produced3909/3603 rather than3905/3595 for the two internal failures;
random real UUID/key text changes small margins. Both exact trials are retained.

The focused checkpoint passed67 executed tests with one explicit opt-in processor
skip. The opt-in9-test input suite and3-test literal-null suite then passed.
Frozen null/malformed plan fields reach the actual SDK manual decoder and bounded
refusal, optional null/omission route equally only before admission, batches and
schema windows remain fixed, real clarification restores full schema, and a
counter refusal after an actual rename retains its actual changed name/revision.
The initial failed compile is preserved: the macro requires its schema carrier
to be internal rather than private; the approved one-keyword correction changes
no fields, schema, plan state or authority. Native artifacts were byte/hash
identical to checkpoint05 and reused without a rebuild/cache copy.

## Measured components

Raw component token counts are **non-additive**. Full switch schema costs905
literal tokens; frozen phase-only schema69. The first read's literal instructions
cost465, rename458; after admission the actual plan/factual context grows those
instructions (read740, rename904). Full requests and the processor template remain
the acceptance unit; removing a component does not guarantee that many saved tokens.

The initial read domain window contains:

| Tool | Raw schema | Raw description |
|---|---:|---:|
| layer_tree_list | 62 | 42 |
| projection_crs_preview | 140 | 38 |
| layer_blend_list | 43 | 19 |
| tile_pmtiles_describe | 83 | 21 |
| view_feature_query | 352 | 67 |

The initial rename domain window contains layer_name_set(86/18),
layer_tree_list(62/42), document_info_describe(52/31),
projection_crs_set(88/31), layer_visibility_set(89/23). After the plan, the same
SDK window contains layer_name_set, layer_tree_list, asset_file_list,
document_project_get and layer_blend_list. The precise definitions per stage are
retained in the receipt. Five controls and five domain tools are exposed at
every captured stage; compacting immutable plan presentation did not change routing.

## Proposed next experiment — not implemented

Measure a smaller host-selected domain window through the existing
`PhaseRanking.domainTools(..., limit:)` seam, retaining all five controls and the
existing1–5 domain bound. A two-domain initial candidate preserves the current
rank order and keeps both rename and inspection tools in the ordinary rename
case, while avoiding some unrelated expensive read schemas. Discovery/inspect
must still reach any implemented scoped operation through an explicit next outer
generation. A lexical match or model-authored plan may help rank presentation;
neither can authorize an invocation or establish requested semantic success.

This needs one shared immutable window selection used by actual tool presentation
and the names promised by inspect/switch_phase. Keep SDK-internal window/schema
carriers fixed, no hidden per-request rewriting or effect clipping. Preserve the
existing canonical argument normalizer, grounding, frozen plan/effect reservations,
receipts, final revision, scope/policy/constraints/Stop and all tool/compute bounds.
Measure candidates before choosing a count; the raw component table predicts no
exact saving or reliable future tool-result size.

Add an actual4096/512 counter/compaction checkpoint using the installed complete
text/template counter at the shared preparation/admission seam, not a roomy fake
counter with external fit arithmetic. Reuse owned engine state and actual SDK
history; retain whole tool-call/output pairs, latest-turn integrity, constraints,
current goal/epoch, and factual committed/partial effects without old authority.
Record exactly which whole old turns leave and whether the latest necessary
evidence still fits. Test both a fitting history and an irreducibly over-budget
latest turn, with no forwarding/replay on refusal. Keep per-request checks on
every internal continuation, because outer compaction cannot fix a later SDK
request retroactively. A smaller tool window still needs actual full-stage and
processor parity measurements before any inference or qualification.

No production follow-up has been implemented and no context/reserve/routing
change is authorized by this document. #682 remains open; earlier generated-model
failures and the actual16GB gate remain unmet.
