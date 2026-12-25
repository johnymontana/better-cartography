# M5 Illustration and layout — execution status

**2026-12-25 checkpoint · M5 is the active milestone.** On 2026-10-25 the owner re-sliced
[milestone 6](https://github.com/johnymontana/better-cartography/milestone/6) into 79
"A tester can …" issues, #837–#915, labelled `m5-slice`; the original M5 issues are their
parents, labelled `type:epic`, and the loop picks slices only. At `7fc18747`, **64 slices are closed
and 15 remain open**. The open count includes #913, implemented in #1025 with a second-account
offline test still outstanding. The plan and the owner's decisions
D-1 to D-8 are recorded on the acceptance epic
[#68](https://github.com/johnymontana/better-cartography/issues/68). Read
[AGENTS.md](../AGENTS.md) and [the M1 handoff](m1-status.md) first; the coordinate contract
is [ADR 0015](adr/0015-page-and-artwork-coordinates.md).

M3.1 and M4 are implemented and wait only for their owner acceptance epics #50 and #58
([M3.1](m3.1-status.md), [M4](m4-status.md)). After M5 come M5.1 Studio production,
M3.5 Terrain v2, M5.5, M6 and M7. Milestone 18, "Map 1 - Fire tower viewshed reference
map" (23 open tasks and their parent at this checkpoint), exists; the owner has not placed it in the sequence.

## Owner decisions (2026-10-25, on #68)

| | Decision |
|---|---|
| D-1 | Colour management with Little CMS 2; bundle only redistributable ICC profiles; user ICC import in M5. |
| D-2 | PDF/X-4 validation with callas pdfToolbox on the owner's Mac; veraPDF for structural checks in CI. |
| D-3 | Synthetic fixtures and open-licence fonts in the repository; the real corpus fetched from an owner location by `testdata/fetch.sh`. |
| D-4 | The PDF writer is the `pdf-writer` crate (with `subsetter`), not Skia's PDF backend. |
| D-5 | #384–#387 (PDF/EPS/AI migration, templates, atlas, batch revisions) moved to M5.1 Studio production. |
| D-6 | Concept boards 18 to 23 (`design/native-v0.2/boards/18-layout.jpg` to `23-export.jpg`) are the design reference; deviations are noted per pull request. |
| D-7 | The Layout workspace is off by default in Release builds until #849; since #849 merged it is on unless the tester turns off Settings › Show Layout workspace (always on in Debug). |
| D-8 | Four implementer lanes when more than 140 GB is free (superseded by the scheduler's control file, below). |

## Closed slices (64)

| Area | Slices |
|---|---|
| Pages and the Layout workspace | #837 #838 #839 #841 #843 #846 #849 #855, #869 guides and snapping, #878 page management |
| Map frames | #844 #847 #850 #852 #859 #895, #898 rotated GeoTIFF |
| Map furniture | #853 scale bar, #856 legend, #865 north arrow, #872 graticules and grids, #884 attribution block, #881 grid labels, #886 legend overrides |
| Vector artwork | #842 #858 #861 #866 #873 #879 #889 #907, #877 gradients and patterns, #894 advanced strokes |
| Text and fonts | #845 #851 #862 #867, #864 text editing, #870 typography inspector |
| Colour | #854 CMYK and spot fills, #860 document colour profiles |
| Masks, effects and images | #874 placed images, #882 opacity and luminance masks, #885 drop shadow and blur, #891 glows and inner shadow, #897 knockouts |
| Source-linked edits | #876 feature overrides, #883 refresh with override conflicts, #902 representation geometry, #904 direct anchors |
| Export | #840 page PNG/SVG, #848 PDF, #857 PDF text, #863 multipage PDF with layers, #868 process and Separation colour, #875 transparency, gradients and patterns, #899 PDF/X-4 output intent and page boxes, #901 the app's page export sheet, #893 preflight, #896 native findings and remedies, #900 PDF compositing, #903 reviewed export |
| Assistant | #911 page and selection context grounded in object IDs |

Each merged slice has a `changelog.d/` entry; the issue and its pull request carry the click
path.

## What remains

### Open slices (15)

| Issue | Slice |
|---|---|
| #871 | A tester can draw rectangles, ellipses, polygons, stars and lines with shape tools |
| #880 | A tester can manage document swatches including spots and update every use at once |
| #887 | A tester can see the main frame's live footprint on the locator frame |
| #888 | A tester can turn on Proof Colors for a CMYK profile and see that colour values are unchanged |
| #890 | A tester can make a symbol from artwork, place instances on several pages and edit them all at once |
| #892 | A tester can hide individual plates and preview overprint on the page |
| #905 | A tester can freeze a live layer into editable artwork from the CLI |
| #906 | A tester can freeze a layer to artwork from the app after reading the scope and loss report |
| #908 | A tester can copy, cut, paste and paste in place artwork within a document |
| #909 | A tester can import SVG text, masks and patterns as editable objects |
| #910 | A tester can copy artwork from one document and paste it into another with its assets |
| #912 | A tester can ask for two layout variants and apply one while pinned labels stay put |
| #913 | A tester can relink a missing or changed image and Save As a portable package |
| #914 | The owner can see independent PDF/X-4 validation reports for the fixture corpus |
| #915 | A tester can run the deterministic M5 agent task suite headlessly |

### Development order

Fix save integrity (#1043), rotated grids (#1044) and grid profile conversion (#1045).
Use #1046 for an opt-in launch and export check on a hosted Mac. For the next features,
run these independent checks alongside the work on the remaining tools.

- Verify canvas-only proofing (#888) before plate visibility and overprint (#892).
  Compare exported bytes and independently rendered plates. Prepare the #914 corpus in parallel.
- Freeze live layers from the CLI (#905) before adding the native loss preview (#906).
  Keep source geometry and editable artwork separate through refresh and Undo.
- Start with same-document paste (#908). Include symbol instances (#890) when verifying
  cross-document transfers (#910).
- Exercise deterministic assistant tasks and negative controls (#915). Record real-model
  qualification separately.

### Human-gated and acceptance issues

- [#913](https://github.com/johnymontana/better-cartography/issues/913) still needs an
  offline open and export in a second account. The originating account passed.

- [#914](https://github.com/johnymontana/better-cartography/issues/914) is a slice, but its
  acceptance is independent PDF/X-4 validation reports from the owner-chosen validator (D-2),
  which only the owner's Mac has.
- [#390](https://github.com/johnymontana/better-cartography/issues/390) integrated
  qualification (persistence, refresh, fidelity, recovery, performance) depends on the slice
  list and precedes customer acceptance.
- [#391](https://github.com/johnymontana/better-cartography/issues/391) one-tool customer
  and print-shop acceptance evidence needs real customers and a print shop; PLAN §5 allows a
  controlled M6 artifact to collect it.
- [#68](https://github.com/johnymontana/better-cartography/issues/68) is the M5 acceptance
  epic. It requires both #390 and #391. Parent epics are excluded from the implementation queue.

## Retained limitations

Findings posted on triage issue [#731](https://github.com/johnymontana/better-cartography/issues/731)
since 2026-10-30 that touch M5. Check the linked issues for the current disposition.

- **Artwork size (#1043)** — an SVG import of about 40,000 small paths succeeds in the session, but the
  package then cannot be saved ("project metadata exceeds 32 MiB") until Undo (#974).
- **Text:** path text takes no style runs, leading, paragraph spacing or indent yet (#982).
  Text with style runs is drawn as segments, so the font report and `art.text_outline.add`
  may skip styled text (#862 against #867).
- **Colour (#1045)** — frame grid stroke paints are not converted by a document colour-profile
  convert or assign, so a CMYK grid keeps its old values (#983).
- **Rotation (#1044)** — a turned view (#895) misplaces grid lines, ticks and labels.
  Check projected grids and graticules at 0°, 30° and 90°.
- **Layout app:** the image inspector's Crop Image button can enter crop mode while the pen
  tool is chosen, and the crop handles then cannot be dragged (#948).
- **Assistant routing:** the `feature.override.*` rows are listed under the control phase,
  not the style phase; which phase they belong to is an owner decision (#954).
- **Conformance table:** #976 and #958 each added `page`/`art` rows and merged green side by
  side, which turned main red until the rows were added to `context_page_tests.rs`'s
  `TABLE`. AGENTS.md now carries the rule.
- **Load flakes:** app tests with 10–20 s `eventually` deadlines (`NativeAgentChatTests`,
  now 40 s after #968; `AgentSkillNativeTests`; `ControlledTerrainJobRuntimeTests`) and
  `JobBridgeRetirementTests` timed out or failed under load and passed when run alone.

## Merge policy in force

AGENTS.md is canonical; [the roadmap scripts README](../scripts/roadmap/README.md) documents
the M5 scheduler. In short:

- Slices run through `scripts/roadmap/m5-scheduler.js`, which runs `m4-round.js` per slice
  (implement, one correctness review, fix) and adds the `approved` label when no must-fix
  finding remains. Its control file `.claude/plans/m5-control.json` sets slots, pause and the
  load ceiling without a restart.
- `approved` starts the `ci.yml` gate on standard GitHub-hosted runners. `ci-fast.yml` gives
  independent Linux feedback. `scripts/merge-queue.sh` merges green pull requests oldest
  first. Newer slices wait while the oldest approved slice's CI is pending, or for up to
  90 minutes while it is `ci-failed` and being repaired. Tooling and documentation pull
  requests neither wait nor hold.
- A red run on a pull request that merges cleanly has its failed jobs re-run once and its
  `ci-failed` label removed before any repair. Repairs of approved pull requests merge main
  and the heads of older approved slice pull requests (the train) into the branch; they never
  rebase or force-push.
- `scripts/local-ci.sh` is the fallback, or the way to test a batch together before it merges.
  On 2026-11-01 nine approved slice pull requests (#973, #974, #977, #980, #982, #983, #985,
  #986, #987) were tested in one local-CI train and merged by hand in the receipt's order,
  with main's tree checked against its `LOCAL CI tree`.
