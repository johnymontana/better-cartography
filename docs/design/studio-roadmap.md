# Studio execution map

[Milestone 20](https://github.com/johnymontana/better-cartography/milestone/20) · [Owner acceptance #1218](https://github.com/johnymontana/better-cartography/issues/1218) · [Contract](studio.md) · [Existing routes](studio-routes.md) · [Design kit](../../design/studio-v1/README.md)

**Active by owner request on 2026-12-28.** The index maps 64 tasks including the design handoff. It does not change the sequence in [AGENTS.md](../../AGENTS.md). The issue label `agent-ready` describes implementation detail. It does not grant permission to start. The epic remains `needs-human`.

## Working order

1. **Handoff.** 00 checks in this kit. The kit merged in #1342, enabling S01. By owner approval on 2026-12-28, stack Studio branches on verified predecessors. Each named predecessor must be implemented, reviewed and tested locally in the running app before dependent work starts. Satisfy any additional live dependencies. Record the verified base commits in the PR. Keep each issue on its own branch, preserve dependency and queue order, retarget to main after the predecessors merge, and rerun affected checks on the integrated head. Do not mark a stacked issue complete before merge. GitHub issue numbers can be interleaved with unrelated work.
2. **Independent work.** S02 and S03 can proceed after S01 verification. After W01, styling, table and viewport work can progress independently. After D01, map finishing can proceed alongside page setup. P01 uses the existing page renderer. P02 additionally requires verified proposal recovery. Never bypass a dependency just because a separate area has started.
3. **Integration.** Q01 through Q04 cover different evidence. Q05 reconciles the entire surface with then-current main, including concurrent additions. Q06 removes all remaining legacy paths. The owner verifies the same final build in #1218. A successful fixture or a count of closed issues alone cannot close this epic.
4. **Per issue.** Read the linked task, [contract](studio.md), source pointers, its referenced states and the [route table](studio-routes.md). Deliver the user action end to end, including engine, FFI, Swift and tests where needed. Follow the normal one-issue worktree, review, screenshot and CI process. If a dependency changes, edit the graph and GitHub task together. Put verification in the PR, never in a per-issue evidence file.

IDs such as W05 are stable cross-references. The dependency column uses those IDs. Each GitHub issue spells out the corresponding issue numbers. Unqualified image numbers refer to [Studio boards](../../design/studio-v1/README.md#board-index). The older [native boards](../../design/native-v0.2/README.md) supply domain-specific details where indicated.

## Design kit

| ID | A tester can… | Depends on | Reference |
| --- | --- | --- | --- |
| [00 · #1219](https://github.com/johnymontana/better-cartography/issues/1219) | open the Studio design kit and follow the full replacement plan | None | 01–19 |

## Window and native controls

| ID | A tester can… | Depends on | Reference |
| --- | --- | --- | --- |
| [S01 · #1220](https://github.com/johnymontana/better-cartography/issues/1220) | open real documents in the three-mode Studio window | 00 | 01, 10, 15 |
| [S02 · #1221](https://github.com/johnymontana/better-cartography/issues/1221) | resize Studio without losing a half-typed value | S01 | 01, 06, 10 · compact legacy 11–13 |
| [S03 · #1222](https://github.com/johnymontana/better-cartography/issues/1222) | read and operate a consistent native inspector in both appearances | S01 | 01, 02, 10, 18 |
| [S04 · #1224](https://github.com/johnymontana/better-cartography/issues/1224) | start a project and find help without configuring a model | S03 | 01 · Welcome |
| [S05 · #1225](https://github.com/johnymontana/better-cartography/issues/1225) | save, duplicate and recover the right map from any mode | S02 | 01, 10, 17 · document lifecycle |
| [S06 · #1226](https://github.com/johnymontana/better-cartography/issues/1226) | use menus, tools and Undo in the intended responder | S02, S03 | 01, 10, 13, 15 |
| [S07 · #1227](https://github.com/johnymontana/better-cartography/issues/1227) | follow real activity and recover from a stopped or failed job | S03, S06 | 06, 07, 08 · activity |

## Workbench

| ID | A tester can… | Depends on | Reference |
| --- | --- | --- | --- |
| [W01 · #1228](https://github.com/johnymontana/better-cartography/issues/1228) | manage layers and sources from a compact source list | S02, S03 | 01, 06, 08 |
| [W02 · #1230](https://github.com/johnymontana/better-cartography/issues/1230) | pan and inspect the map with accurate status and selection feedback | W01, S06 | 01, 10 |
| [W03 · #1231](https://github.com/johnymontana/better-cartography/issues/1231) | sort and filter the attribute table without widening the edit target | W01, S06 | 01, 03, 08 |
| [W04 · #1232](https://github.com/johnymontana/better-cartography/issues/1232) | edit a layered symbol without flattening its rules or expressions | W01, S03 | 01, 09 |
| [W05 · #1233](https://github.com/johnymontana/better-cartography/issues/1233) | thicken only the intended Snake River reaches | W03, W04 | 01–05, 09 |
| [W06 · #1234](https://github.com/johnymontana/better-cartography/issues/1234) | calculate fields and inspect joins before committing them | W03 | 01, 09 · table |
| [W07 · #1235](https://github.com/johnymontana/better-cartography/issues/1235) | classify a layer and verify the result against its legend | W03, W04 | 01, 15 · thematic styling |
| [W08 · #1236](https://github.com/johnymontana/better-cartography/issues/1236) | choose a projection and measure a real feature in context | W02, W03 | 01 · projection and measurement |
| [W09 · #1237](https://github.com/johnymontana/better-cartography/issues/1237) | adjust raster appearance and diagnose a missing layer | W01, W02 | 01, 14 · raster |
| [W10 · #1238](https://github.com/johnymontana/better-cartography/issues/1238) | trace edits, source provenance and the brief without losing context | S05, W01 | 01, 05, 09 · inspector |

## Catalog and Processing

| ID | A tester can… | Depends on | Reference |
| --- | --- | --- | --- |
| [C01 · #1239](https://github.com/johnymontana/better-cartography/issues/1239) | inspect local files and choose exactly what to import | W01, S05 | 01, 06 · v0.2 board 17 |
| [C02 · #1240](https://github.com/johnymontana/better-cartography/issues/1240) | search the Catalog and compare coverage before adding data | W02, S02 | 01, 06 · v0.2 boards 04, 14 |
| [C03 · #1241](https://github.com/johnymontana/better-cartography/issues/1241) | review provider access, license and cost before a transfer | C02 | 06, 08 · v0.2 board 15 |
| [C04 · #1242](https://github.com/johnymontana/better-cartography/issues/1242) | configure imagery, elevation and basemap recipes in a visible acquisition plan | C02 | 01, 06 · v0.2 boards 04, 14 |
| [C05 · #1243](https://github.com/johnymontana/better-cartography/issues/1243) | track, cancel and resume a data acquisition from any mode | C03, C04, S07 | 06, 07 · v0.2 boards 05–06 |
| [C06 · #1244](https://github.com/johnymontana/better-cartography/issues/1244) | refresh, relink and prepare sources for offline editing | C01, C05, W10 | 04, 09 · v0.2 board 16 |
| [C07 · #1245](https://github.com/johnymontana/better-cartography/issues/1245) | run and review a spatial recipe before adding its result | W03, S07 | 06, 07 · v0.2 boards 09–10 |
| [C08 · #1246](https://github.com/johnymontana/better-cartography/issues/1246) | prepare a raster, sample it and trace a derived layer | C07, W09 | 06, 07, 14 · processing |
| [C09 · #1247](https://github.com/johnymontana/better-cartography/issues/1247) | generate contours and terrain classes with one truthful result state | C07, W09 | 06–07, 14 |

## Drawing Board

| ID | A tester can… | Depends on | Reference |
| --- | --- | --- | --- |
| [D01 · #1248](https://github.com/johnymontana/better-cartography/issues/1248) | enter a quiet canvas and return to the same work | W02, S06 | 10, 13 |
| [D02 · #1249](https://github.com/johnymontana/better-cartography/issues/1249) | move, rotate and reset a single placed name | D01, W01 | 10–13 |
| [D03 · #1250](https://github.com/johnymontana/better-cartography/issues/1250) | diagnose missing labels and tune cartographic lettering by class | D02, W04 | 10–13 |
| [D04 · #1251](https://github.com/johnymontana/better-cartography/issues/1251) | sculpt the lighting of real relief while preserving heights | D01, W09, S07 | 14 |
| [D05 · #1252](https://github.com/johnymontana/better-cartography/issues/1252) | edit a drawing representation without moving geographic data | D01, W03 | 10, 13 · v0.2 boards 07–08 |
| [D06 · #1253](https://github.com/johnymontana/better-cartography/issues/1253) | draw or correct an editable geographic route deliberately | D05, C01 | 10, 13 · geographic tools |

## Layout and illustration

| ID | A tester can… | Depends on | Reference |
| --- | --- | --- | --- |
| [L01 · #1254](https://github.com/johnymontana/better-cartography/issues/1254) | compose a real page from Workbench or Drawing Board | D01, S05 | 10, 15 · v0.2 board 18 |
| [L02 · #1255](https://github.com/johnymontana/better-cartography/issues/1255) | edit a frame and its map contents without confusing the two | L01, W08 | 10, 15 · v0.2 board 19 |
| [L03 · #1256](https://github.com/johnymontana/better-cartography/issues/1256) | keep a frame legend, scale and north indicator synchronized | L02, W07 | 15–17 · v0.2 board 20 |
| [L04 · #1257](https://github.com/johnymontana/better-cartography/issues/1257) | select, arrange and align artwork with precision | L01, S06 | 10, 13 · v0.2 board 18 |
| [L05 · #1258](https://github.com/johnymontana/better-cartography/issues/1258) | draw paths and refine Bézier handles on the page | L04 | 10, 13 · v0.2 boards 07–08 |
| [L06 · #1259](https://github.com/johnymontana/better-cartography/issues/1259) | craft page typography and repair overset or missing fonts | L04 | 15–17 · title and text |
| [L07 · #1260](https://github.com/johnymontana/better-cartography/issues/1260) | adjust artwork color, ink and effects with reusable styles | L04, W04 | 13, 18 · artwork |
| [L08 · #1261](https://github.com/johnymontana/better-cartography/issues/1261) | reuse symbols and move editable artwork across documents | L05, L07, S05 | 10, 13 · symbols and exchange |
| [L09 · #1262](https://github.com/johnymontana/better-cartography/issues/1262) | place, repair and package images without breaking the layout | L04, C06 | 15, 18 · linked assets |
| [L10 · #1263](https://github.com/johnymontana/better-cartography/issues/1263) | freeze a frame and insert specialist map artwork | L02, L05, L07 | 10, 15 · specialist layout |

## Local assistance

| ID | A tester can… | Depends on | Reference |
| --- | --- | --- | --- |
| [A01 · #1264](https://github.com/johnymontana/better-cartography/issues/1264) | ask about the selected object without leaving the editor | W03, D02, L02 | 02, 08, 11 |
| [A02 · #1265](https://github.com/johnymontana/better-cartography/issues/1265) | choose an available local model or continue manually | S04, A01 | 02, 08–09 · availability |
| [A03 · #1266](https://github.com/johnymontana/better-cartography/issues/1266) | review a map brief and advance a spatial plan without hidden work | A01, W10, C05, C07 | 02, 06–09 · M5.2 #1091 |
| [A04 · #1268](https://github.com/johnymontana/better-cartography/issues/1268) | protect a layer and decide exactly what the assistant may change | A01, W01, S07 | 02, 08, 11 · permission and Stop |
| [A05 · #1270](https://github.com/johnymontana/better-cartography/issues/1270) | compare a scoped real proposal without blocking manual work when parked | A04, W05 | 03–05, 12 · preview |
| [A06 · #1272](https://github.com/johnymontana/better-cartography/issues/1272) | refresh an out-of-date suggestion while keeping newer edits | A05, D02, S05 | 04–05, 08–09, 12–13 |
| [A07 · #1274](https://github.com/johnymontana/better-cartography/issues/1274) | inspect what changed and revert only reviewed values | A06, W10 | 05, 13, 17 · history |
| [A08 · #1276](https://github.com/johnymontana/better-cartography/issues/1276) | inspect, retain and remove local conversations deliberately | A02, A04, W10 | 02, 08 · transcript and history |

## Proof Room and delivery

| ID | A tester can… | Depends on | Reference |
| --- | --- | --- | --- |
| [P01 · #1282](https://github.com/johnymontana/better-cartography/issues/1282) | review the current map or a named page without creating content | S06, W02, L02 | 15–16 · entry |
| [P02 · #1284](https://github.com/johnymontana/better-cartography/issues/1284) | compare two page treatments and keep only the selected one | P01, A06, L06 | 15–17 · variants |
| [P03 · #1285](https://github.com/johnymontana/better-cartography/issues/1285) | judge actual type and line detail at matching proof scales | P02 | 15–16 · linked detail |
| [P04 · #1287](https://github.com/johnymontana/better-cartography/issues/1287) | inspect paper proof and separations without changing artwork | P03, L07 | 18 · v0.2 board 22 |
| [P05 · #1288](https://github.com/johnymontana/better-cartography/issues/1288) | locate a preflight finding and return after repair | P01, L03, L09 | 18–19 · v0.2 board 21 |
| [P06 · #1289](https://github.com/johnymontana/better-cartography/issues/1289) | deliver the same approved pages and print preset reviewed in Proof Room | P04, P05, S07 | 18–19 · v0.2 board 23 |
| [P07 · #1290](https://github.com/johnymontana/better-cartography/issues/1290) | export the intended map view, artwork or geographic features | P01, D05, W03 | 15, 19 · File menu |

## Cross-workflow verification and retirement

| ID | A tester can… | Depends on | Reference |
| --- | --- | --- | --- |
| [Q01 · #1291](https://github.com/johnymontana/better-cartography/issues/1291) | operate Studio with a keyboard and VoiceOver at compact widths | A08, D03, D04, L08, P06, S06 | 01, 06, 10, 15, 18 · access |
| [Q02 · #1292](https://github.com/johnymontana/better-cartography/issues/1292) | work through a large map and proof without stale frames or stalled input | P03, P06, D04, C09, S07 | 06, 14, 16, 18 · performance |
| [Q03 · #1293](https://github.com/johnymontana/better-cartography/issues/1293) | complete the Tetons publication journey with and without the assistant | A07, A08, W05, D02, D03, L03, L06, P06 | 01–05, 10–19 · #1135 |
| [Q04 · #1294](https://github.com/johnymontana/better-cartography/issues/1294) | complete data-intensive and illustration journeys on upgraded projects | C08, C09, D06, L08, L09, L10, P07, S05, W06, W07, W08, W09 | 01, 06–07, 10, 15 · #1136–1137 |
| [Q05 · #1295](https://github.com/johnymontana/better-cartography/issues/1295) | reach every supported command in the redesigned interface | A03, Q01, Q02, Q03, Q04 | 01–19 · full parity |
| [Q06 · #1296](https://github.com/johnymontana/better-cartography/issues/1296) | launch only Studio with old preferences and existing documents intact | Q05 | 01, 10, 15 · cutover |

## After Q05

[Q06 · #1296](https://github.com/johnymontana/better-cartography/issues/1296) follows the [Q05 route audit](https://github.com/johnymontana/better-cartography/pull/1440). [Owner acceptance #1218](https://github.com/johnymontana/better-cartography/issues/1218) remains open. The index tracks the live merge state, independent checks and the candidate for acceptance.

1. Start Q06 from current main. The publication workflow [#1438](https://github.com/johnymontana/better-cartography/pull/1438) and field projects [#1439](https://github.com/johnymontana/better-cartography/pull/1439) reached main at `51a9587e5`. The Q05 audit covers main through `400cf1343`, including the guided reviews and Catalog sources recorded in the [current-main delta](studio-routes.md#command-prerequisites-and-native-checks). Compare subsequent changes against the merged audit. Retest changed workflows on the new candidate.
2. Reconcile new commands and contextual paths against [the route inventory](studio-routes.md#how-to-reconcile) in Q06. A change that adds a menu command adds its inventory row in the same pull request. Check clean and upgraded preferences, saved projects and relaunch in production Debug and Release. Preserve the separate Layout availability setting under D-7. Update in-product Help and current screenshots.
3. Run the [completion matrix](studio.md#completion) on one final candidate. Isolate fixtures in the combined hosted suite, including repeated elevation input and package names. Run the installed profile separately. The on-device system model reached its context limit before a scoped proposal. Manual publication succeeded and cannot certify the model path. The owner reserved the VoiceOver walkthrough. Keep remaining accessibility, performance, release, offline and print checks explicit on the index.
4. Leave #1218 open for the owner's decision. Studio implementation does not qualify #913, #914, #390, #391, #509 or #511.

## Adjacent ownership

Studio owns presentation and integration of the capabilities that exist when work begins. Use the implementation in main and check the active [M5.2 index](https://github.com/johnymontana/better-cartography/issues/1091) for the brief, skill handoffs and scenario owners. Coordinate #1093–1097, #1101–1109 and #1135–1137 without copying their planners or changing their issue status. Where a capability still belongs to an unshipped milestone, keep its prerequisite or unavailable state truthful. Record that boundary in Q05. Any new work required for **existing** feature parity remains in scope.

Keep the separate M5 offline package, independent PDF/X-4 and acceptance items #913, #914, #390 and #391. The M6 agent hardware and latency checks #509 and #511 remain independent. This index authorizes no deployment or releases.
