# Shared collaboration and recovery — review v0.1

Design ID: COLLAB · Version: 0.1 · Date: 2026-10-15

Design status: **Draft for review.** Implementation status: **Prototype only; production integration not performed.** Design owner: #700, under #698. Reviewer: founder. Approval evidence: the founder accepted #699's shell as a basic prototype and requested continuation; this is not approval of the detailed collaboration decisions below.

## User goal and boundaries

The cartographer should move fluently between direct manipulation and local AI assistance without losing authorship, source integrity or newer manual edits. The assistant should act on clear instructions, ask a focused question when necessary, and offer inspectable alternatives for subjective design work. Repeated confirmation for a simple reversible edit makes collaboration cumbersome; silent acceptance of a broad redesign undermines control.

This package follows the workflow template in foundation PR #704 and shell direction in PR #705. Both remain separate drafts. It specifies the shared interaction rules used by catalog #701, geoprocessing #702 and vector editing #703, without completing those downstream workflows. No existing engineering issue or milestone is modified.

[Open the prototype](../../../design/collaboration-v0.1/prototype.html) by downloading the self-contained HTML. [Annotated scenario board](../../../design/collaboration-v0.1/scenarios.png) summarizes the primary paths. These are fictional scenarios and original schematic artwork, not running-app screenshots or computed geographic outputs.

## Baseline and current availability

Audited main: `309747ffff55a3fb44821b1ade03ee5d45ea2989`. Read current #323, #330, #501, #508 and `docs/m3/671-interactive-preview-scope.md`; reused the native shell source audit in #699. No running native app was inspected here.

The M3 preview supports its immutable subset of inspection and simple reversible style/view edits. It excludes proposals, catalog acquisition, full vector operations and unfinished constraint-dependent mutations. Existing active constraints with incomplete enforcement must refuse preview mutations at the shared engine boundary. The prototype deliberately shows future full-agent semantics; it does not justify exposing those controls in the preview build. Local model inference never falls back to cloud or downloads a model implicitly. External catalog requests are separate, explicit operations.

## Preconditions and fixture

Two in-memory documents, Alpine visitor map and Coastal guide, begin independently at revision 0. Each has Main trail artwork at 100% opacity, protected manual labels, protected source geography and a legend. IDs are fixture identities only. Source artwork is schematic; there is no claimed real CRS, geographic measurement, dataset license or provider coverage. Controls simulate state changes and never access files, models, credentials or network services. Reload resets the fixture.

Production context includes document incarnation (not only persisted UUID), revision, stable target IDs, relevant property versions, explicit constraints with provenance/lifetime, capability registry and model availability. User-facing context summarizes document, artwork/source distinction, selection, units and constraints; technical identifiers live in inspectable details. Human names alone must never identify a mutation target.

## Decision paths — COLLAB-001

| Condition | Behavior | Example and manual equivalent |
|---|---|---|
| Explicit, bounded, authorized, supported reversible edit | Validate and execute directly; report actual result | “Set selected trail artwork opacity to 70%.” Equivalent: Inspector opacity field |
| Broad or subjective request | Stage proposal and compare before applying | “Make this trail quieter.” Equivalent: manually experiment with style and Undo |
| Material ambiguity | Ask one focused question before preparation | “Smooth this route.” Ask artwork or source geometry; do not infer source edits |
| External effect | Apply the relevant exact-request permission boundary | Coverage search transmits AOI to a provider; disclose this separately from local inference |
| Unsupported, unavailable or constraint conflict | Explain the actual limit with a usable next step | Open model management or use manual controls; never invent successful work |

An exact numeric request is not automatically safe: target ambiguity, protected content, unsupported tools or unknown effects still block dispatch. A broad request is not permission to generate unlimited alternatives. Allow at most three live variants per document, prepared sequentially and bounded by the existing resource coordinator. The prototype offers two choices.

## Screen and interaction sequence

### A. Precise edit

1. User submits the explicit 70% opacity request. Context identifies the selected artwork and protected source content.
2. UI shows preparation and Stop; no History transaction is held open during inference.
3. Dispatch revalidates target, document incarnation, revision, policy and constraints. On success the shared command commits once and native inspector/canvas/dirty state update.
4. Result says “Set Main trail artwork opacity to 70%.” Ordinary Undo is discoverable. There is no redundant proposal confirmation.
5. If relevant state changed before dispatch, stop short of mutation and request revalidation or clarification. The fixture conservatively pauses on every revision change.

### B. Broad proposal, comparison and revision

1. User requests a quieter trail while preserving labels and source geography. Explicit constraints appear in context; model guesses do not become durable preferences.
2. Assistant prepares staged changes. Live document and ordinary undo history remain unchanged. Preparation can be stopped.
3. Proposal card presents target, base context, semantic diff and protected content. Two illustrative variants are A at 70% and B at 55%. Clicking a variant never applies it. In production both previews must come from the engine's staged project and share the same source revision.
4. User can revise the request, discard, or Apply the chosen variant. Revision replaces/reclaims staged resources according to the three-live-preview bound. Discard leaves the live document unchanged.
5. Apply revalidates the staged change set, then commits it as a coherent undoable operation. Proposal acceptance does not grant additional external permissions.

### C. Continue manual work while preparing

A manual change from 100% to 85% opacity makes the old trail proposal stale. Apply is disabled. The user can prepare a fresh proposal from 85% or keep the edit. Do not silently rebase or apply an old preview after merely replacing its revision number.

An unrelated legend rename also marks the original proposal stale. Explicit revalidation may rebuild/repreview the same scoped operation against a new revision while retaining the rename. This requires engine evidence that targets, dependencies, constraints and relevant inputs remain valid. The prototype's fixed property comparison is only an illustration; it must not become the production conflict algorithm. #501's moved-base rejection remains intact: create a newly validated staged object rather than committing the old one. Variant selection remains explicit after repreview.

### D. Stop, partial completion and selective revert

A two-operation fixture commits the first opacity change, then prepares the second. Stop blocks further commits and the UI reports that the first change remains. A simulated second-operation failure produces the same effect ledger with a failure reason. Neither outcome claims rollback.

Ordinary Undo reverses the latest document edit, even if that edit was manual. “Revert this agent change” is a distinct compensating command bound to the original operation. If current opacity still equals that operation's result, revert may restore the previous value after validation. If the user has since set 85%, show a conflict and keep 85%. Offer “Keep current value” and the normal Inspector route for a new explicit edit; do not offer a misleading force-revert shortcut. Unrelated later edits must survive selective revert. Undoing the compensating command uses ordinary history.

Production revalidation must inspect operation IDs, dependencies and relevant property history, not only value equality. A later edit that returns to the same numeric value does not by itself prove revert safety. Preserve partial effects and unknown external outcomes in the ledger.

### E. Exact external permission

The request card names the provider, request type, transmitted AOI or fields, purpose, file/network effects, destination and known cost; unknown values remain unknown. “Allow this request” and “Deny” bind to an immutable request record. Changing AOI, provider, payload or destination requires renewed authorization under the applicable policy. Denial is not model failure and does not block manual work. Credentials use the existing secure native flow; never place secrets in chat or logs. The prototype's provider is fictional and neither button performs a network request.

## State matrix — COLLAB-002 through COLLAB-006

| State | Presentation and allowed actions | Exit / recovery |
|---|---|---|
| Empty document | Explain missing target or source; offer import/discovery where supported | No fabricated data or automatic acquisition |
| Loading history | Loading state; old content not treated as current execution | Restore conversation, then validate scope |
| Ready / selected | Concise document/selection/constraints; composer available | Submit or manually edit |
| Mixed selection | Name eligible/protected targets and field compatibility | Clarify if partial application changes intent |
| Locked | Explain enforced protection; inspection remains usable | Explicit authorized constraint/lock revision |
| Invalid request/input | Inline reason with relevant units and target | Correct field or answer focused question |
| Model/capability unavailable | Specific prerequisite; manual alternative | Explicit model management or supported action |
| Offline | Local work remains available; external data operation unavailable | Retry external request explicitly when online |
| Permission denied | Request not performed; no document success claim | Revise request or abandon |
| Queued | Real queue reason; no invented percentage | Cancel queued work or wait |
| Preparing/running | Actual phase, known progress, Stop | Engine events determine next state |
| Stopping | Stop future commits according to engine contract; wait for effect accounting | Confirm cancellation/partial/unknown outcome |
| Proposal ready | Staged state and semantic diff, Apply/Revise/Discard | Validated commit or discard |
| Stale | Name changed context; disable Apply | Revalidate and repreview, or start fresh |
| Partial | Completed, failed, untouched and unknown effects distinguished | Inspect, validated revert, or prepare remaining work |
| Failed | Actionable error; retry is not automatic replay | Reconcile effects before retry |
| Canceled | State whether changes remain | Inspect completed effects or continue |
| Applied | Engine-confirmed operation and scope | Continue, ordinary Undo, selective revert |

All states are specified; the small prototype exercises only the scenarios listed in its README. Queued/history loading, same-UUID replacement, resource exhaustion, real stopping latency, unknown network outcomes and mixed selections require production evidence. “Finish simulation” is a review aid, not a proposed app control. The prototype omits a temporal Stopping state because its fixture operations are synchronous; production must expose it when acknowledgment/effect accounting is pending.

## Data, persistence and command effects

COLLAB-002: Snapshot scope binds document incarnation/revision and stable target IDs. Selection changes never retarget pending work. Switching windows leaves each job with its owner; same-UUID replacement is a new incarnation. Closing a document requires existing controlled lifecycle handling. No reopening, history selection or restoration automatically resumes a mutation.

COLLAB-003: Staging has no live document/history effects. Apply uses shared engine Commands with revalidation. Swift presents events and local inference; it must not duplicate domain policy. A newly validated preview retains unrelated edits. Discard and cancellation free staged resources. Unsupported future operations remain unavailable.

COLLAB-004: Stop immediately prevents future commits under the existing engine guarantee; already committed and external effects are reported truthfully. Disable duplicate Stop requests if cancellation is pending, but keep status visible. Never infer cancellation or rollback from a model sentence. Retrying partial work first reconciles operation IDs and effects, avoiding duplicate side effects.

COLLAB-005: Ordinary Undo, transaction Undo and selective revert have distinct labels and boundaries. Revert is a new validated compensating command and must not consume newer manual operations. The prototype tests only a single-property fixture; real dependency graphs remain #330's responsibility.

COLLAB-006: Persist confirmed constraints with scope, provenance and lifetime and preserve actual conversation/effect records using existing storage contracts. Pending proposals may be shown as historical/non-executable after reopen until revalidated and recreated with resources available. Do not persist raw credentials or claim recovered model reasoning. Save/reopen does not silently approve, resume or replay anything.

## Accessibility and input — COLLAB-007

Retain #699's native layout/focus contract and existing menu accelerators. Proposed new actions are named menu/control actions without newly assigned shortcuts until #507's collision audit. Composer Return behavior must respect multiline input and existing native conventions. Text Undo stays with the active editor; document Undo must not steal it.

Action labels contain verbs and scope; “Apply selected proposal” is distinct from “Allow this request.” Announce phase transitions, completion and conflict through a throttled accessibility status region. Do not read every token or steal focus on background completion. Explicit user Review moves focus to the proposal heading; dismissal returns it to the invoking action. Keyboard alternatives cover comparison, diff expansion, revise, apply, discard and Stop. Disabled controls expose their reason in nearby text.

At compact width the assistant uses the shared utility region; global activity remains visible when it closes. The review HTML stacks for small screens only as a reading accommodation. Native font scaling, VoiceOver, full keyboard access, focus restoration, contrast and reduced motion require native proof. There are no motion-dependent explanations or color-only state labels.

## Microcopy

- “Preparing a proposal. Your document has not changed.”
- “This trail changed after the preview. Review a new proposal.”
- “Revalidated against your current document. Your legend edit is retained.” Only after actual engine confirmation.
- “Stopped. One earlier change remains in the document.”
- “Could not confirm whether the external request completed. Check its status before retrying.”
- “Your manual edit conflicts with this revert. Nothing was changed.”
- “This operation is unavailable in this build.”
- “Local model unavailable. You can continue editing manually.”

Avoid blanket “Done,” percentages without measurable progress, success based on generated text, or “all changes undone” when an external effect cannot be recalled.

## Acceptance scenarios and engineering ownership

| ID | Given / When / Then | Existing owner | Required evidence |
|---|---|---|---|
| COLLAB-001A | Clear supported edit → send → one validated edit without redundant approval | #330, #44; preview #670 subset | Service tests and actual-model native edit |
| COLLAB-001B | Ambiguous route → request smoothing → clarify representation without mutation | #323/#330 | Duplicate-name and artwork/source cases |
| COLLAB-003A | Broad request → compare/revise/discard → live project/history unchanged | #501/#330/#508 | Byte/history assertions and real rendered previews |
| COLLAB-003B | Two variants → Apply one → exactly one coherent command group | #330/#508 | Native variant comparison and Undo |
| COLLAB-002A | Relevant manual edit → Apply old preview → refuse and preserve manual work | #323/#330/#501 | Revision conflict plus actual native editing |
| COLLAB-003C | Unrelated edit → explicit revalidation → newly staged preview retains edit | #330/#501 | Engine dependency validation, no stale replay |
| COLLAB-004A | First operation committed → Stop/fail second → truthful effect ledger, no later commit | #329/#44/#330 | Deterministic race tests plus native status |
| COLLAB-005A | Agent edit then conflicting manual edit → selective revert → preserve current value | #330/#508 | Conflict/dependency tests, native controls |
| COLLAB-005B | Compatible agent change → revert → new command; Undo restores prior result | #330 | Shared history tests |
| COLLAB-002B | Two documents or same-UUID replacement → finish old run → no cross-document mutation | #323/#329 | Native two-window and replacement evidence |
| COLLAB-006A | Pending proposal and constraints saved → reopen → retained context, no execution | #323/#554 and storage owners | Save/reopen native evidence |
| COLLAB-007A | Editor active → Undo/panel dismiss → text and document history route correctly | #507/#508 | Native responder/VoiceOver demonstration |

External permissions reuse existing controlled request/approval adapters; #701 will name provider-specific ownership. No new engineering issue is created until an approved design delta is identified. These mappings coordinate existing ownership without changing issue scope.

## Decisions and validation

Recommended defaults: direct execution for precise authorized reversible edits; proposal for subjective requests; at most three sequential variants; explicit revalidation/repreview after any stale base; conservative selective revert with no forced overwrite; effect ledger for Stop/failure. Founder owns UX acceptance; engine owners own validation feasibility and exact command/resource semantics. Native owner verifies controls/focus. Record approved version/commit in implementation PRs.

Executed DOM tests pass for direct edit without an Apply step, two variants without live mutation, stale proposals, unrelated-edit retention through explicit revalidation, partial Stop/failure, compatible and conflicting selective revert, ordinary Undo, two-document routing, focused clarification, permission denial and unavailable model/manual work. These checks exercise a fixture state machine, not the production engine. No native build, real model, network request, browser screenshot, VoiceOver or full repository CI was run. Native evidence, founder review and current-main merge gates remain outstanding. #700 remains open.
