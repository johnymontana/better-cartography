# M5 Illustration and layout — execution status

**2027-01-02.** Every M5 slice except two is merged, and the page tools ship in the app. What is
open needs a person: the offline package check in a second account (#913), independent PDF/X-4
validation (#914), technical qualification (#390), then customer and print-shop acceptance (#391).
M5.1's four issues (#384 to #387) are not started.

**2026-12-26 checkpoint.** On 2026-10-25 the owner re-sliced
[milestone 6](https://github.com/johnymontana/better-cartography/milestone/6) into 79
"A tester can …" issues, #837–#915, labelled `m5-slice`. The original M5 issues are their
parents, labelled `type:epic`, and the scheduler picks slices only. At `2e931695`, **77 slices are closed
and two remain open**. Portable packages need an offline check in a second account (#913).
PDF/X-4 needs independent validation reports (#914). The plan and the owner's decisions
D-1 to D-8 are recorded on the acceptance epic
[#68](https://github.com/johnymontana/better-cartography/issues/68). Read
[AGENTS.md](../AGENTS.md) and [the M1 handoff](m1-status.md) first. The coordinate contract
is [ADR 0015](adr/0015-page-and-artwork-coordinates.md).

M3.1 and M4 are implemented and wait only for their owner acceptance epics #50 and #58
([M3.1](m3.1-status.md), [M4](m4-status.md)). After M5 come M5.1 Studio production,
M3.5 Terrain v2, M5.5, M6 and M7. Milestone 18, "Map 1 - Fire tower viewshed reference
map", still awaits a place in the execution sequence.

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

## Closed slices (77)

| Area | Slices |
|---|---|
| Pages and the Layout workspace | #837 #838 #839 #841 #843 #846 #849 #855, #869 guides and snapping, #878 page management |
| Map frames | #844 #847 #850 #852 #859 #895, #898 rotated GeoTIFF, #887 live locator footprints |
| Map furniture | #853 scale bar, #856 legend, #865 north arrow, #872 graticules and grids, #884 attribution block, #881 grid labels, #886 legend overrides |
| Vector artwork | #842 #858 #861 #866 #873 #879 #889 #907, #877 gradients and patterns, #894 advanced strokes, #871 shape tools and path expansion, #890 reusable symbols and graphic styles |
| Text and fonts | #845 #851 #862 #867, #864 text editing, #870 typography inspector |
| Colour | #854 CMYK and spot fills, #860 document colour profiles, #880 document swatches, #888 Proof Colors, #892 plate visibility and overprint preview |
| Masks, effects and images | #874 placed images, #882 opacity and luminance masks, #885 drop shadow and blur, #891 glows and inner shadow, #897 knockouts |
| Source-linked edits | #876 feature overrides, #883 refresh with override conflicts, #902 representation geometry, #904 direct anchors, #905 CLI Freeze, #906 Freeze with a loss preview in the app |
| Export | #840 page PNG/SVG, #848 PDF, #857 PDF text, #863 multipage PDF with layers, #868 process and Separation colour, #875 transparency, gradients and patterns, #899 PDF/X-4 output intent and page boxes, #901 the app's page export sheet, #893 preflight, #896 native findings and remedies, #900 PDF compositing, #903 reviewed export |
| Import and clipboard | #908 copy and paste within a document, #909 editable SVG text, masks and patterns, #910 transfer artwork and assets across documents |
| Assistant | #911 page and selection context grounded in object IDs, #912 two layout variants with pins and selective revert, #915 deterministic tasks |

The issues and pull requests carry the click paths. The corresponding changelog entries
live in `changelog.d/`.

## Save, alignment and export fixes

- #1043 checks the expanded SVG against the 32 MiB package metadata limit before
  insertion. Refusing the edit leaves the open document and Undo history intact.
- #1044 enables Rotation in the frame's Contents inspector. Grids, graticules and
  edge labels now use the map transform on the canvas and in exports.
- #1045 includes grid strokes and spot alternates in profile assignment, conversion
  and Undo.
- #1046 reserves memory as terrain SVG output grows so the Tetons sample can
  export at its default size within the existing memory limit.

## Integration checks

The runs below used standard GitHub-hosted Macs. The combined application, poster and
plate checks used dedicated test branches. The Tetons smoke test is available on main.

- The [poster check](https://github.com/johnymontana/better-cartography/actions/runs/51871933865)
  exercised #1043–#1045 together. It refused a 40,000-path SVG that exceeded the save
  limit, preserved the original package, and checked Undo, Save As and reopen. It covered
  profile assignment and conversion for the frame, grid and spot alternate using two
  copies of Generic CMYK. Across PNG, SVG and PDF at 0°, 30° and 90°, the maximum
  measured errors were 0.070 pt for the marker and 0.015 pt for the tick.
- The [combined Mac run](https://github.com/johnymontana/better-cartography/actions/runs/51938494239)
  passed 12 app-hosted cases without skips. It used native controls and Metal readback.
  To repeat the Tetons portion, run [Mac app smoke](mac-ui-smoke.md) on demand (#1046).
  It covers Final relief, contours, saving, reopening, PNG and full-size SVG export.
- The [five-plate check](https://github.com/johnymontana/better-cartography/actions/runs/51938711742)
  compared preview coverage against Ghostscript separations. The largest difference
  was 0.29 percentage points on Black. Proof and overprint previews are indicative.
- The [assistant checks](https://github.com/johnymontana/better-cartography/actions/runs/51918323932)
  passed 35 scripted tasks and rejected 35 wrong results through the production runner.
  These use explicit mocks. Real-model acceptance remains separate.

## What remains

### Open slices (2)

- [#913](https://github.com/johnymontana/better-cartography/issues/913) — #1025 implemented
  relinking and portable packages. The original account passed. Open and export offline
  in a second account to verify the package has all permitted assets.
- [#914](https://github.com/johnymontana/better-cartography/issues/914) — #1053 added
  the production PDF fixtures and the validation script.
  The [corpus check](https://github.com/johnymontana/better-cartography/actions/runs/51981008122)
  verified two clean inputs and the expected failure for each of three negative controls.
  Follow [ADR 0016](adr/0016-pdf-x-4-production-profile.md#independent-report-workflow)
  on the owner's Mac with the pinned callas pdfToolbox profile. Generating the corpus
  alone reports `UNQUALIFIED`. Keep the independent reports private.

### Acceptance order

- [#390](https://github.com/johnymontana/better-cartography/issues/390) covers integrated
  qualification of persistence, refresh, fidelity, recovery and performance. It follows
  the two remaining slices and precedes customer acceptance.
- [#391](https://github.com/johnymontana/better-cartography/issues/391) requires at least ten customers
  to complete real projects in the app, plus print-shop acceptance. PLAN §5 allows a
  controlled M6 artifact to collect it.
- [#68](https://github.com/johnymontana/better-cartography/issues/68) is the M5 acceptance
  epic. It requires both #390 and #391. Parent epics are excluded from the implementation queue.

## Retained limitations

The [triage thread](https://github.com/johnymontana/better-cartography/issues/731)
and the linked pull requests record the remaining limits.

- **Transfer and import** — native clipboard transfers require a recent copy in the
  same running app and a payload within 16 MiB. Live maps and furniture are excluded.
  The SVG compatibility sheet reports approximations and external references.
- **Proofing** — the separations preview supports up to 32 plates, with a maximum of
  1,440 pixels on the long edge. Blends and effects can be approximate.
- **Assistant** — the two layout alternatives cover reversible changes on a single page.
- **Performance** — hosted timings vary. The million-point frame test can pass with
  a warning above the two-second target. Measure release performance on the hardware
  specified by #390.
- **Text:** path text takes no style runs, leading, paragraph spacing or indent yet (#982).
  Text with style runs is drawn as segments, so the font report and `art.text_outline.add`
  may skip styled text (#862 against #867).
- **Layout app:** the image inspector's Crop Image button can enter crop mode while the pen
  tool is chosen, and the crop handles then cannot be dragged (#948).
- **Assistant routing:** the `feature.override.*` rows are listed under the control phase,
  not the style phase. Which phase they belong to is an owner decision (#954).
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
