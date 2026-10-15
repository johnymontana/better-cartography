# Complete user-journey UX coverage audit

Date: 2026-10-15. Tracker #698. Read with ../baseline.md.
Scope: required supported 1.0 journeys, plus truthful preview/beta boundaries.
Sources: PLAN.md at `b8010812e2c3680884c518378902b9b0b9d91082`; live open issue bodies retrieved this turn; pinned package specifications; earlier M1/M2 and native-readiness evidence.

This is a requirements/design audit, not a fresh functional or native test. “Detailed” means a design describes an interaction, not that the app implements it. “Partial” means engineering behavior has owners but the reviewed UX package does not show the complete journey. No numerical completion percentage is justified by screen counts.

## Finding

The engineering roadmap is substantially broader than the five design prototypes. Onboarding, offline help, accessibility, recovery, print, commercial access and beta research already have explicit owners and many concrete acceptance conditions. The highest-value remaining work is joining those contracts into understandable screen sequences. Creating duplicate implementation issues would obscure ownership.

## Journey coverage matrix

| ID / user outcome | Product reference and existing owners | Reviewed design coverage | Remaining design work / priority |
|---|---|---|---|
| J01 Discover product, understand availability, get alpha | PLAN §7; #650/#653/#654/#656, #80 | Website work exists separately; current download journey not revalidated here | Align versioned capability/requirements copy with actual build; separate interest signup from download eligibility. P1 before beta access expansion. |
| J02 First launch → useful map without AI | §3.8; #76/#394/#395 | Partial: shell empty state, no complete welcome/sample walkthrough in reviewed packages | Welcome/Open/New/sample/manual-first sequence, skipped/interrupted setup and first export. P0 design packet. |
| J03 Install/select/repair local model | §3.7; #76/#394, #607/#608/#559 | Partial: unavailable/model-management handoffs | Explain download size/resources/license, cancellation and ready-for-use versus downloaded; recovery without blocking manual work. P0 with J02. |
| J04 Open/import local data with correct meaning | §§3.1/3.10; #433–#438, #431 | Partial: catalog handles remote acquisition; local intake has detailed engineering contracts | Sublayer/schema/CRS/units/loss-review sequence, tables vs geographic data vs artwork, missing sidecars and cancel. P1. |
| J05 Discover/acquire remote data | §3.1; #52/#51/#336/#338/#57 | Detailed CAT-01–07 and integrated scenario | Provider credential handoff, side-by-side comparison and actual native fit remain; fictional estimates must not ship. P1 refinement under #701. |
| J06 Inspect attributes, join and classify | §§3.1–3.2; #505/#434/#439/#440/#441 | Partial: processing recipe/table, no complete thematic workbench | Join diagnostics → normalization → histogram/breaks/nulls → linked legend; reversible previews. P1 finishing packet. |
| J07 Create and refine relief | §3.4; #36/#40 historical v1; #317/#318/#479 v2 | Existing native evidence; reviewed shell only embeds terrain summary | Audit existing editor before redesign. Retouch/source-change screens, coordinate/physical-scale explanations and failure recovery. P1 as v2 work approaches. |
| J08 Prepare/analyze geography | §3.10; #431/#432/#442–#445/#450/#451 | Detailed GEO recipe example; other operation-specific screens partial | Shared input scope/units/validity/result review, raster options and actionable empty results; retain finite supported tools. P1 under #702. |
| J09 Author original vectors and refine representations | §3.5; #63/#62/#367–#371 | Detailed VEC scenario with bounded curve/appearance editing | Broader selection/isolation/transform/mask tools need native task checks; do not conflate with geographic edits. P1 under #703. |
| J10 Edit geographic features | §3.10; #446/#447 | Boundary specified; no full vertex/shared-boundary/conflict flow | Explicit editable fork, geographic mode, topology feedback and split/merge review. P1 before M5.5 native work. |
| J11 Set type and repair labels | §§3.3/3.5; #65/#372/#373/#449/#327 | Partial: protected labels/typography mentioned, full text editing absent | Label vs artwork text, IME/range editing, font substitution/overset, unplaced-label navigation and protected-label repair. P0 finishing packet. |
| J12 Compose pages, insets and furniture | §3.5; #59/#60/#61/#377–#379/#171 | Partial: legend protected in fixtures, no full page authoring | Frame selection vs map-content movement, units/scale, page navigation, legend overrides, inset and attribution. P0 finishing packet. |
| J13 Proof/preflight/export deliverable | §3.6; #67/#380–#383/#452/#455 | Partial: workflow destination, not detailed production screens | Preset → diagnostics → locate/repair → snapshot → output result; distinguish visual, geographic and PDF/X claims. P0 finishing packet. |
| J14 Save/reopen, recover and move a project | §3.8; #374/#390/#396/#293 | Integrated simulation covers only in-memory restore; native baseline separate | Saved copy vs portable package, missing/changed assets, low disk, newer format, crash recovery and exact retained work. P0 lifecycle packet. |
| J15 Refresh sources while preserving design | §§1/3.1; #318/#359/#360/#432/#62 | Integrated retained-snapshot/rerun example; full source-maintenance flow partial | Source inspector, offline completeness, base/local/incoming conflict queue and unresolved overrides across layers. P0 lifecycle packet. |
| J16 Reuse styles/templates; atlas/batch production | §3.5; #370/#385/#386/#387/#453/#454 | No complete workflow in reviewed prototypes | Binding/instance distinctions, page manifest, stable keys and failed-item recovery. P2 before Studio production UI. |
| J17 Collaborate with local agent | §3.7; #323/#330/#501/#508/#507/#691 | Detailed shared and integrated designs | Resolve Escape contract; actual model/focus/native validation; distinguish current capabilities from future fixture actions. P0 coordination, not another prototype. |
| J18 Navigate/access core operations | §3.8; #155/#402/#507/#726/#727 | Shared guidance and shell scenarios | Semantic canvas alternative, whole-app focus inventory and task-based assistive testing. P0 across new packets. |
| J19 Updates, offline/expired access, purchase/restore | §7; #398/#395/#411/#410 | Engineering contracts detailed; complete visual sequence absent | Unsaved-work update deferral, paid-awaiting-access, offline grant and expired read/export. P2 before M6/M7 UI; no new pricing decision. |
| J20 Learn, report a problem and get help | §§6–7; #394/#74/#399/#400/#77 | Partial: error/help references | Contextual help and privacy-preserving diagnostic preview/export; no project attachment required. P1 beta packet. |

Priority P0 means next design attention, not a new release gate or milestone priority override. P1 follows within the responsible feature work; P2 can wait until its UI is approaching implementation.

## Three bounded design packets to do next

### A. First-use and beta experience — first

Proposed design coordination: #698, with #76/#394/#395/#399 as implementation owners. No replacement onboarding issue.

Deliver a small flow and state specification: Welcome → sample/local file/blank choice → optional model setup → first meaningful manual edit → save/reopen → first usable export → feedback. Use one licensed sample and a no-model route. An early preview must use only its real supported outputs; the full M6 guided relief/PDF workflow remains #76's contract.

Include interrupted download, unavailable model, denied file access, no network, missing resource and failed first export. Explain what remains usable and provide one clear next action. Decide how to return to setup later without starting a second installer. Keep trial/diagnostic consent separate.

Acceptance for design: a reader can complete the manual-first path, identify current capabilities and recover from each named interruption without an explanation from the author. Validate with participants; a checklist alone is insufficient.

### B. Cartographic finishing — second

Proposed coordination: #698/#703, retaining #61/#373/#449/#382/#383 ownership. One destination-map task is enough to expose the major interaction seams.

Sequence: refine a source-linked label → add/edit a title → resolve a font/overflow problem → compose main frame/inset → add legend/scale/credit → inspect preflight → fix one targeted issue → export. Specify frame-move versus map-content navigation, selection breadcrumbs, typography modes, inherited versus local legend/style values, and keyboard access.

Use reusable native inspector/dialog patterns. Do not redraw every property panel before validating the task. Include a deliberately broken fixture and user-visible diagnosis; a beautiful completed poster alone cannot demonstrate production UX.

### C. Document and source recovery — third

Proposed coordination: #698/#701; existing #318/#360/#374/#396/#432 owners remain.

Sequence: reopen a project with a missing linked asset → inspect last usable content → relink without losing placement → prepare source refresh → resolve one ambiguous identity → preserve protected work → save a portable copy → reopen offline. Also specify low disk and unsupported future version. Distinguish source replacement, refresh, rerun and application/document migration.

The integrated prototype already demonstrates retained input versions. Extend only missing recovery decisions rather than rebuilding the successful acquisition/processing chain.

## Risks and design debt to track

1. Generic “AI progress” can hide the difference between generation, document commands and independent output jobs. Reuse truthful stage/effect language, not a new cancellation engine.
2. Source/representation/artwork/label/frame distinctions are technically sound but may confuse users. Test users' predicted effects before an action.
3. The current native question accessibility problem belongs to #507. The whole-app inventory belongs to #402. New layouts must preserve these responsibilities.
4. #507 and #726 differ on Escape. Resolve the command-bar-specific rule before implementing it; keep editor dismissal and explicit Stop unambiguous.
5. “First usable export” must match the build's actual capability and format matrix. Sample completion is not real-data activation and prototype success is not one-tool replacement evidence.
6. Detailed requirements do not establish understandable screens. Conversely, absent mockups do not mean absent engineering requirements. Keep both status dimensions.
7. Live issue scope can change independently from main/PLAN. Recheck owners before handing a packet to an agent; this audit records observed ownership, not a frozen milestone assignment.

## Usability validation and stopping rule

Use the accompanying five-participant formative study plan. Test current available prototype tasks now; first-use and finishing tasks become eligible only when their bounded flows exist. Do not recruit a duplicate mandatory beta cohort or treat these sessions as #76/#77/#391 release evidence.

After each packet, fix observed blockers and update the decision register. Design work is sufficiently specified when the bounded implementation has clear behavior and remaining questions are testable during native development. Do not require a polished screen for every future state before implementation can proceed.

No milestone, engineering issue body, production source, dependency, release threshold or detailed package approval was changed by this audit.
