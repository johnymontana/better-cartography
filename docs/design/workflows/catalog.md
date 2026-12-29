# CAT — Catalog discovery and acquisition

> **Studio UI · milestone 20.** Use the [Studio contract](../studio.md#catalog-and-processing) for the replacement. This earlier reference retains its original scope and behavioral requirements.

> **Native reference (v0.3):** [native concept v0.2](../../../design/native-v0.2/README.md), boards 04–06. Adoption: M4 #52/#51/#340 per the [adoption plan](../reviews/698-native-adoption-plan.md).

Draft v0.1 · #701 · Approval pending · Implementation status: not assessed.
Engineering: M4 #51 and provider/native/job children #335–#363; acceptance #58/#363.

## Goal and fixture

Prepare a visitor-map project with suitable trails and elevation. Use a permissioned bounded fixture with source metadata; the generated catalog illustration is fictional and does not establish coverage or provider eligibility. Start with an explicit document/AOI, CRS, retained-source policy and online/offline state.

## Proposed flow

1. Open Catalog without losing canvas selection. Search by place/data category or use the current area; make AOI selection explicit.
2. Inspect candidate source coverage, version/date, resolution/scale, formats, usage evidence and missing metadata. Unknown values remain unknown.
3. Ask “Find trails and elevation for this area.” Assistant proposes eligible sources with reasons; it does not invent source terms or infer availability from a pretty thumbnail.
4. User says “Keep originals and clip working copies to this extent.” Update the acquisition plan and output/source policy; show changed area, data details, estimates and required access.
5. Review relevant external permissions, then execute using shared jobs. Show preparation/download/materialization states separately.
6. Inspect actual complete/partial/empty outcomes, new layers and provenance. Preserve source snapshots according to the engineering contract.

## Requirements and recovery

CAT-001: Every proposed acquisition binds to source identity, AOI and parameters. AOI/source changes require revalidation before execution.
CAT-002: Coverage gaps, incompatible CRS and unresolved license/access details are visible before committing to a source. Provider limitations are not repaired by AI guesses.
CAT-003: Cancel does not publish incomplete staged output as a successful layer. Show retained downloads/cache effects and retry options truthfully.
CAT-004: Offline discovery distinguishes locally available data from unavailable remote results. Credential failures expose a supported reconnect path without revealing secrets.
CAT-005: Partial output requires explicit completeness information; an HTTP success is insufficient. Attribution follows source/output into the document.

## Input, persistence and review

Keyboard-accessible search/results/details/AOI controls; provide numeric/bounds alternative to dragging where qualified. Preserve search and selection when the assistant opens; announce job outcomes without interrupting typing. Save acquisition provenance and derived layers according to #51; external requests are not undone by document Undo.

Acceptance: normal acquisition; no coverage; unknown estimate; credential denial; cancel; partial result; stale area; source unavailable after plan. Map each to exact M4 child and fixture before approval. Native focus/VoiceOver and compact-layout validation remain required.

Open decision: catalog sidebar versus detail sheet. Recommend a persistent search sidebar with expanded source detail so consequential metadata remains readable; resolve in #699. Provider list and request budget are engineering contracts, not fixed by the mockup.
