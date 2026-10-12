# 0009. Versioned terrain documents and metric typed pipelines

Status: accepted
Date: 2026-10-11

## Tone/composition V1 contract (#33)

These transfer rules are frozen before their execution implementation. Scalar
operators consume normalized shade, never colors or physical heights. Aerial
perspective additionally requires an explicit Elevation reference. With
`t=clamp((z-low)/(high-low),0,1)` and `f=strength*(1-t)`, its output is
`(1-f)*shade + f*brightness`. Low elevations lose contrast toward the selected
brightness; strength zero is identity. This is an artistic elevation-based
approximation, not a simulation of atmospheric viewing distance. The range must
increase; strength/brightness are in [0,1]. Suggested starting strength is .25,
brightness 1, with a range chosen explicitly for the source.

CurveV1 retains 2–4096 ordered normalized points, linear interpolation and endpoint
clamping; the identity curve is [(0,0),(1,1)]. LevelsV1 normalizes/clamps its input range, raises it to `1/gamma`, and
maps to the output range. Input endpoints strictly increase in [0,1]; output
endpoints are nondecreasing in [0,1]; gamma is [.1,10]. Identity is [0,1], gamma 1,
[0,1]. ClampShadeV1 clamps to nondecreasing normalized endpoints, default [0,1].

BlurShadeV1 is a separable Gaussian with metre sigma and truncation in (0,8],
radius `ceil(truncation*sigma_m/cell_size_m)` capped explicitly at 256 cells.
The square product support is mandatory even for weights rounded to zero.
Missing support at actual grid edges or nodata yields invalid output; a tile
boundary never does. The two passes have budgeted intermediate values/masks.
UnsharpShadeV1 returns `clamp(s + amount*(s-blur(s)),0,1)` for amount [0,8].
Starting blur/unsharp parameters are sigma one processing cell in ground metres,
truncation 3, amount 1; persisted values always remain metres. These operations
do not alter the source or infer physical scale from zoom/export DPI.

The shared Gaussian helper owns canonical symmetric f64 weights and their memory
lease. GPU conversion is explicit and charged, with measured parity rather than
a claim that f32 and f64 accumulation are bit-identical. Kernel support/weights
are independent of whether an elevation or shade wrapper consumes them.

BlendV1 uses the separable blend/source-over equations in
[W3C Compositing and Blending Level 1](https://www.w3.org/TR/compositing-1/), in our
explicit **linear sRGB** working space. Let `a=top_alpha*opacity*mask`,
`b=bottom_alpha`; `out_alpha=a+b-a*b`. For unassociated channel values S and B,
the premultiplied result is `(1-a)*bottom_rgb + (1-b)*top_rgb*opacity*mask + a*b*F(B,S)`.
F is S (Normal), B*S (Multiply), B+S-B*S (Screen), or the piecewise Overlay
function `2*B*S` for B≤.5 and `1-2*(1-B)*(1-S)` otherwise. Unassociation at zero
alpha yields zero, and zero output alpha has exactly zero RGB. Opacity and mask
multiply both source color and alpha; they are never applied only to RGB.

An invalid color input contributes no coverage, like a missing image sample;
a valid transparent color remains a valid sample. An invalid mask suppresses
the top sample but preserves a valid bottom. Output validity is the union of
the bottom's validity and the top's validity with valid mask support. Filled
provenance is retained only from actual nonzero-alpha contributors. These rules
avoid turning missing top relief into a dark edge over a valid lower color layer.
Scalar tone operations require their typed input support and never treat black
or zero metres as nodata. Renderer adapters must explicitly convert these linear
premultiplied floats; no RGBA8 or transfer-curve assumption is implicit here.

Metal must refuse unsupported precision ranges rather than collapse distinct
curve/level thresholds or reinterpret f64 parameters. Auto may use the exact CPU
operation with an explicit diagnostic; RequireMetal remains strict. Neighborhood
dispatches are bounded by contribution count as well as pixel count, with
cancellation checked between batches and all submitted buffers leased to completion.

Per-primitive CPU/Metal tolerance does not imply tolerance after an amplifying
transfer. An actual-Metal regression demonstrated Classic shade rounding followed
by gamma 10 producing 0.16862664 where the CPU composition is exactly zero; a
subnormal constant followed by gamma 10 produced 0 versus 0.00015848932. Increasing
the tolerance would hide visible changes. Active amplifying tone nodes therefore
require their numeric ancestor nodes to use canonical CPU execution in Auto;
the tone kernel may still run on Metal with those canonical inputs. This is
reported as CPU preparation, not an all-GPU pipeline. RequireMetal refuses a graph
that needs that preparation before reading sources. Dead nodes and disabled
operators do not force preparation. Direct native tests still require actual
Metal execution for every supported tone primitive; nonamplifying compositions
separately exercise complete GPU graphs. Extreme unrepresentable parameters and
subnormal inputs use an explicit CPU fallback in Auto, or refusal in RequireMetal.

## Tint and relief modulation V1 (#314)

`TintV1` requires a named Elevation input. For each valid physical metre sample
`z`, evaluate `q = f64(z) - reference_m`; compare q to 2–4096 strictly increasing
finite metre stops. The reference is an artistic sea-level anchor, not a vertical
datum conversion. Negative values are ordinary elevations and never imply a
water mask. Endpoint colors clamp outside the stop interval. Stepped ramps use
the lower stop, with equality selecting the new stop; continuous ramps interpolate
in linear sRGB. These semantics belong to the versioned operation, so a preset
cannot silently change its interpolation space.

Each stop persists normalized unassociated sRGB RGBA. Apply the standard sRGB
transfer curve to RGB, then premultiply by alpha **before** interpolating both RGB
and alpha. This follows the [sRGB conversion](https://www.w3.org/TR/css-color-4/#color-conversion-code)
and [premultiplied interpolation](https://www.w3.org/TR/css-color-4/#interpolation-alpha)
definitions. Output floats are linear premultiplied RGBA; fully transparent colors
have zero RGB. Invalid elevation yields invalid zero color; valid zero-alpha
samples remain valid and retain the elevation's filled provenance. UI and export
adapters must perform their explicit working-space conversions.

`ModulateColorV1` combines Color and ScalarShade with strength in [0,1]. Its
factor is `(1-strength) + strength*shade`; multiply premultiplied RGB by that
factor and preserve alpha exactly. Invalid color stays invalid zero. Missing
shade preserves valid color, including at physical support edges. Filled
provenance is color-filled OR shade-filled when shade is valid and strength is
positive. Strength zero ignores shade values/provenance while retaining both
validated dependencies. This operation is distinct from BlendV1 Multiply, whose
source-over coverage legitimately increases when an opaque shade layer is added.

Arbitrarily narrow tint transitions can amplify tiny differences in computed
elevation. Active Tint inputs therefore use canonical CPU ancestors, with an
explicit diagnostic in Auto and pre-read rejection in RequireMetal. Original
Elevation requires no such numeric ancestor. Metal quantizes stop comparisons by
finding the first finite Float32 sample satisfying the exact f64 subtraction
predicate; step boundaries do not depend on rounded absolute endpoints. Continuous
ramps use split endpoints and conservative parameter admission; unrepresentable,
subnormal or ill-conditioned cases use explicit CPU fallback in Auto and refusal
in RequireMetal. Stop tables, native buffers and output tiles are leased and
checked against the memory budget; GPU dispatches and cancellation are bounded.
These are numeric semantics, not acceptance of the final Swiss-style lake mask,
canvas or 150/300/600-dpi exports, which remain downstream gates.

## Context

M2 extends PLAN §4.2 beyond a parameter-only linear `TerrainPipeline`. Multiple
shade branches, original elevation, masks, durable source revisions and bounded
GPU tiles need shared contracts before implementation can proceed in parallel.
The previous model recorded neither elevation units nor a processing CRS/grid;
its only implemented relief functions were Horn/Lambert and an equal blend of
four light directions. It would be incorrect to infer missing metadata or replace
those weights with Mark's aspect-dependent method during a project upgrade.

## Decision

`carto_core::terrain` owns the types and pure validation below. Native source
preparation (#29), execution (#30 onward), commands (#311) and rendering adapters
consume them; this ADR does not implement those features or change M1 drawing.
`LayerKind::Terrain { document: TerrainDocument }` is the sole persisted terrain
payload. Project schema **2**, terrain document/pipeline/preset versions **1** and
explicit algorithm identifiers are independently checked. Unknown enum variants
and future versions fail; there is no "best effort" fallback or rewrite.

### Persistence and migration

`Project`'s custom serde implementation is the version gate for **every** JSON
read/write, including native document loading, session replacement and raw serde.
It migrates v1 nested terrain layers deterministically, preserving layer IDs and
all unrelated fields. `project.json` is authoritative; `manifest.json` remains
advisory package metadata, as in M1. Its version is not a second format authority.
Validation happens before package directories/writes and before `AddLayer` changes
history. Rendering still reports that terrain is unsupported until the later M2
renderer is implemented.

`LegacyTerrainPipeline`/`LegacyTerrainNode` retain every old parameter, order,
repeated node and empty sequence. `TerrainDocument::from_legacy` does no I/O and
uses deterministic document-local UUIDs. It retains the original `RasterSource`
(including missing/relative File, XYZ and PMTiles references) without inferring
an elevation encoding. A single supported shade maps to
`LegacyHornLambertV0` or `LegacyEqualFourV0`, followed by explicit shade-to-color.
Generalization, tone/aerial filters, empty or ambiguous sequences are preserved
as `LegacyUnresolvedPipeline`, not assigned invented math. Finite but out-of-range
old parameters are retained in that unresolved state. Credential-bearing old
URLs fail with an unsafe-reference diagnostic rather than being saved again.

Only the **exact unchanged migration result** may omit source metadata, processing
and map scale. Merely setting `legacy`/`legacy_notes` does not waive validation.
Resolution replaces that state atomically with a complete document; it may retain
the original `legacy` record for provenance. Unknown vertical reference is an
explicit status and is allowed; unknown vertical *units* block new documents and
all computation. Existing accepted non-terrain v1 documents continue to load.
Schemas describe current writes, not all historical read formats.

### Shared structures

The exact Rust declarations are in `terrain/model.rs`, re-exported by
`carto_core::terrain`; JSON schemas are `terrain.schema.json`,
`terrain-preset.schema.json` and the terrain branch of `project.schema.json`.

| Type | Contract |
|---|---|
| `TerrainDocument` | `version`, ordered `sources`, `processing`, `map_scale_denominator`, `pipeline`, `managed_files`, `legacy_notes`, optional original `legacy`. Last valid source wins, independent of fetch completion. |
| `TerrainSource` | Stable `TerrainSourceId`, `location`, content `revision`, `horizontal_crs`, pixel-corner `geo_transform: [f64;6]`, `size: [u64;2]`, selected `band`, `provenance`. Missing metadata is only an unresolved migration state. |
| `TerrainLocation` | Linked file, credential-free HTTPS, managed file, explicitly encoded Terrain-RGB/Terrarium XYZ, or unresolved legacy raster. Packed RGB decoding precedes resampling. |
| `SourceRevision` | Content SHA-256, or remote ETag + content length + optional last-modified. A managed source's SHA must agree with its inventory file. Refresh must publish changed content/revision together; a URL alone is never a revision. |
| `TerrainBand` | One-based band, finite scale/offset, `TerrainNodata::{None,Value,Nan}`, vertical unit and reference. Compare raw nodata first; metres = `(raw * scale + offset) * metres_per_unit`. This does not transform a vertical datum. |
| `VerticalUnit` | Metres, international feet (0.3048 m), US survey feet (1200/3937 m), or unresolved Unknown. |
| `TerrainProvenance` | Dataset/provider/license/attribution, credential-free source URL, acquisition timestamp, explicit field/value/reason assumptions. |
| `ManagedTerrainFile` | Package-relative `assets/terrain/...` path, SHA-256 and nonzero byte count. Inventory is authoritative: source references must match path/hash/size exactly; duplicate paths and conflicting hashes are rejected. |
| `TerrainProcessing` | `ProcessingGrid` and `ProcessingSelection::{AutoUtm,Explicit}`. |
| `ProcessingGrid` | Explicit CRS, top-left **pixel corner** origin, positive square `resolution_m`, nonzero u64 width/height. X increases with column; Y decreases with row. Checked `center`/`extent` reject unrepresentable/overflowing coordinates. |
| `GridWindow` | Signed integer x/y origin plus u32 width/height, allowing negative halo origins. Checked cell counts and addressing precede allocation. |
| `TerrainNode` | Stable UUID, enabled flag, explicit typed bypass when disabled, and a versioned operation. |
| `TerrainInput` | Named `OriginalElevation` or a stable node UUID. Original means decoded, metre-valued ordered source mosaic, never a shade. |
| `TerrainPipeline` | Version, authoring-order node list and explicit output. Validation returns a deterministic topological order and output types. |
| `TerrainPreset` | Version, stable string ID, nonzero revision, pipeline and independent map-scale denominator. |
| `TerrainTile` | Window, typed row-major `TerrainValues`, separate `valid` and `filled` masks. No serialized caches or GPU objects. |
| `TerrainEdit` | Layer ID, expected complete document and replacement complete document. These are settings/references, not raster byte arrays. |

`ManagedTerrainFile` is deliberately separate from the marker `Assets` map of
in-memory byte vectors. #311/#318 must retain bounded file handles/references for
current documents, Undo/Redo, prepared commands and export snapshots; publish a
file before its reference and delete it only after every durable snapshot releases
it. Resolve beneath the package and reject symlink escapes at I/O time (pure core
validation cannot inspect a filesystem). Files in `cache/` are always disposable,
never managed inputs. Credentials must remain in an ephemeral source resolver;
HTTPS durable references forbid user info, query strings and fragments rather
than guessing which parameter carries a secret. This conservative restriction
also applies to templates, provenance URLs and preserved legacy URLs.

### Grid, coordinates and execution readiness

Processing is **north-up, square-pixel, projected metre XY, elevation metres**.
Source geographic, rotated or unequal-pixel affine grids are valid metadata and
are warped during #29 preparation. Explicit CRS text is not evidence of valid
units: `validate_for_execution` requires a native inspector to return
`TerrainCrsFacts { projected, metres_per_unit }`, with projected metre units for
the processing grid. The provider must also validate transform-domain coverage
of the requested extent before work; core has no GDAL/PROJ dependency.

Automatic selection is deliberately conservative: a finite AOI at most 3° × 3°,
inside a single ordinary 6° UTM zone and one hemisphere, between 80°S and 84°N.
Cross-zone, polar, equator-crossing and antimeridian-crossing AOIs require an
explicit validated projected metric CRS or a clear rejection. No global metric
approximation is silently selected. Grid axes are bounded by exact f64 cell
addressing, products use checked arithmetic, and source affine determinants and
all four corners must remain finite.

Light azimuth is **clockwise from processing-grid north**, modulo 360°; altitude
is degrees above the horizon, `(0,90]`; vertical exaggeration is positive finite.
A north-up display reprojection changes presentation only, not illumination or
the processing grid. Nonzero/nonfinite view rotation is rejected for terrain
until #171. `map_scale_denominator` is positive finite cartographic intent,
independent of viewport zoom and export DPI. Final output resolution may change
sampling requirements, not the stored map scale or light orientation.

`validate_storage` allows only structurally safe complete documents or exact
unresolved migrations. `validate_for_execution` adds native CRS checks, rotation,
complete source metadata, units, resolved operators and explicit Color output.
It must run before tile allocation/compute; storage validity does not imply
readiness. #29 supplies native facts; #311 must report errors before mutation.

### Typed graph, algorithm and color semantics

Inputs/outputs are `Elevation`, `ScalarShade`, `Mask`, `Color`. All references,
including inactive operation inputs and optional bypasses, must be acyclic and
correctly typed; enabling a node cannot reveal a hidden invalid graph. Validation
is iterative and bounded to 4096 nodes, with stable UUID ordering for ties.

| Operation | Inputs → output; units/range/version rule |
|---|---|
| `GaussianV1` | Elevation → Elevation; positive sigma metres, positive truncation ≤8 sigma. #32 defines boundary/validity policy with the kernel and its fixtures before execution. |
| `Classic` | Elevation → ScalarShade; explicit `HornLambertV1` or `LegacyHornLambertV0`, light degrees, positive z-factor. |
| `Multidirectional` | Elevation → ScalarShade; explicit `MarkV1` or `LegacyEqualFourV0`. Legacy means equal weights at 225°,270°,315°,360°, including the existing Horn edge/nodata behavior. |
| `CombineShadeV1` | 1–256 scalar branches → ScalarShade; finite nonnegative weights with positive finite sum, normalized weighted mean. |
| `AerialPerspectiveV1` | Shade + Elevation → Shade; strictly increasing metre range, strength/brightness in [0,1]. #33 locks the transfer function and reference fixtures before implementing this identifier. |
| `CurveV1` | Shade → Shade; ≥2 ordered [0,1] points, piecewise linear with endpoint clamping. |
| `ElevationMaskV1` | Elevation → Mask; strictly increasing metre interval, 1 inside inclusive interval and 0 outside. |
| `TintV1` | Elevation → Color; ordered elevation stops in metres, finite reference elevation, normalized sRGB UI colors. Lower-stop step or linear-light interpolation, endpoint clamping. |
| `ShadeToColorV1` | Shade → Color; explicit opaque linear grey for valid shade. |
| `ModulateColorV1` | Color + ScalarShade → Color; strength [0,1] scales RGB relief while preserving alpha. Missing shade retains the color. |
| `BlendV1` | Color + Color + optional Mask → Color; opacity [0,1], Normal/Multiply/Screen/Overlay in linear premultiplied representation. #33 adds exact compositing fixtures. |
| `LegacyUnresolved` / `LegacyUnresolvedPipeline` | Preserved historical parameters; never executable until explicitly replaced. |

These identifiers reserve a contract; they are not an implicit claim that an
algorithm is implemented. If its assigned implementation issue needs different
parameters/semantics, update the versioned contract and fixtures explicitly before
publishing computable documents. Do not reinterpret an already implemented ID.
The old `carto_terrain::Grid` remains compatibility-only: its NaN sentinel must be
translated at a boundary, not propagated as the M2 validity contract.

A valid elevation can be zero or negative; a valid shade can be black. Only
`valid` determines computational support. A filled sample has `valid=true` and
`filled=true`; original support is `valid && !filled`. Invalid buffer slots may
contain NaN and must not be read as samples. Valid elevation is finite f32;
valid shade/mask is [0,1]. Color is finite linear-sRGB **premultiplied** float RGBA,
components [0,1], RGB ≤ alpha. Tint colors are stored as unpremultiplied sRGB but
converted before interpolation/composition. Rendering adapters explicitly convert
to the display-list image format; no backend assumes these floats are RGBA8.

The independent `branched_pipeline` test is the executable authoring example:
original elevation branches to Gaussian→classic and to multidirectional; the
weighted shades pass aerial/curve, the untouched elevation feeds tint and a mask,
and shade color blends over tint with that mask. Reversed authoring order proves
that wiring, rather than list position, controls execution.

### Errors, caches and mutation boundaries

`TerrainDiagnostic { code, path, message }` exposes stable field paths and these
codes: UnsupportedVersion, InvalidParameter, InvalidGrid, UnsafeReference,
DuplicateId, DanglingInput, WrongInputType, Cycle, MissingProcessing,
MissingSourceMetadata, UnknownUnits, InvalidCrs, LegacyNeedsResolution,
UnsupportedRotation. Serde reports unsupported version/variant text before a
project exists; typed validation returns structured diagnostics. NaN/Inf cannot
be published through `Project` serde or package save as JSON null.

`cache_key_material(window, quality, producer_revision)` produces canonical UTF-8
for a downstream SHA-256 key, including cache version 1, complete terrain settings,
source revisions/order/decoding, actual grid, algorithm/preset-derived parameters,
tile address/halo, Preview/Final quality and the numeric implementation revision.
Display CRS, zoom and DPI are absent. Include any future preprocessing or nodata
policy in these settings before caching it. In particular #29 must add versioned
opt-in void-fill radius/hole-area/neighborhood settings before publishing a
filled result; those choices cannot hide in provider state. Compute resources, transient URLs,
progress and cache bytes never enter the durable document.

#311 implements `TerrainEdit` as one Command: validate replacement and managed-file
ownership, compare the current document to `expected`, reject stale preparation
without mutation, then install replacement. Revert restores expected state. GUI,
CLI and agent adapters submit this same operation, and native Undo registration
follows its commit in the same MainActor turn. No algorithm or Swift editor may
mutate a layer directly. Large DEMs must not be copied into payloads.

To extend nodes: add an explicit versioned enum variant/identifier; declare typed
inputs/output and finite/unit/range validation; add CPU oracle and relevant Metal
parity/halo fixtures; include its parameters in serialization/cache material;
regenerate schemas; expose one shared command path; add a migration only when old
semantics are known. Unknown operators remain errors, not skipped nodes.

## Alternatives considered

- Keep a linear vector: cannot distinguish original elevation from prior shade,
  represent branched blends/masks, or validate references after reordering.
- Infer CRS/units from filenames, display CRS or old `cell_size`: guesses physical
  meaning and can silently alter legacy relief.
- Use arbitrary dynamic operator JSON: hides type/version errors until execution.
- Reuse marker byte assets for DEMs: makes history/export memory scale with source
  size and confuses disposable caches with durable source ownership.
- Put native CRS validation in core: adds a GDAL dependency to the pure domain;
  explicit inspected facts keep source preparation testable and authoritative.

## Consequences and verification

There is one shared model for #29/#30/#311 onward, with strict failure before
computation or project mutation. New projects need explicit preparation; old
terrain stays readable but unresolved until its missing assumptions are supplied.
Schema 2 is not a supported interchange format for older engines. Prior package
readers rejected future versions, but prior native JSON readers lacked that gate.
The shared gate now enforces version rejection on every current entry point.

Core tests exercise schema/serde round-trips, stable legacy IDs/parameters and
non-terrain compatibility; malformed graphs, numeric/grid/asset/credential errors;
command/history and save atomicity; metric facts and validity. No terrain image,
Metal throughput, native terrain UI or cartographer acceptance is claimed here.
Those remain the explicitly listed downstream gates in #40. Native regression
for this contract is opening and saving an accepted M1 non-terrain package and
confirming its layers/styles remain unchanged except project schema version; an
unsupported-future project must show an error without replacing the open document.

## Elevation preparation refinement (#29)

Terrain documents now write version 2; Project schema remains 2 and graph/preset
versions remain 1. Reading a terrain v1 document preserves all prior metadata and
parameters but leaves preprocessing, native sample types and resolved source
preparation absent. Computation requires explicit preparation. A v1 document may
not smuggle in v2 preparation fields, and v1-only readers reject the new document
version rather than silently discarding the new numerical settings.

Native Int64/UInt64 nodata uses canonical decimal strings on the wire. Native
samples are compared with that exact sentinel before conversion to floating point,
scale/offset and physical metres. Zero and negative finite heights remain valid.

FootprintCubicV1 records support caps and a source-pixel nine-point residual limit.
It uses base samples, the Catmull–Rom kernel with axis widths derived from absolute
mapped cell geometry, full nonzero support plus containing-centre validity,
row-major f64 accumulation and a single f32 result. It retains signed overshoot.
The fixed centre/corner/edge stencil is an explicit approximation: bounded residual
is not proof of arbitrary interior projection extrema. Native preparation must
validate its AOI and pin a concrete horizontal operation. Quality limits at normal
coarse scales require the independent experiment; no numeric safe range is claimed
by this contract alone. Budget/support exhaustion is an error, never a modified
validity mask, truncated filter or automatic overview selection.

Optional BoundedIdwV1 uses four-connected holes, full-cell area, half the full-cell
bounding-box diagonal, and per-target circular donor radii in metres. Components
open to the processing boundary remain missing. Donors are original valid cells,
never earlier filled outputs; deterministic nearest-neighbour ties use global row
then column. Original values remain unchanged and filled provenance is explicit.

Each source retains its original revision. A separately hashed managed manifest
records ordered VRT children/terrain tiles, nested content revisions and explicit
204/404 missing members. Transport failures are errors. Manifests are bounded and
streamed rather than stored in the in-memory marker asset collection. Resolved
horizontal operations record processing-to-source XY direction, fixed AOI, PROJ
version/database hash and required grid identities; no vertical transformation,
credential-bearing URLs, absolute resource paths or network-selected PROJ grids.
These records and preprocessing parameters are included by the document's complete
cache-key material. Native resources and output tiles retain RAII memory reservations
for their actual lifetimes; cancellation and accounting share a job control object.

The native provider executes horizontal transformations with traditional GIS XY
order and unknown time. WGS84 datum ensembles support static transformations;
named dynamic frames, explicit coordinate epochs, time-rate operations and
optional grids require later versioned support and are refused. A grid resource
is located through the same PROJ context that resolves the operation, copied with
streamed hash verification, and read only through a private file finder. The
private resource set outlives the operation and its context, including lazy reads.
At most 64 grids and 512 MiB of files (including proj.db) may be staged per operation.

External-grid memory admission currently audits PROJ 9.8.1. Other PROJ versions
can run grid-free operations but need a cache audit before using external grids.
Only numeric 2D GeoTIFF main-chain directories with NONE, LZW or DEFLATE compression
are admitted: at most 64 IFDs, 1,048,576 blocks per IFD and 16 MiB per decoded block;
SubIFD trees and other formats/codecs fail explicitly. Metadata-only inspection
reserves 8 MiB plus 64 KiB, and caps libtiff's cumulative header allocations at
8 MiB before opening. The operation then retains a conservative native reservation
for the 23-vector transient LRU maximum, each IFD's decoded buffer, a predictor
block, two compressed input blocks, fixed codec state and metadata. Repeated
pipeline operations and repeated grid-list references are charged separately. Compressed file size alone never
sets the decoded-grid budget. This bounds admitted operation-dependent grid
buffers; whole-process/allocator/SQLite baselines and aggregate worker memory
still require the #320 physical-footprint measurements.

## Executor foundation (#30)

`CompiledTerrainPlan` validates the durable source preparation and typed graph
before source reads or tile allocation. Each input edge declares its support in
processing-grid cells. A reverse traversal expands and unions required windows;
support is cumulative through chains and independent branches, rather than the
largest single node radius. Only the true outer processing boundary clips this
support. Later ground-unit kernels must resolve their support at the immutable
grid resolution before planning.

The initial production operations are `LegacyHornLambertV0` and `ShadeToColorV1`.
They preserve the existing classic CPU equations, clamp at the global grid edge,
substitute the valid center for an invalid neighbor, and leave an invalid center
invalid. Shade-to-color produces linear premultiplied grayscale RGBA. Valid zero
and black remain distinct from missing data. `filled` follows contributing valid
cells. Disabled nodes use their validated typed bypass. Other active operations
fail explicitly; this foundation does not define the later HornLambertV1,
multidirectional, filtering, compositing or neural algorithms.

CPU execution is the reference. Metal uses the same support and masks, with
single-precision math and a declared 1e-4 valid-value comparison tolerance. It
admits at most 1M output cells per dispatch and rejects parameters outside its
tested numeric range. Auto mode falls back to the same CPU algorithm on Metal
unavailability, allocation/command failure or admission failure; it never lowers
resolution or changes the validity policy. RequireMetal returns an error, making
GPU validation fail rather than silently exercising CPU. A canceled job cannot
publish even if its already-submitted Metal command finishes. Native objects are
drained inside per-initialization and per-dispatch autorelease pools before the
corresponding buffer reservations are released.

`TerrainMemoryBudget` caps the shared terrain ledger at the minimum of the caller
limit, 2 GiB and one quarter of physical RAM. Separate jobs share this ledger and
have independent cancellation tokens. CPU tiles, actual capacities, GPU buffer
allocation bounds, staging/readback, cache entries, and retained result metadata
carry reservations for their lifetimes. Last-use release and typed bypass avoid
unnecessary live copies. Native device/pipeline and process baselines remain
outside this buffer ledger and are measured under #320. Budget failure returns an
error, after evicting optional caches where possible; it cannot change the result.

The first scheduler deliberately has one worker and one in-flight Metal command.
Its pending queue and preview-channel registry are bounded. A newer generation
coalesces queued work and cancels active work for that preview channel; immutable
exports have separate cancellation. Delivery checks generation again under the
publication lock through a short callback, so a result becoming stale after
computation cannot be accepted. The callback must not block or reenter the
scheduler. Dropping a pending handle or closing the scheduler cancels its work.
This seam performs no document mutation, Undo registration or UI delivery itself.

The optional result LRU includes complete durable preparation/pipeline/grid/quality
identity, node, absolute window, requested backend and compiled kernel build ID.
Auto fallback results are not cached as Metal output. Leases remain charged while
results are cached or held by the caller. Current cache hits may still require
upstream source reads; avoiding those reads is a performance optimization, not a
change to the cache's correctness contract.

Cargo compiles the Metal source with the Xcode Metal toolchain and embeds the
metallib in the engine. A small typed FFI resource-info function is consumed by
app startup, preventing the linker from treating it as an unused capability.
Engine packaging checks the exact compiled payload in both
static and dynamic libraries. CLI and app therefore use the same kernels without
runtime shader compilation or a source-tree working directory. Build identity
includes source, compiler version, flags and compiled bytes. Instrumentation
separates source, CPU, GPU upload, GPU execution, readback and crop/sink timings;
the streaming 100M-cell benchmark does not allocate a full DEM. Its procedural
source timing must not be reported as native raster read/warp performance.
## Terrain authoring and project presets (#311)

Project schema 3 adds a project-owned named terrain-preset map. Reading schemas
1 and 2 migrates to an empty map; those versions cannot carry schema-3 preset
fields. Current readers reject future versions. Terrain document, graph and
preset versions are unchanged. Presets remain portable typed pipeline/settings
values, while their names and revisions are undoable document state rather than
an untracked application preference or filesystem sidecar.

One core `ApplyTerrainEdit` compares the complete expected terrain document and
replaces it only after validation. Undo restores the exact source, graph IDs,
settings and managed identities; redo performs no source I/O. Preset application
remaps graph inputs to document-local IDs once and uses the same edit command.
Preset library updates have their own compare-and-replace command.

Preparation snapshots retain cancellation, document instance and destination
identity. Native reads and file installation happen outside the session lock;
short commit rechecks identity, permission, cancellation, destination and asset
leases before adding one history entry. Abandoned preparations own private file
pools. Committed file leases remain available to current state, history and save
snapshots independently of temporary compute caches.

Gesture previews are session-owned transient copies. They never change Project
or History until a single validated commit. Cancel, document replacement/close
and Undo/Redo invalidate them; generations distinguish later executor results.
The native adapter commits and registers Undo in one MainActor turn and flushes
its pending gesture before a save snapshot. This defines authoring semantics;
it does not claim #30 computation, #35 rendering or #36 workflow acceptance.

## Physical shading and ordered combination (#31)

`HornLambertV1`, `MarkV1`, `SlopeDegreesV1` and `AspectDegreesV1` share
`carto_terrain::shading::HornDerivativesV1`. Source preparation has already applied
nodata, scale/offset and vertical units. On square metre cells of size `r`, with
row-major neighbourhood `a b c / d e f / g h i`, the derivatives are:

```text
p = ((c-a) + 2(f-d) + (i-g)) / (8r)       east
q = ((a-g) + 2(b-h) + (c-i)) / (8r)       north
slope = degrees(atan(hypot(p,q)))
aspect = wrap360(degrees(atan2(-p,-q)))
```

Aspect is the downhill direction clockwise from **processing-grid north**, not
geodetic north. Physical fields do not depend on lighting exaggeration. All nine
samples, including the centre, must be valid. The true outer one-cell rim and
cells beside missing support are invalid; tile boundaries do not create edges.
Filled provenance is the OR of contributing support. An exactly flat derivative
has valid zero slope and undefined aspect (`AspectDegrees.valid = false`); query
the slope field to distinguish flat from missing support. There is no epsilon
flat class. Degree fields have their own runtime/wire type declarations and
cannot masquerade as shade/mask inputs. Durable terrain documents still require
Color output; analytical runtime graph requests may return degree fields.

Both backends retain cancellation terms with a six-term, error-free floating
expansion in bounded stack storage. CPU accumulates in f64 on admitted f32 source
samples, then rounds the output once. Metal uses f32 expansions. A nonzero CPU
numerator that underflows after resolution conversion errors instead of inventing
flat terrain. Metal V1 admits cell size and exaggeration in `[1e-10,1e10]`, and
valid heights either exact zero or absolute magnitude in `[1e-10,1e15]`. These
bounds keep cancellation terms and derivative products away from f32 denormals
and overflow. Outside this range RequireMetal refuses execution; Auto reports
same-semantics CPU fallback. The required ordinary-surface comparisons are
1e-4 normalized shade and 1e-4 degrees (circular distance for aspect), with exact
valid/filled masks. Near-flat and cancellation cases have separate admission
and defined-bearing checks; these tests do not claim a universal angular-error
bound for every possible Float32 surface.

Classic V1 uses the upward normal and a clockwise grid-north light azimuth `A`:

```text
I = clamp((sin(h) - k*cos(h)*(p*sin(A)+q*cos(A)))
          / sqrt(1+(k*p)^2+(k*q)^2), 0, 1)
```

The implementation scales the normal before multiplication to avoid intermediate
overflow. Azimuth is finite and wrapped to `[0,360)` for computation, with zero
canonicalized; finite altitude is `(0,90]`, and finite exaggeration `k` is positive.
Defaults remain 315°, 45°, 1. Exaggeration changes lighting only, never source
units or physical slope classes. Flat shade is `sin(h)`; valid black is not nodata.

Mark V1 evaluates 225°, 270°, 315° and 0° independently, clamps each Lambert result,
then applies `sin²(aspect-A)` weights divided by their sum (mathematically two).
Flat shade is `sin(h)`. This adopts the explicit sine-squared weights from
[Mark 1992](https://pubs.usgs.gov/publication/ofr92422) using the same surface's
physical grid-north aspect. The paper's example instead uses an independently
generalized aspect surface and 30° altitude. Our default altitude remains 45°;
30° can be selected explicitly. This is not GDAL multidirectional equivalence:
GDAL 3.13.1 applies its internal angular convention, which algebraically produces
complementary cosine-squared weights when expressed in our compass-aspect
coordinates. The pinned GDAL diagnostic verifies that difference separately; it
is not a parity oracle for MarkV1. No hidden smoothing, local-light model, AO or
claim of completed Swiss-style relief is introduced.

`LegacyHornLambertV0` and `LegacyEqualFourV0` retain their original global-edge
clamping and valid-centre substitution. Equal-four retains the fixed
225/270/315/360° order and historical f32 division/accumulation. CPU compatibility
is tested bit-for-bit against the old `Grid` functions. Migration and authoring
defaults never silently select V1; selection is an explicit graph change.

`CombineShadeV1` has 1–256 ordered typed shade inputs, finite nonnegative weights
and a positive finite sum. It divides weights by that sum and accumulates in
stored order. Positive-weight validity intersects, with OR filled provenance;
missing branches are never renormalized away. Zero weights keep validated graph
references but schedule no source work and contribute no values or masks. A
positive weight that rounds to zero in Metal still contributes its mask. Degree
fields are refused as Combine inputs. The executor now retains ordered input
edges, including repeated references, and releases a tile only after its last
consumer. Metal Combine uploads one branch at a time into leased reusable buffers
and accumulates in a charged output; it does not bind 256 buffers or allocate a
full-image stack. Cancellation is checked between passes and after each submitted
command completes; per-pass autorelease pools drain before buffer-budget release.

Typed pipeline JSON can be supplied to the read-only CLI run through the generic
session execution adapter. Omission preserves the original legacy default. The
CPU, CLI and native FFI share graph validation and algorithms; there is no UI
expression language or UI lighting math. See `shading-reference.md` and the
independent analytical/native-fixture tests for reference settings and limits.

Metal retains typed terrain admission and cancellation errors across its backend
boundary. A budget failure first evicts optional result entries and retries
without inserting new cache entries, so unrelated warm results cannot prevent a
window that fits cold or force an avoidable Auto fallback. RequireMetal preserves
`BudgetExceeded`; after optional cache removal, Auto may use the equivalent CPU
kernel if native buffers still cannot fit. Actual native allocation/command
failures retain their separate backend diagnostics. No retry publishes a partial
result or releases buffers before submitted work completes.

## Generalization V1 extension (#32)

Generalization operates on physical metre elevation and writes a derived
Elevation branch. The original provider/source, vertical units, processing grid
and analytical contour branch are unchanged. Ground parameters do not depend on
viewport zoom or output DPI. Existing legacy `radius_px` remains unresolved:
neither its original cell size nor a historical radius-to-sigma convention may
be guessed from the current grid. An explicit replacement with a physical V1
node is required before that legacy operation can execute.

`GaussianV1` shares `GaussianSupportV1` and `GaussianKernelV1` with shade blur,
without adopting normalized-shade clamping. Radius is
`ceil(truncate_sigma * sigma_m / resolution_m)`, limited to 256 cells. The
normalized symmetric one-dimensional table is generated in f64; horizontal then
vertical passes accumulate differences from a valid centre and round each
intermediate elevation to f32. Support is the full square, even if a tap weight
underflows. `BilateralV1` uses a spatial sigma in metres, a height-range sigma in
metres and the same truncation convention, with an explicit 64-cell radius cap.
Its finite square traverses rows then columns with weight
`exp(-.5*((dx/r_sigma)^2+(dy/r_sigma)^2+(height_delta/range_sigma_m)^2))`, where
`r_sigma=spatial_sigma_m/resolution_m`. It returns the centre plus the weighted
mean of height differences.

`PeronaMalikV1` is the named ridge-preserving alternative: four-cardinal-neighbour
reciprocal-conductivity diffusion, not an unspecified curvature estimator.
Physical time is `diffusion_sigma_m²/2`; on cell size `r`, let
`t=.5*(diffusion_sigma_m/r)²`, `N=ceil(t/.2)` and `lambda=t/N`. Each of at most
256 separately rounded Jacobi stages computes ordered N/E/S/W flux
`delta/(1+((delta/r)/gradient_threshold)²)`, and adds `lambda*sum(flux)`.
`gradient_threshold` is a positive dimensionless metre/metre slope. The planner
requests N cells of halo, covering the exact N-step Manhattan dependency.
Parameter/grid pairs beyond the declared bounds fail; budget pressure never
reduces support, stage count or quality. Primary references, finite adaptations
and independent quality gates are in `testdata/terrain/generalization/README.md`.

All three operators require every declared donor, propagate its filled flag and
preserve valid zero/negative heights. A true-domain edge or missing support
invalidates the output, rather than filling holes or using a tile edge as a
boundary. CPU uses f64 accumulations; Metal uses centred compensated f32 sums
and explicit parameter/sample admission. Gaussian intermediate and diffusion
ping-pong storage are leased. GPU commands cap both pixels and neighbourhood
visits (at most 8,388,608 visits per command); cancellation waits for an already
submitted bounded command before releasing its storage. Physical elevation and
downstream normalized shade have separate declared gates, not a universal
arbitrary-graph error guarantee. Sensitive transfer ancestor policies remain in
force for composed graphs.

`ScaleBlendShadeV1` stores two typed shade branches and positive increasing map
scale anchors. Its coarse weight is the clamped fraction of logarithmic scale
between those anchors, exactly zero/one at the endpoints. It lowers to the same
ordered `CombineShadeV1` implementation, including positive-weight mask
intersection, zero-weight scheduling exclusion and filled provenance. Resolved
weights and stored scale are cache identity inputs. Runtime-only providers must
supply explicit scale for this operator; the session/CLI options default to the
existing 1:25,000 only when no caller value is supplied. Native authoring already
has an explicit saved map-scale setting; view zoom does not rewrite it.

Six frozen revision-1 starter presets expose Classic and Swiss-inspired graphs
at 1:25,000, 1:100,000 and 1:500,000 through the same shared preset Command.
Within each family the physical filters/anchors are identical; only stored scale
changes. Their JSON records live beside the session catalog. They are editable
starting points, not an official Swiss map reproduction or completed human
quality acceptance. Algorithm image/CLI evidence is separate from pending canvas,
final export and UI controls in #35/#315/#36, and from the #40 cartographer gate.
### Non-destructive masks (#313)

Mask definitions are ordinary stable-ID typed pipeline nodes. A vector mask stores
its project layer ID and its own optional SQL filter. There is no layer-wide filter
in the current vector model: per-style-rule predicates remain presentation settings,
and neither those rules nor visibility, scale visibility, labels or opacity define
mask membership. Only imported polygon tables are admitted initially; an unavailable
reference remains a saveable, editable diagnostic, never an all-one mask.

`ElevationMaskV1` uses closed finite metre bounds (`lo < hi`). Mask zero is valid
coverage outside the selection. Invert is `1-m`; union/intersection/subtract are
`max(a,b)`, `min(a,b)`, `min(a,1-b)`. All declared input validity is required.
`FeatherMaskV1` samples a separable normalized Gaussian at processing-cell centres,
with sigma in metres and fixed `ceil(3*sigma/resolution)` support. Zero sigma is an
exact bypass. Invalid or out-of-grid support remains invalid; feather does not fill
nodata. Filled provenance is the OR of contributing valid inputs. `FlattenShadeV1`
returns `(1-m)*shade + m`, removing relief variation toward multiplicative-neutral
white, without changing the DEM or color alpha. Color composition must scale both
premultiplied RGB and alpha together; it must not interpolate straight RGB against
transparent black.

Vector preparation runs on an independent DuckDB connection in an explicit read
transaction. Relevant geometries are checked as valid 2D polygons and clipped in source
coordinates against a one-cell-padded inverse processing outline. Mid/quarterpoint
refinement targets 1/32 processing-cell deviation; ambiguous/discontinuous inverse
outlines refuse preparation. This excludes distant out-of-domain features without
trying to warp them and retains crossing polygons' local coverage. The selected
clipped WKB is read in stable feature-ID order by one streaming query, split into
at most 4 KiB fragments, rather than repeated per-feature table scans. Fetch errors
remain errors (the fallible DuckDB step API is used). Only one <=4 MiB feature is
assembled at a time, transformed by the fixed offline PROJ operation, then staged
in a private numeric file. Selected WKB and aggregate projected staging each have
512 MiB caps; bounded worker scratch and retained descriptor metadata are charged.
No native file descriptor is retained per prepared mask. The fingerprint includes layer/table/filter, selected
clipped WKB and feature IDs, processing grid, transform and resource hashes, and algorithm
version. It intentionally excludes unrelated columns, tables and display properties.
It is an exact selected-content identity, not a topological-equivalence claim for
arbitrarily reordered WKB/rings. Alias layers remain distinct explicit dependencies.

Coverage uses 4×4 subcell centres on absolute processing-grid coordinates. Polygon
holes subtract membership; overlapping polygons form a union, so order cannot add
coverage twice. Half-open ray crossings define vertex/edge ties consistently.
Projection curves are adaptively checked at midpoints and quarter points to 1/32
processing cell, with explicit depth/vertex limits; this is a sampled curvature
bound, not a proof for arbitrary pathological transforms. Nonfinite/domain failures
refuse the snapshot rather than omit lake vertices. Coverage resolution is fixed by
the stored grid, not output DPI. The one-output-pixel shoreline acceptance remains a
measured gate on a declared sufficiently fine grid in canvas and export.

Global data revision detects a concurrent preparation race but is not a mask cache
key. A changed global version allows off-lock selected-content revalidation; an
unchanged dependency fingerprint receives a fresh short publication proof. The
publication boundary checks document identity, terrain settings, referenced source
metadata and the current proof under the engine lock. Per-node transitive cache
identities must retain unrelated mask branches and DEM shading. Undo that restores
selected content restores its fingerprint. Native database memory is governed by the
database runtime budget; mask-owned geometry, transforms, coverage and staging have
separate explicit job/disk bounds and cancellation checks. No whole-process RSS cap
is implied.

Slope/aspect mask integration reuses #31's versioned physical Horn fields, including
complete 3×3 validity, grid-north bearings, exact-flat undefined aspect and no lighting
z-factor. It must not reproduce derivatives through LegacyV0 shading. The mask needs
slope validity to distinguish a known flat from missing support. Full lake presentation
and export acceptance awaits #35/#315; core mask tests do not establish that gate.

`SlopeMaskV1` accepts a closed degree interval in `[0,90]`. `AspectMaskV1`
uses either an explicit full circle or two distinct bearings in `[0,360)`;
start greater than end wraps across north. Both endpoints are included. Known
zero slope uses an explicit include/exclude-flat setting even though its aspect
is undefined; missing slope support stays invalid. No tolerance widens a range.
Hard classifications consume canonical CPU numeric ancestor cones in Auto so
CPU/Metal derivative rounding cannot flip a threshold. This policy is recorded
in node diagnostics. RequireMetal rejects such graphs before source reads; it
never silently runs those CPU cones. A direct elevation mask needs no computed
ancestor, and mask kernels can run on Metal with identical prepared fields.
Metal rounds f64 range bounds inward to the representable f32 interval, preserving
exact membership of every supplied f32 field sample. Feathering is separable on
both backends; its floating values have a tested numeric tolerance, while
validity, filled provenance and hard membership are exact. Extreme native batch
support produces an explicit Auto fallback or RequireMetal error, never a
smaller halo. Submitted work retains all native leases through completion.

Executor cache entries identify each node by its versioned operation parameters,
ordered upstream content digests, actual CPU/Metal producer, processing grid,
quality, kernel build and any prepared vector fingerprint. Stable node IDs and
list order are wiring, not numeric content. A disabled node aliases its typed
bypass identity. A changed vector does not evict unrelated vector coverage or
DEM shading; restored content can reuse prior entries. CPU fallback output is
not cached under a Metal identity, including downstream nodes. Mask workers use
the ordinary scheduler cancellation/generation boundary and ledger, and the
session retains its selected-content publication proof independently. A native
consumer must validate both before presenting a result. Compiled shader sources
are separately linked translation units; the content identity covers their
sorted sources, headers, compiler version and resulting embedded metallib.

### Finite local illumination and sky view (#312)

Two additive, explicitly versioned Elevation → ScalarShade operations keep the
physical elevation branch unchanged. `LocalCurvatureLightV1` is our signed,
one-sided quadratic-structure light approximation, **not a reproduction of
Brassel's method**. `HorizonSkyViewV1` is finite sampled visible-sky solid angle,
where 1 is unobstructed. It is not cast shadows, surface-normal sky irradiance or
a continuous ray/surface intersection solver. The solid-angle aggregation is
`1 − mean(sin(max(0, horizon angle)))`, as derived in
[Zakšek, Oštir and Kokalj (2011)](https://doi.org/10.3390/rs3020398). The following
finite neighborhoods, sampling and validity rules are our versioned choices.

Local light fits a physical quadratic over a complete square with
`r = ceil(radius_m / resolution_m)`, bounded to 1–64 cells. The normalized integer
basis is `n*i² − sum(i²)`, `n*j² − sum(j²)`, and `i*j`; inverse-position pairs
accumulate `z(p) + z(-p) − 2*z(center)` with a bounded error-free expansion before
multiplication. Fixed-order compensated sums, then normalized denominators and
two cell-size divisions, yield the Hessian H in inverse metres. Grid north is
negative row. All box cells, including zero-weight terms, are validity and filled
provenance dependencies. The center's strict physical Horn stencil runs in parallel
with this box, so support is `max(r,1)`, not `r+1`.

Normalize H by its largest absolute entry before forming `K=HᵀH`. With
`t=Kxx+Kyy`, `q=hypot(Kxx−Kyy,2*Kxy)`, and horizontal base light L, the alignment
weight is `clamp((q−((Kxx−Kyy)*(Le²−Ln²)+4*Kxy*Le*Ln))/(2*t),0,1)`.
Zero H gives exactly zero adjustment. Multiply the weight by stored strength,
signed maximum turn (−45°…45°), and
`||H||F / (||H||F + curvature_scale_per_m)`. The result adjusts the existing
Horn/Lambert V1 azimuth. This continuous sign-independent structure measure avoids
an unstable eigenvector at an isotropic bowl or equal-magnitude saddle; the stored
turn sign chooses handedness explicitly. Lighting z-factor never affects the
estimator. Strength zero or turn zero executes precisely Classic V1 with only
one-cell support, while unused stored parameters still validate.

Sky view stores both Preview and Final ray schedules with a common radius
(0–10,000 m), 8–64 directions divisible by four, and at most 512 radial samples.
The radius may span at most 512 processing cells. Final directions must be a
multiple of Preview directions, and exact Final distances must contain every
Preview distance. The last sample is the stored radius exactly; floating-point
`count*spacing` cannot create a shorter endpoint or duplicate the final sample.
Host generation fixes compass angles, exact cardinal directions, signed integer
donor offsets and f32 bilinear fractions. Each interpolated height uses centered
nested interpolation and one final f32 rounding. All four declared donors are
required, including zero-weight donors. Holes or thin obstacles between scheduled
samples are not examined; denser Final sampling reduces this limitation without
claiming continuous visibility.

Each ray takes its greatest positive height-difference/distance slope h. Its
visible fraction is evaluated as `inverse²/(1+h/hypot(1,h))`, where
`inverse=1/hypot(1,h)`, avoiding subtractive cancellation at steep horizons.
Vertical sky elevation is integrated analytically; there is no dead or hidden
elevation-angle sampling control. Average rays in fixed order. Nonfinite or
unrepresentable positive results fail explicitly, rather than producing a
fabricated zero/flat classification. No lighting z-factor applies to sky view.

Coefficient and ray tables retain charged, fallibly allocated job leases. CPU
polls at most every 1,024 contributors and at each row. Planner support and checked
wide work counts precede provider reads. Quality selects stored settings before
support and numeric identity; public identity still contains the whole durable
pipeline, while unchanged numeric sibling branches can reuse caches across
qualities. Computed elevation ancestors of active adjusted local/sky nodes require
canonical CPU preparation, retaining strict RequireMetal refusal for mixed graphs.
Actual producer identity remains transitive. Native kernels use the numerical
admission below and retain the 1e-4 normalized-shade parity gate. This source
contract alone does not establish measured GPU or performance acceptance.

The 90 m local / 300 m sky-view starter settings are candidates for measurement,
not aesthetic or interactive-performance claims. Quality/DPI never changes the
physical processing grid or stored radius. #35/#315 must explicitly request Final
for export; kernel/helper checks alone do not close that native integration gate.

#### Local-light and sky-view native admission

The local-light native kernel accumulates the shared integer quadratic basis in
signed 64-bit integers. Every valid normal f32 height is represented exactly in
one tile-wide power-of-two quantum; inverse pairs subtract the centre before
multiplication. Admission bounds the absolute conversion and the sum of absolute
weighted pair differences below 2^60, so **every partial sum** is representable.
A large common elevation offset does not itself enter the curvature error bound.
The final exact numerator is converted to a high/low f32 pair and multiplied by a
split physical normalization. Tensor normalization, the positive curvature
regularizer, parameter quantization and Horn/Lambert arithmetic have separate
conservative error allowances. The admission helper retains a factor-of-two
margin inside the 1e-4 normalized output gate; it does not run a per-pixel CPU
oracle. Extremely wide height exponents, excessive coefficient/range products,
or poorly conditioned physical normalization require CPU execution explicitly.

Sky view uses the same host-generated donor offsets, f32 fractions and exact
last radial endpoint as CPU. Its native nested bilinear interpolation uses
high/low arithmetic and one final f32 height, then a split inverse distance.
Admission propagates one height ULP plus the interpolation residual through the
minimum radial distance and the nonexpansive horizon/sky transfer. Consequently,
large absolute elevation offsets with very short sampling distances can require
CPU even if local relief is small. The maximum possible positive horizon is
bounded at 1e10 before dispatch; the reciprocal-form visibility remains positive
and normal instead of flushing to a fabricated zero. No epsilon reclassifies a
flat sample, changes a donor mask or reduces the stored sampling schedule.

Both kernels have at most 1,048,576 declared contributors and 65,536 output cells
per submitted command. Tables and native aligned allocations retain their leases
through completion, readback and autorelease-pool drain. Cancellation is checked
between commands; a submitted command itself remains nonpreemptible. Numerical
refusal is an explicit Auto fallback or RequireMetal error, and actual producer
identity continues through downstream cache keys. These bounds are admission
policy, not a measured performance claim; actual-device parity/resource tests and
pinned terrain evidence remain required before feature acceptance.

### Canvas terrain ownership and worker policy (#35)

Canvas requests use one process-wide terrain scheduler and allocation ledger,
requesting 512 MiB under the existing physical-RAM cap. Additional documents share
that budget and worker rather than multiplying them. Tests may inject a separate
scheduler/backend/budget. Each document/layer gets a process-unique preview
channel. Closing a document cancels/releases only its channels, without joining
the shared worker on the UI thread. Released channels free registry entries and
invalidate delivered results; unique ticket serials prevent a reused explicit
channel/generation from revalidating an old delivery. Immutable export work has
separate cancellation/lifetime and is not cancelled as a preview (#315).

One aggregate generation includes source/mask preparation, bounded execution
windows, display resampling, encoding and publication. Queue retirement, failed
result sends and automatic payload destruction occur outside the generation
mutex. The short publication callback receives an immutable retained result and
must not call Session, observers or the scheduler. Observer notification happens
after unlocking. Inline task/result allocations and their retained buffers carry
leases; no API detaches a published result's allocation from its ownership.

An `ImageItem` retains immutable `ImagePixels`. The renderer transfers one retained
pixel owner into SkData's supported release callback without copying the pixels.
SkImages, nested Pictures and their clones thereby keep the host allocation charge
alive even after scene/session eviction. Each immutable pixel resource also has a
process-unique, clone-stable runtime ID. Native terrain picture keys include the
actual built image ID, dimensions and destination, rather than relying only on a
controller version sampled before request-time completion. This separates same-ID
document copies and empty-pending versus completed fragments without changing
semantic executor caches. The runtime ID never enters durable serialization or
pixel-value equality. The callback can run on another thread,
requires Send+Sync ownership and cannot unwind through C++. This establishes host
pixel lifetime only: native GPU texture/surface/cache allowances and in-flight
commands must be bounded and measured independently before whole canvas memory
claims. A soft Skia cache limit alone does not bound pinned resources or total RSS.

Scene assembly accepts an optional vector database. Raster/terrain-only documents
need no synthetic database; a table-backed vector or external vector mask reports
its missing database explicitly. Zoom to All likewise accepts an absent vector
database and includes each stored processing-grid rectangle alongside ordinary
vector/raster bounds, including nested and hidden layers under existing All rules.
It uses no DEM/source reads: a fixed 64-interval perimeter and centre navigation
fit uses traditional XY order. The existing projection-domain metadata admits
samples in the target's geographic datum/prime meridian, rejecting its known
latitude limits, caps, central-meridian sheet cut and hemispheric interruptions.
Same-CRS fitting retains exact stored bounds after this admission. Invalid or
unresolved grids, failed samples and geographic wrapping fail before the
view/history mutation. This sampled fit is not a display-coverage proof or a new
pinned execution operation.
Terrain pixel centres come from the inverse of
the actual canvas point-to-device transform, including rounded point dimensions
and fractional backing scale. The fixed processing grid and durable map scale do
not change with canvas pixel dimensions. Current nonzero view-rotation limitations
remain explicit. Both transformed whole-scene fallback paths refuse incompatible
terrain model/source/mask/CRS state; compatible pans retain world placement.

Requested quality is selected in the shared Session: live viewport gestures or a
still-valid active terrain edit token request Preview for that layer; a settled
layer without an active token requests Final. Other layers are unaffected by an
inspector gesture. Status distinguishes requested quality, the latest compatible
completed image's available quality, and the last successfully submitted canvas
list's quality. Immutable pixel provenance follows retained display lists; a
Final completion cannot relabel an older Preview frame retained by SceneCache.
The latch records exact immutable image identity too: a previous Final at another
viewport remains an explicit fallback until the newly completed image is submitted.
Only a successful renderer submission updates that display latch, and a submitted
blank frame clears it. Completed-image statistics are not frame statistics or
progress percentages. Immutable export capture keeps its explicit caller-supplied
quality policy.

Completed terrain images are quarantined when a referenced database epoch changes.
The worker compares newly prepared selected-content fingerprints, verifies current
source revisions, and reuses the retained image only when its quality, world/pixel
lattice and pinned display operation also match. Unrelated table edits may therefore
reuse masks, numeric cache entries and image ownership; changed selected geometry
cannot pass that proof. A later epoch/model mutation retires the publication channel
immediately, including between preparation and delivery. Layer/ancestor visibility
and scale-range metadata similarly retire eligibility without native work under the
Session lock. Locking a layer/ancestor revokes its transient authoring gesture;
starting a replacement gesture withdraws the previous preview before another draw.

Canvas color uses the shared premultiplied linear-sRGB area/bilinear sampler, then
canonical unpremultiplied sRGB RGBA8 encoding at the IR boundary. Finite adaptive
patches require convex unfurled geometry and a nine-probe residual of at most 0.05
processing pixels, with depth at most six. Mixed sampled projection-domain patches
may subdivide to depth twelve: unresolved coverage of at most 1/1024 of an output
pixel is transparent in the complete-pixel denominator; greater loss is an explicit
error. This bounds only observed mixed leaves, not unsampled islands (nine invalid
samples are admitted as outside). Inverse/forward consistency rejects clamped PROJ
rim coordinates. Two-dimensional datum operations can discard ellipsoid height,
making their nominal inverse approximate: the Swiss datum regression measured a
1.7 mm forward residual, incorrectly rejected by the numerical domain guard.
Display sampling now permits at most three checked local Newton corrections of
that inverse seed through the same pinned forward operation. Derivative probes
are 0.01–1 metre in the processing CRS; each correction and total displacement
stay within one metre per ordinate (an L∞ bound). Nonfinite, ill-conditioned or nonconverging neighborhoods
remain outside; the final guard is unchanged at `1e-9 + 1e-12 * |map coordinate|`.
One counted warp transform probe uses at most eleven native PROJ calls: the
inverse seed plus up to ten forward calls. It does not select
another operation, wrap coordinates or relax the domain threshold.
Display operation selection admits a conservative global longitude
AOI for a world grid; elevation-source preparation keeps its compact-region rule.
Discontinuities, folds, resource changes and unsupported operations are not repaired
by wrapping or choosing a different pipeline during rendering.

The canvas policy permits at most 65,536 in-grid candidate cells per footprint,
256 million candidates and 512 million transform probes per job, with 128-square
processing windows, eight retained color windows, and a 16,777,216-pixel output cap.
Outside-grid area is clipped for work admission while retaining the full footprint
denominator. These bounds permit source-area workloads above 100 million cells by
count; they are not throughput evidence. Fixed processing resolution, ground radii,
map-scale intent and requested quality never change to meet the canvas work limit.
The pure sampler and warp expose explicit limits for deterministic resource tests.

Native terrain frames reserve a separate process-wide 512 MiB workload allowance
before drawing: two aligned RGBA copies per owned image occurrence for staging and
texture work, BGRA8 main MSAA/resolve surfaces, and conservative isolated-group
surface allowances. A callback-free surface flush first resolves the wrapped MSAA surface into the
drawable. The reservation then transfers only through context-wide Skia flush,
whose finished callback covers preceding work and native failure/teardown paths;
surface/image overloads can return before callback adoption and are not used for
this ownership boundary. Failed submit never releases the reservation manually.
The callback touches only atomic accounting, not Session, renderer or UI locks.
Skia's resource cache additionally has a 128 MiB soft limit. These explicit workload
coefficients and host leases do not claim a hard bound on opaque driver allocations
or whole-process RSS; those require the measured #320 qualification.

The immutable export seam captures metadata and asset leases under Session, prepares
sources/masks/operations off-lock, and requires a fresh short model plus selected-data
publication proof before completion. A published snapshot owns prepared source and
mask lifetimes independently of preview closure and executes with its own cancellation
control. Reopened sources and the exact captured display operation verify identities
again. The seam shares execution and color warping with canvas; output layout,
DPI/strip policy and file publication remain #315 responsibilities.

## Export layout, immutable jobs and publication (#315)

An export captures durable terrain documents at Final quality. Active gesture and
comparison presentation state are not export inputs. Native adapters first validate
and commit accepted drafts through the shared document preflight, both when opening
the export action and immediately before capture. The shared Session job snapshots
Project, styles, assets, map extent and every visible terrain layer; preparation uses
one private database read transaction for vector overlays and selected mask content.
The combined short publication proof checks document instance, durable Project and
database epoch. Only then is the job independent of later edits or preview closure.
Managed source leases survive close. Linked sources and captured projection resources
are verified on reopen and around cached execution reads; a changed resource errors
instead of silently refreshing the job. Export does not add a Command/history entry.

Physical page aspect is resolved once, before DPI rounding. For millimetres `W,H`
and requested density `D`, dimensions are `round(W/25.4*D), round(H/25.4*D)`. The
fixed outer map extent is unchanged by that rounding. Pixel centres are
`min_x + (i+0.5)*extent_width/width` and
`max_y - (j+0.5)*extent_height/height`. The global origin and integer tile offsets
remain fixed; tiles never rebase the floating-point origin. X and Y spacing may
therefore differ slightly. World files and GeoTIFF record both spacings, while
PNG/TIFF density records requested DPI. SVG keeps an exact physical page and point
viewBox; terrain-image density is a separate raster sampling choice. Processing
resolution, physical operator parameters, stored terrain scale and Final quality
schedules do not change with export DPI. Nonzero view rotation remains the explicit
#171 refusal. A selected-terrain export emits the pipeline's color output with
opacity one and Normal compositing, without inherited map/group effects. UInt16
containers do not add precision to the existing RGBA8 terrain IR boundary.

Vector and label layout is built once at physical page scale. Terrain placeholders
stay at their established display-list group positions. Raster output hydrates
256-square tiles with one-pixel image gutters and disjoint core clips, replaying the
same frozen vector IR. SVG streams clipped image fragments into the existing groups,
retaining editable vectors and group compositing. Image support, projection-domain
rules, premultiplied linear color sampling and RGBA8 conversion are shared with canvas.
One job-owned provider/transform/executor is reused across tiles without operation
reselection. No complete map raster or accumulated SVG image set is retained.

The process terrain ledger is shared by preview, export and native renderer workload
reservations. Export has its own cancellation token, not another independent memory
budget. Application rows are admitted before copying query values; scene expansion
is admitted before smoothing, marker repetition, labels, obstacle/candidate/index
generation and parsed-asset copies. Exhaustion fails preparation rather than dropping
features. Export assets use a private cache whose lifetime follows the retained IR.
SVG parsing admits a bounded plain solid-vector subset and counts inherited dash/style
replication before native parsing; compressed/reference/text/image/effect constructs
without a supported expansion bound are refused with an actionable diagnostic. Live
vector tiles require a fixed imported snapshot rather than mutating the database
inside export's read transaction. These are explicit admission limits, not promises
that every finite legacy style can fit. Codec, font and graphics-driver internals
remain separately qualified native allowances, not a hard total-RSS guarantee.

Raster strips, current terrain windows, PNG/base64 scratch and retained SVG definitions
have distinct leases. SVG body data is spooled, image scratch releases only after its
body/linked payload has been flushed, and metadata leases follow publication results.
Work limits apply across the complete job, not afresh for each tile. Cancellation
interrupts the private query connection and is polled during preparation, rendering,
encoding, staged-copy operations and immediately before publication.

Outputs are staged beside their destination in separate payload and backup namespaces.
A process-wide guard serializes installation/rollback of artifact sets; it does not
serialize rendering. Companions install first and the main file's rename is the last
fallible commit operation. Ordinary precommit failures restore previous companions
and leave the old main file intact. Failed rollback retains recovery files and reports
only targets still needing recovery. Linked SVG images use unique generation names so
an older SVG's assets are not overwritten. Results distinguish Uncommitted, Committed
and RecoveryRequired; cancellation after the commit point cannot claim that nothing
was written. Multiple renames are not claimed to be crash-atomic or coordinated with
writers in other processes.
