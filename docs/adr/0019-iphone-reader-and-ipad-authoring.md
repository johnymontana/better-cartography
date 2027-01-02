# 0019. A free Reader for published maps and an iPad authoring app

Status: accepted (records the owner's direction of 2026-12-31 and the design basis of milestone 22)
Date: 2026-12-31

## Context

Until 2026-12-31 the plan kept Better Cartography on the Mac. PLAN.md §3.9 lists iPad authoring
as a non-goal for 1.0. #86 (Post-1.0) scoped an iPad discovery that compared a review companion
with full authoring and allowed a no-go, under the admission gates of #420. ADR 0006 sets
macOS 27, and ADR 0008 chose direct distribution, which does not exist on iOS.

On 2026-12-31 the owner decided to build two iOS apps now, as an independent milestone. This
record states that direction, the owner's decisions and the architecture the three design tracks
settled on, so that implementation can start from the repository alone. Detail is in
[the design contract](../design/ios.md), [the published-map format](../design/published-map.md),
[the roadmap](../design/ios-roadmap.md) and [the status document](../ios-status.md).

What the research of 2026-12-31 read from the code at main `400cf1343`, and what constrains
every choice below:

- A `.bcarto` stores inputs and a recipe. No rendered product is persisted; relief is recomputed
  per view and labels are placed per render. Opening a package copies the database and managed
  assets to working storage and writes to the database; there is no read-only open.
- The renderer cannot be slimmed: `carto-render` depends on `carto-data` (DuckDB with spatial,
  GDAL, PROJ) and `carto-terrain`, and the display list is not serializable. The UniFFI Swift
  bindings verify a checksum per function, so every platform slice must export the same FFI
  surface.
- Layers carry blend modes, opacity and scale ranges, and labels compete across layers, so
  separately baked per-layer images do not in general composite to what the engine draws. A map
  CRS may be any EPSG code or PROJ definition, and each page frame can have its own CRS, scale
  and rotation. Fonts are resolved from the system by family name and never stored in a document.
- DuckDB spatial is loaded at run time as an extension file, which an iOS process cannot do. The
  iOS SDK has no libcurl. vcpkg ships GDAL 3.12.4 and the engine needs the 3.13 API.
- Terrain layers open only on the exact PROJ version and `proj.db` SHA-256 that prepared them.
  The release pin is GDAL 3.13.1, PROJ 9.8.1 and GEOS 3.14.1
  (`deps/preview/native-dependencies.json`).
- Memory caps are desktop-sized compile-time constants, and all performance evidence is from a
  64 GB Mac.
- The Mac app is one macOS target with no platform conditionals and no touch code; its document
  class is an `NSDocument` subclass used across the app. Every shipped MLX profile is refused at
  16 GiB of memory or less, so on an iPad only Apple's on-device system model is admitted.
- Files under `app/` start the 120-minute macOS App job, and the guard scripts, the merge queue
  and the CI tests assume macOS only.

## Decision

Build two iOS apps on the existing engine and document model: **Better Cartography Reader**, a
free universal app that opens published maps, and **Better Cartography** for iPad, an authoring
app at full parity with the Mac app, delivered in phases. The work is
[milestone 22](https://github.com/johnymontana/better-cartography/milestone/22) with index
[#1500](https://github.com/johnymontana/better-cartography/issues/1500). It runs independently of
the feature sequence, whose order is unchanged.

The owner's decisions are fixed. The architecture decisions after them are the design basis;
where one rests on an unfinished proof or an open owner decision, it says so.

### Owner decisions (2026-12-31)

The numbers are this ADR's; the published-map format cites them as "owner decision N". Index
#1500 groups and numbers the same decisions differently, and the design contract cites its
numbers as "#1500 decision N".

1. Two separate apps. The Reader opens a self-contained published map, not a `.bcarto`; its
   audience is the cartographer and anyone a map is sent to, and it needs no project data and no
   licence. The iPad app creates and manages maps like the Mac app.
2. The Reader's first release needs all four of: (a) offline pan and zoom, sharp at any zoom, no
   network; (b) GPS position on georeferenced maps; (c) legend, layer toggles and tap a feature
   for its name and attributes; (d) notes and tracks that return to the authoring app.
3. iPad: full parity with the Mac app, in phases. P1 open, style and labels; P2 page layout and
   export; P3 data acquisition and terrain; P4 the local assistant where the iPad has enough
   memory.
4. Order: the design, this ADR, a roadmap and a proof that the engine builds and renders on iOS
   come first. Feature building then runs as its own milestone (the Studio UI precedent), not
   inside the M3.1 to M7 sequence.
5. The records land as one change before implementation starts.
6. Layer toggles in the Reader are groups the author chooses when publishing. A published map
   is a baked artifact, and the Reader does not run the full engine.
7. Both apps require 27.0 (iOS 27.0 and iPadOS 27.0), matching the Mac's macOS 27 rule.
8. The Reader is universal: one app with proper iPhone and iPad layouts. The iPad authoring app
   also opens published maps.
9. Names and identifiers: "Better Cartography Reader", `com.bettercartography.reader`; "Better
   Cartography" for iPad, `com.bettercartography.ipad`. Two App Store records.
10. Sources live under `app/` and are proprietary like the Mac app. CI path rules change so that
    iOS-only changes do not start the macOS App job.
11. Mac and iPad documents: iCloud Drive from the first iPad release; projects open directly
    from iCloud Drive on both devices. The large-database sync test comes before anything else in
    the iPad track and the release waits on it. Files and AirDrop also work.
12. GEOS ships on iOS as an embedded dynamic framework, as on the Mac (ADR 0007 unchanged). A
    proof may link it statically as a shortcut only.
13. iPad pricing is decided later. The iPad app is free and ungated in TestFlight; pricing is an
    open gate before any App Store release. The Reader is free and has no purchase path.
14. Assistant on iPad: P1 to P3 ship without it. P4 adds it with Apple's on-device system model
    only. MLX models are considered only after measurement on real iPads.
15. Signing uses the owner's Apple Developer Program membership. The owner supplies the team ID
    when device builds start; until then work is verified in the simulator.
16. Desktop basis: Studio v1 (Workbench, Drawing Board, Proof Room). Studio UI is active again
    by owner statement of 2026-12-31, and the iPad app mirrors it.
17. The #420 admission gates are waived for the iOS apps. #86 is superseded by the milestone;
    its document-safety tasks are carried into slices.
18. One milestone, one index issue and three tracks, each with its own slice prefix: foundation
    (engine on iOS and shared code), publish and reader, iPad.
19. iOS slices follow the standing rule: one correctness review, the orchestrating agent adds
    `approved`, the merge queue merges. Filing the slices is authorized.

### Published map and Reader

**A baked file; the Reader runs no engine (RD-D1, PL-D1).** A published map (`.bcmap`) is an
immutable file the engine writes from one publish profile of one document. It holds rendered
pixels, the numbers that place a GPS fix on them, which feature lies under a tap, the attributes
the author allowlisted, legend entries, credits and identity. It holds no source geometry, style,
font, history or path, and no app can turn it back into a `.bcarto` (PM-01). The names `.bcmap`
and `.bcfield` await the owner's confirmation (open decision 6). The Reader is pure
Swift and links no Rust, Skia, GDAL, PROJ or DuckDB. So the engine on iOS is on the iPad's
critical path only, and its risks cannot delay the Reader.

**Container and versioning (RD-D2, RD-D16 to RD-D18).** One SQLite file, read with the SDK's
SQLite. The container major is checked first; features are governed by `requires` and `optional`
strings in the manifest. A reader ignores what is optional or unknown and refuses an unknown
requirement with "needs a newer reader". Integrity is a SHA-256 over the manifest and the tables
it lists; format 1.0 has no signature. A file never holds a virtual table, view or trigger. The
manifest type lives in `carto-core`, so its JSON Schema is generated like the others.

**Pixels, toggles, position, tap (RD-D4, RD-D6, RD-D7, RD-D9 to RD-D14).** Sheets are pages or
map views, tiled at several levels; the level-choice rule is data in the manifest. The author's
toggle groups are baked as band planes that an ordered compose program in the manifest combines.
The engine decides whether a group can be separated and fails closed: a group that cannot is a
blocked finding at publish, never a wrong toggle. Labels are placed once with every group on.
Position works for any CRS with no PROJ on the device: per map frame the engine writes two
lattices (WGS 84 to frame CRS and back) and an affine to sheet units, built from one pinned
operation. Device, registration and datum accuracy are shown as three separate figures. Tap uses
per-layer feature-id grids and a table of allowlisted attributes. Only allowlisted columns are
queried, and publishing passes the existing catalog rights classes (which class gates what is
open decision 2).

**Publishing is an engine operation (RD-D21, RD-D22).** Publish profiles live in `project.json`
and change only through Commands. Check, bake, status and inspection are in `carto-session`,
exposed through `carto-ffi`, `carto publish` and capability rows in a new `publish` domain. The
Mac, the CLI and later the iPad (P2) share them. Each build writes its own record file in the
package, and Outdated compares a content fingerprint. The design reuses the Publish pattern
planned for the web bundle (#89).

**Notes and tracks return as `.bcfield` (RD-D19, RD-D20).** A SQLite file whose schema is
normative in `carto-core`. The authoring apps import it as WGS 84 layers in one undoable Command,
idempotent by return id. The Reader writes no GPX in 1.0; GPX comes from the authoring app's
existing export.

**Format 1.0 is frozen once and the writer is staged (RD-D8, RD-D32).** The Reader implements
all of format 1.0 from its first build. The writer first emits one composite plane per sheet,
then toggle groups, which the first App Store release needs for owner decision 2(c). The engine
records which format level the released Reader supports, and the publish check warns when a file
needs a newer one.

**Named exception to "one behaviour, one place" (RD-D26).** The Reader cannot call the engine,
so a fixed set of algorithms exists twice: lattice evaluation, tile addressing and level choice,
id-grid decoding and tap search, plane composition, container validation with the digest, and
`.bcfield` writing. `carto_core::published` is normative, the Swift code is a port, and the CLI's
Rust reference reader is the oracle. Engine-generated fixtures and a hostile-file corpus run in
both test suites. Nothing that draws map content is written in Swift.

**Sharpness (RD-D29).** A baked raster cannot be sharp without bound. Requirement 2(a) ships as
"sharp to a stated depth", stated in the product; this needs the owner's written acceptance (open
decision 1). The upgrade is an optional vector plane drawn by a slim Rust draw core. It is decided
by an amendment to this ADR after the foundation track has `carto-core` and Skia running on iOS,
and readers already installed keep working on files that list it as optional.

**Reader app (RD-D23, RD-D27, RD-D28, RD-D30, RD-D31).** SwiftUI with one Metal compositor and no
third-party dependency. The Reader has no network code, and a CI guard enforces it (RD-02).
Incoming files are copied into a private library; maps are excluded from device backup and field
data is included. Editions are keyed by map id and the user confirms a replacement; there is no
update channel. Location uses When-In-Use authorisation only. The iPad authoring app opens
`.bcmap` read-only with the same view component and keeps no library.

### iPad authoring app

**Same engine, second host (PD-D1).** The iPad app links the same engine through the same UniFFI
surface and reads and writes the same `.bcarto` with the same Commands, undo, SQL expressions and
display-list renderer. Content a phase cannot edit is still loaded, kept and saved intact.

**Code structure (PD-D2 to PD-D6).** Swift is shared by dual target membership in place: shared
files stay under `app/Sources` and are listed in the iOS project spec. Nothing moves and nothing
becomes `public`. The Mac keeps `MapDocument: NSDocument`; the iPad target declares its own
`MapDocument: UIDocument` with the same member surface. One edit core, `DocumentSessionCore`,
owns edits, undo registration, pending edits, checkpoints and locks for both hosts. Its contract
tests are written against the Mac first, and the extraction must keep them passing. Six host
seams (prompts, file access, canvas, resources, style, pasteboard) replace the AppKit couplings.
The iPad binary holds no CartoAgent, MLX or Hub code in P1 to P3.

**Shell, input and parity (PD-D19 to PD-D24).** A custom container lays out the Studio v1 panes
by scene width in four tiers, down to a compact tier that stays fully editable. Workbench,
Drawing Board and Proof Room all do real work in P1. One input router serves finger, Pencil and
pointer with hit metrics per kind; a drag is provisional until release and one gesture is one
Undo. Parity is tracked against every route in `docs/design/studio-routes.md`. A capability the
iPad lacks is shown disabled with its reason, through an iPad overlay on the capability registry.
A row missing from the overlay is unavailable, so Mac work never fails because of the iPad.

**Phases (PD-D22, PD-D27, PD-D28).** P1 is style and label parity on documents made on the Mac;
New Map waits for import in P3. P2 adds page layout, export and publishing through the shared
engine operation. P4 uses the system model only, in a named bounded scope, and amends ADR 0004
when it is scoped.

**Document class and save (PD-D7 to PD-D9, PD-D16).** `UIDocument` with a document-browser launch
scene and the Mac's type, `com.bettercartography.bcarto.project`. `contents(forType:)` returns
only a token on the main thread. The snapshot and the write run in the background write and can
be cancelled through a new FFI export. Nothing is written to a package during open.

**Safety on synced storage (PL-D25, PD-D10 to PD-D15).** Every package read and write is
file-coordinated, and every member is downloaded before opening. The database is never opened
inside a synced package (ADR 0003's working copy). Conflicts are shown and never merged.
`manifest.json` gains a consistency stamp written last; a package whose stamp does not match its
files is refused as torn. The engine inspects compatibility before open. Content this build
cannot save without loss opens under a lock, and unknown top-level `project.json` keys are
carried through. A recovery checkpoint follows every accepted Command, and full saves into the
package follow a cadence that depends on the location. Identity follows location and content
digest, not the inode, and a copy is forked in memory. The Mac must adopt the same policy before
an iPad build reaches a tester; that changes a Mac document-safety contract and needs the owner's
confirmation (open decision 12).

**Sync test first (owner decision 11, PD-D11).** The large-database iCloud Drive test is the
first work of the iPad track, on a real Mac and iPad, and the iPad release waits on it. Its
result chooses the save strategy.

### Engine on iOS

**Targets and floor (PL-D2, PL-D3).** `aarch64-apple-ios` and `aarch64-apple-ios-sim` only: no
x86_64 simulator, Mac Catalyst or visionOS. One deployment floor, 27.0, covers the engine slices,
the native libraries, the terrain metallib, every Swift package and both apps.
`scripts/check-deployment-target.sh` stays one equality group that gains the iOS entries.

**Native dependencies (PL-D4 to PL-D7).** Pinned source tarballs are built with CMake by one
script from one manifest under `deps/native/`, which the Mac's static path (#72) also uses.
Codec parity with the Mac has to be shown by a committed codec matrix, not assumed. The shipped
`proj.db` is one canonical file, the one in the pinned PROJ 9.8.1 bottle that the Mac release
ships. It is checked at build and at launch in every bundled mode, because terrain layers are
pinned to its hash and a generated file is not byte-reproducible (the proof's notes report this
for PROJ 9.9.0). GEOS
ships as one embedded, signed dynamic framework. There is no static fallback: if static GDAL or
spatial cannot resolve GEOS from the framework, the iPad track stops and the owner is told why.

**DuckDB and the linked runtime mode (PL-D8 to PL-D10).** DuckDB is built statically with
spatial, `core_functions`, `json` and `parquet` linked in. The engine gains a third runtime mode,
*linked*, beside *installed* and *bundled files*: no `INSTALL`, no `LOAD`, and every connection
checks that spatial is loaded and fails with a named error otherwise. Which GDAL and PROJ spatial
uses on iOS is not decided here. Three candidates are tried in a fixed order against six
acceptance criteria, and a gate in the foundation track accepts the result.

**Network, Skia and platform gates (PL-D11 to PL-D13).** No libcurl on iOS. The engine returns a
typed "no transport" error until P3 adds a UniFFI callback that the host implements with
`URLSession`. The vendored Skia typeinfo patch (#95) applies to every Apple target. macOS-only
`cfg` gates widen to `target_vendor = "apple"`; on iOS job cancellation is in-process and no
socket is created.

**Resources and frames (PL-D14, PL-D16, PD-D17, PD-D18, PD-D29).** Desktop compile-time caps
become a process resource profile, passed once before the first engine is created. Its defaults
equal today's constants, so the Mac does not change. MSAA stays at 4; memory is controlled by a
drawable scale ladder, and a reduced scale is shown to the user. P1 and P2 draw existing terrain
with the CPU executor.

**One XCFramework, one FFI surface (PL-D17).** Up to three slices with identical UniFFI
checksums. Exported items carry no platform `cfg`. A new FFI method exists on every platform, and
a platform that cannot perform it returns a typed error (PD-01).

### Repository layout and licence

Both apps live under `app/iOS/` with one xcodegen spec, separate from `app/project.yml` (PL-D18).
iOS-only scripts live under `scripts/ios/`; the native manifest and build script under
`deps/native/`. `app/` stays the proprietary directory: `app/LICENSE` is retitled to cover the
macOS, iOS and iPadOS applications, and ADR 0007's decision is unchanged. Engine changes for iOS
stay Apache-2.0. No team ID, certificate, profile or API key is committed.

Each document type has one exporter per platform, and the other app imports it (PL-D19). The Mac
and iPad apps own `.bcarto` on their platforms. The Reader owns the published-map type on iOS
and the iPad app opens it at alternate rank (the default opener is open decision 8).

The reader and iPad designs name some paths and workflows differently (`app/Reader`, `app/iPad`,
`app/project-ipad.yml`, an `ipad.yml` workflow, a `Reader (iOS)` job in `ci.yml`). Layout and CI
follow the platform decisions here and in the next section. The mechanisms of RD-D25, PD-D2 and
PD-D25 stand: reader-only and iPad-only changes skip the Mac jobs, and shared Swift files stay in
place.

### CI

A pull request whose changed paths are all under `app/iOS/` or `scripts/ios/`, or CI-ignored, is
classified iOS-only by a Guard output computed in `scripts/local_ci_plan.py` (PL-D20). It runs
Guard, runs neither Mac job and takes no Mac slot in the window or the queue. The workflows'
`paths:` lists do not change. The classification lands before any file exists under `app/iOS/`.

A separate `ios.yml` builds and tests in the simulator in three stages, each entered on evidence
(PL-D21): advisory, on a nightly schedule, by hand and on pushes to main that touch iOS paths;
then required for pull requests that touch `app/iOS/`; then required for engine-affecting changes,
only by owner decision. While the job is advisory, an iOS-only pull request merges on Guard and
its review, and the author puts the local iOS run in the pull request body. iOS saves one bounded
cache family, from main and nightly runs only (PL-D22).

Rendering parity is a golden subset run inside the simulator against the committed Mac
references, with a required count of executed comparisons (PL-D23). Today a golden test passes
with zero comparisons when spatial or its fixtures are missing, so a passing run alone proves
nothing.

### Distribution

TestFlight and the App Store only, with two App Store records, under the owner's Apple Developer
Program membership (PL-D24). There is no Developer ID path and no Sparkle on iOS. The team ID
arrives through a gitignored xcconfig when device builds start. Simulator acceptance is the rule
until then, and the first uploads are made by hand.

The Reader is free, has no purchase path and sets `ITSAppUsesNonExemptEncryption` to `NO`
(PL-D26). The iPad app is free and ungated in TestFlight behind an `EntitlementProvider` seam
(PL-D27). Its pricing and its export-compliance declaration are owner gates (open decisions 17
and 18). Each app ships a privacy manifest with tracking off and no collected data.

### Milestone and process

One milestone with index #1500, label `area:ios` and three slice prefixes: `[iOS F nn]`
foundation, `[iOS R nn]` publish and reader, `[iOS P nn]` iPad (PL-D30). Slices are filed from
the roadmap and follow the standing process. A gate with no agent work carries `type:epic` and
`needs-human` and is never labelled `blocked`, because the round planner treats a `blocked`
dependency as satisfied (PL-D31). Foundation slices that touch full-gate paths are batched
(PL-D32). #86's document-safety tasks are mapped to named iPad slices (PL-D29).

## What this amends

- **PLAN.md §3.9.** "iPad authoring" leaves the non-goals. iPhone and iPad apps stay outside
  Mac 1.0 and are scoped in a new §3.11; section numbers are frozen. §5 gets a dated paragraph:
  the milestone is active, independent of the feature sequence, and supersedes iPad discovery.
  §7.1 gains the iOS identifiers and distribution, and the §8 risk row notes the selection.
- **PLAN.md §4.2.** The table keeps describing the Mac app; its rows and numbers are not
  edited. This ADR records how the decisions apply on iOS and iPadOS. Decision 4 (data engine):
  spatial is linked statically under the linked runtime mode. Decision 5 (raster and formats):
  a source-built static prefix from one manifest, GEOS as a framework. Decision 6 (UI): UIKit
  and SwiftUI hosts beside AppKit on the Mac. Decisions 7 and 8 (agent runtime, model
  distribution): the iPad's P4 uses the system model only and downloads nothing. Decision 10
  (minimum platform): macOS, iOS and iPadOS 27.0 as one floor.
- **ADR 0006**, amendment of 2026-12-31. The Mac decision is unchanged. The iOS and iPadOS apps
  target 27.0, all deployment targets are equal, and only the two Apple silicon iOS Rust targets
  are built. The canonical `proj.db` rule binds #72: a source-built Mac PROJ ships the same bytes,
  or both platforms change together.
- **ADR 0007**, addendum of 2026-12-31. `app/` also holds `app/iOS`, covered by `app/LICENSE`;
  on iOS the dynamic GEOS is an embedded, signed framework. The decision itself is unchanged.
- **ADR 0008**, amendment of 2026-12-31. Direct distribution first remains the Mac decision. The
  iOS and iPadOS apps ship only through TestFlight and the App Store, and the `FileAccess`
  abstraction gets an iOS implementation.
- **ADR 0011**, amendment of 2026-12-31. iPad discovery leaves the Post-1.0 candidates
  (decision 8 there). The iOS milestone runs beside the required sequence, whose order is
  unchanged.
- **ADR 0012**, amendment of 2026-12-31. A `host-only` row names its binding per host (AppKit,
  UIKit or SwiftUI). A capability a host lacks is reported unavailable, not hidden.
- **#86** (Post-1.0 iPad discovery) is superseded by milestone 22. The owner chose full authoring
  over a companion; no slice depends on #86.
- **#420.** Its admission gates are waived for the iOS apps by the owner on 2026-12-31. The
  waiver is an owner decision, not validation evidence, and applies to nothing else in the
  Post-1.0 backlog.

Not amended: ADRs 0001 to 0003 (the iOS document layer applies ADR 0003's working copy), ADR 0004
until P4, ADR 0009's PROJ pin, and the Mac commercial policy of #407.

## Evidence

Engine-on-iOS proof: branch `ios/engine-spike`, draft pull request
[#1501](https://github.com/johnymontana/better-cartography/pull/1501). The work stopped there
for the handover; [the status document](../ios-status.md) records what it reached.

Reported by the proof's stage notes and not yet independently verified:

- GDAL 3.13.1, PROJ 9.9.0, GEOS 3.14.1 and libtiff 4.7.1 build as static libraries for the
  simulator and pass a smoke test in the simulator.
- The engine builds a simulator static library with Skia and bundled DuckDB, and packages an
  XCFramework with Swift bindings.
- Rust test executables run in the simulator.
- A probe with DuckDB spatial linked statically runs in the simulator. Spatial shares the
  engine's one copy of GDAL and PROJ there, and the probe's transforms are bit-identical between
  DuckDB and the engine. That is the third arrangement of PL-D9; it is evidence for the gate,
  not its decision.
- A host app shell draws Metal frames in iPhone and iPad simulators with a stand-in engine.

Shown by the proof's last run, whose log and screenshots were read at the handover and which
was not repeated independently:

- The engine, linked into the host app with the library that links spatial, opens the Tetons
  sample in the iPhone 17 Pro simulator (iOS 26.5) and draws it: relief, lakes, rivers and
  labels. It pans and zooms, saves the document and reopens it, and the Mac's command-line
  tool opens the package written there.
- Relief is rendered on the CPU in that build, because the engine's Metal terrain path is not
  available on iOS: the first Tetons frame takes about 90 s. The vector sample's first frame
  takes about 0.9 s.

Not done:

- Nothing has run on a device.
- There is no HTTP transport on iOS.
- The proof targets iOS 26.0, because only an iOS 26.5 simulator runtime is installed; the
  decision is 27.0 for both apps. It also uses PROJ 9.9.0 where the release pin is 9.8.1, and
  it links GEOS statically where the decision is an embedded dynamic framework.

No device has run anything. Nothing is measured for memory, GPU behaviour, GPS, Pencil, iCloud
sync or download size. The designs' byte sizes, memory budgets, times and effort ranges are
estimates until their spikes measure them. Proof results are stopgap evidence: a slice cites one
only after it is repeated on the iOS 27 runtime at a 27.0 minimum with the pinned PROJ (PL-50).

## Open owner decisions

These questions were open on 2026-12-31. Dated decisions supersede the recommendations.

Published map and Reader:

1. **Decided 2027-01-01.** For requirement 2(a), the [format 1.0 default](https://github.com/johnymontana/better-cartography/issues/1509#issuecomment-8294017503)
   keeps type and linework sharp through 4× on a 3× phone and shows the 8× zoom limit.
   Relief detail depends on the elevation data and engine limits.
2. Which rights classes gate a published map, and whether a credit line the Reader draws
   permanently on view sheets counts as visible attribution. Recommendation: `Printing(credits)`
   for pixels the engine renders, `Redistribution` for attribute values, titles and label strings,
   both for a tile service's own pixels; accept the Reader-drawn line; confirm with counsel.
3. Cut lines for the first App Store release: ladder view sheets in the publish UI, photos on
   notes, GPX export from the Reader. Recommendation: ladder sheets after sizes are measured,
   photos only if on schedule, GPX in Reader 1.1.
4. Sample maps bundled with the Reader. Recommendation: a Natural Earth world map and the Tetons
   sample; nothing made from restricted sources.
5. The wording that the position dot is an aid and not a navigation instrument. Recommendation:
   one plain sentence on the Position sheet and in the store text.
6. **Decided 2027-01-01.** The owner confirmed `.bcmap` (`com.bettercartography.bcmap`) and
   `.bcfield` (`com.bettercartography.bcfield`) and [froze format 1.0](https://github.com/johnymontana/better-cartography/issues/1509#issuecomment-8294017503).
7. Advisory-only onward sharing, and an author-typed return hint in the file. Recommendation:
   accept both.
8. The default opener of a published map on an iPad with both apps. Recommendation: the Reader.

iPad authoring:

9. Device floor and document envelope. Recommendation: M1 or later with 8 GB, and databases up
   to 2 GB qualified (PD-D26), confirmed by device measurement; TestFlight only until then. An
   update cannot narrow the supported devices, so the first App Store release fixes it.
10. An iCloud container. The designs differ. The iPad design recommends none in the first
    release: projects open in place from user-chosen iCloud Drive folders, which needs no
    entitlement. The platform plan recommends a container for the iPad app from its first
    document slice, with the Mac joining when the owner creates its provisioning profile.
11. If whole-package replacement fails the sync rule, may saves on file-provider locations write
    `project.json` and `manifest.json` in place? Recommendation: yes, on those locations only,
    after the sync test shows it passes.
12. May the Mac stop forking and writing identity into a package at open, and adopt the shared
    location-and-digest policy (#496, #521)? Recommendation: yes, before any iPad build reaches a
    tester.
13. Under touch, are committed view changes on the Undo stack? Recommendation: not on iPad; then
    enable the three-finger undo gestures on the canvas.
14. Fonts. Recommendation: let users add font files; bundle only openly licensed fonts the
    samples need; always report substitutes.
15. How PROJ grids reach an iPad. Recommendation: ship none in P1 and refuse by name; decide
    before P1 reaches TestFlight.
16. Is opening published maps required in the iPad app's first TestFlight build?
    Recommendation: only by its App Store release.
17. Pricing of the iPad app. No recommendation. Due before any App Store submission.
18. The export-compliance declaration for the iPad app; the engine carries DuckDB's mbedTLS and
    `ring`. Recommendation: decide from a symbol inventory of a release binary. Due before the
    first upload of any iPad build, TestFlight included.
19. P4: the bar the system model must meet, and whether edits ship with it. Recommendation:
    inspections first, reversible edits after an iPad eval subset passes a bar the owner sets.
20. Model hosting, if an MLX profile ever qualifies on an iPad. Deferred.

Platform:

21. Pin developer Macs to PROJ 9.8.1 so terrain prepared locally opens on an iOS build.
    Recommendation: yes; until then cross-device fixtures come from CI.
22. Apply the `proj.db` launch check to the current Mac preview. Recommendation: yes, in every
    bundled mode.
23. iOS and the merge gate. Before P1 exit, does an iPad build failure block Mac pull requests
    that touch shared files? Recommendation: no, advisory. When is the iOS job required for engine
    changes? Recommendation: only on the criteria the design contract states for CI stage 2.
24. Publish a prebuilt native prefix as a release asset. Recommendation: not now.
25. The licensor line in `app/LICENSE`. Recommendation: the App Store seller's name, filled in
    when the file is retitled.

The owner also supplies what no one else can: the team ID and signing identity, a test iPad, the
App IDs with their capabilities, the two app records, and the privacy policy and support URLs.
None of it blocks simulator work. All of it blocks device installs, the sync test and TestFlight.

## What this ADR does not decide

- Pricing or any purchase mechanism for the iPad app, a Mac App Store build (#83), or any change
  to #407.
- Dates, or any change to the Mac 1.0 sequence and its gates.
- Which GDAL and PROJ DuckDB spatial uses on iOS (PL-D9). Evidence decides it.
- The [published-map contract](../design/published-map.md) sets the format 1.0 densities,
  codec thresholds and parity tolerances from the Mac measurements.
- The vector plane. It needs an amendment to this ADR.
- The scope of P2 to P4 beyond the phase list. Their issues are filed when the previous phase's
  gate closes.
- MLX on iPad.
- Two mechanisms on which the designs differ. How the iPad host supplies native resource
  admission without CartoAgent: a shared package of the model-free files (PL-D15) or its own
  implementation of the four-method protocol (PD-D6). Whether the Metal terrain kernels are
  ported before P3 in any case (PL-D16) or only if CPU timing misses its target (PD-D29). The
  roadmap's slices settle both; each keeps CartoAgent and MLX out of the binary until P4.
- Device qualification. No claim about memory, GPU, GPS, Pencil, iCloud sync or download size
  follows from simulator evidence.

## Alternatives considered

- The full engine in the Reader — excluded by owner decision 6; it also puts static spatial,
  app size, memory and export compliance on the path of a free viewer.
- A frozen vector drawing in the Reader through a Rust draw core, now — needs `carto-core` and
  Skia proven on iOS first. Kept as a reserved optional plane.
- A vector renderer, label placement or reprojection written in Swift — a second implementation
  of engine behaviour.
- MBTiles or PMTiles, GeoPDF or GeoTIFF, or a ZIP or package directory as the container — no
  pages, alpha planes, lattices or exact toggles; packages travel badly through AirDrop and Mail.
- GPX as the return format — loses per-fix accuracy, note anchors, binding to the map edition
  and idempotent re-import.
- A companion-only iPad app or a reduced document model (#86's comparison) — the owner chose
  full parity in phases.
- One app for reading and authoring — the owner chose two: a free reader with no purchase path,
  and an authoring app behind a pricing gate.
- Mac Catalyst, or the iPad app offered on the Mac — the Mac app is the Mac product.
- A 26.x minimum to match the installed simulator runtime — contradicts the equal-targets rule.
- A shared Swift package for Mac and iPad views now — forces `public` on every shared
  declaration and touches most open pull requests under `app/Sources`.
- The SwiftUI document protocol new in iOS 27 — hides file coordination. Kept as a later option.
- Opening DuckDB inside the synced package, or merging conflicts automatically — unsafe under a
  file provider that replaces files underneath the app.
- vcpkg for the native prefix — it ships GDAL 3.12.4. Static curl with its own TLS stack —
  bypasses system trust, proxy and transport policy. Static GEOS with a relink offer — owner
  decision 12. The bundled DuckDB crate plus a C++ shim — two compilations of DuckDB's internal
  headers that must agree silently.
- A top-level `ios/` directory or an Apache-2.0 reader — owner decision 10.
- Adding `app/iOS` to the workflow path filters, or iOS as a fourth `ci.yml` job from the start —
  the first leaves iOS-only pull requests with no gate; the second slows a saturated Mac gate.

## Consequences

- The two apps have independent paths. The Reader needs only engine work on the Mac side and a
  Swift app, so it can ship while the engine on iOS is unproven. If static spatial or the GEOS
  framework fails, the iPad track stops and the Reader continues.
- The engine gains a published-map writer, verifier and reference reader, `.bcfield` intake, the
  linked runtime mode, a process resource profile, a host HTTP transport, and package stamp,
  compatibility inspection, recovery checkpoint and cancellable write. Each is engine behaviour
  available to the CLI, and the FFI surface stays identical on every platform.
- The Mac changes too, under the full Mac gate and Mac review: the edit core extraction, the
  identity policy, the Publish command, the `proj.db` launch check, the packaging script and the
  deployment-target script. One canonical `proj.db` is shared by the Mac release and iOS.
- "One behaviour, one place" has one named exception, bounded by an oracle and shared fixtures.
  The capability registry stays one engine-owned registry; bindings and availability are stated
  per host.
- CI gains a second platform. iOS-only pull requests take no Mac slot, and until the iOS job is
  required nothing compiles iOS code before such a pull request merges. The run on main and the
  author's local run carry that evidence.
- Distribution gains App Store obligations the Mac's direct path does not have: two app records,
  privacy manifests, an export-compliance answer, review, and TestFlight as the only beta channel.
- Claims stay truthful. Simulator evidence is labelled as such; device steps are `needs-human`
  with a written protocol; each iPad build states what it does not do.
- The milestone runs beside 3D, M5.2 and Studio UI and competes for the owner's review time. The
  platform plan's stop rule applies: if a Mac 1.0 gate slips because of iOS review load, the owner
  pauses the milestone.
