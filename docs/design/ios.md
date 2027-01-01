# iOS apps · Reader and iPad authoring

[Milestone 22](https://github.com/johnymontana/better-cartography/milestone/22) · [Execution index and owner acceptance #1500](https://github.com/johnymontana/better-cartography/issues/1500) · [Published map format](published-map.md) · [Slices and dependencies](ios-roadmap.md) · [ADR 0019](../adr/0019-iphone-reader-and-ipad-authoring.md) · [Status](../ios-status.md)

**Owner direction, 2026-12-31.** Build two iOS apps on the existing engine: a free universal
Reader for published maps, and an iPad authoring app at full parity with the Mac app, delivered
in phases. Milestone 22 runs independently of the execution sequence in
[AGENTS.md](../../AGENTS.md). This contract ships no change to any application.

## Status of this contract

- **Decided.** The owner decisions in #1500 (numbered 1 to 17 there and cited below as "#1500
  decision N") and the names and identifiers in its Context. ADR 0019 records the same decisions
  as owner decisions 1 to 19. Design decisions carry the ids RD-D (Reader and published map),
  PD-D (iPad) and PL-D (platform); the register is at the end.
- **Evidence.** Nothing described here is built. The only evidence is the unfinished
  engine-on-iOS proof on branch `ios/engine-spike` (draft pull request #1501); *Evidence on
  2026-12-31* states exactly what it reports.
  A figure called a target, an estimate or a placeholder awaits measurement, and the spike that
  measures it is named.
- **Open.** *Open owner decisions* lists what the design leaves to the owner, each with the
  design's recommendation. A recommendation is not a decision.

| Ids | Meaning | Defined in |
| --- | --- | --- |
| RD-01 to RD-31 | Reader requirements | *Better Cartography Reader* |
| PM-01 to PM-30 | Published-map format and publishing requirements | [published-map.md](published-map.md) |
| PD-01 to PD-38 | iPad requirements | *Better Cartography for iPad* |
| PD-E1 to PD-E16, G0 to G5 | Engine and FFI items for the iPad; gates before iPad feature slices | *Engine items and gates* |
| PL-01 to PL-51 | Platform requirements | *Shared platform* |
| S1 to S12 and S9b, S-NAME, SP-n | Spikes of the reader, iPad and platform designs | *Spikes*; named where a claim depends on one |

Code references were checked at `400cf1343`. Recheck a path or a line before relying on it.

## Scope

| | Better Cartography Reader | Better Cartography (iPad) |
| --- | --- | --- |
| Bundle identifier | `com.bettercartography.reader` | `com.bettercartography.ipad` |
| Devices | iPhone and iPad, one universal app | iPad |
| Minimum OS | iOS and iPadOS 27.0 | iPadOS 27.0 |
| Audience | The cartographer and anyone a map is sent to | The cartographer |
| Opens | Published maps (`.bcmap`) | `.bcarto` projects; published maps, read-only |
| Writes | Field data (`.bcfield`) for return to an authoring app | `.bcarto`; published maps and exports from P2 |
| Engine | None. Decodes a baked file in Swift | The same engine and FFI surface as the Mac |
| Price | Free, no purchase path | Free and ungated in TestFlight; pricing is an owner gate before any App Store release |
| Desktop basis | None | Studio v1: Workbench, Drawing Board, Proof Room ([studio.md](studio.md)) |
| Track in #1500 | Publish and reader | iPad |

Both ship through TestFlight and the App Store only, as two App Store records with no universal
purchase. The foundation track (engine on iOS and shared code) serves the iPad app; the Reader
does not depend on it.

**Reader, first release (#1500 decision 2), all four required:** (a) offline pan and zoom, sharp
at any zoom, with no network; (b) GPS position on georeferenced maps; (c) legend, layer toggles
for the groups the author chose, and tap a feature for its name and attributes; (d) notes and
tracks that return to the authoring app. "Sharp at any zoom" is the owner's wording as ADR 0019
records it (owner decision 2). The design meets it to a stated depth only; whether that is
accepted is open owner decision 1.

**iPad, phases (#1500 decision 5):** P1 open, style and labels; P2 page layout and export; P3
data acquisition and terrain; P4 the local assistant where the system model is available. P0
(foundations) precedes them.

### Non-goals

- The Reader does not run the engine and cannot edit, re-style, reproject or re-place labels. No
  app turns a published map back into a document (PM-01).
- No iPhone authoring. No Mac Catalyst, visionOS or x86_64 simulator build (PL-D2); "Designed for
  iPad" availability on Mac and visionOS is off at first release.
- No cloud inference, Private Cloud Compute or model download in the inference path (ADR 0004).
  MLX models on iPad are considered only after measurement on real iPads.
- No simultaneous editing and no merge. Two devices editing one document get a conflict chooser.
- No direct distribution on iOS. ADR 0008 remains the Mac decision.
- In the Reader: no account, analytics, third-party SDK, update channel, store or purchase, and
  none of the items in RD-30.
- The milestone is outside Mac 1.0 and does not change the order of any other milestone.

## Contracts carried over from the Mac app

These hold on iOS unchanged. The right column names where this contract applies them.

| Contract | Source | On iOS |
| --- | --- | --- |
| One behaviour, one place: logic the CLI would need lives in the engine | AGENTS.md conventions | iPad: PD-01. Reader: the engine writes every byte and decides everything cartographic; six named algorithms are ported to Swift under a recorded exception (RD-D26, RD-29, ADR 0019) |
| Every mutation is a `Command` with apply and revert; one committed gesture is one Undo | AGENTS.md; ST-10 | PD-05, PD-24. Publish profiles and field import are Commands (PM-21, PM-28) |
| Rendering consumes the display-list IR only | AGENTS.md | iPad uses the same renderer (PD-D1). The Reader draws no cartographic content: its overlays are chrome (RD-D23, RD-D29) |
| Styles are constants or SQL evaluated by DuckDB; no second expression language | AGENTS.md | PD-D1 |
| The database works on a per-document copy; packages are written whole | ADR 0003 | PD-07, PD-09, PD-14, PL-41 |
| Document identity survives transfer; a copy is a fork | Mac document contracts (#496, #521) | PD-13, with a Mac change (PD-D10) |
| Pending drafts, marked text, insertion point and scroll survive a layout change | ST-05 | PD-21, with new triggers: rotation, the software keyboard, window resize, sheet detents |
| A mode switch alone does not dirty the file, create history, start a job or send a prompt | ST-03 | PD-19. Viewing a published map writes nothing to it; toggles and camera are app state |
| Dismissal neither approves nor stops; Stop and Apply are explicit | ST-06, ST-13 | PD-23, PD-35. A swipe or an outside tap is a dismissal |
| Truthful progress, Stop and unavailability; no success for work not done | AGENTS.md process rules; ADR 0012 | PD-28, PD-31, PL-27; RD-06, RD-07, RD-30 |
| Local-only inference | ADR 0004 | PD-06, PD-35, PL-40. The Reader has no network code at all (RD-02) |
| All deployment targets are equal | ADR 0006 | PL-03: one group at 27.0 |
| Licence follows the directory; GEOS links dynamically | ADR 0007 | PL-30, PL-12 |
| Page and artwork coordinates | ADR 0015 | Sheet units of a published map (PM-07); page layout on iPad in P2 |
| PDF/X-4 production profile | ADR 0016 | PD-33: iPad output is labelled not print-qualified until validated |
| A UI pull request names its board and shows the running app beside it | AGENTS.md; ST-16 | RD-31, PD-37, *Design package* |

The rule that the shell stays AppKit and is not replaced by a SwiftUI window or split view
([adoption plan](reviews/698-native-adoption-plan.md)) was written for the Mac window and stays a
Mac rule. The iPad shell has its own decision (PD-D19).

## Better Cartography Reader

**What it reads.** A published map is one immutable file written by the engine. It holds rendered
tile planes for each *sheet* (a laid-out `page`, or a `view` extent without page furniture) at
several *levels*, georeference lattices for each map *frame*, feature-id grids, the attributes
the author allowlisted, legend entries, credits and identity. [published-map.md](published-map.md)
is the format contract. The Reader decodes and composites that file in Swift and links no Rust,
Skia, GDAL, PROJ or DuckDB (RD-D1, #1500 decision 3). Notes and tracks leave it as a `.bcfield`
file (PM-27) that the authoring apps import (PM-28).

**Who decides what.** The engine decides what is drawn, band splitting, label placement, legend
entries, scale ranges, the level-choice rule, georeference and accuracy figures, feature ids, the
allowlist, rights and findings. Swift owns sensors, gestures, windows, the library, field capture
and the evaluation of data the engine wrote. Six algorithms are ported to Swift because the
Reader cannot call the engine: lattice evaluation, tile addressing and level choice, id-grid
decode and tap search, the compose program, container validation and digest, and `.bcfield`
writing. `carto_core::published` is normative, the CLI's Rust reference reader is the oracle, and
engine-generated fixtures and a hostile-file corpus run in both test suites (RD-D26).

**First release.** Writer stage A (one composite plane per sheet, georeference, id grids, legend,
credits, `.bcfield` return) serves the first internal TestFlight build. Stage B (author-chosen
toggle groups as band planes, frame masks, the label table) is required for the App Store
release, because layer toggles are a first-release requirement. The Reader implements all of
format 1.0 from its first build, so later writer stages do not break installed readers (RD-D8).

### Modules

| Module | Content | Builds for |
| --- | --- | --- |
| `PublishedMapKit`, decode core | Container open and validation, manifest types, tile store, codecs, lattice evaluation, id-grid decode, level choice, compose plan, digest. Foundation, SQLite3, Compression, ImageIO and CryptoKit only | iOS 27.0 and macOS 27.0, so its tests run on a Mac host without a simulator |
| `PublishedMapKit`, view | Metal compositor view and camera. Used by the Reader, by the iPad authoring app and by the Mac's recipient preview (PM-24) | iOS 27.0 and macOS 27.0 |
| `FieldKit` | Notes and tracks store (SQLite, in Application Support, in device backup), recorder, `.bcfield` writer | iOS 27.0; store and writer also build on macOS for tests |
| Reader app | SwiftUI: library, map screen, panels, share | iOS 27.0, universal |

No third-party dependency (RD-D23). System frameworks: SwiftUI, UIKit, Metal, MetalKit, Core
Location, SQLite3, Compression, ImageIO, Core Graphics, Accelerate, CryptoKit and
UniformTypeIdentifiers; PhotosUI and AVFoundation only if photos ship.

### Screen inventory

Each row is a board of the design package; each state is a `--demo` state. Every board is
captured on an iPhone and on an iPad at regular width.

| Board | Screen | Purpose | States |
| --- | --- | --- | --- |
| `reader-01-library` | Library | Maps on the device | Empty (samples and how to add a file); list or grid with title, edition, date, size and field-data count; importing with progress; map file missing; low storage |
| `reader-02-open` | Open prompts | What to do with an incoming file | New map; update to a newer edition; older edition; already present; damaged; needs a newer reader (names the minimum reader version, lists nothing technical); not a published map |
| `reader-03-map` | Map | Pan, zoom, position, tap | Loading tiles; normal; maximum detail; page-up, north-up, heading-up; no georeference; outside the mapped area; approximate position; reduced-accuracy permission; location denied; recording a track; permanent credit line on a view sheet; the dot in two frames of one page |
| `reader-04-sheets` | Sheet picker | Switch between pages and views | One sheet (picker hidden); several; "Open this map" from a frame |
| `reader-05-layers` | Layers and legend | Toggle groups, read the legend | Groups with the author's defaults; "Not shown at this zoom"; the label-position statement; no groups (legend only); reset to the author's defaults |
| `reader-06-feature` | Feature info | What was tapped | One hit; several hits as a list; label hit; no allowlisted fields (title only); nothing here; add a note to this feature |
| `reader-07-find` | Find | Search titles and labels | Empty query; results with distance when a fix exists; no results; image-only map (says why nothing is searchable) |
| `reader-08-position` | Position | Accuracy and coordinates | Three accuracy figures; approximate tie; datum not stated; WGS 84 and frame-CRS coordinates with copy; the aid-not-instrument statement |
| `reader-09-note` | Note editor | Create or edit a note | At my position; at a tapped point; on a feature; sheet-anchored; with photos; waiting for a fix; poor-accuracy warning |
| `reader-10-field-data` | Notes and tracks | Review field data for a map | Empty; lists with filters; track detail (length, duration, accuracy summary); placed on an earlier edition; delete with confirmation |
| `reader-11-recording` | Track recording | Start, pause, stop | Idle; recording in the foreground; recording in the background; paused; interrupted and resumable; permission needed |
| `reader-12-share` | Share field data | Produce a `.bcfield` | All, or since the last share; optional author label; the author's return hint; export progress; system share sheet |
| `reader-13-map-info` | Map info | Identity, sharpness, credits | Title, edition, published date, source document id; sharp-to and maximum zoom for this device; findings the author accepted; credits and licences; onward-sharing advice; share the map file; delete the map (field data kept or deleted, asked) |
| `reader-14-settings` | Settings and about | App-level choices | Units; coordinate format; track sampling (5 m, 10 m, 1 s); privacy statement; versions; licences |
| `reader-15-access` | Features in view and Nearby | The textual alternative to the map surface (RD-23) | Features in view; Nearby with distance and bearing from the dot; a map with no pickable layer; a panel at the largest accessibility text size |

### Interaction and states

**Map surface.** The camera is a sheet, a centre in sheet units, a zoom in screen points per
sheet unit, and a rotation. Gestures: inertial pan, pinch, double tap, and two-finger rotate
(off while page-up is locked). The level comes from the rule in the manifest, never from a rule
in Swift. Tiles are decoded off the main thread, composed per tile into one texture and cached by
bytes: 128 MB of tile textures on devices with 6 GB or more, 64 MB otherwise with the prefetch
ring off. The dot, accuracy ring, heading cone, track line, note pins, selection highlight and
the view-sheet credit line are the Reader's own chrome in fixed styles and never pass through the
compose program.

**Sharp to a stated depth.** On a fixed sheet at the default 12 px per sheet unit, a 3x iPhone is
sharp to 4x magnification and stops at 8x; a 2x iPad is sharp to 6x and stops at 12x. Map info
shows the figures for the device in hand and the zoom badge reads "maximum detail" past the sharp
limit (RD-07). Relief is limited by the source DEM and by engine caps. This is how requirement
(a) ships in the first release (RD-D29); the owner's acceptance is open.

**Position.** A fix is placed by bilinear interpolation in the frame's forward lattice and then
the frame's affine; a tap goes back through the inverse. The Reader runs no PROJ. A fix is tried
against every frame of a page and a dot is drawn in each frame that accepts it, so a main map and
an inset can both show it; a tap uses the topmost frame. Three accuracy figures are shown and
never merged (RD-11). Orientation is page-up (default), north-up or heading-up; north is computed
at the user's position through the lattice, so it is right on rotated frames and away from a
central meridian. Baked type turns with the map; the Reader's controls stay upright.

| Condition | What the Reader does |
| --- | --- |
| Frame tied by a ballpark operation | Labels the dot "Approximate position" and shows no datum figure |
| Fix in a cell outside the projection's valid area, or outside the sheet | No dot; says the position is outside the mapped area |
| Sheet without georeference | No dot; the location control is disabled with the reason from the manifest; tracks and GPS notes still record |
| Reduced-accuracy permission | Says so and offers the system's temporary full-accuracy request |
| Heading accuracy negative or worse than 25 degrees | Widens the heading cone; heading-up falls back to page-up with a notice |
| Location denied | States it and how to change it; everything except the dot and GPS capture works |

**Layers and legend.** The Reader toggles exactly the author's groups, at most 16, starting from
the author's defaults. Labels were placed once with every group on: hiding a group removes its
labels and the others keep their positions. The panel says so: "Labels keep the positions chosen
with all layers shown." A group or a legend entry with nothing drawn at the current level is
listed under "Not shown at this zoom". Toggling recomposes the visible tiles.

**Tap and Find.** A tap searches the id-grid cells within 22 pt of the touch in every visible
pickable layer and returns the nearest ink per layer, topmost first, as a list. Hidden groups are
skipped. Tapping a label selects its feature. The card shows the title and the allowlisted fields
in the author's order with the author's display names. The highlight is drawn from the id grid and
is blocky at deep zoom; stated. Find searches titles and label strings on the device.

**Notes and tracks.** A note is anchored by `gps` (the device fix), `map` (a tap on a
georeferenced frame) or `sheet` (a tap where there is no georeference). Every fix of a track is
kept with its accuracy; nothing is dropped for being inaccurate. Points are committed every 10
points or 10 seconds, so a crash loses at most that tail. A track interrupted by termination is
closed as interrupted and can resume as a new segment. Location uses When-In-Use permission with
the system location indicator while recording in the background; the Reader never asks for Always
(RD-D31; S11 verifies a four-hour background recording on iOS 27). Every note and track stores
the map and build it was made on.

**Return.** "Share field data" writes one `.bcfield` for one map and hands it to the system share
sheet (AirDrop, Files, iCloud Drive, Mail, Messages). The Reader writes no GPX in the first
release; GPX comes from the authoring app after import.

**Library and editions.** Incoming files are copied into a private library, so a map stays
available whatever happens to its source. The key is the map id.

| Incoming file | Action |
| --- | --- |
| Newer (higher sequence, then later publication time, then build id) | "Update to edition N? Your notes and tracks stay." Atomic replace |
| Older | "This is an older edition than the one you have." Keeps the current one by default |
| Same build id, same digest | "Already in your library" |
| Same build id, different digest | Treated as damaged unless the user replaces it explicitly |
| Needs a newer reader, damaged, or not a published map | Refused with a plain message and a stable code; the library is unchanged |

The Reader never fetches a URL and never checks for editions; the author redistributes.

### Layouts

| | iPhone | iPad, regular width |
| --- | --- | --- |
| Library | Root list | Sidebar |
| Map | Full screen | Detail |
| Layers, Legend, feature info, notes | Sheets | Inspector column |
| Input | Touch | Touch; keyboard shortcuts for zoom, find and panels; pointer hover highlights the feature under the cursor |
| Windows | One | One, resizable, in 1.0 |

An iPad without GNSS reports whatever accuracy Core Location gives; the Reader shows it. The
layout of an iPad scene at compact width is not specified; the expected rule is to follow the
size class and use the iPhone layout.

### Requirements

**RD-01 · One free universal app.** "Better Cartography Reader", `com.bettercartography.reader`,
iOS and iPadOS 27.0, no purchase path, sources under `app/`, proprietary.

**RD-02 · Offline by construction.** The Reader contains no network code. A CI guard fails on any
networking API in its sources: URLSession, Network, WebKit, CFNetwork, NSURLConnection. The guard
is the extended local-only check of PL-40; for the Reader's directories its pattern also gains
CFNetwork and NSURLConnection, which PL-40 does not list. Every function works in airplane mode.

**RD-03 · Opening.** A `.bcmap` from AirDrop, Files, Mail, Messages or a Safari download opens in
the Reader, is verified by digest with progress, and is copied into the library so it no longer
depends on its source.

**RD-04 · Library.** The library lists maps with title, edition, date, size and field-data count,
works with no maps, and shows a missing map file without losing its field data.

**RD-05 · Editions.** An incoming file with a known map id is classified as newer, older,
identical or damaged, and the user is asked before anything is replaced. Field data is never
removed by an update.

**RD-06 · Refusals.** A file that needs a newer reader, is damaged or is not a published map is
refused with a plain message and a stable code, and nothing in the library changes.

**RD-07 · Sharp to a stated depth.** Pan and zoom are continuous. The Reader shows the sharp-to
and maximum magnification for the device in Map info and marks when the view is past the sharp
limit.

**RD-08 · Composition.** The Reader composites planes as the manifest's compose program states,
in encoded sRGB on a layer tagged sRGB, within 2/255 per channel of the Rust reference for
lossless planes.

**RD-09 · Budgets.** First tile within 300 ms of opening, no frame over 16.7 ms while panning a
cached viewport, visible viewport recomposed within 150 ms after a toggle, foreground footprint
under 250 MB. Verified on the lowest-memory device that runs iOS 27 (S3). These are targets.

**RD-10 · Position on any georeferenced frame.** A fix is placed through the frame's lattice and
affine for any CRS, on every frame that accepts it, including rotated frames and frames with
their own CRS.

**RD-11 · Accuracy.** Device, registration and datum accuracy are shown as three figures. The
ring is never smaller than 2 m plus registration. An approximate tie and reduced-accuracy
permission are labelled.

**RD-12 · Orientation.** Page-up, north-up and heading-up are offered. North is computed at the
user's position through the lattice. Heading-up falls back with a notice when heading accuracy is
poor.

**RD-13 · No georeference.** On a sheet without georeference the Reader shows the reason, draws
no dot, and still records tracks and GPS notes for return.

**RD-14 · Legend.** The legend lists the engine's entries with swatches under their groups and
marks entries not drawn at the current level.

**RD-15 · Toggles.** The Reader toggles exactly the author's groups, starts from the author's
defaults, can reset to them, and states that labels keep the positions chosen with all layers
shown and that a group may have nothing to show at the current zoom.

**RD-16 · Tap.** A tap returns the features within 22 pt in visible pickable layers, topmost
first, as a list. A label tap selects its feature. The selection is highlighted. The card shows
only allowlisted fields.

**RD-17 · Find.** Find searches feature titles and label strings on the device and says so when a
map has no searchable text.

**RD-18 · Notes.** A note can be made at the current position, at a tapped point or on a tapped
feature, with text, an optional category and optional photos, and stores how it was anchored and
with what accuracy.

**RD-19 · Tracks.** Tracks record in the foreground and background with When-In-Use permission,
keep every fix with its accuracy, persist at least every 10 points or 10 seconds, and survive
termination as a resumable track.

**RD-20 · Return.** "Share field data" writes a `.bcfield` for one map, bound to the map and
build it was recorded on, and hands it to the system share sheet. The file passes the engine's
`describe`.

**RD-21 · Credits.** On view sheets the author's credit line is permanently visible on the map,
up to three lines and never behind a tap. Map info lists every source with its credit and licence
text.

**RD-22 · Privacy.** The Reader collects nothing, needs no account, asks only for When-In-Use
location (and the camera if photos ship), and sends data off the device only in files the user
shares.

**RD-23 · Accessibility.** Every panel works with VoiceOver and Dynamic Type. The map offers
Features in view, Nearby, Find, and zoom and pan as custom actions. The product states that baked
map text cannot be resized or read aloud.

**RD-24 · Localization readiness.** All strings are in a String Catalog. Engine codes map to
localized text. Units and number formats follow the locale. Map content is shown as authored,
with its language tag.

**RD-25 · iPad.** At regular width the Reader uses a sidebar, detail and inspector layout with
keyboard and pointer support and the same functions as on iPhone.

**RD-26 · Coordinates.** The Reader shows WGS 84 coordinates and frame-CRS coordinates with the
CRS name, for the dot and for a tapped point, with copy.

**RD-27 · Onward sharing.** Sharing a map file shows the author's onward-sharing advice. The
advice is not enforced.

**RD-28 · Storage.** Maps are excluded from device backup, field data is included, and import
refuses before copying when space is short (file size plus 10 percent plus 50 MB).

**RD-29 · Conformance.** The Swift ports of lattice evaluation, level choice, id-grid decode,
composition, validation and `.bcfield` writing pass the engine-generated fixtures and the hostile
corpus in the package tests.

**RD-30 · Deliberate absences.** The first release has no account, network use, store or
catalog, update check, editing or re-styling, reprojection, label re-placement, measuring tool,
routing or navigation, geofence, GPX import or export, import of GeoPDF, GeoTIFF or MBTiles, live
location sharing, Watch or CarPlay app, widget, Quick Look thumbnail, 3D, Always location
permission, analytics or crash SDK, or purchase. The App Store text does not imply them.

**RD-31 · Design reference.** Every Reader UI pull request names the `design/ios-v1` board and
state it implements and shows the running app beside it.

Spikes that settle Reader behaviour: S3 (memory and speed of the compositor on the lowest-memory
iOS 27 device), S10 (decode exactness against the Rust reference) and S11 (background recording).
The other reader-design spikes concern the format and are in [published-map.md](published-map.md).

## Better Cartography for iPad

**Same engine, second host (PD-D1).** The iPad app links the same engine through the same UniFFI
surface (722 checksums, identical on every slice), reads and writes the same `.bcarto` package
and uses the same Commands, undo, SQL expressions and display-list renderer. Nothing about the
document is iPad-specific. Content a phase cannot edit is still loaded, kept and saved intact.
Only schema lag and unknown keys can lose content, and both are handled (PD-08, PD-E9).

### Code structure and sharing

| Rule | Content |
| --- | --- |
| Sources (PD-D2) | iPad-only sources live in `app/iOS/Authoring/`. A Swift file the Mac also compiles stays where it is under `app/Sources` and joins the iPad target through a marked block of shared sources in `app/iOS/project.yml`. No `public` modifiers, no module boundary and no file moves. Nothing under `app/Sources` moves before Studio Q06 (#1296) closes |
| Shared list | A file is listed only after it compiles for iOS, unchanged or through a seam. `scripts/check-ipad-shared.py` fails when a listed file imports AppKit or uses a denylisted symbol: `NSViewRepresentable`, `NSColor`, `NSFont`, `NSEvent`, `NSAlert`, `NSMenu`, `NSWorkspace`, `NSPasteboard`, `runModal`, `windowForSheet`, `onExitCommand`, `Color(nsColor:`, `Image(nsImage:`, `.buttonStyle(.link)`, `.listStyle(.bordered`, `.toggleStyle(.checkbox)`. The size of the first list is measured in P0 (S-SHARED), not assumed |
| Busy Mac files | This track does not edit a file with more than two open pull requests (PD-04). `MapWindowController.swift`, `LayerSourceSection.swift` and the Catalog views get iPad counterparts written new; they converge with the Mac later |
| `MapDocument` (PD-D3) | The Mac keeps `MapDocument: NSDocument`, unrenamed. The iPad target declares its own `final class MapDocument: UIDocument` with the same member surface: `engine`, `state`, `isLocked`, `performEngineEdit`, `performScopedEngineEdit`, pending-edit registration. Shared views compile against whichever host they are built into |
| One edit core (PD-D4) | `DocumentSessionCore` (Foundation and CartoEngine only, `@MainActor`, in `app/Sources/Document/`) owns the engine, `DocumentState` and refresh, `performEngineEdit` with one Undo registration, pending-edit flush before save, model checkpoints, the lock state and save tokens. Each host supplies a `DocumentChangeSink`. `DocumentSessionContractTests` is written first against the Mac document as it is today; the extraction keeps it green; the same test source then runs against the iPad document |
| No assistant code (PD-D6) | The iPad binary holds no CartoAgent, MLX or Hub code in P1 to P3. Native resource admission works without them (PL-23) |

Six host seams keep platform conditionals out of shared views (PD-D5):

| Seam | Purpose | Mac | iPad |
| --- | --- | --- | --- |
| `HostPrompts` | Confirmation, error and choice prompts as `async` calls; shared code never calls `runModal` or `windowForSheet` | NSAlert sheets | `UIAlertController`, sheets |
| `HostFileAccess` | Pickers, security-scoped access, bookmarks | NSOpenPanel and the existing grants | `UIDocumentPickerViewController`, scoped bookmarks in an app-local grants table |
| `CanvasHost` | `requestRedraw()`, visibility, drawable size and scale, whether GPU work is allowed | MTKView in an NSWindow | MTKView in a UIWindowScene |
| `ResourceHost` | Native capacity changes and the capacity epoch | CartoAgent's coordinator | The iPad's admission (PL-23) |
| `PlatformStyle` | Colours, fonts and control styles in `DesignSystem` | Current values | UIKit equivalents |
| `HostPasteboard` | Copy, paste, drag and drop; needed from P2 | NSPasteboard | UIPasteboard, drag interactions |

Start-up order, before any scene connects: bundled runtime, process resource profile, host
directories, native resource admission, then the first `Engine` (PD-06, PL-24). A failure shows a
blocking launch error that states the cause.

### Shell

**Scenes.** One `UIWindowScene` per open document; the Library is its own scene. Opening a
document that is already open activates its scene. A second window on the same document is not
offered in P1 (S-EXT investigates it and external displays, which mirror only).

**Container (PD-D19).** `StudioContainerViewController` lays out three panes from a pure
function: the shared `MapShellLayout` (thresholds 1100 and 900) extended with an iPad tier.
`UISplitViewController` is not used, because its automatic collapse cannot guarantee ST-05.
Sidebar and inspector are hosting controllers of shared SwiftUI views; on a tier change they are
re-parented, never recreated, so marked text, insertion point and scroll survive. The tier
follows the scene's width, not the device:

| Tier | Scene width | Layout | Typical case |
| --- | --- | --- | --- |
| Wide | 1100 pt and up | Sidebar 240 to 280 and inspector 310 to 340, both docked | 13 inch and 11 inch landscape, full screen |
| Medium | 900 to 1099 | Canvas with the inspector docked; the sidebar overlays | 13 inch portrait, large Stage Manager windows |
| Narrow | 700 to 899 | One temporary panel at a time over the canvas | 11 inch portrait |
| Compact | Below 700 | Canvas full width; Layers or Inspector in a bottom sheet with medium and large detents, undimmed at medium so the canvas stays live; the mode selector becomes a labelled menu | Split View halves and thirds, Slide Over, small windows |

The compact tier is fully editable: every operation of the current phase is reachable in it.
Minimum scene size 375 × 500 pt. Test widths: 375, 590, 678, 834, 1024, 1194, 1366.

**Modes (PD-D20).** All three Studio modes do real work in P1, as ST-03 defines them.

| Mode | Key | P1 content |
| --- | --- | --- |
| Workbench | ⌘1 | Layers, canvas, optional attribute table, contextual inspector |
| Drawing Board | ⌘2 | The active editor with docks parked, the tool palette, selection tools and a status strip. The default mode when no hardware keyboard or pointer is attached |
| Proof Room | ⌘3 | Map review, labelled as such because no page is targeted: the map without editing chrome and a findings list (label diagnostics, missing fonts, layers hidden by scale, render warnings, unresolved sources). Locate goes to the object in the editor and offers a return. Page proof arrives in P2 |

Mode, preferred docks and previous responder are scene state and are restored with the scene.
The mode control sits in the centre group of the navigation bar. Activity and Stop stay visible
in the bar without opening any history.

**Menus, keys, pointer.** The main menu is built with `UIMenuBuilder` and mirrors the Mac's File,
Edit, View, Map, Layout, Window and Help; it shows in the iPadOS menu bar and the keyboard
shortcut overlay. Keys keep their Mac meaning where the system allows: ⌘1, ⌘2, ⌘3; ⌘0, ⌘+, ⌘-;
⌘Z, ⇧⌘Z; ⌘S (Save Now), ⇧⌘S (Save a Copy), ⌘D, ⌘W, ⌘O (Library), ⌘,; ⌥⌘T, ⌃⌘L; ⇧⌘P
(Projection on Map, Place on Layout); ⌘. (Stop); Escape (cancels the gesture, then the innermost
transient). H, L and A are canvas-only and never fire in a text field. ⌘K stays reserved for Ask
Assistant and is not rebound; before P4 the item is shown disabled with its reason. System-owned
chords (⌘H, ⌘Space, ⌘Tab, Globe combinations) are not used. With a pointer or trackpad, scroll
pans, pinch zooms, handles have hover effects, and a secondary click opens the same context menus
as a long press.

### Route mapping

The Mac inventory, [studio-routes.md](studio-routes.md), is the parity baseline: 92 routes. The
iPad holds one `Route` per Mac action in a route table in the iPad sources (action, phase,
availability, menu path, key, touch path, capability row ids). `docs/design/ipad-routes.md` is
generated from that table; it does not exist until the slice that adds the table.

- Two tests: every action in `studio-routes.md` has exactly one `Route`; every `Route` marked
  available is registered in the menu builder and cites capability rows the iPad overlay marks
  available.
- A route that is not yet available is shown disabled with its reason. It is never omitted.
- Seven routes have no iPadOS counterpart and are recorded as such: Hide, Hide Others, Show All,
  Quit, Minimize, Zoom, Bring All to Front.
- The "Beyond the menu bar" families of the Mac inventory get the same treatment: each context
  menu, toolbar item, drop and canvas tool has a `Route`.
- The verification rule of `studio-routes.md` applies, with touch added: exercise the menu, the
  key and the touch path; check no selection, a valid selection, a locked selection, pending text
  and another document.

| Menu group | P1 | P2 | P3 | P4 |
| --- | --- | --- | --- | --- |
| App | About, Settings | | | Models (system model status) |
| File | Open, Close, Save, Save As (as Save a Copy), Duplicate, Revert | Save As Portable; Import Symbol, Import Editable SVG; Linked Images, Place Linked Image, Place; Export, Export Geographic Data, Export GPX | New Map; Import Data, Inspect and Import Local Data; Import Terrain, Generate Contours, Generate Class Polygons; Add Tile Layer, Add from URL | |
| Edit | Undo, Redo, Cut, Copy, Paste, Delete, Select All | Copy as SVG, Paste in Place | | |
| View | Workbench, Drawing Board, Proof Room; Zoom to Fit, In, Out; Pan Tool, Labels Tool; Layers Sidebar, Inspector, Style, Data, History; Attribute Table; Show Activity | Layout; Edit Anchors Tool | Geoprocessing, Catalog, Go to Place | Show Assistant |
| Map | Projection presets (4), Custom, Projection; Measurement Inspector; Thematic Classification; Layer Effects | Scale Representations | Visibility Analysis Settings; Geographic Features | Ask Assistant, Apply Proposal, Compare Before/After, Stop Assistant, Conversation History |
| Layout | | All 11 entries | | |
| Library | | Symbols, Graphic and Text Styles | | |
| Window | Welcome (as Library) | | | |
| Help | Better Cartography Help (offline) | | | |

### Input model

**One router (PD-D21).** `CanvasInput` is one overlay view over the `MTKView`. It classifies each
touch as finger, Pencil or pointer and reads hover, Pencil double-tap and squeeze, keyboard
modifiers and key presses. Tools receive abstract events (begin, move, end, cancel, hover, with
input kind and modifiers), so a tool is written once. Handles are drawn at the same size for
every kind; only hit regions change, and regions are spaced so they do not overlap.

| | Pointer | Pencil | Finger |
| --- | --- | --- | --- |
| Feature and label pick tolerance | 4 pt | 6 pt | 16 pt |
| Handle hit radius | 7 pt | 10 pt | 22 pt (44 pt target) |
| Rotation handle hit radius | 9 pt | 12 pt | 22 pt, handle drawn at least 44 pt from the quad |

If `canvasFeatureAt` takes no tolerance, one is added in the engine (S-PICK).

**Navigation and editing.** With the Pan tool one finger pans, pinch zooms about the centroid,
double tap zooms in and a two-finger tap zooms out. There is no rotate gesture: the frame call
has no rotation and terrain refuses non-zero rotation (#171). With an edit tool, Pencil and
pointer edit; one finger edits when "Edit with Finger" is on (a toolbar toggle, on until a Pencil
is seen in the session, following the system's "Only Draw with Apple Pencil" setting); two
fingers always navigate. A second finger landing during a one-finger drag cancels the drag,
restores the start and commits nothing. ST-10 holds for every input kind: a drag is provisional
until release; one committed gesture is one Undo with the Mac's action name; a cancel (second
finger, Escape, palm rejection, resign-active, a cancelled touch) restores the start.

**Precision under a finger.**

| Aid | Behaviour |
| --- | --- |
| Loupe | During a finger drag of a label or handle, a 120 pt loupe at 2× with a crosshair sits 60 pt above the finger. It samples the last rendered frame and costs no engine render |
| Disambiguation | If the finger's pick region holds more than one candidate, a popover lists them by name and layer at the touch point. Pointer and Pencil pick the topmost; long press or secondary click opens the same list |
| Numbers | Every drag has a numeric equivalent. A number-pad popover (digits, sign, decimal, unit, stepper, nudge arrows) opens beside the field or the selection and flips so it does not cover the target. With a hardware keyboard, fields take typing and Tab |
| Modifier bar | Without a hardware keyboard, three chips stand in for modifiers: Constrain, From Centre, No Snap; held, or latched by double tap |
| Pencil | Hover shows the pre-selection highlight and the handle under the tip. Double-tap toggles the current tool and Pan. Squeeze opens the tool palette at the tip. Pressure and tilt are unused: the Mac has no freehand tool |

**Tools by phase.** P1: Pan; Labels (select, move, rotate, hide, edit text, rotate to 0°, reset,
reset all in layer, numeric position and rotation), built on the shared `LabelGeometry.swift` and
the engine's label override Commands. P2: page artwork selection, transform handles, node and pen
editing, text on the page, guides and snap, representation anchors. P3: geographic vertex
editing; relief light with a directional control and a numeric equivalent.

**Text.** Label text, names and SQL expressions use the system keyboard. The expression field has
an accessory bar with column names, functions and operators and a completion popover. The
keyboard layout guide keeps the edited field visible. IME composition gets first refusal on
Escape and Return.

**Undo gestures.** The three-finger undo and redo gestures stay disabled on the canvas until the
owner rules on whether committed view changes belong on the Undo stack under touch (PD-D30).
Until then Undo and Redo are toolbar buttons, menu items and ⌘Z.

### Document layer and the iCloud Drive rule

`MapDocument` is a `UIDocument` and the launch scene is a document browser with a Library header
for recents, the sample and compatibility badges (PD-D7). The app declares
`com.bettercartography.bcarto.project` exactly as the Mac does. On My iPad and iCloud Drive are
the qualified locations; AirDrop and "Open in" deliver a copy. Third-party providers are not
qualified for directory packages: when a coordinated open fails the app offers "Copy to On My
iPad and open" (S-PROVIDER).

**The iCloud Drive rule (#1500 decision 7).** Projects open directly from iCloud Drive on Mac and
iPad in the first iPad release. That holds only if all of the following do:

1. Every read and write of a package is file-coordinated, and every member of the package is
   downloaded before it is read. A package with a missing member is still downloading; it is
   never opened partially (PL-41).
2. The database is never opened in place inside a synced package. Open copies it to a working
   copy in the app container; save writes a complete package (ADR 0003, PL-41).
3. Open writes nothing to the package (PD-07). A copy is forked in memory and the next save
   carries the new identity (PD-D9).
4. Every save writes a consistency stamp last, and no reader opens a package whose stamp does not
   match its files (PD-14).
5. Publication into the package follows the location (PD-12); durability between publications
   comes from the recovery checkpoint (PD-11).
6. Conflicts are shown and never merged (PD-15).
7. The large-database sync test is the first item of the iPad track and the release waits on it
   (PD-18, gate G5).

**Open, in order, before any edit is possible.**

| Step | What happens |
| --- | --- |
| 1 Materialize | For ubiquitous items, start the download of the package and every child and wait until each reports current. Progress, with Cancel |
| 2 Inspect | `package_compatibility(path)` (PD-E6), inside a coordinated read, returns schema version, stored minimum reader, engine version, document id, revision, database bytes, stamp state (consistent, absent, torn), unknown top-level keys and missing files. Outcomes: open; refuse "Needs a newer Better Cartography" with both versions; refuse a torn package after a bounded wait; open under the compatibility lock |
| 3 Storage preflight | Open needs free space of at least 1.2 times the package plus 512 MiB. The message names the shortfall |
| 4 Read | On UIDocument's background queue, `preparePackageOpen` copies the database and managed assets into the working copy with SHA-256 verification |
| 5 Identity | Decide with the identity table below. A copy is forked in memory and the document is marked edited |
| 6 Adopt | `adoptPackageOpen(prepared:)`, then one refresh |
| 7 Report | One open report: missing fonts with substitutes, linked sources that do not resolve on this iPad, terrain layers whose PROJ pin does not match, and content this phase preserves but cannot edit. The Proof Room repeats it (PD-17) |

The working copy lives under Application Support, excluded from backup, with file protection
"complete until first user authentication" so a background save works while the device is locked.
It is not `tmp/`, which the system may purge. PD-E3 makes the root host-supplied; whether it
already is configurable is unverified (S-WORKDIR).

**Compatibility lock.** A document whose content this build cannot save without loss opens locked
through the existing `isLocked` path: view and navigate, every save refused, the reason shown.
There is no degraded open that can still save. A document with a newer schema is refused whole,
before parsing, in the Library and at open.

**Save.**

- `contents(forType:)` runs on the main thread and returns only a save token (model change token,
  pending-edit generation, identity intent). It first flushes pending edits; a field that cannot
  be flushed safely defers the save and stays visible.
- `writeContents(...)` runs on UIDocument's background queue inside the coordinated write. It
  calls `engine.preparePackageWrite()` there, which the engine documents as worker-only, writes
  the candidate, and UIDocument replaces the package.
- On completion the core reconciles the token: edits made while the write ran keep the document
  edited; a failed write leaves it edited and shows the error.
- The write is cancellable (PD-E4): background-task expiry, Close and Stop cancel it; the
  candidate is discarded and the package is untouched.
- A data-changing save needs free space of three times the database plus 1 GiB (a save peaks at
  four database copies today) and says so. PD-E7 removes two of the copies for saves that changed
  no user table.
- Unverified: that UIDocument's safe-save hands a new or empty candidate directory for a package
  (S-UIDOC). Fallback: an item-replacement directory with `replaceItemAt`.

Save a Copy and Duplicate write a new identity to a new location. Revert rereads the package.
Save As Portable and every export need the atomic publisher on Apple targets and arrive in P2
(PD-E13).

**Recovery and publication are separate mechanisms (PD-D15).**

| Mechanism | Rule |
| --- | --- |
| Recovery checkpoint (PD-E8) | After every accepted Command, debounced 1 s, the engine's `project.json` bytes, document id, revision and the stamp of the package they are based on are written atomically to Application Support. From P3 the working database must also survive termination |
| Publication, local storage | Every 10 s while edited |
| Publication, file providers | No sooner than 30 s after the last edit and at most once per 2 minutes |
| Publication, immediate | Save Now, Close, resign-active |
| Resign-active | Write the checkpoint synchronously, begin a background task, request publication. On expiry cancel the write; the checkpoint remains |
| Relaunch with a checkpoint newer than the package | "Recover unsaved changes from <time>": Recover, Discard, Save a Copy. Recover is refused when the package no longer matches the checkpoint's base; Save a Copy is offered instead |

After the scene enters the background no Metal work is submitted. Jobs show "Paused while in
background" and resume; they never report success for work not done (PD-31).

**Identity (PD-D10).** The policy is shared and Foundation-only; the registry directory is
injected.

| Situation for a package whose document id is already recorded | Result |
| --- | --- |
| Same location, any inode | Same document. Sync replaced the files |
| Same location, and its `project.json` digest equals the digest last written here, or its revision descends from the recorded one | Same document (re-claim), even if an earlier session forked it by mistake |
| Different location, and the recorded location still holds that id | Copy: fork in memory; the parent is the old id |
| Different location, and the recorded location is gone | Move: adopt and update the record |
| Id never seen on this device (AirDrop, first sync) | Adopt |

Mac work that blocks P1: the Mac registry today treats a changed physical file as a copy and
publishes a forked identity into the package at open. If sync replaces a file with a new inode,
the Mac would fork a document the iPad just saved and write to it on open. The Mac adopts the
shared policy before the first iPad build reaches a tester. Whether iCloud replacement changes
inode or birth time is unverified (S-INODE). The change touches a Mac document-safety contract
and needs the owner's confirmation.

**Coordination and conflicts.** A change from another device with no local edits is reread
through the open pipeline. With local edits and a different incoming revision the app shows Keep
Mine, Use Other, Keep Both; Keep Both writes the other version as a sibling with a forked
identity. Unresolved `NSFileVersion` conflict versions are listed with device name and time;
losers are removed only after the choice is saved. A package deleted elsewhere while it has
unsaved edits offers Save a Copy from the working copy. Eviction of the package does not affect
the session, because the working copy is local.

**Consistency stamp (PD-E5).** `manifest.json` gains an optional `consistency` object:
`revision`, `project_sha256`, `database_bytes`, `database_sha256`. The write order inside a save
is database, `project.json`, then `manifest.json` last. A reader that finds a stamp that does not
match the files reports `PackageTorn`; on a file-provider location it waits and retries for up to
30 s before refusing. An older engine ignores the field on read and drops it on write, so a stale
stamp cannot survive an older writer. Absence means "not stamped", never "torn".

**Sync test.** Database sizes 50 MB, 500 MB, 2 GB and 5 GB; a style-only save, a small data edit
and a full replace; in both directions; for three save strategies: (A) whole-package replace with
a re-exported database, which is today's behaviour; (B) whole-package replace with the database
carried forward byte-identical (PD-E7); (C) in-place save of `project.json` and `manifest.json`
only. Measured: bytes uploaded, time until the other device can open, conflict versions, torn
states, offline then online, eviction and re-download, inode and identifier changes, and the Mac
registry's reaction. It needs a physical iPad, a device build and so the owner's team id.

*Pass rule:* a style-only save of a 2 GB package uploads at most 5 % of the database bytes and
the other device can open it within 60 s on the reference network; no torn package is opened
silently; no identity fork happens without a real copy. *Remedies in order:* B, then C. Strategy
C gives up whole-package atomic replacement on file providers and relies on per-file atomic
renames plus the stamp; that trade is an owner decision. If nothing passes at 2 GB the first
release states a smaller supported size for iCloud Drive, and the release still waits on the
test.

**Fonts, links, terrain pins, unknown keys.**

- Packages carry no fonts. The open report lists each missing family, its substitute and where
  it is used. P1 lets the user add font files registered for the process; whether Skia's font
  manager then resolves them is unverified (S-FONT). Bundling any font is an owner licence
  ruling.
- Links made on a Mac do not resolve on an iPad. P1 shows each as "Source not on this iPad",
  draws what the package holds and recommends Save As Portable on the Mac. Relink, refresh and
  local copy arrive in P3.
- Terrain layers open only on the PROJ version and `proj.db` hash that prepared them. The iPad
  build ships PROJ 9.8.1 and the canonical `proj.db` (PL-07). A document prepared on a
  development Mac with another PROJ shows no relief and says why (PD-32). The bundled Tetons
  sample and the gate fixtures are re-prepared with 9.8.1 before P1.
- Unknown top-level `project.json` keys are probably dropped on save today, because the wire
  type has no catch-all (inference; S-KEYS runs the test). PD-E9 carries them through verbatim.
  Unknown files in the package already survive.

**The document-safety tasks of #86** are tracked under [#1500](https://github.com/johnymontana/better-cartography/issues/1500)
decision 15. The linked slices identify where each task will be tested. The iCloud Drive
sync test and owner gates still apply.

| #86 task | Contract | Milestone 22 slices |
| --- | --- | --- |
| Transfer, open and reopen without Mac-only resources or absolute paths, including fonts, linked assets and caches | Check compatibility, report missing resources and test round trips (PD-02, PD-07, PD-17). | [P 07 #1569](https://github.com/johnymontana/better-cartography/issues/1569), [P 08 #1570](https://github.com/johnymontana/better-cartography/issues/1570), [P 12 #1574](https://github.com/johnymontana/better-cartography/issues/1574), [P 22 #1584](https://github.com/johnymontana/better-cartography/issues/1584) |
| Preserve unknown content or refuse before modification | Inspect the package and apply the compatibility lock before edits (PD-E9, PD-08). | [P 07 #1569](https://github.com/johnymontana/better-cartography/issues/1569), [P 08 #1570](https://github.com/johnymontana/better-cartography/issues/1570), [P 12 #1574](https://github.com/johnymontana/better-cartography/issues/1574), [P 22 #1584](https://github.com/johnymontana/better-cartography/issues/1584) |
| Keep document identity across revisions and return edits to the Mac | Check identity at open and preserve the saved revision (PD-13, PD-14). The Mac change awaits OD 11. | [P 06 #1568](https://github.com/johnymontana/better-cartography/issues/1568), [P 09 #1571](https://github.com/johnymontana/better-cartography/issues/1571) |
| Protect the last good copy through termination, suspension, low disk or memory, cancellation, conflicts and future schemas | Refuse unsafe opens, cancel writes, recover edits and test interrupted saves (PD-08 to PD-11, PD-15, PD-16, G2 and G3). | [P 07 #1569](https://github.com/johnymontana/better-cartography/issues/1569), [P 09 #1571](https://github.com/johnymontana/better-cartography/issues/1571), [P 10 #1572](https://github.com/johnymontana/better-cartography/issues/1572), [P 11 #1573](https://github.com/johnymontana/better-cartography/issues/1573), [P 22 #1584](https://github.com/johnymontana/better-cartography/issues/1584) |
| Qualify iPad hardware, OS and resource limits separately | Measure performance and memory on devices (PD-29, G3). | [F 09 #1540](https://github.com/johnymontana/better-cartography/issues/1540), [F 10 #1541](https://github.com/johnymontana/better-cartography/issues/1541), [P 24 #1586](https://github.com/johnymontana/better-cartography/issues/1586) |
| Support touch, Pencil, keyboard and accessibility, and explain unavailable operations | Check routes against the operation matrix, canvas input and label editing (PD-25 to PD-28). | [P 14 #1576](https://github.com/johnymontana/better-cartography/issues/1576), [P 15 #1577](https://github.com/johnymontana/better-cartography/issues/1577), [P 19 #1581](https://github.com/johnymontana/better-cartography/issues/1581), [P 21 #1583](https://github.com/johnymontana/better-cartography/issues/1583) |
| Preserve content and identity in Mac → iPad → Mac fixtures, including interrupted saves | Test each stored schema and verify the saved package on the Mac (PD-02, G1, G2 and G5). | [P 06 #1568](https://github.com/johnymontana/better-cartography/issues/1568), [P 09 #1571](https://github.com/johnymontana/better-cartography/issues/1571), [P 22 #1584](https://github.com/johnymontana/better-cartography/issues/1584) |

**Discovery tasks not carried into implementation**

- The owner selected full authoring and waived the #420 admission and budget exercise
  on 2026-12-31. This settles the companion comparison. It supplies no customer or device evidence.
- Distribution and pricing remain owner gates. The iPad decision does not change the
  Mac App Store investigation (#83) or Mac purchase rights (#407).
- [ADR 0019](../adr/0019-iphone-reader-and-ipad-authoring.md) records the product decision
  and implementation split. Device measurements and phase acceptance remain outstanding.

### Phases and the supported-operation matrix

| Phase | A tester can | Main content |
| --- | --- | --- |
| P0 Foundations | (no tester outcome) The sync question is answered, both hosts run one edit core under contract tests, the engine runs on iPad under a resource profile, and the gates have passed or named their blocker | Sync test, first stage. Contract tests on the Mac, then the edit-core extraction. Shared-source block and lint. Identity policy and the Mac registry change. Resource admission and start-up order. PD-E1 to PD-E3. Sample and fixtures re-prepared with PROJ 9.8.1; fixtures for schema 6 to 31. Boards `ipad-01` to `ipad-19`. Gates G0, G1, G3 set up |
| P1 Open, style and labels | open a Mac project from iCloud Drive on an iPad, restyle it and place labels by hand with finger, Pencil or trackpad in any window size, save, and reopen it on the Mac with nothing lost. First TestFlight build | Document layer. PD-E4 to PD-E12. Shell, tiers, three modes, menus, route table. Canvas through the seams, scale ladder, background GPU rule. Input. Layer tree, style stack, rules, SQL expressions, thematic classification, layer effects, projection, measurement, label settings and the label tool, attribute table viewing, Activity, Settings, Help. Capability overlay. Gates G0 to G4 and the sync test's first stage before the build |
| P2 Page layout and export | lay out a page, proof it, export map and pages, save a portable copy and publish a map, with print output labelled not print-qualified on iPad | Layout mode and all eleven Layout routes; artwork, text, guides, masks, effects, styles, libraries; node and pen editing; placed and linked images; editable SVG; scale representations. Proof Room page proof and print review. Exports, Save As Portable, share sheet. Publish with layer groups and a preview in the embedded reader. PD-E13, PD-E14. Boards `ipad-20` to `ipad-24` |
| P3 Data acquisition and terrain | start a new map, import local data, add data from the Catalog, run processing and terrain tools, edit geographic features and relink sources | New Map; local import; Catalog with provider authorization and Keychain; tile and URL sources; Go to Place; Geoprocessing; terrain import, contours, class polygons, visibility analysis, relief light; vertex editing; table calculations and joins; source refresh, relink, local copy, offline preparation. Needs the host HTTP transport (PL-19) and the Metal terrain port (PL-D16). Boards `ipad-25`, `ipad-26` |
| P4 Local assistant | where Apple's on-device system model is available, ask the assistant to inspect and, once qualified, make reversible edits through verify, compare and Apply; elsewhere the app says the assistant is unavailable and why | CartoAgent split into a provider-neutral core and an MLX product (Mac work). System-model provider; availability states; a named iPad scope; PD-E16. ⌘K enabled. Board `ipad-27` |

Issues for P2 to P4 are filed when the previous phase's gate closes. Estimates, low confidence,
excluding the engine link for iOS and owner wait time: P0 4 to 6 weeks; P1 11 to 20; P2 12 to 18;
P3 12 to 20; P4 6 to 10 plus qualification.

A = available. R = loaded, shown and preserved, not editable. — = unavailable: shown disabled
with a reason; content preserved on save.

| Operation | P1 | P2 | P3 | P4 |
| --- | --- | --- | --- | --- |
| Open and save `.bcarto` on On My iPad, iCloud Drive, AirDrop | A | A | A | A |
| Save a Copy, Duplicate, Revert, recovery after termination | A | A | A | A |
| New Map | — | — | A | A |
| Layer tree: show, hide, reorder, rename, group, lock, shield | A | A | A | A |
| Style stack, symbol layers, rules, SQL expressions with completion and validation | A | A | A | A |
| Thematic classification; layer effects | A | A | A | A |
| Projection presets, picker, custom CRS; measurement inspector | A | A | A | A |
| Label classes and placement settings; label diagnostics | A | A | A | A |
| Label tool: move, rotate, hide, text override, reset, numeric | A | A | A | A |
| Attribute table: view, sort, filter, select, zoom to | A | A | A | A |
| Attribute table: calculations, joins | — | — | A | A |
| Data and History inspectors | R | R | A | A |
| Existing terrain layers | R (CPU) | R | A | A |
| Pages and page artwork | R (preserved, not shown) | A | A | A |
| Scale representations and anchors | — | A | A | A |
| Symbol, graphic style and text style libraries; editable SVG | — | A | A | A |
| Placed and linked images | R | A | A | A |
| Export map and pages, Export Geographic Data, Export GPX | — | A | A | A |
| Save As Portable | — | A | A | A |
| Publish a map | — | A | A | A |
| Open a published map | When the reader module ships; required at App Store release | A | A | A |
| Import local data; Catalog; tile and URL sources; Go to Place | — | — | A | A |
| Geoprocessing; terrain import, contours, class polygons; visibility analysis; relief light | — | — | A | A |
| Geographic feature (vertex) editing | — | — | A | A |
| Source refresh, relink, local copy, offline preparation | — (reported) | — | A | A |
| Assistant | — | — | — | A where the system model is available |
| Activity and Stop; Settings; Help | A | A | A | A |

Import of a `.bcfield` (PM-28) has no row: its iPad phase is not assigned.

**Truthful unavailability (PD-D23, ADR 0012).** The capability registry stays engine-owned and is
not forked. `schemas/capabilities.ipad.json` is an overlay keyed by row id: `state`, `reason` and
`symbols` (the iPad Swift symbols that reach the row). A row missing from the overlay is
unavailable with the reason "Not available on iPad in this version", so a Mac pull request that
adds a row never fails because of the iPad. Conformance runs both ways: every overlay entry names
an existing row and its symbols exist in the iPad sources; every `Route` and every capability
gate in iPad code cites a row the overlay marks available. Typed engine methods bypass the
registry, so the host enforces the gate: views for unavailable features are not mounted and their
routes are disabled with the reason.

### Engine items and gates

Every new FFI method exists on all platforms; a platform that cannot do something returns a typed
error. Building and linking the engine for iOS belongs to the foundation track (*Shared
platform*) and is a dependency of P1.

| Item | What | Needed by |
| --- | --- | --- |
| PD-E1 | Apple-target gates in `range_vsi.rs`, `publication.rs` and `package_io.rs` widened to `target_vendor = "apple"`; tests on iOS | P0 |
| PD-E2 | Process resource profile passed before the first engine; memory probe on all Apple targets plus a host-supplied process limit; desktop constants become profile fields with Mac defaults unchanged (PL-22) | P0 |
| PD-E3 | Host-supplied directories: working-copy root, temp, job journal, tile cache; no `/tmp` cancel socket on iOS | P0 |
| PD-E4 | Cancellable package write exported through the FFI (`write_contents_with_control` exists in `carto-session` and is not exported) | P1 |
| PD-E5 | Manifest consistency stamp and `PackageTorn` | P1 |
| PD-E6 | `package_compatibility(path)`: engine function, FFI, CLI, capability row | P1 |
| PD-E7 | Database carry-forward: keep a byte-identical base copy at open and reuse it for saves in which no user table changed | P1 if the sync test needs it, otherwise P2 |
| PD-E8 | Recovery checkpoint, and reopen with a checkpoint | P1 |
| PD-E9 | Unknown top-level `project.json` keys carried through; a test that an additive field whose loss changes rendering or meaning raises the stored minimum reader | P1 |
| PD-E10 | Frame step-down: the renderer reports the largest admitted drawable; MSAA stays 4 | P1 |
| PD-E11 | GPU gate: GPU paths park with a typed "suspended" outcome when the host disallows GPU | P1 |
| PD-E12 | Registry: `HostOnly` wording generalized from AppKit to the native host; a third source root for the conformance scan when needed | P1 |
| PD-E13 | Atomic publisher verified in the iOS container and on file-provider locations (exports, Save As Portable, asset import) | P2 |
| PD-E14 | Export admission against the profile; a streaming PDF writer if measurement requires it | P2 |
| PD-E15 | Terrain Metal kernels for iOS (PL-D16); an entry condition of P3 if CPU timing misses its target | P3 |
| PD-E16 | A named assistant scope for the iPad and a scope-specific refusal code | P4 |

| Gate | Rule |
| --- | --- |
| G0 size | The release device slice links; app `__TEXT` at most 400 MB. The release budget is tighter: see *Distribution and compliance* |
| G1 fidelity | Render goldens pass on simulator and device; a 12-pair reprojection corpus matches the Mac release (PROJ 9.8.1, identical `proj.db`) |
| G2 durability | Kill during save at five points (before the candidate, during the database copy, after the database, after `project.json`, during replace) on local and iCloud storage: the package is old or new, never opened torn; recovery is offered |
| G3 memory | 8 GB device, a 500 MB database fixture plus Tetons, a 5 minute pan and zoom script: peak footprint at most 2.0 GiB, no termination; a memory warning frees at least half of cache bytes |
| G4 latency | Style-only save p95 at most 2 s local and 5 s to the local iCloud copy for a 500 MB database (with PD-E7); data-changing save p95 at most 20 s; pan median at least 50 frames per second at the admitted scale |
| G5 sync | The pass rule of the sync test. Holds the release |

The numbers in G3 and G4 are initial targets, stated so that a miss is visible.

### Resources and performance

**Devices (PD-D26, owner confirmation open).** iPadOS 27.0. The design's floor is Apple silicon
M1 or later with at least 8 GB, declared with the `ipad-minimum-performance-m1` device capability
(meaning and store acceptance unverified, S-CAPKEY); A-series iPads are not supported; a database
up to 2 GB is qualified in the first release and a larger one opens with a warning and no claim.
Qualification devices: one 8 GB M1 or M2 iPad and one 16 GB iPad Pro. Simulator runs cover logic
and layout only. Memory, Metal and Pencil claims come from devices.

**Process resource profile (PD-D18, PL-D14).** The host computes it at launch from physical
memory and the process's available memory. Every value below is a placeholder until a device is
measured (S-MEM, SP-4); all performance evidence so far is from an M3 Max with 64 GB.

| Budget | Mac today | iPad 8 GB | iPad 16 GB |
| --- | --- | --- | --- |
| DuckDB `memory_limit` | none | 1 GiB | 2 GiB |
| DuckDB threads | default | 4 | 6 |
| DuckDB temp directory | default | under `Library/Caches`, capped | same |
| Picture cache | 512 MiB | 128 MiB | 256 MiB |
| Terrain ledger | 512 MiB | 256 MiB | 384 MiB |
| Terrain submission allowance | 512 MiB | 384 MiB | 512 MiB |
| Placed-image cache | 512 MiB | 128 MiB | 256 MiB |
| Raster window per layer | 256 MiB | 128 MiB | 192 MiB |
| `GDAL_CACHEMAX` | 512 MB | 128 MB | 256 MB |
| Skia GPU cache | 128 MiB | 96 MiB | 128 MiB |
| Terrain export reserve | 1 GiB | 512 MiB | 768 MiB |
| Steady-state footprint target | — | 2.0 GiB | 3.5 GiB |

Whether to request the increased-memory-limit entitlement is decided from the same measurement;
the owner enables the capability.

**Drawable scale (PD-D17).** MSAA stays at 4: without it Skia rasterizes large anti-aliased path
masks on the CPU every frame. Memory is controlled by drawable size. The host sets the drawable
to bounds times a scale from the ladder 2.0, 1.5, 1.0; the engine reports the largest admitted
size (PD-E10) and the status strip states a reduced scale ("Preview at 1.5×"). A terrain frame
that cannot be admitted at 1.0 is refused with the existing admission message while vector layers
still draw.

**Terrain.** P1 and P2 display existing terrain with the CPU executor. S-TERRAIN measures a
full-viewport relief refresh of the Tetons fixture on the floor device against a 3 s target. The
Metal kernel port is foundation work scheduled before P3 (PL-D16). No map rotation is offered.

**Export memory (P2).** PDF output is built in memory today. An export is admitted only if its
estimate fits the profile; otherwise it is refused before starting, with the size named and a
pointer to exporting on a Mac, unless PD-E14's streaming writer has landed.

### Assistant (P4)

- P1 to P3 ship without an assistant. Manual editing is complete without a model.
- P4 uses Apple's on-device system model only (#1500 decision 6). The local-only guard scans the
  iPad sources from P0.
- Availability: the system model is unavailable when the device is not eligible, Apple
  Intelligence is not enabled, or the model is not ready. Each state is shown as it is, with no
  fallback. MLX open-weights models are not planned: every shipped MLX profile is refused at
  16 GiB or less.
- Scope: a named iPad scope starting from the 45 operations of
  `AgentCapabilityScope.interactivePreview` (36 inspections, 9 reversible edits), intersected
  with the rows the overlay marks available. It grows only with qualification evidence. The
  engine enforces it in controlled dispatch (PD-E16).
- The Mac's contract is unchanged: verified proposal, visible comparison, explicit Apply
  (⌘Return), Stop (⌘.); dismissal neither applies nor stops.
- Before P4, CartoAgent is split into a provider-neutral core and an MLX product, as Mac work
  with Mac review, when its queue of open pull requests allows.
- Unverified: the system model's context size, tool calling and latency on iPadOS 27
  (S-SYSMODEL).

### Published maps on iPad

The iPad app opens a `.bcmap` read-only in a reader scene with the shared `PublishedMapKit` view:
the baked artifact, the author's toggle groups, no engine session, no editing. The Library badges
it "Published". The iPad app keeps no reader library and records no field data; that is the
Reader's job (RD-D30). It declares the type at alternate rank, so the Reader stays the default
opener when both are installed. Opening is required at App Store release and is not a condition
of the first TestFlight build (owner confirmation open).

Publishing arrives in P2. It is the engine operation shared with the Mac and the CLI; the iPad
adds no baking logic. "Preview as reader" opens the file just written in the embedded reader, so
the author checks the real artifact (PD-D28).

### First shippable build

P1 on TestFlight, free and ungated, after gates G0 to G4 pass and the first stage of the sync
test has a passing strategy. App Store release additionally needs the sync test on the release
candidate, the pricing decision and published-map opening.

**It can claim:** opens projects made on the Mac (schema 6 to 31) from iCloud Drive, On My iPad
and AirDrop on supported iPads; edits layer order and visibility, styles, symbol layers, rules,
SQL expressions, thematic classification, layer effects and projection; places labels by hand
with numeric entry; works with finger, Pencil, trackpad and keyboard, in full screen, Split View
and windows, in all three modes; saves so the Mac opens the same document with nothing lost;
recovers unsaved edits after termination; says what it cannot do.

**It must not claim:** creating maps or importing data; page layout, export, publishing or print
readiness; terrain processing (existing relief shows only when the PROJ pin matches); an
assistant; relinking or refreshing sources; simultaneous editing; qualified behaviour for
databases over 2 GB, third-party file providers or external displays; support for A-series iPads.

### Requirements

**PD-01 · One engine, one format.** The iPad app links the same engine and FFI surface as the
Mac. Every new FFI method exists on every platform; a platform that cannot perform it returns a
typed error. No document logic lives in Swift that the CLI would also need.

**PD-02 · Nothing is lost by a round trip.** A document saved on iPad reopens on the Mac with
`project.json` equal except revision and timestamps, table checksums equal, unknown files and
unknown top-level keys present, and identity unchanged. Content a phase cannot edit is preserved.

**PD-03 · Sources.** iPad sources live in `app/iOS/Authoring` and are built from
`app/iOS/project.yml`. Shared files stay in place under `app/Sources` and are listed in the
marked block. No file under `app/Sources` moves before #1296 closes. The Mac `MapDocument` is not
renamed.

**PD-04 · Shared list discipline.** A file is shared only after it compiles for iOS. The lint
fails on an AppKit import or a denylisted symbol in a shared file. Files with more than two open
pull requests are not edited by this track.

**PD-05 · One edit core.** Both hosts perform edits, undo registration, pending-edit flush,
checkpoints and locks through `DocumentSessionCore`. `DocumentSessionContractTests` passes on
both hosts in every pull request that touches the core.

**PD-06 · Start-up order.** Bundled runtime, process resource profile, host directories, native
resource admission, then the first engine. A failure blocks launch with a stated reason. The iPad
binary contains no CartoAgent, MLX or Hub code before P4.

**PD-07 · Open is read-only on the package.** Materialize, inspect with `package_compatibility`,
check storage, read into the working copy, decide identity, adopt, report. No step writes to the
package.

**PD-08 · Refuse before modifying.** A newer schema is refused in the Library and at open with
both versions named. A torn package is refused after a bounded wait. Content that cannot be saved
without loss opens under the compatibility lock.

**PD-09 · Save threading.** `contents(forType:)` returns a token only. The snapshot and the write
run in the background write. Edits made during a write leave the document edited. A failed or
cancelled write leaves the package as it was.

**PD-10 · Cancellable write.** Background expiry, Close and Stop cancel an in-flight package
write through the FFI; the candidate is discarded.

**PD-11 · Recovery.** After every accepted Command a checkpoint is written within 1 s. After
termination the app offers Recover, Discard or Save a Copy, and refuses Recover when the package
no longer matches the checkpoint's base.

**PD-12 · Publication cadence.** 10 s on local storage; on file providers no sooner than 30 s
after the last edit and at most once per 2 minutes; immediately on Save, Close and resign-active.

**PD-13 · Identity.** Same location is the same document whatever its inode. A copy is forked in
memory and saved with the next publication. The Mac uses the same policy before any iPad build
reaches a tester. No identity fork happens without a real copy.

**PD-14 · Consistency stamp.** Every save writes the stamp last. A reader never opens a package
whose stamp does not match its files. An absent stamp is not an error.

**PD-15 · Conflicts.** A change from another device with local edits present offers Keep Mine,
Use Other or Keep Both. Nothing is merged or discarded without the user's choice.

**PD-16 · Storage preflight.** Open and save state the free space they need before starting and
name the shortfall. The save figure reflects the four-copy peak until PD-E7 lands.

**PD-17 · Open report.** Missing fonts with substitutes, unresolved linked sources, terrain pin
mismatches and preserved-but-not-editable content are listed once at open and again in the Proof
Room.

**PD-18 · Sync gate.** A style-only save of a 2 GB package uploads at most 5 % of the database
bytes and is openable on the other device within 60 s. The release waits on this test.

**PD-19 · Three modes.** Workbench, Drawing Board and Proof Room operate on the same open
document in P1. A mode switch alone does not dirty the file, create history, start a job or send
a prompt.

**PD-20 · Tiers.** Layout follows scene width: 1100 and up, 900 to 1099, 700 to 899, below 700.
Every operation of the current phase is reachable in every tier down to 375 by 500 pt.

**PD-21 · Resize safety.** A tier or size change preserves marked text, insertion point, scroll
and pending values. If a safe move is impossible the field stays visible with Finish or Cancel. A
second object is never edited through an overlay.

**PD-22 · Routes.** Each of the 92 Mac routes has one route-table entry. An available route is
reachable by menu, by key where one exists, and by touch. An unavailable route is visible,
disabled and explains why. Seven routes are recorded as having no counterpart.

**PD-23 · Keys.** Mac key equivalents keep their meaning. Canvas keys never fire in a text field.
⌘K is reserved for Ask Assistant and is not reused.

**PD-24 · Direct manipulation.** A drag is provisional until release, one committed gesture is
one Undo with the Mac's action name, and cancel restores the start. A second finger during a drag
cancels it. This holds for finger, Pencil and pointer.

**PD-25 · Hit targets.** Pick tolerance is 4, 6 and 16 pt and handle radius 7, 10 and 22 pt for
pointer, Pencil and finger. Hit regions do not overlap. Touch controls are at least 44 by 44 pt.

**PD-26 · Numeric equivalent.** Every drag has exact numeric entry that leaves the target
visible. Validation errors keep the typed value and name the field.

**PD-27 · Accessibility.** Canvas selections and handles are exposed with roles, values and
actions. Every canvas-only pick has a navigable alternative. Outcomes are announced once. Dynamic
Type, Reduce Motion, Reduce Transparency, Increase Contrast and Full Keyboard Access are
honoured.

**PD-28 · Truthful availability.** Every control that reaches the engine cites a capability row
the iPad overlay marks available. A row absent from the overlay is unavailable. No control is a
silent no-op, and no phase reports success for work it did not do.

**PD-29 · Resource profile.** The engine runs under the process resource profile. On the 8 GB
floor device the G3 script stays at or below 2.0 GiB with no termination, and a memory warning
frees at least half of cache bytes.

**PD-30 · Drawable scale.** MSAA is 4. When a frame is not admitted at the current scale the
canvas steps down and shows the reduced scale. A frame that cannot be admitted at 1.0 is refused
with a reason while other layers still draw.

**PD-31 · Background.** No GPU work is submitted after the scene enters the background. Jobs show
a paused state and resume. A save started at resign-active either completes or is cancelled
cleanly.

**PD-32 · Terrain honesty.** Terrain prepared with a different PROJ pin is shown as unavailable
with the reason. The bundled sample displays relief on a release build.

**PD-33 · Export limits (P2).** An export that exceeds the profile is refused before it starts
with the size named. PDF/X-4 output is labelled "Not print-qualified on iPad" in the export sheet
and the Proof Room until validated on iPad output.

**PD-34 · Published maps.** The iPad opens published maps in a reader scene with author-chosen
layer toggles and no editing. Publishing uses the shared engine operation and offers a preview in
the same reader.

**PD-35 · Assistant (P4).** Inference is on-device with the system model only. Each unavailable
state is shown as it is, with no fallback. Proposals are verified, compared and applied
explicitly. Manual editing never depends on a model.

**PD-36 · CI.** A pull request that changes only iOS-only paths starts neither Mac job, takes no
Mac slot and merges under the rule of the CI stage in force (PL-33 to PL-36). `ci.yml` keeps
three jobs until stage 2. The local-only and deployment-target checks cover the iPad target.

**PD-37 · Evidence.** Each UI pull request names its `design/ios-v1` board, shows a simulator
screenshot beside that board and the matching Studio v1 board, gives tap-by-tap steps and states
what was checked on a device. Memory, Metal and Pencil claims come from devices.

**PD-38 · Claims.** Release notes and store text state the supported devices, locations and
document size, and the list of what the build does not do.

## Shared platform

The engine on iOS is on the iPad critical path only (PL-D1). Everything in this section except
the layout, CI and distribution rules can slip without delaying the Reader.

### Engine on iOS

| Topic | Decision |
| --- | --- |
| Targets (PL-D2, PL-D3) | `aarch64-apple-ios` and `aarch64-apple-ios-sim` only. One floor, 27.0, for engine slices, native libraries, the terrain metallib, every Swift package and both apps. `scripts/check-deployment-target.sh` stays one equality group that gains iOS entries; an entry that stops matching fails |
| Native prefix (PL-D4) | Pinned source tarballs built with CMake by one script, `deps/native/build.sh <macosx\|iphoneos\|iphonesimulator>`, from one manifest, `deps/native/manifest.json`, which #72 (the Mac's static path) also uses. vcpkg ships GDAL 3.12.4 and the engine needs the 3.13 API. Components: PROJ 9.8.1, GDAL 3.13.1, GEOS 3.14.1, libtiff 4.7.1, libjpeg-turbo, libpng, zstd, xz, libwebp, DuckDB v1.5.6 and duckdb-spatial at a pinned revision. No host library may leak in; the compiled-in data directory is a path that does not exist; no checkout path reaches a binary |
| Codec parity (PL-D6) | zstd, xz, WebP, libjpeg-turbo and libpng are built into the prefix and proven by a committed codec matrix that runs on the Mac and in the simulator. sqlite3, z, iconv, xml2 and expat come from the SDK |
| `proj.db` (PL-D5) | One canonical file: the one inside the pinned Homebrew PROJ 9.8.1 bottle that the Mac release ships. A generated `proj.db` carries the generating SQLite's version in its header, so two correct builds hash differently (reported for PROJ 9.9.0; the 9.8.1 size and hash are not measured, SP-8). Terrain layers are pinned to the hash. The build checks the file against the manifest; the runtime checks it at launch in every bundled mode. No such launch check exists today |
| Grids | P1 bundles `proj.db`, `proj.ini` and the small text resources and no grid. The Mac release carries the whole PROJ data directory, which an iOS app cannot. A terrain layer that recorded a grid is refused by name. How grids reach an iPad is an owner decision |
| GEOS (PL-D7) | One embedded, signed dynamic framework, `GEOS.xcframework`, that static GDAL and DuckDB spatial both resolve against (ADR 0007 unchanged, #1500 decision 12). Unverified (SP-3). There is no static fallback: if SP-3 fails the iPad track stops and the owner is told why |
| DuckDB (PL-D8) | DuckDB v1.5.6 from its own CMake static build with spatial, `core_functions`, `json` and `parquet` as linked extensions, merged into `libduckdb_static.a`. On iOS the `duckdb` dependency is target-specific with default features off |
| Spatial's GDAL and PROJ (PL-D9) | Decided by SP-2 against six acceptance criteria, trying in order: a private copy with a wildcard export list that keeps DuckDB and libc++ weak symbols coalescable; a private copy with prefix-renamed third-party symbols; spatial built against the engine's prefix with a recorded `ST_Transform` parity table. On the Mac, spatial already runs its own GDAL and PROJ beside the engine's |
| Runtime mode (PL-D10) | A third mode, *linked*, beside *installed* and *bundled files*: no `INSTALL`, no `LOAD`, no extension file; every connection checks that spatial is loaded and fails with a message naming the contract otherwise. Its logic tests run on the Mac gate; the linked-spatial tests run in the simulator |
| Network (PL-D11) | No libcurl on iOS, ever. Without a transport the fetch entry points return a typed error. P3 adds a UniFFI `HttpTransport` callback implemented with `URLSession` in `app/iOS/Packages/CartoTransport`, the one named exception in the local-only guard. P1 and P2 need no network |
| Skia (PL-D12) | The vendored typeinfo patch (#95) extends to all Apple targets; CI forces the prebuilt download |
| Apple gates (PL-D13) | The listed macOS gates widen to `target_vendor = "apple"`. On iOS the job-cancel endpoint creates no socket and cancellation is in-process |
| Resources (PL-D14, PL-D15) | Compile-time desktop caps become a process resource profile passed once through `configure_process_resources`, present on every slice, with defaults equal to today's constants. The model-free admission files move from CartoAgent to a new `app/Packages/CartoResources` |
| Metal terrain (PL-D16) | P1 ships CPU relief with a visible preparing state; the kernel port lands before P3. A Mac-made terrain cache must read as a miss on iOS, not an error |
| Packaging (PL-D17) | One XCFramework with up to three slices. rustc bundles the native archives into `libcarto_ffi.a` (checked: the archive must define `GDALAllRegister`); GEOS comes from its own framework. The sorted UniFFI checksum names must be identical across slices. `scripts/ios/build-engine.sh` builds the iOS slices; Makefile targets `ios-native`, `bindings-ios`, `ios-app`, `ios-test` |

PL-D15 and PD-D6 differ on mechanism. PL-D15 moves six model-free files into `CartoResources`;
PD-D6 has the iPad implement the engine's four-method admission protocol itself, because
CartoAgent's `Coordination/` directory is tied to provider types and has many open pull requests.
Both serve PL-23 and PD-06. The foundation slice that delivers the resource profile settles it;
whichever it chooses must respect PD-04.

### Repository layout and licence

`app/` is the proprietary directory (ADR 0007, #1500 decision 11). Both iOS apps live inside it
(PL-D18).

```
app/
  LICENSE                   retitled: covers the macOS, iOS and iPadOS applications
  project.yml               the Mac app; does not reference app/iOS
  iOS/
    project.yml             one xcodegen spec: Reader, Authoring and their test targets
    Signing.xcconfig        committed; includes the optional Signing.local.xcconfig
    Signing.local.xcconfig  gitignored; DEVELOPMENT_TEAM lives here
    Reader/                 Sources/ Resources/ Tests/ UITests/ PrivacyInfo.xcprivacy
    Authoring/              Sources/ Resources/ Tests/ EngineHostTests/ UITests/
                            PrivacyInfo.xcprivacy Authoring.entitlements
    Packages/
      CartoTransport/       P3: URLSession transport; the guard's named exception
  Packages/
    CartoEngine/            existing; gains iOS and the GEOS binary target
    CartoResources/         new; model-free admission, shared by Mac and iPad
    CartoAgent/             existing; gains .iOS("27.0") at P4
scripts/ios/                iOS-only scripts: build-engine.sh, sim-test.sh, sim-runner.sh, ci.sh
deps/native/                shared native manifest and build script (Apache-2.0)
engine/, vendor/            engine changes for iOS stay Apache-2.0
```

- Code the Mac also uses stays in `app/Packages/`; iOS-only packages go under
  `app/iOS/Packages/`. The directory is `Authoring`, not `Studio`: "Studio" already names a UI
  milestone and a commercial tier.
- `PublishedMapKit` is linked by both iOS apps and, for the recipient preview, by the Mac
  (PM-24). By the rule above it belongs in `app/Packages/`; the platform plan drew it under
  `app/iOS/Packages/`. The scaffold slice settles the path. A package the Mac links must not be
  classified iOS-only. `FieldKit` is Reader-only and goes under `app/iOS/Packages/`.
- Type ownership: one exporter per type per platform; the other app imports (PL-D19).
  `com.bettercartography.bcarto.project` is exported by the Mac app on macOS and by the iPad app
  on iPadOS; the Reader does not declare it. The published-map type is exported by the Reader on
  iOS at rank Owner and imported by the iPad app at rank Alternate; this is the design's
  recommendation, and the default opener is open owner decision 8. The Reader also exports the
  field-data type; the Mac app declares both types, opening `.bcmap` for preview and inspection
  and `.bcfield` for import (PM-24, PM-28), and the iPad app opens `.bcfield` for import in a
  phase not yet assigned.
  `scripts/check-uti-declarations.py` compares identifier, conformance and extension between the
  two specs.

Names. These are the names for all three tracks. Where a neighbouring record still uses an
earlier name, this table says what it means.

| Thing | Name | Earlier names |
| --- | --- | --- |
| Reader sources | `app/iOS/Reader/` | `app/Reader/` |
| iPad app sources and tests | `app/iOS/Authoring/` | `app/iPad/`, `app/iPadTests/` |
| Spec for both apps | `app/iOS/project.yml` | `app/project-ipad.yml`, a Reader-only `project.yml` |
| Published-map decoder and view | `PublishedMapKit` | `PublishedMap`, `PublishedMapCore`, `PublishedMapView` |
| iOS workflow and job | `.github/workflows/ios.yml`, `iOS (Simulator)` | `ipad.yml`, `iPad (Xcode)`, `Reader (iOS)` |
| iOS-only path class | `IOS_ONLY` | `IPAD_ONLY` |
| Reader offline guard | `scripts/check-agent-local-only.sh`, extended | `scripts/check-reader-offline.sh` |
| Design package | `design/ios-v1/` | `design/reader-v1/`, `design/ipad-v1/` |
| Design contract | this file | `docs/design/ipad.md`, `docs/design/ios/` |
| Process resource profile | `configure_process_resources(profile)` | Device profile |
| Published-map fixtures | `testdata/published-map/` ([published-map.md](published-map.md), *Validation*) | `testdata/published/conformance/` |
| iPad capability overlay | `schemas/capabilities.ipad.json`; its path is not settled (see *CI*) | `app/iOS/Authoring/Resources/capabilities.ipad.json` |

### CI

Today a pull request that changes only files under `app/iOS/` would start `ci.yml`, count as
app-affecting because its path begins with `app/`, take one of the three Mac slots and need both
Mac jobs. The classification change therefore merges before any file exists under `app/iOS/`
(PL-D32).

**Classification (PL-D20).** `scripts/local_ci_plan.py` gains `IOS_ONLY = ("app/iOS/",
"scripts/ios/")`, tested before `app/`. Guard emits `ios_only`; `Engine (Rust)` and `App (Xcode)`
do not run for such a pull request; Guard still runs every Linux check. The workflow `paths:`
lists do not change. `scripts/ci_window.py` and `scripts/merge-queue.sh` learn the class, with
`test_local_ci_plan.py`, `test_ci_window.py` and `test_merge_queue.py`. `scripts/local-ci.sh`
follows `local_ci_plan.py`.

| Stage | What gates an iOS-only pull request | Entry |
| --- | --- | --- |
| 0 Advisory | Guard and the review. `.github/workflows/ios.yml` runs nightly, by manual dispatch and on pushes to main that touch `app/iOS/**`, `scripts/ios/**`, `deps/native/**` or the workflow; it never sets `ci-failed`. Nothing compiles iOS code before the merge, so the author runs `scripts/ios/ci.sh` locally and puts the commands and results in the pull request body | The classification has merged |
| 1 Required for pull requests that touch `app/iOS/` | `iOS (Simulator)` success on the head. Admission by deferral and re-run, as Mac CI; a cancelled run is pending, not `ci-failed`. A mixed pull request takes the Mac gate and the iOS job | PL-36, all by evidence |
| 2 Required for engine-affecting changes | `iOS (Simulator)` becomes a fourth `ci.yml` job | Owner decision, on stated criteria: iPad P1 in TestFlight; warm median under 45 minutes; under 2 % non-code failures in the last 50 runs; approved queue at or below 10; cache within its limit |

- Before stage 2 a Mac change that breaks the iOS build through a shared file or the FFI is found
  by the nightly run, reported in one line on #731 and repaired by the iOS track. It does not
  block the Mac pull request.
- `iOS (Simulator)` on `xcode-27`: Metal toolchain; `deps/native/build.sh iphonesimulator`;
  `scripts/ios/build-engine.sh release ios-sim`; `xcodegen` in `app/iOS`; `xcodebuild test` for
  both apps with signing off; `scripts/ios/sim-test.sh`; the `PublishedMapKit` host tests.
  Nightly and main also build the device slice (compile only) and run the packaging checks.
- SP-6 is a blocker for any hosted iOS job: one manual probe of the `xcode-27` image (is an
  iOS 27 simulator runtime present, SDK version, macOS job concurrency, cold and warm times). If
  the image has no iOS 27 runtime, hosted jobs build but do not test and stage 1 cannot start.
- Cache (PL-D22): on 2026-12-31 the repository's Actions cache held 10.74 GB against a 10 GB
  limit, so any new cache evicts an existing one. One iOS cache family, saved only from main and
  nightly runs, within 2 GB compressed; pull-request runs never save.
- Rendering parity (PL-D23): a golden subset runs inside the simulator against the committed Mac
  PNGs at the existing threshold. A pass must mean comparisons happened: two new flags turn the
  silent skips into failures, and the run fails unless the number of comparisons equals the
  number of scenes in the subset.
- The iPad lints (shared-source list, route table, capability overlay) and the new guard scripts
  run as Linux checks in Guard.
- `IOS_ONLY` covers only `app/iOS/` and `scripts/ios/`. `schemas/capabilities.ipad.json` and
  `design/ios-v1/` are outside it, so a change to either takes the Mac gate unless the
  classification slice adds them or the overlay moves under `app/iOS/`. Not settled.
- Not provable in the simulator: jetsam limits and real memory pressure, thermal state, device
  GPU families, GPS hardware, iCloud sync between devices, thinned download size, MLX. Each is a
  `needs-human` device step with a written protocol.

### Distribution and compliance

- **Channels (PL-D24).** TestFlight and the App Store only, under the owner's Apple Developer
  Program membership. Two App Store Connect records. No Sparkle. First uploads by hand from the
  owner's Mac.
- **Signing.** No team, identity or profile exists in the repository. Simulator acceptance is the
  rule until the owner supplies the team id, which then goes into the gitignored
  `app/iOS/Signing.local.xcconfig`. Nothing is committed. This blocks no simulator work; it
  blocks the first device install, the sync test and the first TestFlight build.
- **Size.** App Store limits: 4 GB per app, 500 MB of `__TEXT` per binary. The Reader is Swift
  only, expected under 20 MB plus samples. The iPad app is unmeasured (SP-9). Release budgets:
  download at most 300 MB and `__TEXT` at most 250 MB, both before any grid decision.
- **Export compliance (PL-D26).** The Reader uses only Apple cryptography and sets
  `ITSAppUsesNonExemptEncryption` to `NO`. The engine carries DuckDB's mbedTLS and `ring`, so the
  iPad app's answer is the owner's judgement, needed before the first upload of any iPad build,
  TestFlight included. Engineering narrows it: SQL admission refuses DuckDB's encryption
  statements on every platform and each release candidate carries a symbol inventory (SP-7).
- **Privacy.** One `PrivacyInfo.xcprivacy` per app, tracking off, no collected data. The iPad app
  declares the required-reason API categories confirmed by a scan of a release archive.
- **iCloud.** Every package read and write is coordinated (PL-41). Whether the iPad app declares
  an app container, what it is called and when the Mac joins it are one open owner decision, on
  which the two design recommendations differ; PL-42 applies as the owner decides. The Reader
  has no iCloud entitlement in its first release.
- **Pricing (PL-D27).** The iPad app resolves feature access through an `EntitlementProvider`
  seam from its first slice, always entitled in simulator and TestFlight builds, so the pricing
  decision does not block building. No purchase code ships before the gate closes.

### Evidence on 2026-12-31

The engine-on-iOS proof is on branch `ios/engine-spike`, draft pull request #1501. It stopped
unfinished for the handover. The following is reported by the proof's stage notes and is **not
yet independently verified**:

- GDAL 3.13.1, PROJ 9.9.0, GEOS 3.14.1 and libtiff 4.7.1 build as static libraries for the
  simulator and pass a smoke test in the simulator.
- The engine builds a simulator static library with Skia and bundled DuckDB and packages an
  XCFramework with Swift bindings.
- Rust test executables run in the simulator.
- A probe with DuckDB spatial linked statically, sharing one copy of GDAL and PROJ with the
  engine, runs in the simulator; `ST_Transform` and the engine's own transform return identical
  values there. This is the third arrangement of PL-D9, at the stopgap configuration. It is
  evidence for SP-2, not its decision, and PL-13 to PL-18 are not shown.
- A host app shell draws Metal frames in iPhone and iPad simulators with a stand-in engine.

Shown by the proof's last run, whose log and screenshots were read at the handover and which
was not repeated independently: the engine, linked into the host app with the library that
links spatial, opens the Tetons sample in the iPhone 17 Pro simulator (iOS 26.5) and draws it
with relief, lakes, rivers and labels; it pans and zooms, saves and reopens the document, and
the Mac's command-line tool opens the package written there. Relief is rendered on the CPU in
that build (about 90 s for the first Tetons frame), because the engine's Metal terrain path is
not available on iOS.

Not done: nothing has run on a device; there is no HTTP transport on iOS (there is no
libcurl). The proof targets iOS 26.0, because only an iOS 26.5 simulator runtime is installed,
while both apps require 27.0. It uses PROJ 9.9.0 where the pin is 9.8.1, and links GEOS
statically where the decision is an embedded dynamic framework.

Evidence obtained at a 26.0 minimum, on the 26.5 runtime, with PROJ 9.9.0, with static GEOS or
with a copied Homebrew `proj.db` is stopgap. It is re-run on the iOS 27 runtime with the
production configuration before a slice cites it (PL-50). Nothing else in this contract has been
built, run or measured: no iPhone, iPad, iCloud or App Store behaviour has been observed.
[docs/ios-status.md](../ios-status.md) carries the current state.

### Requirements

| Id | Build and packaging |
| --- | --- |
| PL-01 | `cargo check -p carto-session` passes for `aarch64-apple-ios-sim` and `aarch64-apple-ios` in the iOS job with zero source patches |
| PL-02 | The engine builds as a static library for both targets (`cargo rustc -p carto-ffi --lib --crate-type staticlib`). GDAL, pkg-config and DuckDB variables are set per cargo invocation and never exported. The build fails unless the archive defines `GDALAllRegister` |
| PL-03 | Every deployment target is 27.0. `scripts/check-deployment-target.sh` enforces one equality group covering macOS and iOS entries, accepts `platforms: [.macOS("27.0"), .iOS("27.0")]`, and fails when a listed file's pattern matches nothing |
| PL-26 | `scripts/check-terrain-kernel.py --static-only` verifies an iOS archive, and the sorted `_uniffi_carto_ffi_checksum_*` names are identical across all slices of an XCFramework. Either failure stops packaging |
| PL-27 | Exported FFI items carry no platform `cfg`. A capability unavailable on a host is a run-time error |
| PL-28 | `app/Packages/CartoEngine/Package.swift` makes `ApplicationServices`, `-L/opt/homebrew/lib`, `gdal`, `proj`, `curl` and `tiff` macOS-only in the same change that adds `.iOS("27.0")` |
| PL-29 | `make bindings` and the Mac gate build only the macOS slice. `scripts/build-engine.sh` includes existing iOS archives instead of overwriting a multi-slice XCFramework |

| Id | Native dependencies and PROJ |
| --- | --- |
| PL-04 | `deps/native/manifest.json` is the only source of versions, URLs, SHA-256 values and per-platform CMake options for source-built native components. `scripts/check-native-pins.py` fails when an upstream version (revision suffix stripped) differs from `deps/preview/native-dependencies.json` or the CI action's PROJ pin |
| PL-05 | The native build fails if any `CMakeCache.txt` contains `/opt/homebrew` or `/usr/local`. The compiled-in GDAL and PROJ data directory is a path that does not exist |
| PL-06 | The release iOS app binary contains no `/Users/` path |
| PL-07 | The shipped `proj/proj.db` is the canonical file from the pinned PROJ 9.8.1 bottle. The build checks its SHA-256 and size against the manifest and fails if the generated `proj.db` differs from it outside header bytes 96 to 99 |
| PL-08 | `initialize_bundled_runtime` fails with a named error when `proj/proj.db`'s SHA-256 or the linked PROJ version differs from the compile-time constants generated from the manifest, in every bundled mode. A test proves a one-byte change fails. The FFI signature is unchanged |
| PL-09 | At run time on iOS the engine reports GDAL 3.13.x and PROJ 9.8.1 |
| PL-10 | A committed codec matrix under `testdata/codecs` (one GeoTIFF per `COMPRESS` value of the Mac release's GTiff driver, plus WebP, PNG and JPEG) opens on the Mac and in the simulator. A codec missing on iOS fails unless the manifest lists it as a named exclusion with its behaviour on transfer |
| PL-11 | No PROJ grid is bundled in P1. A terrain layer that recorded a grid is refused on iPad with the existing error that names the grid |
| PL-12 | GEOS is linked only as an embedded dynamic framework: `otool -L` on the app binary lists `@rpath/GEOS.framework/GEOS`; `nm -gU` shows no `geos::` and no `_GEOS` symbol defined in the app binary; `libcarto_ffi.a` contains no GEOS object |

| Id | DuckDB, spatial, runtime |
| --- | --- |
| PL-13 | The static DuckDB archive is named `libduckdb_static.a`. On iOS the `duckdb` dependency has default features off. `read_parquet` and `read_json` succeed and `duckdb_library_version()` returns `v1.5.6` |
| PL-14 | The accepted spatial arrangement shows no non-external DuckDB typeinfo in the prelinked object and an empty strong-symbol intersection with the prefix archives and the engine archive |
| PL-15 | A typed DuckDB error from a spatial function (`ST_GeomFromText` with invalid WKT) reaches the caller through `carto-ffi` with DuckDB's message. The six tests named in `vendor/skia-bindings/PATCH.md` pass in the simulator |
| PL-16 | In linked mode no connection issues `INSTALL` or `LOAD`, automatic install and load are off, and every connection fails with a message naming the contract when `duckdb_extensions()` does not show spatial loaded |
| PL-17 | The linked mode's logic tests run on the Mac gate. The linked-spatial tests run in the iOS simulator |
| PL-18 | For the CRS pairs in `testdata/ios/st-transform-reference.json`, `ST_Transform` in the simulator equals the Mac's within 1e-9 degrees or 1e-4 m |
| PL-19 | No iOS binary links libcurl, OpenSSL or `httpfs`. Without a registered transport the engine's fetch calls return a typed error |
| PL-20 | Both iOS Skia archives contain zero private external `std::exception` typeinfo symbols |
| PL-21 | On iOS the engine creates no Unix socket for job cancellation and writes temporary files only under the app container |

| Id | Resources, terrain, launch |
| --- | --- |
| PL-22 | `configure_process_resources` exists on every slice. With no call or the default profile the Mac's cache and budget values equal today's constants, verified by a test |
| PL-23 | A host that links CartoEngine and the model-free admission code, but not CartoAgent or MLX, can install native resource admission and draw a frame that uses terrain |
| PL-24 | iPad launch runs `initializeBundledRuntime`, `configureProcessResources` and `installNativeResources` in that order. A failure at any step shows a blocking error that states the cause |
| PL-25 | A Mac-authored package with cached terrain products opens in the iOS simulator. The cache is treated as a miss, not an error, and the recomputed product is within the golden threshold |

| Id | Layout and licence |
| --- | --- |
| PL-30 | Everything under `app/iOS` is covered by `app/LICENSE`, whose title names the macOS, iOS and iPadOS applications. `NOTICE`, `README.md` and the AGENTS.md layout table agree. Engine changes for iOS remain Apache-2.0 |
| PL-31 | `DEVELOPMENT_TEAM`, certificates, profiles and API keys are never committed. `app/iOS/Signing.local.xcconfig` is gitignored. `.gitignore` covers `app/iOS/*.xcodeproj/`, `app/iOS/build/`, `deps/native/out/`, `vendor/skia-bindings/skia` and `*.ipa` |
| PL-32 | `scripts/check-uti-declarations.py` fails when the identifier, conformance list or filename extension of a shared document type differs between `app/project.yml` and `app/iOS/project.yml`. Each type has exactly one exporter per platform |

| Id | CI and guards |
| --- | --- |
| PL-33 | A pull request whose changed paths are all under `app/iOS/` or `scripts/ios/` (or CI-ignored) runs Guard and neither `Engine (Rust)` nor `App (Xcode)`, takes no Mac window slot, is not the held slice and is not held behind a pending Mac slice. The three test files cover it |
| PL-34 | The `paths:` lists of `ci.yml` and `ci-fast.yml` are unchanged by the iOS work until stage 2 |
| PL-35 | `ios.yml` never sets `ci-failed` in stage 0. In stage 1 the queue treats a cancelled `ios.yml` run as pending; admission of iOS pull-request runs is by deferral and re-run; concurrency groups are per pull-request ref only |
| PL-36 | Stage 1 starts only when SP-6 is answered, the classification is merged with its tests, ten consecutive nightly runs are green, the measured warm job time is below the Engine job's median, and no Mac cache key was evicted by an iOS save |
| PL-37 | `ios.yml` saves at most one cache family, only from main and nightly runs, within 2 GB compressed. Pull-request runs never save. A macOS slice restores the Mac release cache read-only |
| PL-38 | The simulator golden run sets `CARTO_REQUIRE_SPATIAL=1` and `CARTO_REQUIRE_NATURAL_EARTH=1` and fails unless the number of `compared` lines equals the number of scenes in `ios-subset.txt` and no `skipped` line appears. The Mac Engine job sets the same two flags |
| PL-39 | `EngineHostTests`, hosted in the iPad app in the simulator, initializes the runtime from app resources, opens a sample prepared under PROJ 9.8.1, compares `render_png` and `render_into_texture` with references and round-trips a save |
| PL-40 | `scripts/check-agent-local-only.sh` scans `app/iOS/Reader`, `app/iOS/Authoring`, the published-map package, `app/Packages/CartoResources/Sources` and `app/iOS/project.yml`. An unlisted directory under `app/iOS` fails. `CartoTransport` is the one named exception. The Reader's directories also fail on `WKWebView` and `import WebKit` |

| Id | Documents, iCloud, distribution |
| --- | --- |
| PL-41 | Every package read and write on iOS is file-coordinated. A package with an undownloaded member is reported as downloading and not opened. No DuckDB path the engine opens lies inside the document URL |
| PL-42 | If the owner chooses an app container, the iPad app declares the iCloud container entitlements and `NSUbiquitousContainers` for one shared container. The iPad app opens documents in place through the document browser. Conflict versions are listed to the user and never merged automatically. The Reader copies files into its library (RD-03) |
| PL-43 | The iPad release waits on a recorded sync test on a real Mac and iPad with a database of several hundred megabytes: upload size per save, half-synced visibility and conflict versions |
| PL-44 | Each app ships a `PrivacyInfo.xcprivacy` with tracking off and no collected data. The iPad app declares the required-reason API categories confirmed by a scan of a release archive before its first upload |
| PL-45 | The Reader requests only When-In-Use location, handles reduced accuracy, never requests Always authorization, and sets `ITSAppUsesNonExemptEncryption` to `NO` |
| PL-46 | Every iPad release candidate carries a cryptographic symbol inventory. The engine's SQL admission refuses `add_parquet_key` and encrypted `ATTACH` on every platform |
| PL-47 | The iPad app resolves feature access through an `EntitlementProvider`. Simulator and TestFlight builds are always entitled. No purchase code ships before the pricing gate closes |

| Id | Records and process |
| --- | --- |
| PL-48 | The records pull request changes only CI-ignored paths. AGENTS.md and PLAN.md carry the iOS paragraph separately from the Studio paragraph. ADR 0019 and #1500 state the #420 waiver with its date |
| PL-49 | Gate issues in the milestone carry `type:epic` and `needs-human` and never `blocked`. No slice lists #86 under Depends on; the index maps each #86 document-safety task to a named slice |
| PL-50 | Proof evidence obtained at a 26.0 minimum, on the 26.5 runtime, with PROJ 9.9.0, with static GEOS or with a copied Homebrew `proj.db` is labelled stopgap and is re-run on the iOS 27 runtime with the production configuration before a slice cites it |
| PL-51 | Withdrawn. It governed how these records were drafted and places no requirement on the apps. The number is not reused |

### Kill and stop criteria

| Risk | Criterion |
| --- | --- |
| Static spatial link | If none of the three candidates passes its acceptance criteria within 10 working days of SP-2 starting, the iPad track stops at the gate that accepts the spatial arrangement. The Reader continues |
| GEOS framework | If static GDAL or spatial cannot resolve GEOS from the framework, the iPad track stops. There is no static fallback |
| iCloud with a large database | If a save uploads the whole database and the measured upload makes alternating edits impractical, or a half-synced package can be opened, the iPad release waits until the package layout or the save path changes |
| iPad memory | On the floor device the Tetons sample with live relief stays under 60 % of launch headroom and survives 20 open and close cycles. Failing on 8 GB raises the floor or drops live relief on iPad (owner); failing on 16 GB stops P3 |
| Mac gate slowdown | If the Mac gate's median queue time rises more than 15 % over two weeks, or a Mac cache key is evicted by an iOS save, `ios.yml` drops to nightly and manual runs and stops saving a cache |
| Hosted image lacks an iOS 27 runtime | Hosted iOS jobs are build-only and stage 1 cannot start |
| `proj.db` identity | A shipped `proj.db` whose hash differs from the manifest fails the build and the launch check |
| Size | A download over 300 MB or `__TEXT` over 250 MB stops the release until trimmed |

## Accessibility

Accessibility is required and unproven: the Mac app's own native validation is still outstanding,
so iOS inherits requirements, not accepted solutions. VoiceOver, Switch Control and keyboard
checks are part of the review of the design package and of each UI pull request.

| | Reader (RD-23) | iPad (PD-27) |
| --- | --- | --- |
| Map or canvas | The map is pixels: its type does not follow Dynamic Type and VoiceOver cannot read it. Stated in the product | The canvas is a container whose elements are the selected label or feature and its handles |
| Alternative to a canvas-only pick | Features in view, Nearby (titles with distance and bearing from the dot) and Find. They cover only layers the author made pickable and label strings that passed the redistribution gate; the publish check reports image-only layers | Label search, the layer list and the attribute table selection |
| Actions | Zoom and pan as VoiceOver custom actions | Handles are adjustable (increment and decrement nudge). Custom actions: Move, Rotate, Hide, Edit Text, Reset |
| Announcements | Position changes on request, not continuously | Discrete outcomes, not each move |
| Text size | Every panel supports Dynamic Type through the largest accessibility sizes | Dynamic Type in sidebars and inspectors; rows grow and units stay attached |
| Display settings | Reduce Motion removes animated camera moves. Increase Contrast applies to chrome and overlays only | Reduce Motion, Reduce Transparency (opaque panels), Increase Contrast |
| Keyboard and switch | Keyboard shortcuts on iPad | Full Keyboard Access and Switch Control: focus groups for sidebar, canvas and inspector; visible focus on light and dark terrain |
| Targets | Standard controls | Touch controls at least 44 × 44 pt (PD-25) |

The Mac design system hard-codes font sizes and has targets under 44 pt. Shared views that reach
the iPad go through the `PlatformStyle` seam; they are not copied with those values.

## Localization

- **Reader (RD-24).** All strings live in a String Catalog; English ships first. Engine error
  codes are stable identifiers mapped to localized text in Swift; no engine message text is shown
  raw. Map content (labels, legend labels, field names, credits) is the author's data and is
  shown as written; `content_language` sets the VoiceOver language for it. Distances and
  accuracies follow the locale's measurement system. Layout mirrors for right-to-left languages.
  Coordinates are shown as decimal degrees or degrees, minutes and seconds in WGS 84, and as
  frame-CRS easting and northing with the CRS name.
- **iPad.** The design sets no localization requirement. The Mac app has no string catalog and
  no localized-string use today, and shared views bring that state with them. Recommendation:
  iPad-only sources start with a String Catalog, and the design package includes a long-text
  state. The language scope of either app beyond English is not decided.

## Design package: design/ios-v1

The package does not exist. It is built as its own slice, before any iOS UI slice, by the method
of [native concept v0.2](../../design/native-v0.2/README.md) and
[Studio v1](../../design/studio-v1/README.md): a runnable SwiftUI concept app with `--demo`
states and boards captured from it. HTML mockups are not accepted as the reference.

- One package for both apps, with a runnable concept for the Reader and one for the iPad app
  (one SwiftUI app with both sets of states, or one per product; the slice chooses). Scripted,
  fictional data; no engine, no model, no network and no file I/O. It is a design artifact, not
  production code or evidence of a shipped capability.
- Each board key below is stable once the package merges. The slice assigns one `--demo` state
  per board and per listed state and records the names in the package README. States are
  launched in the simulator (`xcrun simctl launch booted <bundle id> --demo <state>`) and boards
  are captured with `xcrun simctl io booted screenshot`.
- The capture tooling of native-v0.2 is specific to macOS windows and its annotation step
  assumes 2x captures. The slice adapts it for simulator screenshots, including 3x iPhone
  captures.
- The concept app is outside the 27.0 deployment group (PL-03 lists product files). It targets
  iOS 26 so that boards can be captured on the iOS 26.5 simulator runtime installed on
  2026-12-31. Boards are recaptured on the iOS 27 runtime once it is installed; until then a
  board says which runtime it was captured on.
- Each annotated callout cites requirement ids from this contract or issue numbers.
- The package is registered in [package-registry.json](package-registry.json) by the slice that
  builds it, in the shape of `studio_replacement`, with implementation, native validation and
  production qualification recorded as not started. Until then the registry has no iOS entry.
- `design/` is not a CI-ignored path. A pull request that touches the package costs a Mac Engine
  run; land it as at most one pull request per app.

**Reader boards:** `reader-01-library` to `reader-15-access`, with the states in the *Screen
inventory*. Each is captured on an iPhone and on an iPad at regular width.

**iPad boards.** P0 delivers `ipad-01` to `ipad-19`; later boards arrive with their phase.

| Board | State | Phase |
| --- | --- | --- |
| `ipad-01-library` | Library: recents, sample, iCloud status, compatibility badges | P1 |
| `ipad-02-open` | Open: downloading, newer version required, torn package, low storage | P1 |
| `ipad-03-workbench-wide` | Workbench, wide tier | P1 |
| `ipad-04-workbench-medium` | Workbench, medium tier with the sidebar overlay | P1 |
| `ipad-05-workbench-compact` | Workbench, compact tier with the inspector sheet | P1 |
| `ipad-06-style` | Style stack and symbol layer with the number-pad popover | P1 |
| `ipad-07-expression` | Expression field with SQL completion, software and hardware keyboard | P1 |
| `ipad-08-thematic` | Thematic classification | P1 |
| `ipad-09-projection` | Projection picker and custom CRS | P1 |
| `ipad-10-effects` | Layer effects | P1 |
| `ipad-11-table` | Attribute table: filter, selection, zoom to | P1 |
| `ipad-12-labels` | Drawing Board: label move and rotate handles, loupe, palette | P1 |
| `ipad-13-precision` | Drawing Board: disambiguation list, Edit with Finger toggle, modifier bar | P1 |
| `ipad-14-pencil` | Drawing Board: Pencil hover and squeeze palette | P1 |
| `ipad-15-proof-map` | Proof Room: map review with findings | P1 |
| `ipad-16-conflict` | Changed on another device: the conflict sheet | P1 |
| `ipad-17-recovery` | Recovery on relaunch | P1 |
| `ipad-18-open-report` | Open report: missing fonts, unresolved sources, terrain pin mismatch | P1 |
| `ipad-19-activity` | Activity and Stop; paused in background | P1 |
| `ipad-20-layout` | Layout, wide tier | P2 |
| `ipad-21-artwork` | Layout: art handles, guides and snap, text | P2 |
| `ipad-22-proof-page` | Proof Room: page proof and print review with "Not print-qualified on iPad" | P2 |
| `ipad-23-export` | Export and share | P2 |
| `ipad-24-publish` | Publish: layer groups, and the published map opened in the reader | P2 |
| `ipad-25-catalog` | Catalog and Add Data | P3 |
| `ipad-26-processing` | Processing and relief light | P3 |
| `ipad-27-assistant` | Assistant: request, comparison, unavailable states | P4 |

No board shows the narrow tier (700 to 899 pt) or a half-typed value carried across a tier
change (PD-21). The slice adds both as states of `ipad-04` and `ipad-05` without renumbering.

## Evidence per change

A pull request that changes iOS UI carries, in its body (no per-issue evidence file):

- the board key and state it implements, and the requirement ids;
- a simulator screenshot of the running app beside that board, at comparable size, with
  deliberate differences annotated; for the iPad app also the matching Studio v1 board;
- exact tap-by-tap steps, and the menu and key path where one exists;
- the simulator runtime and device type used, and "simulator only" where that is all that was
  checked;
- what was checked on a device. Memory, Metal, Pencil, GPS, background recording and iCloud
  claims come from devices, as `needs-human` steps with a written protocol;
- a failure or recovery check.

iOS slices follow the standing process: one correctness review, the `approved` label, the merge
queue (#1500 decision 16).

## Spikes

A spike replaces an estimate or an *unverified* statement with a measurement. None is complete;
the proof gives stopgap results for SP-1 and for one arrangement of SP-2 (*Evidence on
2026-12-31*). The reader-design spikes S1, S2, S4 to S10, S9b and S12 are defined in
[published-map.md](published-map.md), *Spikes*; S3 and S11 at the end of the Reader's
*Requirements* above.

| iPad spike | Question |
| --- | --- |
| S-SYNC | The large-database sync test of *Document layer and the iCloud Drive rule* (PD-D11, G5) |
| S-INODE | After iCloud replaces a package, do its inode, birth time or file identifiers change, and does the Mac registry then fork it? |
| S-UIDOC | Does `UIDocument`'s safe-save hand over a new or empty candidate directory for a package, and how do iCloud Drive and On My iPad treat the replace? |
| S-AUTOSAVE | Can an autosave override decline or defer publication, so that the save policy owns the cadence? |
| S-CLONE | Does `clonefile` work between the app container and the item-replacement directory or iCloud Drive's local storage, and what does a carried-forward database cost in space and upload? |
| S-WORKDIR | Where does `prepare_package_open` place its working copy, and is that root already host-configurable? |
| S-KEYS | Is an unknown top-level key in `project.json` dropped by a save? |
| S-SHARED | How many candidate shared files compile for iOS unchanged, through a seam, or not at all? |
| S-MEM | Per-process memory limit and available memory on an 8 GB M1 iPad and a 16 GB iPad, with and without the increased-memory-limit entitlement |
| S-MSAA | Supported sample counts on iPad GPUs and the simulator; frame time and memory at drawable scales 2.0, 1.5 and 1.0 |
| S-TERRAIN | CPU relief time for a full-viewport refresh of the Tetons fixture on the floor device; decides PD-E15 |
| S-FONT | After a font file is registered for the process with Core Text, does Skia's font manager resolve the family for layout and PDF embedding? |
| S-PICK | Does `canvasFeatureAt` take a tolerance? If not, size the engine change |
| S-CAPKEY | What `ipad-minimum-performance-m1` means, which devices it excludes and whether the store accepts it for this app |
| S-SIM27 | Does the hosted `xcode-27` runner have an iOS 27 simulator runtime? Size and restore time of the cached iOS engine slice |
| S-PROVIDER | Open and save of a directory package in two third-party file providers |
| S-EXT | A second scene on the same document (second window or external display) against the single-view scene cache |
| S-BG | Background time actually available for a save; whether a continued-processing task can carry long P3 jobs and GPU work |
| S-SYSMODEL | Before P4: the system model's availability states, context size, tool calling and latency on iPadOS 27 |

| Platform spike | Question |
| --- | --- |
| SP-1 | The simulator build proof (*Evidence on 2026-12-31*), rerun at 27.0 on the iOS 27 runtime with a PROJ 9.8.1 prefix (PL-50) |
| SP-2 | Static DuckDB with spatial: try the three arrangements of PL-D9 in order against the evidence of PL-13 to PL-18, with binary size per candidate |
| SP-3 | GEOS as an embedded dynamic framework that static GDAL and spatial both resolve, for device and simulator (PL-12) |
| SP-4 | Device run: the engine host app opens Tetons on a physical iPad; peak footprint, CPU relief time, Metal behaviour, 20 open and close cycles. Needs the owner's team id |
| SP-5 | Rust tests inside the simulator with the GEOS framework, data paths and fixtures provided; the golden subset executes the expected number of comparisons |
| SP-6 | Hosted runner probe on `xcode-27`: iOS 27 runtime present, SDK version, macOS job concurrency, cold and warm times, cache size |
| SP-7 | Release binary inventory for the iPad app: cryptographic symbols, reachability of DuckDB's encryption statements, required-reason API uses, checkout paths |
| SP-8 | The SHA-256 and size of the pinned PROJ 9.8.1 bottle's `proj.db`, and that a source build differs from it only in header bytes 96 to 99 |
| SP-9 | Thinned download size and `__TEXT` size of a release iPad build, before any grid is bundled |
| SP-10 | Font parity: the label golden scenes in the iOS 27 simulator against the Mac references |
| SP-11 | Sandbox behaviour in the engine host app: job cancellation without a socket, working copies under the container, temporary files across suspension |
| SP-12 | Which spatial functions the engine calls, to size the fallback if static spatial fails |
| SP-14 | iCloud and File Provider with a large database: upload per save, half-synced visibility, conflict versions, and whether the atomic swap and whole-file database replacement work inside a File Provider location. Overlaps S-SYNC. SP-13 was replaced by the acceptance test of PL-25 |

## Open owner decisions

Each is open. The recommendation is the design's. The numbers are those of
[ADR 0019](../adr/0019-iphone-reader-and-ipad-authoring.md) and
[docs/ios-status.md](../ios-status.md): 1 to 8 published map and Reader, 9 to 20 iPad, 21 to 25
platform.

| # | Question | Recommendation |
| --- | --- | --- |
| 1 | Reader: does "sharp to a stated depth" (sharp to 4x on a 3x phone by default, maximum 8x, relief limited by the DEM and engine caps) meet requirement (a) in the first release, with any-zoom sharpness later through an optional vector plane? | Accept in writing. Alternatives: a default of 18 px per unit (sharp to 6x, about 2.25 times the bytes), or wait for the vector plane, which depends on the foundation track |
| 2 | Reader: which data-rights classes gate a published map, and does a credit line drawn permanently by the Reader on view sheets count as visible attribution? | `Printing(credits)` for pixels the engine renders from data; `Redistribution` for attribute values, titles and label strings; both for a tile service's own pixels; accept the reader-drawn line. Confirm with counsel before the gate is final |
| 3 | Reader: which cut lines apply to the first App Store release: ladder view sheets in the publish UI, photos on notes, GPX export from the Reader? | Hold ladder sheets in the UI until S1 shows acceptable sizes; include photos only if the field-data work is on schedule; leave GPX export to 1.1 |
| 4 | Reader: which sample maps are bundled, and are their rights cleared? | A Natural Earth world map and the Tetons sample; nothing from restricted sources |
| 5 | Reader: what wording says the dot is an aid and not a navigation instrument? | One plain sentence on the Position sheet and in the App Store description |
| 6 | Reader: confirm `.bcmap` (`com.bettercartography.bcmap`) and `.bcfield` (`com.bettercartography.bcfield`) | Confirm. They cannot change after the first release without orphaning files |
| 7 | Reader: is advisory-only onward sharing acceptable, and may the file carry an author-typed return hint? | Accept both |
| 8 | Default opener of a published map on an iPad with both apps | The Reader |
| 9 | iPad: device floor and document envelope for the first release. Apple does not let an update narrow the supported devices | The design's floor is M1 or later with 8 GB and a database up to 2 GB qualified. Decide after the device measurement (SP-4, S-MEM); TestFlight only until then |
| 10 | iPad: open projects in place from any iCloud Drive folder, or create an app container shared with the Mac; its name; when the Mac joins | Two recommendations. The iPad design: no container in the first release, since opening in place needs no entitlement and leaves the Mac unchanged. The platform plan: `iCloud.com.bettercartography` for the iPad app from its first document slice, with the Mac on ordinary folders until the owner creates a profile that carries iCloud |
| 11 | iPad: if whole-package replacement fails the sync rule even with the database carried forward, may saves on file-provider locations write `project.json` and `manifest.json` in place? | Yes, for file-provider locations only, after the sync test shows it passes |
| 12 | iPad: may the Mac registry stop forking and writing identity into a package at open and adopt the shared policy? | Yes, before any iPad build reaches a tester. It changes a Mac document-safety contract (#496, #521) |
| 13 | iPad: under touch, are committed view changes (pan, zoom) on the Undo stack? This decides whether the three-finger undo gestures can be enabled on the canvas | Not undoable on iPad; then enable the gestures |
| 14 | iPad: may users add font files, and may the app bundle any fonts? | Allow user-added fonts registered for the process; bundle only fonts whose licence permits it and that the samples need; always report substitutes |
| 15 | iPad: how PROJ grids reach an iPad | None in P1, refused by name. Decide before P1 reaches TestFlight, once the grids the Tetons sample pins and grid use in real documents are known |
| 16 | iPad: is opening published maps required in the first TestFlight build, or only by App Store release? | App Store release |
| 17 | iPad: pricing | None. One gate before any App Store submission of the iPad app |
| 18 | iPad: export-compliance declaration, needed before the first upload of any iPad build | Decide from the SP-7 symbol inventory once SQL admission refuses DuckDB's encryption statements; take advice if unsure |
| 19 | iPad P4: what qualification bar must the system model meet, and are edit tools enabled at the first P4 release? | Inspections first; enable the nine reversible edits after an iPad eval subset passes a bar the owner sets |
| 20 | Model hosting, if an MLX profile ever qualifies on an iPad | Defer until one does |
| 21 | Pin developer Macs to PROJ 9.8.1 so terrain documents prepared locally open on an iOS build | Yes, with the bottle CI uses; until then cross-device fixtures come only from CI |
| 22 | Apply the new `proj.db` launch check to the current Mac preview in the same slice | Yes: a correct bundle is unaffected and a wrong one should refuse |
| 23 | When iOS joins the merge gate for engine and shared-file changes (CI stage 2) | Only on the stated criteria. Advisory until then; at P1 exit consider making the Linux shared-source lint gating |
| 24 | Publish a prebuilt iOS native prefix as a release asset (a binary redistribution that includes LGPL GEOS) | Not now; use the bounded cache |
| 25 | Licensor line in `app/LICENSE` (`TODO(M0)` legal entity) | The same name as the App Store seller, filled in by the slice that retitles the file |

The owner also supplies what no one else can: the team id and a signing identity, a physical
test iPad, the App IDs with their capabilities and the two App Store records. The iPad design
asks for them at the start of P0, because the sync test cannot start without them. None of it
blocks simulator work; all of it blocks device installs, the sync test and TestFlight.

## Decision register

One line each. Rationale and rejected alternatives for the format decisions are in
[published-map.md](published-map.md); for the rest, in ADR 0019 and the sections above.

| Id | Reader and published map |
| --- | --- |
| RD-D1 | Baked raster `.bcmap` and a pure-Swift reader |
| RD-D2 | Single SQLite file container |
| RD-D3 | System-linked sqlite binding for the writer; fallback chosen in advance |
| RD-D4 | Page and view sheets; fixed and ladder levels; the level rule is manifest data |
| RD-D5 | Default densities: 12 px per unit fixed; 4.25 px per unit with root-2 steps for ladders |
| RD-D6 | 512 px tiles; JPEG or PNG opaque planes; premultiplied raw DEFLATE for alpha |
| RD-D7 | Toggle groups as band planes with a compose program and frame masks; fail-closed separability; labels placed with all groups on |
| RD-D8 | Staged writer: composite, then groups; reserved features not emitted; the Reader implements all of format 1.0 from its first build |
| RD-D9 | Georeference by lattices and an affine, from one pinned operation |
| RD-D10 | Ballpark ties become "approximate"; otherwise none, with a reason |
| RD-D11 | The dot follows the best operation; the drawn-data offset is measured and stated |
| RD-D12 | Three separate accuracy figures |
| RD-D13 | Per-layer id grids, label boxes, id-grid highlight |
| RD-D14 | Allowlist by construction; rights classes per kind of content |
| RD-D15 | Reader-drawn permanent credit line on view sheets |
| RD-D16 | Generic table digest; no signature in 1.0 |
| RD-D17 | `user_version` is the major; `requires` and `optional` govern features |
| RD-D18 | No virtual tables; search on the device |
| RD-D19 | `.bcfield` SQLite format, normative in the engine; no Swift GPX writer in 1.0 |
| RD-D20 | Field import as WGS 84 layers in one Command with return ids; photos to a folder |
| RD-D21 | One build record file per build in the package; content fingerprint |
| RD-D22 | Profiles in `project.json` as Commands; publish capability rows |
| RD-D23 | SwiftUI and a Metal compositor with a composed-tile cache; no third-party code |
| RD-D24 | iOS 27.0 everywhere; host-run tests instead of lowering the minimum |
| RD-D25 | Reader-only changes skip the Mac jobs; an offline guard. Mechanism as PL-D20 to PL-D22 and PL-40 |
| RD-D26 | The mirrored-algorithm exception, recorded in ADR 0019, with a reference reader |
| RD-D27 | The library copies files in; maps out of backup, field data in |
| RD-D28 | Updates by map id and build ordering; no update channel |
| RD-D29 | Requirement (a) as sharp to a stated depth; the upgrade is a Rust-drawn vector plane |
| RD-D30 | The iPad authoring app opens `.bcmap` read-only with the shared view |
| RD-D31 | When-In-Use location with a background activity session |
| RD-D32 | Released-reader constant in the engine |

| Id | iPad |
| --- | --- |
| PD-D1 | Same engine, second host |
| PD-D2 | Share Swift by dual target membership in place; iPad-only sources in their own directory |
| PD-D3 | Per-target `MapDocument`; the Mac class is not renamed |
| PD-D4 | One shared edit core; contract tests written against the Mac first |
| PD-D5 | Six host seams; `MapCanvasRenderer` shared through `CanvasHost` and `ResourceHost` |
| PD-D6 | No CartoAgent, MLX or Hub packages in the iPad binary for P1 to P3; the iPad implements the engine's admission protocol. Mechanism differs from PL-D15; see *Engine on iOS* |
| PD-D7 | `UIDocument` with a document-browser launch scene; the Mac's document type |
| PD-D8 | Save threading: a token on main; snapshot and write in the background write |
| PD-D9 | Nothing is written to the package during open; a copy is forked in memory |
| PD-D10 | Identity by location plus `project.json` digest with a re-claim rule; the Mac adopts it as P1-blocking work |
| PD-D11 | The large-database sync test is first and gate G5 holds the release |
| PD-D12 | Manifest consistency stamp written last; `PackageTorn`; a bounded wait on file providers |
| PD-D13 | `package_compatibility(path)` before open; the compatibility lock through `isLocked` |
| PD-D14 | Unknown top-level `project.json` keys are carried through by the engine |
| PD-D15 | Recovery checkpoint after every accepted Command; location-aware publication |
| PD-D16 | A cancellable package write exported through the FFI |
| PD-D17 | MSAA stays at 4; a drawable scale ladder with a reported step-down |
| PD-D18 | A process resource profile passed before the first engine; Mac defaults unchanged |
| PD-D19 | A custom container driven by the shared `MapShellLayout` plus a fully editable compact tier; panes re-parented, never recreated |
| PD-D20 | All three Studio modes do real work in P1 |
| PD-D21 | One input router with metrics per input kind; precision aids; a second finger cancels a drag |
| PD-D22 | P1 is real style and label parity; New Map is withheld until import exists in P3 |
| PD-D23 | Truthful unavailability through an iPad overlay file with two-way conformance |
| PD-D24 | Route parity through a route table with one entry per Mac action, two tests and disabled-with-reason items |
| PD-D25 | iPad-only changes take no Mac slot and never block Mac pull requests before the owner decides. Mechanism as PL-D20 to PL-D22 |
| PD-D26 | Hardware floor M1 or later with 8 GB; database up to 2 GB qualified. Owner confirmation open |
| PD-D27 | P4 uses the system model only, in a named bounded scope; CartoAgent is split before P4 |
| PD-D28 | The iPad opens published maps with the shared module and publishes through the shared engine operation |
| PD-D29 | CPU terrain in P1 and P2; sample and fixtures re-prepared with PROJ 9.8.1 |
| PD-D30 | Three-finger undo gestures stay off on the canvas until the owner rules |

| Id | Platform |
| --- | --- |
| PL-D1 | The engine on iOS is on the iPad critical path only; the Reader links no Rust |
| PL-D2 | Build for `aarch64-apple-ios` and `aarch64-apple-ios-sim` only |
| PL-D3 | One deployment floor, 27.0, in one equality group |
| PL-D4 | One native manifest and one CMake build script, shared with #72 |
| PL-D5 | One canonical `proj.db`, checked at build and at launch |
| PL-D6 | Codec parity with the Mac, proven by a codec matrix |
| PL-D7 | GEOS as one embedded dynamic framework; no static fallback |
| PL-D8 | DuckDB from its own static build with spatial linked in |
| PL-D9 | Which GDAL and PROJ spatial uses is decided by SP-2 against six criteria |
| PL-D10 | A third, linked, runtime mode |
| PL-D11 | No libcurl on iOS; a host HTTP transport in P3 |
| PL-D12 | The Skia typeinfo patch on all Apple targets |
| PL-D13 | macOS gates widened to Apple targets; in-process job cancel on iOS |
| PL-D14 | A process resource profile replaces compile-time desktop caps |
| PL-D15 | `app/Packages/CartoResources` holds the model-free admission files |
| PL-D16 | CPU relief in P1; the Metal terrain port before P3; a Mac cache is a miss on iOS |
| PL-D17 | One XCFramework path with packaging checks |
| PL-D18 | Both apps under `app/iOS`; iOS-only scripts under `scripts/ios`; `app/LICENSE` retitled |
| PL-D19 | Two identifiers, two App Store records; one exporter per document type per platform |
| PL-D20 | iOS-only pull requests are classified by a Guard output; workflow path lists do not change |
| PL-D21 | CI in three stages with evidence-based entry |
| PL-D22 | One bounded iOS cache family; the Mac cache is restored read-only |
| PL-D23 | Rendering parity by a golden subset in the simulator with a required comparison count |
| PL-D24 | TestFlight and App Store only; two records; the team id arrives through a gitignored file; first uploads by hand |
| PL-D25 | iCloud Drive from the first release: coordinated package I/O, no in-place database, conflicts never merged, the sync test first |
| PL-D26 | The Reader declares no non-exempt encryption; the iPad app's answer is the owner's, with an inventory |
| PL-D27 | An `EntitlementProvider` seam; pricing is one owner gate |
| PL-D28 | Records: ADR 0019, dated amendments to ADR 0006, 0007, 0008, 0011 and 0012, PLAN.md and AGENTS.md, in one pull request of CI-ignored paths |
| PL-D29 | #86 is superseded and its document-safety tasks are carried into slices; the #420 waiver is recorded with its date |
| PL-D30 | One milestone, one index issue, three slice prefixes: `[iOS F nn]` foundation, `[iOS R nn]` publish and reader, `[iOS P nn]` iPad |
| PL-D31 | Gates with no agent work carry `type:epic` and `needs-human` and are never labelled `blocked` |
| PL-D32 | Foundation slices that touch full-gate paths are batched; the classification lands before any file exists under `app/iOS` |
