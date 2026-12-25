# M5 Illustration and layout — execution status

**2026-11-01 checkpoint: M5 is the active milestone.** On 2026-10-25 the owner re-sliced
[milestone 6](https://github.com/johnymontana/better-cartography/milestone/6) into 79
"A tester can …" issues, #837–#915, labelled `m5-slice`; the original M5 issues are their
parents, labelled `type:epic`, and the loop picks slices only. On 2026-11-01 (main
`529515c4`) **47 slices are merged and 32 are open.** The plan and the owner's decisions
D-1 to D-8 are recorded on the acceptance epic
[#68](https://github.com/johnymontana/better-cartography/issues/68). Read
[AGENTS.md](../AGENTS.md) and [the M1 handoff](m1-status.md) first; the coordinate contract
is [ADR 0015](adr/0015-page-and-artwork-coordinates.md).

M3.1 and M4 are implemented and wait only for their owner acceptance epics #50 and #58
([M3.1](m3.1-status.md), [M4](m4-status.md)). After M5 come M5.1 Studio production,
M3.5 Terrain v2, M5.5, M6 and M7. Milestone 18, "Map 1 - Fire tower viewshed reference
map" (27 open issues on 2026-11-01), exists; the owner has not placed it in the sequence.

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

## What has merged (47 slices)

| Area | Slices |
|---|---|
| Pages and the Layout workspace | #837 #838 #839 #841 #843 #846 #849 #855 |
| Map frames | #844 #847 #850 #852 #859 #895 |
| Map furniture | #853 scale bar, #856 legend, #865 north arrow, #872 graticules and grids, #884 attribution block |
| Vector artwork | #842 #858 #861 #866 #873 #879 #889 #907 |
| Text and fonts | #845 #851 #862 #867 |
| Colour | #854 CMYK and spot fills, #860 document colour profiles |
| Masks, effects and images | #874 placed images, #882 opacity and luminance masks, #885 drop shadow and blur |
| Source-linked edits | #876 feature overrides, #883 refresh with override conflicts |
| Export | #840 page PNG/SVG, #848 PDF, #857 PDF text, #863 multipage PDF with layers, #868 process and Separation colour, #875 transparency, gradients and patterns, #899 PDF/X-4 output intent and page boxes, #901 the app's page export sheet |
| Assistant | #911 page and selection context grounded in object IDs |

Each merged slice has a `changelog.d/` entry; the issue and its pull request carry the click
path.

## What remains

### Open slices (32)

| Issue | Slice |
|---|---|
| #864 | A tester can click with the text tool, type a title and edit it on the page, including IME |
| #869 | A tester can drag guides from the rulers and snap items to guides, grid and other items |
| #870 | A tester can format selected text in a typography inspector and apply named styles |
| #871 | A tester can draw rectangles, ellipses, polygons, stars and lines with shape tools |
| #877 | A tester can edit linear and radial gradients and pattern fills in the appearance inspector |
| #878 | A tester can duplicate, reorder and delete pages without breaking frame links |
| #880 | A tester can manage document swatches including spots and update every use at once |
| #881 | A tester can label grid and graticule lines at the frame edges |
| #886 | A tester can rename, reorder and hide legend entries and keep those edits through style changes |
| #887 | A tester can see the main frame's live footprint on the locator frame |
| #888 | A tester can turn on Proof Colors for a CMYK profile and see that colour values are unchanged |
| #890 | A tester can make a symbol from artwork, place instances on several pages and edit them all at once |
| #891 | A tester can add inner shadow, outer glow and inner glow effects |
| #892 | A tester can hide individual plates and preview overprint on the page |
| #893 | A tester can run preflight from the CLI and get structured findings with object targets |
| #894 | A tester can give strokes arrowheads, variable width profiles and inside or outside alignment |
| #896 | A tester can open the Preflight tab, locate each finding and fix it with an undoable remedy |
| #897 | A tester can make a road band knock out the water and labels beneath it |
| #898 | A tester can export a rotated single-frame map as a GeoTIFF that GIS tools place correctly |
| #900 | A tester can export masks, effects and knockouts to PDF without silently rasterising |
| #902 | A tester can edit a representation's nodes and keep the edit linked to the source feature |
| #903 | A tester can export with a PDF/X-4 preset that is blocked while a preflight error stands |
| #904 | A tester can drag a feature's anchors on the map and see the source line it came from |
| #905 | A tester can freeze a live layer into editable artwork from the CLI |
| #906 | A tester can freeze a layer to artwork from the app after reading the scope and loss report |
| #908 | A tester can copy, cut, paste and paste in place artwork within a document |
| #909 | A tester can import SVG text, masks and patterns as editable objects |
| #910 | A tester can copy artwork from one document and paste it into another with its assets |
| #912 | A tester can ask for two layout variants and apply one while pinned labels stay put |
| #913 | A tester can relink a missing or changed image and Save As a portable package |
| #914 | The owner can see independent PDF/X-4 validation reports for the fixture corpus |
| #915 | A tester can run the deterministic M5 agent task suite headlessly |

### Human-gated and acceptance issues

- [#914](https://github.com/johnymontana/better-cartography/issues/914) is a slice, but its
  acceptance is independent PDF/X-4 validation reports from the owner-chosen validator (D-2),
  which only the owner's Mac has.
- [#390](https://github.com/johnymontana/better-cartography/issues/390) integrated
  qualification (persistence, refresh, fidelity, recovery, performance) depends on the slice
  list.
- [#391](https://github.com/johnymontana/better-cartography/issues/391) one-tool customer
  and print-shop acceptance evidence needs real customers and a print shop; PLAN §5 allows a
  controlled M6 artifact to collect it.
- [#68](https://github.com/johnymontana/better-cartography/issues/68) is the M5 acceptance
  epic.

33 open issues are labelled `type:epic`: #68 and the 32 parents of the slices (#59–#67,
#171, #211, #365–#383, #388, #389). The loop does not pick them.

## Retained limitations

Findings posted on triage issue [#731](https://github.com/johnymontana/better-cartography/issues/731)
since 2026-10-30 that touch M5. They are recorded, not fixed by this document; the owner
triages them.

- **Artwork size:** an SVG import of about 40,000 small paths succeeds in the session, but the
  package then cannot be saved ("project metadata exceeds 32 MiB") until Undo (#974).
- **Text:** path text takes no style runs, leading, paragraph spacing or indent yet (#982).
  Text with style runs is drawn as segments, so the font report and `art.text_outline.add`
  may skip styled text (#862 against #867).
- **Colour:** frame grid stroke paints are not converted by a document colour-profile
  convert or assign, so a CMYK grid keeps its old values (#983).
- **Rotation:** graticules and grids in a frame whose view is turned (#895) are placed
  without the turn and probably misalign with the map; no test covers grids with rotation.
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
