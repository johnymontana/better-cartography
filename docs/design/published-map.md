# Published map · format contract

[Milestone 22](https://github.com/johnymontana/better-cartography/milestone/22) · [Execution index #1500](https://github.com/johnymontana/better-cartography/issues/1500) · [Decision record](../adr/0019-iphone-reader-and-ipad-authoring.md) · [iOS apps contract](ios.md) · [Slices](ios-roadmap.md) · [Status](../ios-status.md)

**Owner direction, 2026-12-31.** A published map is a baked, self-contained file. When publishing,
the author picks the layer groups a recipient can switch on and off. Better Cartography Reader
opens the file with no engine, no project data and no licence (owner decisions 1, 2, 6 and 8 in
[ADR 0019](../adr/0019-iphone-reader-and-ipad-authoring.md)).

**Status, 2027-01-01.** The owner [froze format 1.0 for `.bcmap` and `.bcfield`](https://github.com/johnymontana/better-cartography/issues/1509#issuecomment-8294017503).
The Mac prototypes measure specific fixtures and link configurations.
They do not implement the production writer or qualify the Reader. The original design cited
code paths on main at `5434f1fc8`. The measurements name their own revisions and limits.

**Try the reference implementation.** From `engine/`, run `cargo build -p carto-cli --bin carto`.
Use `target/debug/carto publish make-fixtures ../testdata/published-map` to generate
the conformance files. The reference algorithms live in `carto_core::published`.

**Scope.** Two file formats and the engine work that writes, checks and imports them: `.bcmap`,
the published map, and `.bcfield`, the notes and tracks that return from the reader. This
document carries requirements PM-01 to PM-30 and the format decisions among RD-D1 to RD-D32, with
the ids the design gave them. The reader app and its requirements (RD-01 to RD-31), the iPad app,
Swift package names and directories, CI and the slice order belong to [ios.md](ios.md) and
[ios-roadmap.md](ios-roadmap.md), not here.

## Purpose

*Requirement PM-01 · Decisions RD-D1, RD-D8, RD-D29.*

A published map is an immutable file produced from one publish profile of one document at one
moment. It holds what a recipient needs offline and nothing else: rendered pixels, the numbers
that place a GPS fix on those pixels, which feature is under a tap, the fields the author
allowlisted, legend entries, credits and identity. It holds no source geometry, style, font, undo
history, file path or non-allowlisted attribute. It is not a document: it cannot be edited or
restyled, and no app turns it back into a `.bcarto`.

Two audiences use the same file and the same app. The cartographer publishes from the Mac (later
from the iPad), checks the map in the field and brings notes and tracks back into the document. A
recipient installs the free reader and opens the file with no account and no connection.

The engine writes the file. The reader decodes and composites it in Swift and links no Rust,
Skia, GDAL, PROJ or DuckDB (RD-D1), so the reader does not wait for the engine to run on iOS.
Rejected: frozen vector drawing through a Rust Skia draw core in the first release, which needs
carto-core and Skia proven on iOS and is kept as the reserved `plane.vector.v1`; and the full
engine in the reader, which owner decision 6 excludes.

**Stated limit (RD-D29).** On a 3× phone, type and linework stay sharp through 4×.
The Reader allows zoom to 8× and shows the limit
([owner decision 1](https://github.com/johnymontana/better-cartography/issues/1504)).
Relief detail depends on the source DEM and engine caps (*Fonts, colour and fidelity*).

**Stages (RD-D8).** The reader implements all of format 1.0 from its first build. The writer
grows in stages, so a later writer never breaks an installed reader.

| Stage | The engine writer emits |
| --- | --- |
| A · first internal TestFlight build | One opaque composite plane per sheet; page sheets and fixed-scale view sheets; georeference; id grids and allowlisted attributes; legend; credits; integrity; `.bcfield` return |
| B · first App Store release | Adds the author's toggle groups as band planes (separable groups only, labels `placed_all_on`), frame masks and the label table |
| C · cut line, CLI first | Ladder view sheets: several built scales, labels placed again per scale. They reach the publish UI when S1 shows acceptable sizes (open owner decision 3) |
| D · later, behind new feature strings | Vector planes, base variants, per-combination labels, Display P3, a signature |

## Container

*Requirements PM-02, PM-03 · Decisions RD-D2, RD-D3, RD-D18, RD-D28.*

- One file, extension `.bcmap`, type identifier `com.bettercartography.bcmap` (conforms to
  `public.data`), description "Better Cartography Published Map", MIME type
  `application/vnd.bettercartography.map` (unregistered). The names follow
  `com.bettercartography.bcarto.project` (`app/project.yml`) and cannot change after the first
  release. The owner confirmed both names in [#1509](https://github.com/johnymontana/better-cartography/issues/1509).
- An SQLite database: `PRAGMA application_id = 0x42434D50` ('BCMP'), `PRAGMA user_version = 1`
  (the container major), rollback journal and never WAL, `VACUUM` at the end of writing.
- Ordinary rowid tables with a unique index for tiles, not `WITHOUT ROWID`.
- No virtual table, view or trigger, ever. A reader refuses a file whose `sqlite_schema` holds
  one. So no full-text index ships in the file, and a reader searches titles and label strings
  itself (RD-D18).
- A reader opens the file with `SQLITE_OPEN_READONLY`, `immutable=1`, `SQLITE_DBCONFIG_DEFENSIVE`
  and `trusted_schema=OFF`, with views and triggers disabled, and runs only its own fixed
  statements.

Why SQLite (RD-D2): random access to thousands of small blobs in one file that AirDrop, Mail and
Files treat as one item. The reader uses the system `libsqlite3` (3.54.0 in the iPhoneOS 27.3
SDK) and no third-party code. PROJ already depends on sqlite3 in every engine build, so the
writer adds no native library. Rejected: a stored ZIP or a package directory; MBTiles or PMTiles
(web-mercator tile schemes, no pages, alpha planes or lattices); GeoPDF or GeoTIFF (no exact
toggles, no feature table, no binding for returned field data).

**Writer binding (RD-D3, S4, 2027-01-01).** [The link probe](https://github.com/johnymontana/better-cartography/pull/1595)
ran both non-bundled rusqlite 0.41.1 and a hand-declared FFI against host SQLite on macOS
and [Linux](https://github.com/johnymontana/better-cartography/actions/runs/53109384840/job/164459679066).
Both also linked for the arm64 iOS 27.3 simulator SDK with a 27.0 minimum. Each executable
imported 16 or 4 SQLite symbols respectively and defined none. On the Mac the Homebrew GDAL
dylib itself links a different SQLite from the one used by PROJ and the probes.

With the repository's `deps/build-static.sh` recipe, both bindings ran against arm64
release archives of GDAL 3.12.4, PROJ 9.9.1 and SQLite 3.55.0. Each executable defined 280
SQLite symbols with zero imports or duplicate definitions. The probe normalised framework
names and SDK stub paths in a private copy of `gdal.pc`. This is the current vcpkg recipe.
Repeat the checks with the production dependency set in #72 when available.

Prefer non-bundled rusqlite for the prototype. Keep the stored ZIP fallback with the same
logical tables if neither binding can use the final platform libraries.

| Table | Content |
| --- | --- |
| `meta(key TEXT PRIMARY KEY, value BLOB)` | `manifest` (UTF-8 JSON, at most 1 MiB) and `digest` (32 bytes) |
| `tiles(plane, level, col, row, codec, data, UNIQUE(plane, level, col, row))` | Raster tiles of 512 px. Edge tiles are cropped to the level size |
| `grids(pick, level, col, row, data, UNIQUE(pick, level, col, row))` | Feature-id grid tiles: one grid per pickable layer per built level |
| `lattices(id INTEGER PRIMARY KEY, data BLOB)` | Georeference lattices |
| `features(pick, fid, title, anchor_x, anchor_y, props, PRIMARY KEY(pick, fid))` | Allowlisted attributes as JSON and one representative point per feature, in sheet units |
| `labels(sheet, level, seq, x0, y0, x1, y1, text, pick, fid)` | Optional (`labels.v1`): drawn label strings with their ink boxes, gated by PM-15 |
| `assets(name TEXT PRIMARY KEY, mime, data)` | Legend swatches (PNG, 132 × 84 px) and the thumbnail |

**Identity (PM-03).** `map_id` is the profile's id and is the key a reader's library uses. With
it travel `document_id`, `profile_id`, `build_id`, a per-profile `sequence` (shown as the
edition), a content `fingerprint` and `published_at`. Editions are ordered by `sequence`, then
`published_at`, then `build_id` (RD-D28), which stays deterministic when two devices publish the
same edition number. There is no update channel: a reader never looks for editions, and the
author redistributes.

Which app declares and opens each type, and at what handler rank, is decided per app in ADR 0019
(the default opener on an iPad with both apps is open owner decision 8 there).

## Manifest

`meta('manifest')` is UTF-8 JSON of at most 1 MiB, described by
`schemas/published-map.schema.json`, which is generated from `carto_core::published::Manifest`.
The example is the Tetons sample as a fixed view sheet with one toggle group. It is abbreviated:
two of six levels, one of the integrity tables, and the frame's `georef` shown in full under
*Georeference and accuracy*. Values are illustrative; `{…}` stands for elided text.

```json
{
  "format": {"major": 1, "minor": 0},
  "requires": [],
  "optional": ["labels.v1"],
  "map": {
    "map_id": "{profile uuid}", "title": "Tetons", "document_id": "{uuid}",
    "profile_id": "{uuid}", "build_id": "{uuid}", "sequence": 3,
    "fingerprint": "sha256:{hex}", "published_at": "2027-02-01T18:04:00Z",
    "content_language": "en"
  },
  "writer": {"engine": "{version}", "proj": "9.8.1", "min_reader": "1.0"},
  "color": {"space": "srgb", "bits": 8},
  "tile_px": 512,
  "groups": [{"id": "hydro", "name": "Lakes and rivers", "default_on": true}],
  "label_policy": "placed_all_on",
  "sheets": [{
    "id": 1, "kind": "view", "name": "Tetons", "unit": "pt", "size": [750.5, 997.8],
    "reference_scale": 174000, "background": "#ffffff",
    "level_choice": "density", "max_upsample": 2,
    "levels": [
      {"level": 0, "kind": "built", "design_scale": 174000, "px_per_unit": 12,
       "size_px": [9006, 11974]},
      {"level": 1, "kind": "overview", "px_per_unit": 6, "size_px": [4503, 5987]}
    ],
    "planes": [
      {"plane": 1, "role": "base", "alpha": false},
      {"plane": 2, "role": "group", "group": "hydro", "alpha": true}
    ],
    "compose": [{"plane": 1}, {"plane": 2, "if": "hydro"}],
    "frames": [{
      "id": "view", "name": "Tetons", "z": 0,
      "outline": [[0, 0], [750.5, 0], [750.5, 997.8], [0, 997.8]],
      "georef": {"kind": "lattice", "tie": "exact"}
    }],
    "pick": [{
      "pick": 1, "frame": "view", "name": "Rivers", "group": "hydro",
      "grid_divisor": 2, "title_field": "name",
      "fields": [{"key": "name", "label": "Name"}]
    }]
  }],
  "legend": [
    {"sheet": 1, "group": "hydro", "label": "River", "swatch": "legend/3.png",
     "min_scale": null, "max_scale": null}
  ],
  "credits": {
    "on_map": ["USGS 3DEP, GNIS"],
    "full": [{"title": "USGS 3DEP", "credit": "U.S. Geological Survey",
              "licence": "Public domain"}]
  },
  "return_hint": "",
  "onward_sharing": "allowed",
  "findings": [],
  "integrity": {
    "algorithm": "sha256",
    "tables": [{"name": "tiles", "key": ["plane", "level", "col", "row"],
                "columns": ["codec", "data"]}]
  }
}
```

| Key | Meaning |
| --- | --- |
| `format` | `major` equals the container's `user_version`. `minor` rises with additive features |
| `requires`, `optional` | Feature strings. A reader must know every `requires` string and may ignore an `optional` one (*Versioning and compatibility*) |
| `map` | Identity (above), the `title` and `content_language`, the language of the author's content |
| `writer` | Engine version, PROJ version and `min_reader`, the minimum reader the file needs |
| `color` | `srgb`, 8 bits in format 1.0 |
| `tile_px` | 512 |
| `groups[]` | The author's toggle groups: `id`, `name`, `default_on`. At most 16 |
| `label_policy` | `placed_all_on` in format 1.0 |
| `sheets[]` | `id`, `kind` (`page` or `view`), `name`, `unit`, `size` in sheet units, `reference_scale` (view sheets), `background`, `level_choice`, `max_upsample`, then the five lists below |
| `sheets[].levels[]` | `level`, `kind` (`built` or `overview`), `design_scale` (built levels), `px_per_unit`, `size_px` |
| `sheets[].planes[]` | `plane` (the id in `tiles.plane`), `role`, `alpha`, and `group` for a group plane |
| `sheets[].compose[]` | The ordered compose program: plane steps, plane steps conditional on a group (`if`), and frame steps with a mask (*Legend and toggle groups*) |
| `sheets[].frames[]` | Map frames: `id`, `name`, `z` order, `outline` polygon in sheet units, `georef`, and optionally `opens_sheet` |
| `sheets[].pick[]` | Pickable layers: `pick` (the id in `grids` and `features`), `frame`, `name`, `group`, `grid_divisor`, `title_field`, and `fields[]` (`key`, `label`) in the author's order |
| `legend[]` | `sheet`, `group`, `label`, `swatch` (a name in `assets`), `min_scale`, `max_scale` |
| `credits` | `on_map[]`, the strings a reader shows permanently on a view sheet; `full[]`, every source with `title`, `credit` and `licence` |
| `return_hint` | Free text from the author, shown beside "Share field data" |
| `onward_sharing` | `allowed`, `ask_author` or `not_allowed`. Advice, not enforcement |
| `findings[]` | The findings the author accepted at publish, as `kind`, `code`, `subject`, `message` |
| `integrity` | `algorithm` and, in digest order, each hashed table with its `key` and `columns` |

The manifest is a safe distribution subset. Resolved inputs, settings and acceptances stay in the
private build record inside the document package (*Engine writer*).

## Sheets, levels and tiles

*Requirements PM-07 to PM-09 · Decisions RD-D4 to RD-D6.*

**Sheets.** A profile publishes one or more sheets.

- `page`: a layout page exactly as `carto_render::page::compile_page` compiles it, with frames,
  legend, title and margins. Unit: page points, origin top-left, y down
  ([ADR 0015](../adr/0015-page-and-artwork-coordinates.md)). One design scale per frame.
  Magnifying a page enlarges its type, as in a PDF.
- `view`: a map extent without page furniture, for a document without pages (the Tetons sample
  has none) or as the explorable companion of a page frame. The extent is stored in the profile,
  not taken from the live view. Unit: points at the sheet's `reference_scale`.

A page frame can name a view sheet (`opens_sheet`), which a reader offers as "Open this map".

**Levels.** Each level states `px_per_unit` and a kind. A `built` level is drawn from a display
list built for that level's `design_scale`. An `overview` level is the same display list drawn at
a halved density, for zooming out.

| Sheet | Levels | `level_choice` |
| --- | --- | --- |
| Fixed | One built level and its overviews | `density`: the coarsest level whose density is at least what the screen needs, else the finest level magnified up to `max_upsample` |
| Ladder (stage C) | Several built levels in steps of √2 | `design_floor`: the built level with the smallest design-scale denominator that is at least the display-scale denominator. Content is never drawn smaller than designed and never more than 1.41× larger |

The rule is data in the manifest. It is defined once, in
`carto_core::published::tiles::level_for`, and ported to Swift against engine-generated vectors
(*Validation*). A reader does not choose its own rule.

**Densities (RD-D5).** The default is a fixed sheet at 12 px per unit. Authors can choose 6, 9, 12 or 18,
which are sharp to 2×, 3×, 4× and 6× on a 3× phone. Ladder sheets use 4.25 px per unit (3 × √2)
with √2 steps, so no level is upsampled on a 3× screen. With `max_upsample` 2, a fixed sheet at
12 px per unit is sharp to 4× and stops at 8× on a 3× iPhone, and is sharp to 6× and stops at 12×
on a 2× iPad. On a ladder sheet type stays between 1× and 1.41× of its designed size across the
ladder, and the image softens only beyond the finest built scale.

**Tiles (RD-D6).** 512 px square, addressed by `(plane, level, col, row)`. Edge tiles are cropped
to the level size. A missing row in an alpha plane is a transparent tile.

| `codec` | Name | Use | Exactness |
| --- | --- | --- | --- |
| 0 | `jpeg` | Opaque tiles in high quality, baseline 4:4:4 | Lossy, see S1 under *Size budget* |
| 1 | `png` | Opaque planes, lossless, 8-bit RGB | Exact |
| 2 | `rgba8p-deflate` | Alpha planes: premultiplied RGBA8, row-major, raw DEFLATE | Exact by construction; no decoder premultiplies |
| 3 | `solid` | A tile of one colour: 4 bytes | Exact |
| 4 | `a8-deflate` | Frame coverage masks | Exact |

In quality `high` the writer uses baseline 4:4:4 JPEG at Q90 or higher only when it is
smaller than PNG. If the decoded level scores below 40 dB RGB PSNR against the original
opaque pixels, the writer re-encodes the entire level losslessly (PM-30).
Quality `lossless` forbids JPEG. The encoders (`jpeg-encoder`, `png`, `flate2`) are already in
`engine/Cargo.lock`. Rejected: PNG with straight alpha for overlay planes, because decoder
premultiplication rounds differently from Skia; WebP or JPEG XL in 1.0, which can arrive later as
a codec named in `requires`; 2048 px tiles.

**Caps.** A view level may not exceed 1,000,000,000 px or 65,536 px per side, the caps of map
export (`engine/crates/carto-session/src/map_export/raster.rs`). A page level may not exceed
65,535 px per side (`MAX_PAGE_EXPORT_SIDE_PX`). A level over a cap is refused with a finding that
names the finest allowed scale. A windowed bake with shared label placement would lift the cap
and is not designed.

## Georeference and accuracy

*Requirements PM-11 to PM-13 · Decisions RD-D9 to RD-D12.*

A reader runs no PROJ. For each georeferenced map frame the engine ships two lattices and one
affine transform:

- `forward`: a regular longitude and latitude grid over the frame's geographic bounds. Each node
  holds the frame-CRS coordinate of that WGS 84 position.
- `inverse`: a regular grid in frame-CRS coordinates. Each node holds longitude and latitude.
- `crs_to_sheet`: the affine from frame-CRS coordinates to sheet units. It carries scale, page
  placement, frame rotation (`FrameView.rotation_deg`) and any artwork transform.
  `engine/crates/carto-session/src/page_export/frame_raster.rs` already derives the same
  placement as `geo_transform` and `footprint`, and publishing reuses that derivation.

A fix is placed by bilinear interpolation in `forward`, then the affine. A tap is converted by
the inverse affine, then bilinear interpolation in `inverse`. This works for any CRS the engine
can transform, including grid-shift datums, because the shift is sampled at publish time.
Rejected: per-projection formulas in Swift; PROJ in the reader; bicubic interpolation, whose 4 × 4
neighbourhood complicates invalid cells and the Swift port.

A georeferenced frame's `georef` (values illustrative):

```json
{
  "kind": "lattice", "tie": "exact",
  "crs": {"id": "EPSG:26912", "name": "NAD83 / UTM zone 12N", "wkt2": "{wkt}"},
  "crs_to_sheet": [0.016291057, 0, -8112.3924, 0, -0.016291057, 79331.3212],
  "operation": {
    "pipeline": "+proj=pipeline {steps}", "proj_version": "9.8.1",
    "proj_db_sha256": "{hex}", "grids": [],
    "area_of_use_wgs84": [-114.0, 31.3, -108.0, 84.0]
  },
  "forward": {"lattice": 1, "lon0": -111.02, "lat0": 43.40, "dlon": 0.0175, "dlat": 0.0175,
              "cols": 33, "rows": 33, "lon_wrap": false, "encoding": "f64le"},
  "inverse": {"lattice": 2, "x0": 497000, "y0": 4807000, "dx": 1500, "dy": 2000,
              "cols": 33, "rows": 33, "encoding": "f64le"},
  "accuracy": {"tolerance_m": 1.28, "registration_m": 0.03, "datum_m": 4.0,
               "datum_operation": "{name and code}", "drawn_data_offset_m": 0.0}
}
```

`area_of_use_wgs84` is west, south, east, north. The `crs_to_sheet`
order is `[a, b, c, d, e, f]`, with x = a·E + b·N + c and y = d·E + e·N + f.
A frame without georeference carries `{"kind": "none", "reason": …}`,
where the reason is `no_crs`, `no_operation`, `operation_area` or `author_disabled`.

| Rule | Statement |
| --- | --- |
| One operation | Nodes, check points and the reported accuracy come from the single operation pinned by `projection::resolve_in_area` and opened with `Projection::open` (`engine/crates/carto-data/src/terrain/projection.rs`). `window::transform_points` is not used, because it lets GDAL pick its own operation. The pipeline string, PROJ version, `proj.db` hash and grid list are written into `operation` |
| Domain | Outside a projection's valid area PROJ returns plausible wrong coordinates. A node is valid only if it round-trips within tolerance. A cell is valid only if its four nodes are valid and its centre check passes. Invalid nodes are NaN. A fix in an invalid cell shows no dot, with the reason. `lon_wrap` declares longitude wrap. Mask interrupted cells at the refinement cap (S5) |
| Tolerance | `tolerance_m` is a quarter of a native pixel on the ground or 0.05 m, whichever is larger |
| Refinement | The builder halves the spacing until the largest error at the check points (cell centres plus 1,024 random interior points) is within the tolerance. Where the caps stop it first, the measured error is stated and the author accepts a finding |
| Caps | 1,025 nodes per axis and 262,144 nodes per lattice. That admits a 33 × 33 local lattice and a 361 × 181 or 721 × 361 world lattice |
| Self-check | After encoding, the writer reads the lattice back through the reference reader and measures again. If the measured error exceeds the figure about to be written, the build fails |
| Encodings | `f64le`, and `f32le_offset` (an f64 origin plus f32 deltas) only when its quantisation error is under 1/64 of the tolerance |

**Measured lattice errors (S5, 2027-01-01).** The [Mac probe](https://github.com/johnymontana/better-cartography/commit/87ed6a1ccf1b50d6b255a25db445e6d8c5cbd28f)
used PROJ 9.8.1, 12 px per point, every cell centre and 1,024 seeded interior points in each
direction. Pairs are forward / inverse. A grid size listed once applies in both directions.
Errors are maxima in metres at samples in accepted cells, rounded up to a millimetre.
The reference uses projected distances for
eastings and northings and great-circle distances for geographic coordinates.

| Frame | Nodes | Tolerance (m) | Error (m) | Cells above tolerance at the cap |
| --- | --- | ---: | ---: | ---: |
| NAD83 / UTM 12N (Tetons) | 33×33 | 1.2788 | 0.041 / 0.041 | 0 / 0 |
| Lambert-93 | 33×33 / 65×65 | 14.6991 | 12.450 / 3.808 | 0 / 0 |
| Equal Earth | 721×361 | 734.9537 | 304.925 / 670.952 | 0 / 7060 |
| Robinson | 721×361 | 734.9537 | 331.440 / 720.269 | 0 / 3968 |
| Polar stereographic | 361×181 / 721×361 | 183.7384 | 116.326 / 183.206 | 0 / 1180 |
| Interrupted Goode homolosine | 721×361 | 734.9537 | 734.940 / 734.311 | 7294 / 2599 |
| OSGB36 with OSTN15 | 33×33 | 7.3495 | 3.063 / 3.422 | 0 / 0 |
| OSGB36 without grids | 33×33 | 7.3495 | 2.934 / 3.285 | 0 / 0 |
| LV95 | 33×33 | 7.3495 | 1.928 / 1.996 | 0 / 0 |
| NAD27 / UTM 12N without grids | 33×33 | 1.2788 | 0.060 / 0.061 | 0 / 0 |
| Equidistant cylindrical, wrapped | 33×33 | 36.7477 | 0.239 / 0.240 | 0 / 0 |
| Clarke 1866, ballpark tie | 33×33 | 1.2788 | 0.060 / 0.061 | 0 / 0 |

An over-tolerance cell has finite, round-tripping corners and a failing centre. Counts exclude
cells with an invalid corner or centre. In interrupted Goode homolosine, 69,930 inverse nodes
failed the domain check, and the largest forward error before excluding bad cells exceeded
7,000 km. Refinement alone cannot resolve a discontinuity within these caps. Mask those cells
and report the gap. No sampled extra point in a retained cell missed tolerance. This sample
does not establish a worst-case bound between points.

Keep the quarter-pixel tolerance with the 0.05 m floor. With an origin at the midpoint of
each output range, maximum node quantisation was below 1/64 of tolerance for every tested
lattice. Always recheck the encoded cells, especially at interruptions. A wrapped 169° to
191° test crossed the antimeridian continuously with inverse longitudes above 180°.

**Approximate ties (RD-D10).** The resolver forbids ballpark operations and fails with "no
non-ballpark horizontal operation covers the entire extent". When it fails, publishing retries in
a second mode that admits a ballpark operation. If one exists, the frame is written with
`tie: "approximate"` and no datum figure, a reader labels the dot "Approximate position", and the
finding is `transformed` and must be accepted. If none exists, the frame is `kind: "none"` with a
reason.

**Resolver outcomes (S6).** The test UTM definition with a Clarke 1866 ellipsoid and no
datum tie required a ballpark geographic offset. Allowing ballpark operations did not repair
a missing OSTN15 grid or the bounded grid reader's refusal of the selected NAD27 grid.
In a separate process with only `proj.db`, excluding missing grids from operation selection
gave OSGB36 operation (6) at a stated 2 m and NAD27 operation (6) at 7 m, both without
ballpark offsets. These are diagnostic comparisons. The strict resolver and grid admission
rules remain unchanged.

**Agreement with the drawn map (RD-D11).** Vector layers are reprojected for drawing by DuckDB
spatial's own PROJ through `ST_Transform` (9.1.1 in the extension measured on a development Mac
on 2026-12-31), not by the engine's PROJ. For each distinct source CRS among the drawn vector
layers, the publish check transforms the check points both ways and records the largest
difference as `drawn_data_offset_m`. If it exceeds a quarter pixel or 1 m, flag a `transformed`
finding that names the layers. The lattice stays on the engine's pinned operation, because that
is where a true position belongs in the frame CRS; following a less accurate drawing path would
move the dot off the layers that are native to the frame CRS. Track the drawing discrepancy on
[#731](https://github.com/johnymontana/better-cartography/issues/731).

**Drawing offsets (S8).** For each paired check point the prototype compared the pinned
operation with DuckDB spatial (PROJ 9.1.1) from WGS 84 to the frame and back. Maximum
differences in metres, rounded up to a millimetre, were 3.317 for OSGB36 with OSTN15,
0.504 for NAD83 UTM and 0.002 for LV95. The separate grid-free diagnostics gave
0.002 for OSGB36 and 0.001 for NAD27. Keep the reporting threshold at the smaller of a
quarter pixel and 1 m. Include the offset in registration even below the threshold.
A frame with no usable operation has no measured offset.

**Several frames, or none.** Every map frame on a page has its own georeference, outline polygon
and z order, and a frame with its own CRS (`FrameView.crs`) has its own lattices. A fix is
evaluated against every frame; a dot belongs in each frame whose lattice accepts it and whose
outline contains the result, so a main map and an inset can both show it. A tap uses the topmost
frame containing the point. On a sheet without georeference there is no dot, and the manifest's
reason explains why. Tracks and GPS notes still record in WGS 84 and still return.

**Accuracy rule (RD-D12).** Three figures, never merged into one number.

| Figure | Source | Shown as |
| --- | --- | --- |
| Device | `CLLocation.horizontalAccuracy` | "Phone: within 6 m" |
| Registration | `registration_m`, the measured lattice error plus `drawn_data_offset_m` | "Map registration: 0.1 m" |
| Datum | `proj_coordoperation_get_accuracy` of the pinned operation, with its name | "Datum transformation: 4 m ({operation})" or "not stated" |

The accuracy ring is the device accuracy converted to sheet units through the local derivative of
the lattice, and is never smaller than 2 m plus the registration figure. True north at a position
is the direction of a small northward step evaluated through the lattice, so it is correct for
rotated frames and convergent projections.

## Feature identification

*Requirements PM-14, PM-15 · Decisions RD-D13, RD-D14, RD-D18.*

- **Allowlist.** Per layer the author chooses whether it is pickable, its title field, and the
  fields a recipient sees, with display names. The publish sheet shows the exact list. The writer
  selects only those columns, so nothing else can leak by omission. Rejected: filtering a full
  export afterwards.
- **Id grids.** One grid per pickable layer per built level, at half the level's resolution by
  default (`grid_divisor` 2), drawn without anti-aliasing. A cell is a `u32` that holds one
  feature of that layer; 0 is "no feature". Grid tiles are run-length encoded, then raw DEFLATE.
- **Features.** `features` holds, per pickable layer and feature id, a title, the allowlisted
  values as JSON (`props`, at most 64 KiB) and one representative point in sheet units.
- **Labels.** The optional `labels` table holds the drawn label strings with their ink boxes and
  the feature each belongs to, so a tap on a label selects its feature. It is written only for
  layers whose label field passes the redistribution gate (*Attribution, credits and rights*).
- **Tap search.** A tap searches the cells within 22 pt of the touch in every visible pickable
  layer and returns the nearest ink per layer, topmost layer first. Hidden groups are skipped.
  The result is a list, not a single winner.
- **Highlight.** A reader tints the id-grid cells of the selected feature and strokes their
  outline. No outline geometry ships. At deep zoom the outline is blocky, because one cell is two
  native pixels.
- **Find.** No index ships. A reader searches `features.title` and `labels.text` itself.

The id rasterizer and the label boxes are new engine code. `feature_pick::feature_at` is a PathOps
probe with no rasterizer and matches only paths, and `carto-render`'s `raster.rs` always
anti-aliases. Parity (S7, then a merge gate): `carto publish identify` agrees with
`feature_pick::feature_at` at the same point to within one grid cell.

**Tap measurements (S7, 2027-01-01).** At 12 px per point, keep `grid_divisor` 2 and
one cell of tolerance for direct path picks. Across the three Tetons vector layers and two
Natural Earth layers, 1,915 of 1,920 id or empty results agreed exactly and all agreed
within the surrounding 3 × 3 cells. Samples included 256 stratified taps per layer and
128 taps jittered inside divisor-2 ink cells, so use the comparison as a fixture test.

At a 22 pt touch radius on a 3× phone at native detail, the nearest id and the path
picker's topmost id agreed on 1,871 of 1,920 taps. Hit presence agreed on 1,919.
Test nearest ink separately from draw order. At the centres of 40 clipped label ink boxes,
the box index selected all 40 intended features and paths alone selected one. These are
prototype results. The CLI and Reader checks remain open.

## Legend and toggle groups

*Requirements PM-10, PM-16 · Decision RD-D7.*

**Legend.** Entries come from the engine's existing legend derivation
(`carto_render::page::legend`, `LegendPolicy::VisibleInFrame`), per sheet and, on ladder sheets,
per built level. Each entry has a label, a swatch drawn by the map's own symbol drawer at
44 × 28 pt at 3× (132 × 84 px), its group and its scale range. A reader lists entries under their
toggle group, and lists an entry not drawn at the current level under "Not shown at this zoom".
A page's own legend item stays part of the page pixels.

**Groups.** A group is a named set of layers with a default state, chosen by the author (owner
decision 6). Layers in no group are always on. At most 16 groups. Per-layer toggles are not
offered.

**Planes and the compose program.** A sheet's pixels are an ordered list of planes. Stage A
writes one opaque plane. Stage B splits the stack into bands: the base band, opaque, with
everything from the page background up to the first toggle group; then alternating group planes
and always-on planes, all premultiplied alpha. `compose` is the ordered program a reader runs per
tile: source-over of each plane, skipping a plane whose group is hidden. For a clipped page frame
that holds toggle groups, the frame's bands are baked unclipped and the clip travels once as a
coverage mask: `{"frame": "f1", "mask": 9, "steps": […]}` composes the steps, multiplies by the
mask, then composes onto what is below. Baking the clip into every band instead would leave an
edge error of c(1 − c)(B − P), up to 64/255.

**Separability is decided by the engine and fails closed.** A group G is emitted on a sheet only
if all of the following hold:

1. Every node on the path from the sheet root to G's layer groups has normal blend, opacity 1, no
   mask, no effects and no knockout. A transform is allowed. A clip is allowed only on a map frame
   group, where it becomes that frame's coverage mask.
2. G's layers composite with normal blend. Opacity and self-contained effects (drop shadow, edge
   light, blur) are allowed, because they are resolved inside the plane. A descendant that blends
   against the backdrop from a non-isolated depth is not allowed.
3. Nothing above G in the same scope reads the backdrop: no item with a blend mode other than
   normal, and no knockout. So on a relief map where a Multiply hillshade sits above tint layers,
   the tints cannot be toggle groups in format 1.0. Linework and points above the hillshade can.
4. G's label batches satisfy the same rules. Labels inherit the layer's blend and opacity; a
   knockout batch sits beside its layer and is not separable.
5. Any node property or item kind the analysis does not recognise makes G not separable.

A group that is not separable is a `blocked` finding that names the node. The author makes the
layers always on, regroups, or changes the blend. Baking both states of an affected band
(`planes.base_variants.v1`) is reserved and not emitted.

**What a toggle does not change.**

- Blend modes: everything always-on is composited exactly as the engine drew it. Only the
  toggles are constrained, and only by the rules above.
- Labels: placed once with every group on (`label_policy: "placed_all_on"`). Hiding a group
  removes its labels. The remaining labels keep their positions, and labels the hidden group had
  displaced do not appear. Per-combination labels are reserved.
- Scale ranges: applied at bake time for each built level's design scale. On a fixed sheet a
  layer out of range at the design scale is absent at every zoom and is an `omitted` finding. On
  a ladder sheet a group with no ink at the current level reads "Not shown at this zoom".

**Recomposition parity** remains a merge gate. Use one fixed set of layer colours for
every visibility state. Each lossless result must match the engine's direct render
within 2/255 per channel. The
[S2 prototype](https://github.com/johnymontana/better-cartography/pull/1595) exceeded it on
2027-01-01. At 800 × 1000 px, one candidate group per painted layer, Tetons admitted all
four groups and differed by up to 3/255 (18 channels over 2). Countries admitted its only
group and differed by up to 4/255 (96 channels over 2). Empty was exact. A control with
Multiply relief over a synthetic tint refused both and admitted the vectors above them.
Direct premultiplied readback and reconstruction from straight RGBA agreed.

**Rounding check (R05).** Combining several draws into one 8-bit plane changes where
rounding occurs. The [Mac probe](../../engine/crates/carto-session/examples/published_parity.rs)
first tries isolated premultiplied bands. It then tries calibrating each band over five
fixed grey backgrounds. If a channel still exceeds 2/255, it tries the adjacent byte of the
topmost visible ink, keeping coverage fixed. The resulting planes must pass against a new
direct render of **every** visibility state. No adjustments travel in the file. If the
comparison fails, refuse the proposed split and name the groups.

At 800 × 1000 px the Mac probe reproduced the S2 maxima above. Calibration alone reduced
Countries to 1/255 but left four all-on Tetons channels at 3/255. Four fixed one-byte
choices brought all 16 Tetons states within 2/255. The Multiply control refused tint and
relief as toggles and met 2/255 in all eight remaining states. Empty was exact. This
qualifies those probe inputs only. The production writer still has to check its own
outputs, including other maps, scales and page frames.

## Attribution, credits and rights

*Requirement PM-17 · Decisions RD-D14, RD-D15.*

The publish check applies the existing catalog rights classes (`CatalogUse` in
`engine/crates/carto-session/src/catalog_rights.rs`) and blocks with `catalog_use_restricted`,
naming the layer.

| What leaves in the file | Class required |
| --- | --- |
| Pixels the engine renders from vector or raster data | `Printing(credits)`, the class page and map export already use |
| Pixels that are a remote tile service's own rendering | `Printing(credits)` and `Redistribution` |
| Attribute values, titles and label strings as text | `Redistribution`, as data delivery uses |

**Credits.** A page sheet is checked against its attribution block exactly as
`require_print_rights` does today. A view sheet has no page, so a reader draws its credit strings
(`credits.on_map`) as a permanent line on the map surface: bottom leading, up to three lines,
never behind a tap. The check passes the same strings to `Printing(credits)`. A credit too long
for three lines at the smallest phone width is a `blocked` finding. `credits.full` lists every
source with its credit and licence text. Pending counsel review, the permanent Reader line
counts as visible attribution under [owner decision 2](https://github.com/johnymontana/better-cartography/issues/1505).

**What a `.bcmap` holds.** The allowlisted attributes, feature ids, credits, the author's return
hint, and the document, profile and build ids. It holds no path, account name, non-allowlisted
column, GPX archive table or undo table. A byte-level test enforces this (PM-14).

**Advice fields.** The Reader shows `onward_sharing` as advice when sharing. It cannot
prevent forwarding. The author can include `return_hint` and previews the instructions before
publishing. Anyone with the file can read them
([owner decision 7](https://github.com/johnymontana/better-cartography/issues/1512)).

**Export is local.** The file is saved to a destination the author chooses. Nothing is uploaded
or sent.

## Fonts, colour and fidelity

*Requirements PM-19, PM-30.*

- **Fonts.** Text is shaped and drawn by the engine with the author's installed fonts and ships
  as pixels. No font file and no glyph outline is in the file, so the embedding-permission
  question that PDF export faces does not arise in format 1.0. It returns with the reserved
  vector plane, which would carry glyph outlines.
- **Labels.** Placed by the engine per built level and never placed again on the device. They
  turn with the map when a reader rotates it.
- **Colour.** The engine renders 8-bit sRGB. A reader draws into a `bgra8Unorm` layer tagged
  sRGB, the arrangement of the Mac canvas, and composites in the encoded space as the engine
  does. Format 1.0 has no wide gamut and no HDR (`color.display_p3.v1` is reserved). CMYK and
  spot swatches appear as the screen preview shows them. JPEG tiles are lossy; `lossless` is a
  profile choice, and S1 reports its byte cost.
- **Relief on view sheets.** View sheets bake through the map export path: terrain is rendered
  per tile at the output resolution with a one-pixel gutter, off the engine lock and cancellable.
  Sharpness is bounded by the DEM, 30 m for the Tetons sample.
- **Relief on page sheets.** Page sheets inherit the page export path. Frame terrain is rendered
  once at 300 dpi (`PAGE_TERRAIN_DPI`), capped at 16,777,216 px per frame
  (`MAX_FRAME_TERRAIN_PIXELS`). A frame with its own CRS gets no terrain. The page is compiled
  under the engine lock, where Stop cannot interrupt. At 12 px per point, page relief is sharp to
  about 1.4× on a 3× phone while type stays sharp to 4×. S9 measures the time under the lock on a
  real multi-frame page.

Each limit is reported as a finding or in the progress sheet ("Preparing page: cannot be
stopped"), with the affected sheet or frame (PM-19).

**Fidelity gate (PM-30).** For every conformance fixture, the reference reader's render of a
whole level with all groups on is compared with the engine's direct export of the same sheet at
the same size. Lossless planes must stay within 2/255 per channel. Levels containing
JPEG must reach at least 40 dB RGB PSNR across the whole level.

**Decoder measurements (S10, 2027-01-01).** On an M4 Max running macOS 27.3.1 the
[codec probe](https://github.com/johnymontana/better-cartography/pull/1595) compared nine
tiles, including Tetons, vector and text renders, noise and a cropped edge. Apple Compression
recovered all 5,214,980 premultiplied colour bytes and 1,303,745 mask bytes exactly from raw
DEFLATE. Two-band masked Metal composition differed from the integer reference by at most
2/255 per channel. These are Mac measurements. Device qualification remains open.

For the same baseline 4:4:4 JPEG bytes, ImageIO and zune-jpeg 0.5.15 differed by up to 41/255
at Q80. Across Q90 through Q100 the maximum was 3/255 over 43,023,585 channel comparisons.
At Q90 or higher, allow at most 3/255 per channel between the two decoders on these
fixtures. This measures agreement between decoders. The fidelity gate above measures
encoding loss against the original pixels.

## Versioning and compatibility

*Requirements PM-04 to PM-06, PM-25 · Decisions RD-D16, RD-D17, RD-D32.*

- **What governs.** `application_id` says the file is a published map. `user_version` is the
  container major and is checked before any JSON is parsed. `manifest.format.major` must equal
  it; a mismatch is `invalid_container`. Features are governed by `manifest.format.minor`,
  `requires` and `optional`.
- **Open rule.** A reader opens a file when it knows the major and every string in `requires`. It
  ignores unknown `optional` strings, unknown manifest keys, unknown tables and unknown columns.
  Otherwise it refuses with `needs_newer_reader`, names the reader version needed, reports
  nothing it does not understand as a fault of the file, and changes nothing in its library.
- **Released-reader constant.** `carto_core::published::RELEASED_READER` records the format minor
  and the feature strings supported by the reader currently on the App Store. A pull request
  raises it when a reader release goes live. The publish check names the minimum reader a file
  needs and warns when that reader is not released.
- **Digest.** `meta('digest')` is SHA-256 over the manifest bytes, then, for each entry of
  `manifest.integrity.tables` in order, every row in key order with length-prefixed column
  values. The digest row is not an input, so nothing is circular. The hashing is generic, so a
  newer writer can list a table an older reader does not understand and the older reader still
  verifies it. A table not listed is outside the digest, and a reader does not read it. The
  digest detects corruption and identifies a build. It proves nothing about who made the file;
  format 1.0 has no signature.
- **Determinism.** The same inputs, build id and `published_at` give the same digest: fixed row
  order, deterministic encoders, no wall-clock value besides `published_at`. The file's bytes are
  not promised identical.
- **Preview files.** A partial preview candidate carries `requires: ["preview.partial"]`, a
  string no released reader accepts.

**Growth is additive.** Additive tables, columns and keys are ignored by older readers. Anything
an older reader cannot safely ignore is a `requires` string. The reserved strings:

| Feature string | Meaning | Older readers |
| --- | --- | --- |
| `plane.vector.v1` | A plane of frozen display-list drawing with a glyph-outline table, drawn by a slim Rust draw core (carto-core display list plus Skia) packaged for the reader | `optional` beside the raster planes: older readers show the raster, newer ones are sharp at any zoom |
| `planes.base_variants.v1` | Both states of a band for a group that is not separable | `optional` if a separable fallback exists, else `requires` |
| `labels.per_combination.v1` | Labels placed per visibility set | `optional`; older readers use the `placed_all_on` planes |
| `color.display_p3.v1` | Wide-gamut planes | `requires` |
| `signature.v1` | The author's signature over the digest | `optional` |
| New tile codecs | Named in `requires` | Refused cleanly |

The vector plane is decided only by an amendment to ADR 0019, after the foundation track has
carto-core and Skia drawing on iOS. On 2026-12-31 the engine has drawn a map on iOS only in the
simulator proof of draft pull request #1501, not in a merged build
([status](../ios-status.md)). Nothing that draws map content is written in Swift.

### Format 1.0 byte layouts

The [owner's sign-off](https://github.com/johnymontana/better-cartography/issues/1509#issuecomment-8294017503)
adopts these six layouts from [R05 at `015edc6e1`](https://github.com/johnymontana/better-cartography/commit/015edc6e1d1e7149d7aa3e1e282487ba80e259e6).
Preserve 1.0 readability as the format grows. The Swift Reader must pass the same
conformance fixtures as the Rust reference. `RELEASED_READER` remains `None` until
a Reader ships.

1. **Affine.** Apply `crs_to_sheet` in the order `[a,b,c,d,e,f]` to the projected pair
   `[E,N]`. The result is `[aE+bN+c,dE+eN+f]` in sheet units. The inverse requires a
   finite, nonzero determinant.
2. **Lattices.** Each blob uses the dimensions and domain in the manifest. Store
   `cols × rows` pairs in row-major order. Longitude increases first and latitude next for
   the forward lattice, which stores easting then northing. Easting increases first and
   northing next for the inverse, which stores longitude then latitude. All floats are
   IEEE 754 little-endian. `f64le` stores two binary64 values per node. `f32le_offset`
   starts with a pair of binary64 output origins, then two binary32 deltas per node.
   Use offsets only below the measured 1/64 tolerance threshold. Invalid nodes carry two
   NaNs. Append one validity bit per cell in the same order, least significant bit first,
   with no row padding. There are `(cols-1) × (rows-1)` bits. Zero any unused high bits
   of the last byte. An enabled cell requires four finite nodes.
3. **Id grids.** For a built level, divide each pixel dimension by `grid_divisor` and round
   up. Split the grid from the top left into 512 × 512 **cell** tiles, cropping the right
   and bottom edges. Each tile is one raw DEFLATE stream of consecutive pairs of
   little-endian unsigned 32-bit integers. A positive run length precedes a feature id
   (zero for no ink). Runs proceed left to right then down, may cross rows and must fill
   the tile exactly. Refuse trailing bytes. For a radius of zero use the containing cell.
   Otherwise use cell centres, breaking distance ties in favour of the later cell.
  On an overview, use its label boxes and the grid of its source display list
  (the coarsest built level). Sheet and pick identifiers start at one.
4. **Digest.** Begin the SHA-256 input with the exact manifest bytes, with no prefix.
   For each declared table in order, append ASCII `T`, its name length as unsigned
   64-bit little-endian and its UTF-8 name. For each row append ASCII `R`, then the
   key values in declaration order, then the remaining declared values in order.
   Each value starts with an ASCII tag and an unsigned 64-bit little-endian payload
   length in bytes. `N` has no payload, `I` carries a two's-complement signed 64-bit
   integer, `F` a finite binary64 with either zero written as positive zero, `S` UTF-8
   text and `B` raw bytes. Both numeric payloads are little-endian. There are no row
   counts, delimiters or implicit row ids. Sort unique non-null keys ascending, integers
   before text with SQLite BINARY collation. Limit text keys to 4,096 bytes. Table and
   physical column names match `[A-Za-z][A-Za-z0-9_]{0,127}`. Allow at most 128 tables
   and 128 projected columns per table including the key. Store the digest as 32 bytes.
5. **Planes.** `base` is opaque RGB, or four solid bytes `[R,G,B,255]`. `group` has an
   explicit group id and `always_on` has no switch. Both use premultiplied RGBA8 in sRGB,
   with missing tiles transparent. `mask` uses A8 and must cover every tile. Composite
   visible planes in program order. For source-over, add the source to the destination
   multiplied by inverse source alpha. Apply a frame mask to all four assembled channels
   once, then composite the frame. Round every byte product as `floor((a*b+127)/255)`.
   Frame steps cannot nest.
6. **Registration.** `registration_m` already includes `drawn_data_offset_m`. Report it
   once. Datum accuracy and device accuracy remain separate.

`.bcfield` follows the same rules, and the authoring apps accept every `.bcfield` major they have
ever accepted.

## Size budget

*Requirement PM-20.*

**Composite tiles measured on 2027-01-01 (S1).** The [prototype](https://github.com/johnymontana/better-cartography/pull/1595)
exported each level on an M4 Max. The writer used 512 px tiles, four bytes for a solid
colour and the smaller of PNG or baseline 4:4:4 JPEG at Q90 for other tiles. Each SQLite
file holds the opaque composite tiles and their index on 4,096-byte pages after VACUUM.
These sizes exclude toggle planes, masks, id grids, lattices, legends stored separately,
feature data and the manifest. The last column times the codec choice and encoding only.

| Sheet | Finest level | Levels | Tiles | SQLite bytes | Encode ms |
| --- | --- | ---: | ---: | ---: | ---: |
| Tetons fixed | 9006 × 11974 | 6 | 584 | 9,519,104 | 7,403 |
| Tetons ladder | 12759 × 16963 | 9 | 1,703 | 23,478,272 | 17,378 |
| Natural Earth world | 11731 × 5710 | 6 | 375 | 2,822,144 | 1,252 |
| Letter portrait | 7344 × 9504 | 6 | 394 | 4,329,472 | 2,862 |

The Tetons view covers 750.5 × 997.8 pt at about 1:174,000 in EPSG:26912. One fixed-sheet
pixel represents about 5.1 m on the ground. The ladder uses five built scales from about
1:43,500 to 1:174,000 in steps of √2, then the overviews of the coarsest built level.
The world uses Natural Earth countries in Equal Earth. The Letter page has a main Tetons
frame, a 15° inset, a legend and an attribution block. The probe made a fresh CLI export
per overview. Reusing a single display list at multiple densities is still to be tested.

**Format 1.0 defaults.** Use 12 px per point for fixed sheets and 4.25 for each ladder
step. At Q90 only the last Tetons overviews fell below 40 dB RGB PSNR (39.984 dB for
fixed and 39.509 dB for ladder). The measured sizes precede the whole-level lossless
fallback. The comparison uses decoded JPEG and lossless tiles together.

The publish check estimates bytes per sheet for each density and quality choice before
writing. Show that estimate in the publish sheet (PM-20). The full package cost and A2
page size remain unmeasured.

## Field return file (`.bcfield`)

*Requirements PM-27, PM-28 · Decisions RD-D19, RD-D20.*

Notes and tracks recorded in the reader return to the authoring app in one file per map. GPX is
not the return format: it cannot carry accuracy per fix, note anchors, photos, the binding to the
map edition, or idempotent re-import. The reader writes no GPX in its first release. GPX comes
from the authoring app after import, through the existing `data.gpx.export`
([gpx.md](../gpx.md)), which keeps one GPX serializer.

- Extension `.bcfield`, type identifier `com.bettercartography.bcfield`, description "Better
  Cartography Field Data". The owner confirmed the extension and type identifier in #1509.
- An SQLite file with `application_id = 0x42434644` ('BCFD') and `user_version = 1`, under the
  rules of `.bcmap`: no virtual table, view or trigger; `requires` and `optional`; the same
  hostile-input checks.
- The DDL and `FieldManifest` are normative in `carto_core::published::field`. The engine has a
  reader and a writer, so fixtures flow both ways.

| Table | Columns |
| --- | --- |
| `meta` | `manifest`: format; `return_id` (the UUID of this export); created time; app version; an optional author label typed by the user; the map binding (`map_id`, `document_id`, `profile_id`, `build_id`, sequence, fingerprint, title); the datum statement "WGS 84 as reported by Core Location"; counts; time range; bounds |
| `notes` | `id`, `rev`, `created_at`, `updated_at`, `deleted`, `text`, `category`, `anchor`, `lat`, `lon`, `ele_m`, `ele_ellipsoid_m`, `h_acc_m`, `v_acc_m`, `fix_time`, `sheet`, `sheet_x`, `sheet_y`, `frame`, `build_id`, `pick`, `fid` |
| `tracks` | `id`, `rev`, `name`, `started_at`, `ended_at`, `ended_reason`, `deleted`, `build_id` |
| `track_points` | `track`, `seg`, `seq`, `time`, `lat`, `lon`, `ele_m`, `ele_ellipsoid_m`, `h_acc_m`, `v_acc_m`, `speed_mps`, `course_deg` |
| `attachments` | `id`, `note`, `mime`, `width`, `height`, `bytes`, `created_at`. Photos, long edge at most 2,048 px, camera location metadata removed |

**Format 1.0 storage.** Store UUIDs and RFC 3339 timestamps ending in `Z` as TEXT, coordinates
and observations as REAL, and missing observations as NULL. The conformance attachment
uses an 8-bit RGB PNG of at most 16 MiB, limited to IHDR, IDAT and IEND chunks. This
restriction keeps location metadata out of the fixture. Photo support at launch is a
separate product decision.

**Anchors.** A note's `anchor` is `gps` (the device fix at creation, with altitudes, accuracies
and fix time), `map` (placed by tap on a georeferenced frame; WGS 84 derived through the inverse
lattice, accuracy set to the registration figure) or `sheet` (placed by tap where there is no
georeference; sheet id and sheet coordinates only). `pick` and `fid` link a note to a tapped
feature. Every note and track stores the `build_id` it was made on. Every fix is kept with its
accuracy; nothing is dropped for being inaccurate.

**What the file holds about the user.** Positions, times, text, photos and random ids. No device
name, and no user name unless the user types an author label.

**Import into a document** (Mac and iPad authoring apps, CLI):

1. `data.field.describe` reviews: counts, time range, extent, the edition the data was recorded
   on against the document's current edition, and the target document. Documents are matched by
   `document_id`, with `parent_document_id` lineage for Save As copies. A mismatch is a warning,
   not a refusal.
2. `data.field.import` applies as one `Command`, so one Undo removes the whole import. It adds a
   layer group "Field data" with "Field notes" (points in EPSG:4326: note id, text, category,
   times, anchor, accuracy, altitude, photo names, edition, and a document-side `status` that
   defaults to `new`) and "Field tracks" (one multi-line per track with one part per segment:
   track id, name, times, point count, geodesic length). "Field track points" is an optional
   third layer.
3. Per-vertex times and altitudes are stored in the `gpx_vertices` encoding that GPX intake
   already uses, so the existing GPX export works on imported tracks. Whether that encoding
   scales to tracks of 100,000 vertices is *unverified* (S9b); the fallback is a child table.
4. Import is idempotent. A hidden table `__carto_field_returns` records `return_id`, record ids
   and revisions. Importing the same or a later export adds new records, updates records whose
   revision rose, marks deletions made on the phone as `deleted_on_phone`, and never overwrites
   document-side columns such as `status`.
5. Sheet-anchored notes have no geography. They import into a non-spatial table "Field page
   notes" (page id, x and y in points, text, edition), and the review says they are not drawn on
   the map.
6. Photos are not written into DuckDB, because saving copies the whole database and there is no
   managed home for attachments yet. The review offers "Save photos to a folder"; the notes carry
   the file names.

**Limits.** A `.bcfield` of more than 256 MiB, 10,000 notes, 2,000 tracks or 2,000,000 points is
refused, and the refusal names the limit. The file does not pass through GPX intake, whose limits
(8 MiB of XML, 50,000 positions) are below a day of one-second fixes.

**Editions.** Positions are WGS 84, so GPS and map-anchored records stay valid across editions
and re-projections of the map. The review shows "Recorded on edition 3; the document has
published edition 5" as information. Sheet-anchored notes are valid only for their build.

## Engine writer

*Requirements PM-18, PM-20 to PM-24, PM-29 · Decisions RD-D21, RD-D22.*

The behaviour lives in `carto-session` and the crates below it and is exposed through `carto-ffi`
and `carto-cli` ([AGENTS.md](../../AGENTS.md), *Conventions*). The Mac, the CLI and later the
iPad share it; no app bakes anything itself.

### Publishing

The design reuses the Publish pattern planned for the web bundle
([#89](https://github.com/johnymontana/better-cartography/issues/89)) and for 3D scenes
(`docs/design/3d-scenes/plan.md`, sections 07, 24 and 26, on branch `issue-1223-3d-plan`, pull
request #1273).

| Step | Contract |
| --- | --- |
| Profile | A named `PublishProfile` stored in the document, with destination `PublishDestination::ReaderMap(ReaderMapSettings)`: sheets, density, quality, groups, pick allowlist, position, credits, return hint, onward sharing. Changed only through the Commands `SetPublishProfile` and `RemovePublishProfile`, with apply and revert (PM-21) |
| Check | `check_publish` reports findings, a byte estimate per density and quality choice, the minimum reader, and a review digest. Each finding is `retained`, `transformed`, `omitted` or `blocked`. A `blocked` finding stops the build. `transformed` and `omitted` findings need explicit acceptance, which is bound into the review digest the build requires (PM-18, PM-20) |
| Build | A job in the existing job registry. Capture happens under the engine lock; preparation and baking run off it and can be stopped, except page compilation (*Fonts, colour and fidelity*). View sheets bake through the map export path (`MapExportCapture`, `MapExportJob`); page sheets through `prepare_page_export` |
| Write | Through `publication::PublicationStage`: the file is written beside its destination and renamed into place only when complete. Stop or a failure leaves no file and leaves an existing file untouched (PM-23) |
| Preview | The publish sheet shows the document beside the candidate file, read by the reader's own view component with working toggles and taps. Preview mode bakes the overviews plus the native tiles under the preview viewport and marks the candidate `preview.partial` (PM-24) |

**Build record and Outdated (PM-22, RD-D21).** Each build writes
`publish/{profile_id}/{build_id}.json` inside the `.bcarto` package: build id, sequence,
fingerprint, `published_at`, engine version, format, digest, device kind, with the resolved
inputs, settings, findings and acceptances. One file per build means two devices never write the
same file, so iCloud Drive has nothing to conflict on. Whether Save and Save As carry `publish/`
through the package copy (`TreeCopy` in `carto-session/src/package_io.rs`) is *unverified*; a
test must pin it on both platforms (S12).

The fingerprint is SHA-256 over the canonical profile, the canonical JSON of the pages, artwork
and layers the profile uses (without `view` and `revision`), and each used table's incarnation
and data revision. It never uses the project revision, which rises on every committed change,
undo, redo and settled pan. Consequence: an undo and redo of a data edit can show Outdated when
the content is equal; Outdated is never missed. A rebuild happens only on request.

The next edition number is the highest recorded sequence plus one. If a Mac and an iPad both
publish offline and both produce edition 4, the records differ by build id, the authoring apps
show "Edition 4 (2 builds)", and the next publish is edition 5.

### Code

| Crate | New | Content |
| --- | --- | --- |
| `carto-core` | Module `published/`: `manifest.rs`, `profile.rs`, `schema.rs`, `lattice.rs`, `tiles.rs`, `idgrid.rs`, `compose.rs`, `integrity.rs`, `field.rs`, `command.rs`. `Project.publish_profiles` in `project.rs` | Types, the SQLite DDL, constants and the normative algorithms over byte slices: lattice encode, decode and bilinear evaluation; tile addressing and `level_for`; id-grid codec and sampling; integer compose; digest. Pure Rust, no native dependency |
| `carto-published` (new crate, `engine/crates/carto-published`) | `Writer`, `Reader`, `verify`, `render(sheet, level, rect, visibility)`, `locate(lat, lon)`, `identify(sheet, x, y, radius)`, the `.bcfield` reader and writer, a fuzz target for the decoder | SQLite container I/O and the Rust reference reader. Depends on `carto-core`, the sqlite binding (S4), `flate2`, `png`, `zune-jpeg` and `sha2`; all but the binding are already in `engine/Cargo.lock` |
| `carto-render` | `bands.rs`, `idgrid.rs`, `label_boxes.rs`, `symbol_sample` in `scene.rs` | `split_bands(list, groups) -> Result<BandPlan, Inseparable>`, the fail-closed analysis. A non-anti-aliased draw variant that writes feature indices; `raster::draw` gains a `DrawMode`. Ink boxes and feature references of drawn `TextItem`s. `symbol_sample(layer, symbol, assets, size_pt, scale)`; today's `symbol_sample_png` (208 × 32 pt at 2×) becomes a wrapper |
| `carto-data` | `georef.rs`, `local/field.rs` | Lattices, check points and accuracy from one pinned operation, as `measurement.rs` pins its operation; round-trip domain detection; the approximate mode; the drawn-data offset check. `.bcfield` intake into tables |
| `carto-session` | `publish_map/{mod,profile,check,capture,bake,record}.rs`, `field_import.rs` | Check, capture, bake, staged publication, build records, status, field describe and import |
| `carto-ffi` | `src/publish.rs` | Nine methods, JSON strings as elsewhere on the surface |
| `carto-cli` | `carto publish`, `carto field` | Twelve commands, including the reference reader |

Types in `published/manifest.rs`: `Manifest`, `Sheet`, `SheetKind`, `Level`, `LevelKind`,
`LevelChoice`, `Plane`, `ComposeStep`, `ToggleGroup`, `Frame`, `FrameGeoref`, `LatticeRef`,
`Accuracy`, `PickLayer`, `LegendEntry`, `Credits`, `Integrity` and
`Finding { kind: Retained | Transformed | Omitted | Blocked, code, subject, message }`.
`published/profile.rs` holds `PublishProfile { id, name, destination }` and `ReaderMapSettings`.
`published/schema.rs` holds the DDL, `FORMAT_MAJOR = 1`, `FORMAT_MINOR = 0`, `KNOWN_REQUIRES` and
`RELEASED_READER`; it is not `carto_core::schema`, which generates the JSON Schemas.

Session entry points:

- `Session::check_publish(profile_id) -> PublishCheck`.
- `Session::prepare_publish(profile_id, review) -> PublishCapture`;
  `PublishCapture::prepare(control) -> PreparedPublish` runs off the engine lock;
  `Session::publish_map(prepared, path)` writes the file.
- `Session::published_status(profile_id) -> Current | Outdated { changed } | NeverPublished`.
- `Session::describe_field(path)` and `Session::import_field(path, selection)`.

`carto-ffi`:

```rust
fn publish_profiles(&self) -> Result<String, EngineError>
fn set_publish_profile(&self, profile_json: String) -> Result<String, EngineError>
fn remove_publish_profile(&self, profile_id: String) -> Result<(), EngineError>
fn check_publish(&self, profile_id: String) -> Result<String, EngineError>
fn start_publish(&self, profile_id: String, review: String, path: String, mode: String) -> Result<String, EngineError>
fn published_status(&self, profile_id: String) -> Result<String, EngineError>
fn inspect_published(&self, path: String) -> Result<String, EngineError>
fn describe_field(&self, path: String) -> Result<String, EngineError>
fn import_field(&self, path: String, selection_json: String) -> Result<String, EngineError>
```

`start_publish` returns a job id in the existing job registry; `mode` is `full` or `preview`.
Every method exists on every platform slice of the engine, because the UniFFI bindings verify a
checksum per function (ADR 0019).

`carto-cli`:

```sh
carto publish profiles DOC
carto publish profiles set DOC --json '{"name":"Field"}'
carto publish profiles remove DOC --profile NAME
carto publish check DOC --profile NAME [--json]
carto publish map DOC --profile NAME -o FILE.bcmap
carto publish status DOC [--profile NAME]
carto publish inspect FILE.bcmap [--verify]
carto publish render FILE.bcmap --sheet N --level L [--rect x,y,w,h] [--hide GROUP] -o OUT.png
carto publish locate FILE.bcmap --lat LAT --lon LON
carto publish identify FILE.bcmap --sheet N --x X --y Y [--level L] [--radius R] [--hide GROUP]
carto publish make-fixtures DIR
carto field describe FILE.bcfield
carto field import DOC FILE.bcfield
carto field make-fixture NEW.bcfield
```

Omit `id` on creation. A new view sheet without an explicit extent and CRS captures both
from the current document. For edits pass the full profile returned by `set` with its original
`id`. A change of map projection requires choosing the extent again before publishing.
Both `check` and `remove` accept a name or UUID. Check is read-only. A successful
check can report `blocked: true`. Its size estimates cover image planes and pick grids,
excluding feature text and registration data. An estimate with `fits: false` is unavailable.

### Capability rows

For R05 the owner authorized a narrow exception to ADR 0012 for seven CLI-only
conformance commands. The coverage test names each one and rejects stale paths or agent bindings.
These are `publish inspect`, `publish render`, `publish locate`, `publish identify`,
`publish make-fixtures`, `field describe` and `field make-fixture`. Move `publish inspect`
to its capability row in #1552 and `field describe` to its row in #1559.

Nine rows, in the shape of
[ADR 0012](../adr/0012-capability-registry-and-operation-contract.md). `schemas/capabilities.json`
has 497 rows on main at `5434f1fc8`. A new `Domain::Publish` is added. None of the rows is in the
`page` or `art` domain, so the conformance `TABLE` in
`carto-session/src/capabilities/adapters/context_page_tests.rs` is unaffected. The rows are not
added to the agent preview subset.

| Id | Kind | Effect | Notes |
| --- | --- | --- | --- |
| `publish.profile.list` | inspect | `inspect` | |
| `publish.profile.set` | action | `reversible_edit` | Undoable |
| `publish.profile.remove` | action | `reversible_edit` | Undoable |
| `publish.profile.check` | inspect | `inspect` | CLI `carto publish check` |
| `publish.map.run` | job | `file_overwrite` | Cancellable |
| `publish.status` | inspect | `inspect` | |
| `publish.map.inspect` | inspect | `inspect` | Reads a file (`file_read`) |
| `data.field.describe` | inspect | `inspect` | Reads a file (`file_read`) |
| `data.field.import` | action | `reversible_edit` | Undoable |

### Schemas

`make schemas` runs two generators. `cargo run -p carto-core --example schemas` writes
the files in `carto_core::schema::FILES`. `cargo run -p carto-session --example capabilities`
writes the 26 entries in `capabilities::files()`, including `schemas/published-map.schema.json`
from `Manifest` and `schemas/field-data.schema.json` from `FieldManifest`. The project schema
includes `publish_profiles` in `schemas/project.schema.json`. Run `make schemas` in the
same pull request as a type change so the committed files pass the freshness test.

### Coordinate with unmerged work

- **Project schema number.** Saved scenes use version 32. Reader publishing profiles use
  version 40 only while the list is nonempty. Versions 33 to 39 are reserved for
  `integration/3d` (milestone 21, [3d-status.md](../3d-status.md)). Admit each reserved
  version only when its corresponding reader lands.
- **Profile type name.** `integration/3d` already defines
  `carto_core::scene_profile::PublishProfile`, per-scene profiles edited by the Command
  `ChangeSceneProfiles`. The published-map profile is a separate type in
  `carto_core::published::profile`. The design's intention that web (#89) and 3D destinations
  become further variants of `PublishDestination` is not reconciled with that stack. The slice
  that adds `profile.rs` states in its pull request how the two names coexist; it does not merge
  the two types.
- **Publishing from the iPad.** The atomic publisher has audited branches for macOS, Linux and
  Android only; on any other target it returns "This platform has no audited atomic
  exclusive/exchange publisher" (`engine/crates/carto-session/src/publication.rs`). Publishing
  from the iPad waits for an iOS branch in the iPad track (ADR 0019, phase P2). The Mac and the
  CLI publish first.

## Validation

*Requirements PM-26, PM-30 · Decision RD-D26.*

**What a reader enforces on every file.** The defensive open under *Container*; the open rule
under *Versioning and compatibility*; the digest, verified with progress on import; and these
bounds:

| Item | Bound |
| --- | --- |
| Manifest | At most 1 MiB |
| Sheets, levels, planes, groups | At most 64 sheets, 24 levels per sheet, 16 planes per sheet of which 8 alpha, 16 groups |
| Tile blob | At most 4 MiB. The decoded size must equal the size computed from the manifest, or the tile is rejected. Inflate writes into a buffer of exactly the expected size |
| Lattice | At most 1,025 nodes per axis and 262,144 nodes in total |
| `props` | At most 64 KiB per feature |

**What the engine checks.** `carto publish inspect FILE.bcmap --verify` and the
`publish.map.inspect` row validate a file against the same rules. The manifest validates against
`schemas/published-map.schema.json`.

**Reference reader (PM-26).** The CLI renders, locates and identifies over a `.bcmap` using only
`carto_core::published` and `carto-published`. It is the oracle for the Swift decoder.

**Named exception to "one behaviour, one place" (RD-D26, ADR 0019).** The reader cannot call the
engine, so a fixed set of algorithms exists twice. `carto_core::published` is normative and the
Swift code is a port. Nothing else is duplicated.

| Ported to Swift | Normative Rust | Conformance |
| --- | --- | --- |
| Lattice decode and bilinear evaluation, forward and inverse | `published::lattice` | Vectors of inputs and expected outputs from `carto publish locate` |
| Tile addressing and level choice | `published::tiles` | `level_choice.json` vectors |
| Id-grid decode and tap search | `published::idgrid` | `carto publish identify` vectors |
| Compose program | `published::compose` | Tiles rendered by `carto publish render`, tolerance 2/255 |
| Container validation and digest | `published::integrity`, `published::schema` | `future.bcmap`, `needs-newer.bcmap`, the hostile corpus |
| `.bcfield` writing | `published::field` | Files the Swift tests write must pass `carto field describe`; engine-written fixtures must read in Swift |

**Fixtures.** `carto publish make-fixtures DIR` writes the conformance set, and
`carto field make-fixture` a field file. They live under `testdata/published-map/`; `cargo test`
checks them and the Swift decoder's tests consume the same files. Keep them small
(AGENTS.md, *Conventions*).

- `future.bcmap`: an unknown optional string, an unknown table, unknown keys and columns. It
  must open and render.
- `needs-newer.bcmap`: an unknown `requires` string. It must be refused cleanly.
- The hostile corpus includes truncated and oversized blobs, lattices over the caps, decoded
  sizes that disagree with the manifest, an oversized manifest, a virtual table and a trigger.
  Inflate the two files ending in `.bcmap.deflate` with raw DEFLATE into temporary files
  before replay. Rust tests exercise the corpus. The standalone fuzz target is under
  `engine/crates/carto-published/fuzz`. Swift replay belongs to the Reader decoder.
- `groups.png` and `groups-hidden.png` are the lossless reference renders for level 0
  of `groups.bcmap`, first with all layers and then with both switchable groups hidden.
- Decode exactness: alpha planes and masks are raw bytes after inflate, and opaque PNG has no
  alpha to premultiply. Use lossless fixtures for bit-exact tests. Allow up to 3/255 per
  channel between ImageIO and the Rust reference for the same Q90–100 JPEG bytes (S10).

**Merge-gate tests the writer slices add.**

| Test | Pass condition |
| --- | --- |
| Allowlist absence (PM-14) | Publish a fixture with sentinel values in non-allowlisted columns, GPX archive tables and undo data; inflate every blob of the result; no sentinel is found |
| Lattice self-check (PM-12) | The error measured on the encoded lattice does not exceed the figure written, or the build fails |
| Determinism (PM-06) | Equal inputs, build id and `published_at` give an equal digest |
| Recomposition parity (PM-10) | Every visibility state matches the direct render within 2/255 per channel for lossless planes |
| Fidelity (PM-30) | Every conformance fixture matches the engine's direct export within the stated tolerance |
| Identify parity (PM-15) | `carto publish identify` agrees with `feature_pick::feature_at` within one grid cell |
| Forward compatibility (PM-04) | `future.bcmap` opens and renders; `needs-newer.bcmap` is refused with `needs_newer_reader` |
| Staged publication (PM-23) | Stop or a failure leaves no file and leaves an existing file untouched |
| Field round trip (PM-27, PM-28) | An engine-written `.bcfield` imports as one Command; importing it again adds nothing |
| Schemas | The two new schema files and `project.schema.json` are current |

## Decisions

Format decisions, with what was rejected. Reader-app decisions (RD-D23 to RD-D25, RD-D27, RD-D30,
RD-D31) are recorded with the app.

| Id | Decision | Rejected |
| --- | --- | --- |
| RD-D1 | A baked raster `.bcmap` written by the engine; a reader in Swift that links no engine | Vector drawing through a Rust draw core now; the full engine in the reader |
| RD-D2 | One SQLite file | Stored ZIP or package directory; MBTiles or PMTiles; GeoPDF or GeoTIFF |
| RD-D3 | The writer links the sqlite3 already in each build; a stored-ZIP fallback is chosen in advance | `rusqlite` with bundled sqlite (duplicate symbols); the OGR SQLite driver (no control of schema or blobs) |
| RD-D4 | Page and view sheets; fixed and ladder levels; the level rule is manifest data | Choosing the nearest level in Swift; a single sheet kind |
| RD-D5 | Default densities: 12 px per unit fixed; 4.25 px per unit with √2 steps for ladders | 2× ladder steps (text upsampled up to 1.41×); one density with no author choice |
| RD-D6 | 512 px tiles; JPEG, PNG or solid for opaque planes; premultiplied raw DEFLATE for alpha | Straight-alpha PNG overlays; WebP or JPEG XL in 1.0; 2048 px tiles |
| RD-D7 | Toggle groups as band planes with a compose program and frame masks; fail-closed separability; `placed_all_on` | Refusing every isolated scope (would refuse every page frame); baking the clip into each band; per-layer toggles; placing labels on the device |
| RD-D8 | A staged writer; reserved features are not emitted; the reader implements all of 1.0 from its first build | Base variants and per-combination labels in the first writer; shipping stage A to the App Store |
| RD-D9 | Two lattices and an affine per frame, from one pinned operation | Per-projection formulas in Swift; PROJ in the reader; `window::transform_points`; a 257 × 257 cap; bicubic interpolation |
| RD-D10 | A ballpark-only tie is "approximate"; otherwise no georeference, with a reason | Treating a ballpark tie as exact; always refusing position for such maps |
| RD-D11 | The dot follows the engine's pinned operation; the offset from the drawing path is measured and stated | Building the lattice from the drawing path; ignoring the difference |
| RD-D12 | Three separate accuracy figures | One combined number; device accuracy alone |
| RD-D13 | Per-layer id grids, label boxes, highlight from the id grid | One topmost grid; shipping outline geometry; `feature_at` on the phone |
| RD-D14 | Allowlist by construction; rights classes per kind of content | Filtering a full export afterwards; treating all pixels as Viewing or Caching; Redistribution for every pixel (would block maps PDF export allows) |
| RD-D15 | A permanent credit line drawn by the reader on view sheets | A credit baked into pixels; credits only on an information screen |
| RD-D16 | A generic table digest; no signature in 1.0 | A digest row inside the hashed table; hashing file bytes; per-tile hashes only |
| RD-D17 | `user_version` is the major; `requires` and `optional` govern features | `user_version` alone; the manifest alone |
| RD-D18 | No virtual tables; the reader searches on the device | An FTS5 index in the file |
| RD-D19 | `.bcfield`, an SQLite format normative in the engine; no GPX writer in Swift in 1.0 | GPX as the return format; JSON or ZIP bundles |
| RD-D20 | Field import as WGS 84 layers in one Command, with return ids; photos to a folder | Routing through GPX intake limits; photos as DuckDB BLOBs; a fresh layer group on every import |
| RD-D21 | One build record file per build in the package; a content fingerprint | One record per profile (iCloud conflicts); build state in `project.json`; Outdated from the project revision |
| RD-D22 | Profiles in `project.json` behind a new schema version, changed by Commands; `Domain::Publish` rows | Profiles in app preferences; rows under `page.*` or `art.*` |
| RD-D26 | The named exception for ported algorithms, with a reference reader as oracle | Unrecorded duplication; a Rust decode library in the reader in 1.0 |
| RD-D28 | Editions keyed by map id and ordered by build; no update channel | Keying by file name or title; silent replacement; an update check |
| RD-D29 | Sharp to a stated depth; the upgrade is a vector plane drawn in Rust | Claiming sharpness at any zoom; a vector renderer in Swift; waiting for the vector plane |
| RD-D32 | A released-reader constant in the engine | Discovering incompatibility on the recipient's phone |

## Owner decisions

The decisions below use ADR 0019 numbering.

| | Decision | Direction | Effect on the format |
| --- | --- | --- | --- |
| 1 | [Zoom](https://github.com/johnymontana/better-cartography/issues/1504) | Sharp through 4× on a 3× phone, show the 8× limit | Default density |
| 2 | [Rights](https://github.com/johnymontana/better-cartography/issues/1505) | Apply both gates to tile-service pixels. Allow permanent Reader attribution pending counsel review | PM-17 |
| 3 | Cut lines for the first App Store release: ladder view sheets in the publish UI, photos on notes, GPX export from the reader | Ladder sheets in the UI after S1 shows acceptable sizes; photos only if the field-data work is on schedule; GPX export in reader 1.1 | None. Format 1.0 carries ladder levels and `attachments` either way |
| 6 | [Format 1.0](https://github.com/johnymontana/better-cartography/issues/1509#issuecomment-8294017503) | Confirmed both extensions and type identifiers. Froze format 1.0 on 2027-01-01 | .bcmap and .bcfield |
| 7 | [Sharing](https://github.com/johnymontana/better-cartography/issues/1512) | Advisory sharing and optional instructions with a preview | `onward_sharing` and `return_hint` |

## Spikes

Each spike replaces an estimate or an *unverified* statement above. S3 (reader memory and speed)
and S11 (background track recording) concern the reader app, not the format.

| Spike | What it does and settles |
| --- | --- |
| S1 · Sizes and codecs | Bake the Tetons view sheet (fixed at 12 px per unit and as a √2 ladder), a Natural Earth world sheet and one real page of the owner's through a prototype writer. Record bytes per level and codec, encode time, and decode time on a device. Fixes the default density, quality thresholds, SQLite page size and the figures under *Size budget* |
| S2 · Separability on real maps | Run a prototype of `split_bands` over the owner's real documents. Count the groups refused and why; measure recomposition error against a direct render; confirm that linework and point planes above a blended relief layer stay separable. Sets the parity tolerance |
| S4 · SQLite writer link | Link `rusqlite` without its bundled feature, and a minimal hand-declared FFI, on the Homebrew development build, the static release build and Linux CI. Check for duplicate sqlite3 symbols. Confirm the iOS SDK link for later iPad publishing. Chooses the binding or the stored-ZIP fallback |
| S5 · Lattice accuracy | Build lattices from the pinned operation for UTM, Lambert conformal, Equal Earth, Robinson, polar stereographic, an interrupted projection, OSGB36 with and without its grid, LV95 and NAD27. Confirms refinement within the caps, round-trip domain detection, antimeridian handling and the `f32le_offset` rule |
| S6 · Ballpark ties | List which CRSs `resolve_in_area` refuses today and what a ballpark-admitting mode returns for them. Confirms the "approximate" treatment |
| S7 · Id-grid parity | Prototype the non-anti-aliased id rasterizer and the label ink boxes. Compare `carto publish identify` with `feature_pick::feature_at` on Tetons and Natural Earth. Sets the grid divisor and the one-cell tolerance |
| S8 · PROJ agreement | Measure DuckDB `ST_Transform` against the engine's pinned operation at lattice check points for NAD27, OSGB36, LV95 and NAD83 UTM. Sets the reporting threshold |
| S9 · Page path | Time `prepare_page_export` under the engine lock for a real multi-frame page at publish densities. Record the effect of the 300 dpi and 16.7 Mpx terrain limits. Decides whether publishing needs an off-lock page compile before release |
| S9b · Track vertex encoding | Check whether the `gpx_vertices` encoding and `data.gpx.export` handle tracks of 100,000 vertices; otherwise specify the child table |
| S10 · Decode exactness | Confirm that raw DEFLATE planes decode byte-identically through Apple's Compression framework. Measure ImageIO against the Rust JPEG decoder. Confirm that shader composition stays within 2/255 of the integer reference. Fixes the JPEG test tolerance |
| S12 · Build records under iCloud Drive | Confirm that `publish/{profile_id}/{build_id}.json` survives Save and Save As on Mac and iPad and syncs without conflicts when both devices publish |

## Requirements

**PM-01 · Baked artifact.** A published map is an immutable file holding rendered pixels,
georeference numbers, feature-id grids, allowlisted attributes, legend entries, credits and
identity. It holds no source geometry, style, font, history or path, and no app can turn it back
into a document.

**PM-02 · One file.** The container is a single SQLite file with extension `.bcmap`,
`application_id` 0x42434D50 and `user_version` 1, written without WAL and holding no virtual
table, view or trigger.

**PM-03 · Identity.** Every file carries `map_id` (the profile id), `document_id`, `profile_id`,
`build_id`, a per-profile `sequence`, a content `fingerprint` and `published_at`.

**PM-04 · Versioning.** A reader opens a file when it knows the major and every `requires`
string, ignores unknown `optional` strings, keys, tables and columns, and otherwise refuses with
`needs_newer_reader`. `user_version` and `manifest.format.major` must agree.

**PM-05 · Integrity.** `meta('digest')` is SHA-256 over the manifest and every table listed in
`manifest.integrity.tables`, hashed generically in key order; the digest row is not an input;
unlisted tables are not read.

**PM-06 · Determinism.** Equal inputs, build id and `published_at` produce an equal digest.

**PM-07 · Sheets.** A file holds one or more sheets of kind `page` or `view`, each with a size in
sheet units, origin top-left, y down; a page frame may name a view sheet to open.

**PM-08 · Levels.** Each level states its pixel density, kind and design scale. The level-choice
rule (`density` or `design_floor`) and `max_upsample` are manifest data, defined once in
`carto_core::published::tiles`.

**PM-09 · Planes and codecs.** Opaque planes are JPEG, PNG or solid tiles; alpha planes are
premultiplied RGBA8 under raw DEFLATE; masks are A8 under raw DEFLATE. No reader-side
premultiplication is ever needed.

**PM-10 · Compose program.** The manifest lists the ordered composition of planes, which plane
belongs to which group, and frame masks. A group is emitted only when the engine's fail-closed
separability analysis proves that hiding it equals not drawing it; otherwise the group is a
blocked finding naming the node.

**PM-11 · Georeference.** Each map frame carries either a forward lattice, an inverse lattice, an
affine to sheet units, the pinned operation (pipeline, PROJ version, database hash, grids) and
accuracy figures, or `kind: none` with a reason.

**PM-12 · Lattice correctness.** Nodes, check points and accuracy come from one pinned operation;
out-of-domain nodes are found by round trip and stored as invalid; spacing is refined to the
tolerance within the caps (1,025 per axis, 262,144 nodes); the build fails if the error measured
on the encoded lattice exceeds the figure written.

**PM-13 · Approximate and offset.** A frame tied only by a ballpark operation is written as
`approximate` with no datum figure and an accepted finding. The difference between the engine's
operation and the DuckDB drawing path is measured per source CRS, reported, and added to the
registration figure.

**PM-14 · Allowlist by construction.** Only columns the author allowlisted are queried and
written. A CI test publishes a fixture with sentinel values in non-allowlisted columns, GPX
archive tables and undo data, inflates every blob of the result and fails if any sentinel is
found.

**PM-15 · Feature identification.** Each pickable layer has an id grid per built level, drawn
without anti-aliasing, and rows in `features` with a title, allowlisted fields and a
representative point. Label strings with ink boxes are written only for layers whose label field
passes the redistribution gate.

**PM-16 · Legend.** Legend entries and swatches are derived by the engine's legend derivation and
symbol drawer, per sheet and per built level, with group and scale range.

**PM-17 · Rights and credits.** Publishing is refused with `catalog_use_restricted` unless
engine-rendered pixels pass `Printing(credits)`, text data passes `Redistribution`, and
tile-service pixels pass both. Page sheets are checked
against their attribution block; view sheets against `credits.on_map`, which the reader shows
permanently.

**PM-18 · Findings.** The publish check reports every difference from the document as retained,
transformed, omitted or blocked. Blocked stops the build; transformed and omitted need
acceptance, which is bound into the review digest the build requires.

**PM-19 · Stated limits.** The check and the progress sheet state the export pixel caps, the page
terrain resolution and cap, missing terrain in frames with their own CRS, and the uninterruptible
page preparation, each with the affected sheet or frame.

**PM-20 · Size before writing.** The check estimates bytes per sheet for each density and quality
choice before anything is written.

**PM-21 · Profiles.** Publish profiles are stored in `project.json` behind a new project schema
version, required only when profiles are present, and changed only through undoable Commands.
The profile version is 40 (see *Coordinate with unmerged work*).

**PM-22 · Build record and Outdated.** Each build writes `publish/{profile_id}/{build_id}.json`
in the document package. Outdated is computed from a content fingerprint, never from the project
revision, may be raised falsely by an undo and redo of a data edit, and is never missed. Two
devices publishing the same profile produce two records and the next edition number is the
highest plus one.

**PM-23 · Staged publication.** The file is written beside its destination and renamed into place
only when complete; Stop or a failure leaves no file and leaves an existing file untouched.

**PM-24 · Recipient preview.** The publish sheet previews the candidate file through the reader's
own view component; a partial preview file is marked so that no released reader accepts it.

**PM-25 · Released reader.** The engine holds the format level of the reader on the App Store;
the check names the minimum reader a file needs and warns when it is not released.

**PM-26 · Reference reader.** The CLI renders, locates and identifies over a `.bcmap` using only
`carto_core::published` and the container crate. Conformance fixtures, `future.bcmap`,
`needs-newer.bcmap` and a hostile corpus are generated by the engine, tested in `cargo test`,
fuzzed in CI and consumed by the Swift tests.

**PM-27 · Field format.** `.bcfield` is a SQLite file whose DDL and manifest are normative in
`carto_core::published::field`; the engine reads and writes it; it follows the same versioning
and hostile-input rules as `.bcmap`.

**PM-28 · Field import.** `data.field.describe` reviews and `data.field.import` applies as one
undoable Command. Import is idempotent by return id and record revision, preserves Mac-side
columns, keeps phone deletions as marks, imports sheet-anchored notes into a non-spatial table,
and writes no photo into the database.

**PM-29 · Surface.** The behaviour is in `carto-session` and below, exposed through nine
capability rows (`publish.*` and `data.field.*`), the FFI functions and CLI commands listed under
*Engine writer*, and two generated schemas.

**PM-30 · Fidelity gate.** The reference reader's render with all groups on matches the engine's
direct export within the stated tolerance for every fixture, in the merge gate.
