# iOS apps roadmap

Milestone 22, "iOS apps — Reader and iPad authoring". Index and owner acceptance: #1500. Decision:
[ADR 0019](../adr/0019-iphone-reader-and-ipad-authoring.md). Design contracts: [ios.md](ios.md) and
[published-map.md](published-map.md). State and handover: [docs/ios-status.md](../ios-status.md).

Filed on 2026-12-31. The issues are the working copy: each holds its Context, Depends on, Tasks,
Acceptance and Pointers, and where an issue and this document differ, the issue wins. This
document records the structure, the order and the owner decisions as filed.

## Structure

One milestone, independent of the M-sequence, with three tracks. Every issue carries `area:ios`.
`agent-ready` marks a slice an agent can complete without a device, an account or an owner answer;
`needs-human` marks one that needs a person; `type:epic` marks a coarse slice that a later planning
pass splits before anyone picks it. An open owner decision is an issue of its own, titled
`[iOS OD nn] Owner decision: …` and labelled `needs-human` and `type:epic`. A slice that lists one
under *Depends on* waits for it; a slice that only mentions one in its Context does not.

| Track | Prefix | Slices | Issues |
|---|---|---|---|
| Foundation: engine on iOS, CI and shared code | `[iOS F nn]` | 11 | #1532 to #1542 |
| Publish and Reader | `[iOS R nn]` | 20 | #1543 to #1562 |
| iPad authoring | `[iOS P nn]` | 27 | #1563 to #1589 |

## Order

| Phase | Slices |
|---|---|
| 0 Records | F 01 (#1532), R 01 (#1543), P 01 (#1563) |
| 1 Design | R 02 (#1544), P 02 (#1564) |
| 2 Engine on iOS | F 02 (#1533), F 03 (#1534), F 04 (#1535), F 05 (#1536), F 06 (#1537), F 07 (#1538), F 08 (#1539), F 09 (#1540), R 03 (#1545), R 04 (#1546) |
| 3 Publish on the Mac | R 05 (#1547), R 06 (#1548), R 07 (#1549), R 08 (#1550), R 09 (#1551), R 10 (#1552), R 11 (#1553) |
| 4 Reader | R 12 (#1554), R 13 (#1555), R 14 (#1556), R 15 (#1557), R 16 (#1558), R 17 (#1559), R 18 (#1560) |
| 5 Reader release | F 10 (#1541), R 19 (#1561) |
| 6 iPad P0 | P 03 (#1565), P 04 (#1566), P 05 (#1567), P 06 (#1568), P 07 (#1569) |
| 7 iPad P1 | P 08 (#1570), P 09 (#1571), P 10 (#1572), P 11 (#1573), P 12 (#1574), P 13 (#1575), P 14 (#1576), P 15 (#1577), P 16 (#1578), P 17 (#1579), P 18 (#1580), P 19 (#1581), P 20 (#1582), P 21 (#1583), P 22 (#1584), P 23 (#1585), P 24 (#1586) |
| 8 iPad P2 to P4 | F 11 (#1542), R 20 (#1562), P 25 (#1587), P 26 (#1588), P 27 (#1589) |

Dependency waves. Each wave needs only slices of earlier waves. Owner decisions are not counted
here; see the next section.

1. F 01, F 02, F 03, R 01, P 01, P 02, P 04, P 07
2. F 04, F 07, F 09, R 02, R 03, R 04, P 06
3. F 05, R 05, P 03
4. F 06, R 06
5. F 08, R 07
6. F 11, R 08, R 12, P 05
7. R 09, R 13, P 08
8. F 10, R 10, R 14, P 09, P 13
9. R 11, R 16, P 10, P 11, P 12, P 14, P 15
10. R 15, R 17, P 16, P 22
11. R 18, P 17, P 18, P 19, P 20, P 23
12. R 19, P 21
13. R 20, P 24
14. P 25
15. P 26
16. P 27

Delivered by the records pull request (#1503): R 01 (#1543).

Can start first (`agent-ready`, no open slice dependency, no owner decision under *Depends on*): F 01 (#1532), F 02 (#1533), F 03 (#1534), R 02 (#1544), R 03 (#1545), R 04 (#1546), P 01 (#1563), P 02 (#1564), P 04 (#1566), P 07 (#1569).

Prior work for the engine-on-iOS slices is draft pull request #1501 (branch `ios/engine-spike`). It is
never merged as it stands: F 03 to F 06 and F 08 each take a part of it, and it is closed when they
have landed. Its results are reported by its own notes and were not independently verified.

## Owner decisions

The ids below are the issue ids. ADR 0019 and `docs/design/ios.md` list the open owner decisions
under their own numbers, 1 to 25; the third column maps them. Two have no number there.

| Id | Issue | ADR 0019 open decision | Question | Holds | Also affects |
|---|---|---|---|---|---|
| OD 01 | #1504 | 1 | Is "sharp to a stated depth" accepted for the Reader's first release? | R 19, R 20 | — |
| OD 02 | #1505 | 2 | Which data rights must a layer pass to be published, and does a Reader-drawn credit line count? | R 19 | R 06, R 08, R 09, R 15 |
| OD 03 | #1506 | 3 | Do ladder sheets, photos on notes and GPX export ship in the first Reader release? | R 19, R 20 | R 16, R 17 |
| OD 04 | #1507 | 4 | Which sample maps ship inside the Reader? | R 19 | — |
| OD 05 | #1508 | 5 | What wording says the position dot is an aid, not a navigation instrument? | R 19 | R 14 |
| OD 06 | #1509 | 6 | [Decided 2027-01-01](https://github.com/johnymontana/better-cartography/issues/1509#issuecomment-8294017503). Names confirmed and format 1.0 frozen. | R 05, R 19 | F 07, R 01 |
| OD 07 | #1510 | — (design decision PL-D9) | May DuckDB spatial share the engine's GDAL and PROJ on iOS? | F 05 | F 06, F 08 |
| OD 08 | #1511 | — (signing and devices) | When can you supply signing and the test devices? | F 10, R 19, P 24 | R 13, R 14, R 16, R 18, P 03, P 08, P 19, P 21 |
| OD 09 | #1512 | 7 | Are advisory onward sharing and an author's return hint acceptable? | R 19 | R 05, R 06, R 10, R 17 |
| OD 10 | #1513 | 11 | May saves to synced folders write project metadata in place if whole-package saves fail the sync rule? | — | P 03, P 09 |
| OD 11 | #1514 | 12 | May the Mac stop writing a new document identity at open? | P 06 | P 08 |
| OD 12 | #1515 | 9 | Which iPads and what project size does the authoring app support? | P 24 | F 10 |
| OD 13 | #1516 | 10 | Open projects in place only, or also create an app-named iCloud folder? | — | P 08 |
| OD 14 | #1517 | 13 | On iPad, do pan and zoom go on the Undo stack? | — | P 15, P 19 |
| OD 15 | #1518 | 14 | May users add fonts to the iPad app, and may it ship any? | — | P 12 |
| OD 16 | #1519 | 18 | What export-compliance declaration does the iPad app make? | P 24 | F 10 |
| OD 17 | #1520 | 17 | How is the iPad app priced? | — | P 25 |
| OD 18 | #1521 | 15 | How do PROJ grid files reach an iPad? | P 24, P 26 | P 18 |
| OD 19 | #1522 | 23 | When does the iOS job become required for engine changes? | — | F 11 |
| OD 20 | #1523 | 23 | Does an iPad build failure block Mac pull requests before P1 ships? | — | — |
| OD 21 | #1524 | 16 | Must the first iPad TestFlight build open published maps? | P 24 | P 23 |
| OD 22 | #1525 | 25 | Which licensor name goes in app/LICENSE? | — | F 07 |
| OD 23 | #1526 | 21 | Pin developer Macs to PROJ 9.8.1? | — | F 08, P 12, P 22 |
| OD 24 | #1527 | 22 | Does the proj.db launch check also apply to the Mac preview? | — | F 05 |
| OD 25 | #1528 | 24 | Publish a prebuilt iOS native prefix, or build it in CI? | — | F 11 |
| OD 26 | #1529 | 8 | Which app opens a published map by default on an iPad with both installed? | — | F 07, P 23 |
| OD 27 | #1530 | 19 | What bar must the iPad assistant pass, and does it first ship with edits? | — | P 27 |
| OD 28 | #1531 | 20 | Where would an iPad download MLX model weights from? | — | — |

*Holds*: the slice lists the decision under *Depends on* without a qualifier and waits for it.
*Also affects*: the slice names the decision but says how it proceeds meanwhile, or the
decision shapes it.

OD 06 (#1509) is closed. OD 07 (#1510) holds F 05 and OD 11 (#1514) holds P 06.
OD 08 (#1511), signing and test devices, holds every device step, first the sync test P 03.

## Slices

### Foundation: engine on iOS, CI and shared code

| Id | Issue | A tester, cartographer or recipient can … | Phase | Depends on | Labels |
|---|---|---|---|---|---|
| F 01 | #1532 | A tester can read the iOS decision consistently in the README, PLAN.md and the status records | 0 Records | — | `area:docs`, `type:chore`, `agent-ready` |
| F 02 | #1533 | A tester can merge an iOS-only pull request without taking a Mac CI slot | 2 Engine on iOS | — | `area:infra`, `type:chore`, `agent-ready` |
| F 03 | #1534 | A tester can type-check the engine for both iOS targets with no source patch | 2 Engine on iOS | — | `area:engine`, `type:feature`, `agent-ready` |
| F 04 | #1535 | A tester can run a native smoke binary in the iOS 27 simulator reporting GDAL 3.13.1, PROJ 9.8.1 and the canonical proj.db | 2 Engine on iOS | F 03 | `area:infra`, `type:feature`, `agent-ready` |
| F 05 | #1536 | A tester can run a spatial query in the iOS simulator through the statically linked engine | 2 Engine on iOS | F 04, OD 07 | `area:engine`, `area:data`, `type:feature` |
| F 06 | #1537 | A tester can build one engine framework with Mac, iOS and simulator slices and identical FFI checksums | 2 Engine on iOS | F 05 | `area:infra`, `type:feature`, `agent-ready` |
| F 07 | #1538 | A tester can launch the empty Reader and iPad apps in the iOS 27 simulator | 2 Engine on iOS | F 02 | `area:app`, `area:infra`, `type:feature`, `agent-ready` |
| F 08 | #1539 | A tester can open the Tetons sample in the iPad simulator and see it drawn by the same engine as the Mac | 2 Engine on iOS | F 06, F 07 | `area:engine`, `area:render`, `type:feature`, `agent-ready` |
| F 09 | #1540 | A tester can draw terrain on a host that links no assistant code, under a process resource profile | 2 Engine on iOS | F 03 | `area:engine`, `area:app`, `type:feature`, `agent-ready` |
| F 10 | #1541 | A tester can install both apps from TestFlight on real devices with measured memory, speed and size | 5 Reader release | F 08, F 09, R 13, OD 08 | `area:infra`, `type:feature`, `needs-human` |
| F 11 | #1542 | A tester can rely on required iOS CI, Metal relief and network fetch on iPad (epic, split before P3) | 8 iPad P2 to P4 | F 08 | `area:infra`, `area:engine`, `area:terrain`, `type:epic` |

### Publish and Reader

| Id | Issue | A tester, cartographer or recipient can … | Phase | Depends on | Labels |
|---|---|---|---|---|---|
| R 01 | #1543 | A tester can read the published-map format decision and the Reader requirements in the repository | 0 Records | — | `area:docs`, `type:chore`, `agent-ready` |
| R 02 | #1544 | A tester can run the Reader concept on an iPhone and an iPad simulator and open every board state | 1 Design | R 01 | `area:docs`, `type:chore`, `agent-ready` |
| R 03 | #1545 | A tester can read measured file sizes, the SQLite link result and toggle separability for real maps | 2 Engine on iOS | R 01 | `area:engine`, `type:spike`, `agent-ready` |
| R 04 | #1546 | A tester can read measured GPS registration error and tap parity across map projections | 2 Engine on iOS | R 01 | `area:engine`, `area:data`, `type:spike`, `agent-ready` |
| R 05 | #1547 | A tester can generate, verify and render conformance published maps from the command line | 3 Publish on the Mac | R 03, R 04, OD 06 | `area:engine`, `type:feature`, `agent-ready` |
| R 06 | #1548 | A tester can define a publish profile and read what will be kept, changed, left out or blocked | 3 Publish on the Mac | R 05 | `area:engine`, `type:feature`, `agent-ready` |
| R 07 | #1549 | A tester can publish the Tetons map to one file and locate a coordinate on it from the command line | 3 Publish on the Mac | R 06 | `area:engine`, `area:render`, `area:data`, `type:feature`, `agent-ready` |
| R 08 | #1550 | A tester can identify a feature and list the legend of a published map, with only allowlisted fields in the file | 3 Publish on the Mac | R 07 | `area:engine`, `area:render`, `type:feature`, `agent-ready` |
| R 09 | #1551 | A tester can publish a laid-out page with a rotated inset and locate a point in both frames | 3 Publish on the Mac | R 08 | `area:engine`, `area:layout`, `type:feature`, `agent-ready` |
| R 10 | #1552 | A cartographer can publish from the Mac, preview exactly what the recipient gets and later see Outdated | 3 Publish on the Mac | R 09, R 13 | `area:app`, `area:engine`, `area:export`, `type:feature`, `agent-ready` |
| R 11 | #1553 | A cartographer can choose which layer groups a reader may switch off, and is told when a group cannot be separated | 3 Publish on the Mac | R 10 | `area:engine`, `area:render`, `area:app`, `type:feature`, `agent-ready` |
| R 12 | #1554 | A tester can open a published map file on an iPhone or iPad and find it in the Reader's library | 4 Reader | R 05, R 07, F 07, R 02 | `area:app`, `type:feature`, `agent-ready` |
| R 13 | #1555 | A tester can pan and zoom a published map offline and see how far it stays sharp | 4 Reader | R 12 | `area:app`, `area:render`, `type:feature`, `agent-ready` |
| R 14 | #1556 | A tester can see their GPS position on any georeferenced frame and turn the map heading-up | 4 Reader | R 13, R 09 | `area:app`, `type:feature`, `agent-ready` |
| R 15 | #1557 | A tester can tap a feature, search names, read the legend and switch the author's layer groups | 4 Reader | R 13, R 08, R 11 | `area:app`, `type:feature`, `agent-ready` |
| R 16 | #1558 | A tester can write notes and record a track on a map, including with the screen locked | 4 Reader | R 14 | `area:app`, `type:feature`, `agent-ready` |
| R 17 | #1559 | A tester can send field notes and tracks from the phone and import them into the Mac document with one Undo | 4 Reader | R 16, R 05 | `area:engine`, `area:app`, `area:data`, `type:feature`, `agent-ready` |
| R 18 | #1560 | A tester can use every Reader function on an iPad, with VoiceOver, large text and a keyboard | 4 Reader | R 15, R 16 | `area:app`, `accessibility`, `type:feature`, `agent-ready` |
| R 19 | #1561 | A recipient can install the free Reader from the App Store and open a sample map with no account and no network | 5 Reader release | R 17, R 18, OD 01, OD 02, OD 03, OD 04, OD 05, OD 06, OD 08, OD 09 | `area:app`, `area:infra`, `type:feature`, `needs-human` |
| R 20 | #1562 | A cartographer can publish scale-ladder maps, and later maps that stay sharp at any zoom (epic, split later) | 8 iPad P2 to P4 | R 19, OD 01, OD 03 | `area:engine`, `type:epic` |

### iPad authoring

| Id | Issue | A tester, cartographer or recipient can … | Phase | Depends on | Labels |
|---|---|---|---|---|---|
| P 01 | #1563 | A tester can follow each document-safety task of #86 to the iPad slice that closes it | 0 Records | — | `area:docs`, `type:chore`, `agent-ready` |
| P 02 | #1564 | A tester can run the iPad concept and open every P1 board state at the test widths | 1 Design | — | `area:docs`, `type:chore`, `agent-ready` |
| P 03 | #1565 | A tester can measure what iCloud Drive uploads when a 2 GB project is saved and read whether the sync rule passes | 6 iPad P0 | F 07 | `area:app`, `type:spike`, `needs-human` |
| P 04 | #1566 | A tester can edit, undo and save on the Mac exactly as before, through the edit core both hosts share | 6 iPad P0 | — | `area:app`, `type:feature`, `agent-ready` |
| P 05 | #1567 | A tester can build the iPad target from the Mac's own view sources, with a lint that keeps AppKit out of them | 6 iPad P0 | P 04, F 08 | `area:app`, `type:feature`, `agent-ready` |
| P 06 | #1568 | A tester can open a project on the Mac after iCloud replaced its files and still get the same document, not a copy | 6 iPad P0 | P 04, OD 11 | `area:app`, `type:feature`, `agent-ready` |
| P 07 | #1569 | A tester can ask from the command line whether a package is safe to open and get torn, needs-newer and unknown-key answers | 6 iPad P0 | — | `area:engine`, `type:feature`, `agent-ready` |
| P 08 | #1570 | A tester can open a Mac project from Files or AirDrop on an iPad and see it drawn, with newer or torn packages refused | 7 iPad P1 | F 08, F 09, P 02, P 05, P 06, P 07 | `area:app`, `type:feature`, `agent-ready` |
| P 09 | #1571 | A tester can restyle a layer on the iPad, save, and open the same document on the Mac with nothing lost | 7 iPad P1 | P 08, P 03 | `area:app`, `area:engine`, `type:feature`, `agent-ready` |
| P 10 | #1572 | A tester can force-quit the iPad app mid-edit and recover the unsaved changes on relaunch | 7 iPad P1 | P 09 | `area:app`, `area:engine`, `area:render`, `type:feature`, `agent-ready` |
| P 11 | #1573 | A tester can edit one project on two devices and get a chooser, never a merge or a silent loss | 7 iPad P1 | P 09 | `area:app`, `type:feature`, `agent-ready` |
| P 12 | #1574 | A tester can read what did not carry over from the Mac when a project opens: fonts, linked sources, relief and locked content | 7 iPad P1 | P 08, P 13 | `area:app`, `type:feature`, `agent-ready` |
| P 13 | #1575 | A tester can work in Workbench, Drawing Board and Proof Room at any window size from full screen to Slide Over | 7 iPad P1 | P 08, P 05 | `area:app`, `type:feature`, `agent-ready` |
| P 14 | #1576 | A tester can find every Mac command in the iPad menus, each working or disabled with a stated reason | 7 iPad P1 | P 13 | `area:app`, `type:feature`, `agent-ready` |
| P 15 | #1577 | A tester can pan and zoom the map with finger, Pencil or trackpad and is told when the preview runs at reduced scale | 7 iPad P1 | P 13 | `area:app`, `area:render`, `area:engine`, `type:feature`, `agent-ready` |
| P 16 | #1578 | A tester can reorder layers and change a stroke width with a number pad while the map stays visible | 7 iPad P1 | P 14, P 15 | `area:app`, `type:feature`, `agent-ready` |
| P 17 | #1579 | A tester can write a SQL style expression with completion, classify a layer thematically and add a layer effect | 7 iPad P1 | P 16 | `area:app`, `type:feature`, `agent-ready` |
| P 18 | #1580 | A tester can change the map projection from presets, the picker or a custom CRS and read measurements | 7 iPad P1 | P 16 | `area:app`, `type:feature`, `agent-ready` |
| P 19 | #1581 | A tester can move, rotate, hide and retype a label by hand with finger, Pencil or trackpad, one Undo per gesture | 7 iPad P1 | P 15, P 16 | `area:app`, `area:labels`, `type:feature`, `agent-ready` |
| P 20 | #1582 | A tester can inspect attributes, watch and stop a job, and read Settings and offline Help on the iPad | 7 iPad P1 | P 16 | `area:app`, `type:feature`, `agent-ready` |
| P 21 | #1583 | A tester can select and nudge a label with VoiceOver and use the app with large text or a keyboard alone | 7 iPad P1 | P 19, P 20 | `area:app`, `accessibility`, `type:feature`, `agent-ready` |
| P 22 | #1584 | A tester can round-trip Mac documents of every schema version through the iPad and kill a save at five points without loss | 7 iPad P1 | P 10, P 11 | `area:app`, `area:engine`, `type:feature`, `agent-ready` |
| P 23 | #1585 | A tester can open a published map in the iPad authoring app in a read-only reader scene | 7 iPad P1 | R 15, P 13 | `area:app`, `type:feature`, `agent-ready` |
| P 24 | #1586 | A tester can install iPad P1 from TestFlight with measured gate results and a stated list of what it does not do | 7 iPad P1 | P 12, P 14, P 17, P 18, P 21, P 22, P 03, F 10, OD 08, OD 12, OD 16, OD 18, OD 21 | `area:app`, `type:feature`, `needs-human` |
| P 25 | #1587 | A tester can lay out a page, export it and publish a map from the iPad (P2 epic, split later) | 8 iPad P2 to P4 | P 24, R 11 | `area:app`, `area:layout`, `area:export`, `type:epic` |
| P 26 | #1588 | A tester can start a new map, import and fetch data and run terrain tools on the iPad (P3 epic, split later) | 8 iPad P2 to P4 | P 25, F 11, OD 18 | `area:app`, `area:data`, `area:terrain`, `area:catalog`, `type:epic` |
| P 27 | #1589 | A tester can ask the on-device assistant to inspect a map on iPads that have the system model (P4 epic, split later) | 8 iPad P2 to P4 | P 26 | `area:agent`, `type:epic`, `needs-human` |
