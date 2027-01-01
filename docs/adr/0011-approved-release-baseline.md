# 0011. Approved business plan and release baseline

Status: accepted (records owner-approved business and milestone scope)
Date: 2026-10-12

## Context

PLAN.md v0.4 predates the revised business plan and detailed M2–M7, M5.5 and
Post-1.0 specifications. It retains a 2–3-developer schedule, opt-in cloud
inference, print features deferred past launch and a smaller agent acceptance
suite. Those assumptions conflict with approved implementation contracts.

The business plan also includes a high-level architecture sketch. It is not an
instruction to replace the established Rust/Swift, DuckDB and shared rendering
architecture or accepted persistence/terrain decisions. This record reconciles
product scope and release qualification while preserving those foundations.

## Decision

1. **Product and operating model.** A single founder/developer supported by coding
   agents builds a complete Mac-native vector editor and cartography application.
   Supported launch workflows must finish without Illustrator or an unplanned
   QGIS preparation step. This does not promise universal QGIS algorithm parity
   or lossless import of every historical Illustrator document. The 18–24-month
   business planning range is unvalidated; no milestone due date is changed.
2. **Local collaborative agent.** Amend ADR 0004: v1/1.0 has no cloud inference
   or remote fallback. Qualify actual local text/tool and visual profiles. Every
   implemented capability/parameter family receives typed access and deterministic
   tests; context profiles may expose bounded subsets. Short revision-checked
   commits replace transactions spanning inference or approval waits. M3 [#50](https://github.com/johnymontana/better-cartography/issues/50) owns
   at least 100 tasks, at least 95% correctness on each of three real-model runs,
   production execution and separate critical integrity/privacy suites. Later
   milestones extend this same registry and evidence.
3. **Required terrain, optional neural research.** Amend ADR 0005: algorithmic
   terrain is required; neural issues are deferred to milestone 10 by the M2 [#40](https://github.com/johnymontana/better-cartography/issues/40)
   owner disposition. Resumption needs owner election, licensed data and bounded
   budget; no automatic training, customer-data reuse or paid compute follows.
4. **Complete authoring and professional output.** M5 owns native vector/type/
   layout, appearances, source-linked overrides, production color including
   CMYK/spot/ICC/overprint/proof, and PDF/X qualification. [#365](https://github.com/johnymontana/better-cartography/issues/365) resolves the editor
   coverage matrix; [#390](https://github.com/johnymontana/better-cartography/issues/390)/[#391](https://github.com/johnymontana/better-cartography/issues/391) require technical, customer and print-shop evidence.
   Both tiers include complete core authoring/output. Studio adds atlas/batch and
   reusable production workflows. Advanced feature names are not claims of
   implementation or qualification.
5. **M5.5 is required launch scope.** [#430](https://github.com/johnymontana/better-cartography/issues/430)–[#458](https://github.com/johnymontana/better-cartography/issues/458) specify qualified local formats,
   thematic design, geographic editing, bounded geoprocessing and measurements,
   coverage-safe generalization, derived lineage, cartographic geometry handling,
   profiles, indexes and bounded geographic PDF. [#458](https://github.com/johnymontana/better-cartography/issues/458) is the acceptance index.
   The launch geographic-PDF subset is owned by [#455](https://github.com/johnymontana/better-cartography/issues/455); [#85](https://github.com/johnymontana/better-cartography/issues/85) remains broader
   Post-1.0 context. Advanced GIS analysis, cloud services and enterprise editing
   are not implied by the new milestone.
6. **Sequence and evidence.** Preserve M0 → M1 → M2 → M3 → M4 → M5 → M5.5 → M6 → M7.
   Technical feature completion precedes broad beta. M6 [#78](https://github.com/johnymontana/better-cartography/issues/78) permits controlled
   candidates to gather M5 [#391](https://github.com/johnymontana/better-cartography/issues/391) human/print evidence, also consumed by M5.5 [#457](https://github.com/johnymontana/better-cartography/issues/457).
   Keep those acceptance gates open until evidence exists; all required gates
   precede commercial promotion. This is not permission to skip implementation
   dependencies. Existing performance obligations remain; additional business
   targets supplement rather than silently weaken them.
7. **Commercial contract.** Amend ADR 0008 with M7 [#407](https://github.com/johnymontana/better-cartography/issues/407): standard Stripe Payments/
   Billing, hosted Checkout/Customer Portal, own business merchant-of-record
   responsibility, no Connect or Managed Payments. Pro USD 149 and Studio USD 299
   annually per named seat; 1–10 same-tier seats and two Macs per named user.
   M6 [#395](https://github.com/johnymontana/better-cartography/issues/395) owns signed offline verification and the no-card local trial; M7 owns
   paid fulfillment/lifecycle. Thirty-day paid renewal grace, no mandatory
   heartbeat, and free expired existing-document read/individual export preserve
   customer access. Confirmed payment, not a redirect or bank payout, gates
   fulfillment. [#407](https://github.com/johnymontana/better-cartography/issues/407) remains the detailed authority for changes/refunds/markets.
8. **Post-1.0 is discovery, not a delivery promise.** [#420](https://github.com/johnymontana/better-cartography/issues/420) owns candidate selection,
   timeboxes, capacity and evidence. App Store, extensions, iPad and advanced
   workflows are conditional candidates. Scope promoted into M5/M5.5 cannot be
   deferred by older backlog descriptions.

PLAN.md sections 1–10 and existing subsection numbers remain stable for issue
references; section 3.10 adds M5.5. The plan states required behavior, while status
documents, exact artifacts and accepted evidence establish implementation status.
New owner decisions should update the relevant specification, this plan and ADRs
as needed; a rewritten summary must not silently change an issue contract.

## Amendment — Terrain v1/v2 sequence, 2026-10-12

The owner-approved revised [M2 #40](https://github.com/johnymontana/better-cartography/issues/40)
and [documentation handoff #480](https://github.com/johnymontana/better-cartography/issues/480)
supersede only the terrain scheduling/acceptance boundary in decisions 3 and 6 above.
The original decision text remains history; no architecture rewrite or release approval
follows from this amendment.

- Required order is **M2 Terrain v1 → M3 Agents v1 → M3.5 Terrain v2 → M4**, then the
  existing M5 → M5.5 → M6 → M7 sequence. Milestone IDs are not execution order.
- M2 v1 retains supported local/managed DEM relief, native editing, contours/classes,
  vector composition, reliable persistence and georeferenced output. #476 retains
  local-input cold/offline integrity and actionable missing/changed-input refusal;
  #320 retains baseline memory/cancellation, integrity and measured latency gates.
  #40 requires the actual <300-second basic cartographer workflow and visual sanity
  checks, without claiming Eduard equivalence.
- Required retouch #317, source refresh/relink/automated offline preparation #318,
  new agent coverage #477, expanded qualification #478 and full two-cartographer
  matched Eduard acceptance #479 transfer to
  [milestone 12](https://github.com/johnymontana/better-cartography/milestone/12).
  They remain open pre-1.0 obligations, to finish after M3 and before M4; they do not
  block v1. #318 supplies M4's source-refresh interface without implementing its catalog.
- Older M3 #328/#50 “required M2” wording now means revised #40. All shipped nodes,
  parameters, masks/ramps, contours/classes, presets, local-source inspection,
  progress/cancel and supported outputs need agent coverage. #477 owns the new v2
  retouch/refresh/preparation operations and scenarios. Unavailable capabilities are
  reported unavailable. The 100%-implemented coverage, local-only inference,
  collaborative/critical suites and actual-model thresholds in decision 2 are unchanged.
- The October 11 optional-neural disposition is unchanged. Milestone 10 is not a
  dependency of v1, M3 or required v2 and resumes only by explicit owner election.
- Exact-current-base CI, native acceptance, signing/distribution and later release
  conditions remain. No broad 16-GB/performance, retouch, automatic refresh/offline
  preparation, or Eduard-equivalence claim belongs to an unqualified v1 preview.

[The M2 handoff](../m2-status.md) records actual evidence, pending work and exact
proposed #328/#50 wording. This documentation change edits neither those M3 issues
nor their model/resource requirements and authorizes no production-code restart.

## Alternatives considered

- Only add a milestone row: leaves contradictory agent, pricing, staffing and
  print requirements elsewhere in the plan.
- Keep the original plan normative until launch: makes coding-agent handoff
  depend on discovering and resolving contradictory instructions.
- Redesign architecture to match a business-plan sketch: introduces an unapproved
  migration unrelated to the approved product scope.
- Rewrite historical ADRs without amendments: loses the rationale and measured
  spike evidence behind earlier decisions.

## Consequences

- Coding agents have one reconciled product baseline with links to detailed
  milestone acceptance contracts. Current engineering instructions remain in
  AGENTS.md and the execution/status documents.
- ADRs 0004, 0005 and 0008 retain history with explicit current amendments. ADRs
  0001–0003, 0006–0007 and terrain ADRs 0009–0010 remain architecturally applicable.
- Full 1.0 claims require actual one-tool, local-agent, format, print, hardware,
  trust and commercial evidence. Detailed issues and closed implementation tasks
  alone cannot establish that result.
- This is a documentation reconciliation. It does not change issues, milestones,
  due dates, production code, provider accounts or release state. It contributes
  to [#408](https://github.com/johnymontana/better-cartography/issues/408)'s plan/ADR reconciliation but does not complete its broader claims,
  website/help and artifact audit obligations.

## Sources

- Cartography-Business-Plan.docx, revised business plan dated October 10, 2026.
- M2 [#40](https://github.com/johnymontana/better-cartography/issues/40); M3 [#50](https://github.com/johnymontana/better-cartography/issues/50); M4 [#58](https://github.com/johnymontana/better-cartography/issues/58); M5 [#68](https://github.com/johnymontana/better-cartography/issues/68)/[#365](https://github.com/johnymontana/better-cartography/issues/365)/[#390](https://github.com/johnymontana/better-cartography/issues/390)/[#391](https://github.com/johnymontana/better-cartography/issues/391); M5.5 [#430](https://github.com/johnymontana/better-cartography/issues/430)/[#458](https://github.com/johnymontana/better-cartography/issues/458);
  M6 [#78](https://github.com/johnymontana/better-cartography/issues/78)/[#393](https://github.com/johnymontana/better-cartography/issues/393)/[#395](https://github.com/johnymontana/better-cartography/issues/395)/[#405](https://github.com/johnymontana/better-cartography/issues/405); M7 [#82](https://github.com/johnymontana/better-cartography/issues/82)/[#407](https://github.com/johnymontana/better-cartography/issues/407)/[#408](https://github.com/johnymontana/better-cartography/issues/408); Post-1.0 [#420](https://github.com/johnymontana/better-cartography/issues/420).
- [PLAN.md](../../PLAN.md), [AGENTS.md](../../AGENTS.md), and accepted terrain
  [ADR 0010](0010-derived-terrain-vectors.md).

## Amendment — 2026-10-16 (owner): sequence after M3.1

The required order becomes **M3.1 → M4 → M5 → M3.5 Terrain v2 → M5.5 → M6 → M7**. Terrain
v2 (milestone 12: #317, #477, #478, #479) moves after M5. #318 moves into M4 because M4's
source refresh #360 and acceptance #58 build on its refresh and relink interface. Terrain
v2 remains a required pre-1.0 obligation; no requirement is waived. Beta 0.5 is a feedback
milestone and gates no milestone. The earlier amendment text above remains history.

## Amendment — 2026-12-31 (owner): iOS apps as an independent milestone

Decision 8 keeps iPad among the conditional Post-1.0 candidates governed by #420. By owner
direction of 2026-12-31 ([ADR 0019](0019-iphone-reader-and-ipad-authoring.md)) iPad leaves
that list: an iPad authoring app and a free Reader for published maps, for iPhone and iPad, are
[milestone 22](https://github.com/johnymontana/better-cartography/milestone/22) (index #1500).
The milestone runs independently of the feature sequence (the owner revision of 2026-12-28 in
PLAN.md section 5), whose order is unchanged: no gate in it waits on the milestone, and the
milestone waives none. The owner waived the #420 admission gates for these apps on the same
day. That is an owner decision, not validation evidence, and #420 still governs the other
candidates. #86 (iPad discovery) is superseded by the milestone; its document-safety tasks are
carried into slices. PLAN.md gains section 3.11 and keeps its existing section numbers.
Decision 7 is not changed by inference: the Reader is free, and iPad pricing is an open owner
decision. The text above remains history.

