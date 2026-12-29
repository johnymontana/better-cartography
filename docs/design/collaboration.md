# Shared collaboration contract

> **Studio UI · milestone 20.** Use the [Studio contract](studio.md#assistance) for the replacement. This earlier reference retains its original scope and behavioral requirements.

Draft v0.1 · #700 · Grounded in #323/#330/#501/#507/#508 and the current preview/full-agent split.

## Decision paths

| Request | Path | Example |
|---|---|---|
| Clear, bounded, authorized, supported reversible edit | Execute directly through validated commands | Set selected trail stroke width to 2 pt |
| Broad/subjective change | Revision-bound proposal, inspect changes, revise/apply/discard | Make this visitor map easier to read |
| Material ambiguity | Focused clarification with relevant choices | Does “route” mean source geometry or artwork? |
| Unsupported, unavailable model, or enforced policy conflict | Explain limit and available next step | Preview build cannot acquire catalog data |
| External effect | Use applicable permission boundary | Provider request, download or file write |

COLLAB-001: Apply paths and result labels reflect actual engine/tool outcomes, not model prose. Visible changes list affected objects/fields and scope. Source data is never fabricated to fulfill a request.

COLLAB-002: Context identifies document incarnation/revision, selected IDs, view/area where relevant, units and active constraints. Display a concise human-readable summary; keep detailed values inspectable. Changes during preparation require engine revalidation; do not silently retarget.

COLLAB-003: A proposal is staged separately from the live document. Relevant manual changes invalidate or require repreview; unrelated changes survive. Up to three sequential variants follow #330. Acceptance is not permission to overwrite newer manual work.

COLLAB-004: Stop prevents future commits immediately per engine contract. It does not promise to undo already committed operations or recall external effects. Show which effects remain; offer valid Undo/revert paths. Do not hold a live History transaction open during inference or questions.

COLLAB-005: Ordinary Undo follows the native history contract. Selective revert is a new validated compensating change; conflicts with subsequent manual edits are reviewed, never blindly overwritten.

## State and recovery table

| State | User sees / can do | Exit condition |
|---|---|---|
| Ready | Document context, composer, model status | Submit supported request |
| Preparing | Plain-language activity, Stop; document editing remains available | Plan, question, dispatch or failure |
| Needs clarification | Focused question and editable answer | Clarify or cancel |
| Proposal ready | Before/after or semantic diff, scope, revise/apply/discard | Validated apply or discard |
| Stale | What changed since proposal; re-evaluate option | Repreview/revalidate, not blind apply |
| Running | Actual operation progress, Stop | Engine outcome |
| Stopping | Pending cancellation, completed effects listed | Engine acknowledges no future commit |
| Applied | Grounded change summary, normal history access | Continue/refine/undo |
| Partial / failed | Completed versus unapplied effects; actionable recovery | Explicit retry/revise/discard |
| Unavailable | Capability/model reason, manual alternative where available | Resolve prerequisite or choose supported work |

Microcopy examples: “This layer changed after the preview. Review an updated proposal.” “Stopped. Two earlier changes remain in the document.” “This operation is unavailable in this build.” Avoid “Done” until completion is established. Unknown time estimates remain unknown.

## Preview boundary

M3 Interactive Agent Preview allows only its immutable supported tool subset. It must not display working proposal/apply, catalog or full-vector flows that bypass dispatch controls. Design/prototype those future states with clear fixture labels; implement only when corresponding milestone contracts are ready. No cloud language/vision fallback. Download/model installation belongs outside inference.

## Layout comparisons

In the full assistant, ask “Try two title treatments.” Inspect the original page and both thumbnails, select A or B and review that choice's field changes. Apply commits one history entry. Revert on the fill row restores the previous colour in a new entry and leaves typography intact. If someone edited the same field after Apply, review that conflict manually.

Both treatments start at the same revision of a single page. The proposal uses `steps` for A and `alternative_steps` for B. Give each reversible property a separate step.

| Operation | Supported properties |
|---|---|
| `page.setup.set` | One of name, size, margins or bleed in `patch` |
| `art.node.set` | Name, visibility or solid fill of a text object, rectangle or path, or a text or rectangle transform |
| `art.text.set` | Font, alignment or tracking |

Lock a label in Layout to protect it. An active `pin_artwork` constraint also protects the artwork IDs in its `value` array, including descendants of pinned groups. Both treatments must pass these checks before the assistant can stage either one. Apply requires a current preview and an explicit variant. In the CLI supply `--before original.png --after a.png --alternative b.png` for the previews and add `--decision apply --variant B` to choose B.

## Review scenarios

Direct edit without a redundant confirmation; broad proposal and user correction; protected labels; relevant manual change before Apply; unrelated edit preserved; Stop mid-run; failed second operation after a first committed operation; conflict-aware revert; model unavailable; two documents including same-UUID replacement; reopen without automatic mutation resumption. Record focus/VoiceOver and evidence separately for each.
