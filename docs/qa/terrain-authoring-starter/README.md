# Untimed authoring starter helper

This source-only QA helper prepares the [#36 walkthrough](../terrain-authoring-walkthrough.md)
through existing Engine APIs. It never prepares terrain, adds styles/presets,
renders, exports or launches an app. No dataset, generated binding, binary, build
cache or finished map belongs in this directory.

The original temporary helper executed successfully before the October 12
rehearsal. `Sources/Starter/Starter.swift` is byte-identical to that source
(SHA-256 `b22c195ee9ddbf39a86aa7426b5e4b0949832c5da560dbdfab375417080e6b93`).
This portable copy changes only preparation documentation and path configuration:
`--reference-root` is explicit and `source-inputs.json` uses basenames. A copy of
these exact Swift/template/preparation/input-manifest bytes **was compiled and
executed** for the first corrected candidate, `a4f83123f2ce117a1193e3ccfbcdb1f2b186e634`.
Its untimed setup passed; helper executable SHA-256 was
`b2ef153b146662c6514c373d1ea598b1b4013a75ca46b2d56a8f3a64aef619f1`.
The [walkthrough evidence](../terrain-authoring-walkthrough.md#corrected-replay-and-final-focus-checks)
identifies its build log, exact command and setup receipt. This run is not proof
of a future product or input bundle. Build/run only in an authorized preparation
slot, never during the participant's attempt or a benchmark window.

## Inputs and provenance

Supply an existing local reference bundle, through an explicit absolute path,
containing:

- `mattertal-original-glo30-epsg4326.tif`: the pinned Mattertal 512 × 512 Float32
  EPSG:4326 window, 1,049,710 bytes, SHA-256
  `0ee8f04da39053d213332b5f4762e4ac319069af7690c790e768f7d03c94a27e`.
- `reference-vectors.gpkg` and `qa_lake_2056-source-records.json`: the previously
  retained QA vector reference bundle. Feature 0 with `keep=true` in
  `qa_lake_2056` is the synthetic lake polygon with an island; the other feature
  must be excluded. The helper verifies exact recorded WKB and attributes.
- A repository checkout containing `testdata/terrain/sources.json` for the
  Mattertal source/license record. [source-inputs.json](source-inputs.json) pins
  the four input files by basename, byte count and SHA-256. It is an input
  manifest, not included data. Obtain the retained files from the QA artifact
  owner; there is no automatic download or substitute geometry.

Use an already-built accepted `carto` CLI and generated `CartoEngine`
package/XCFramework, with a reviewer-verified receipt connecting source, bindings,
native dependencies, Metal payload and app binaries. Require merged #471. The
helper compares the given executable hashes and archives the receipt; it cannot
prove that an arbitrary receipt describes those bindings. macOS 27, the compatible
Swift toolchain and Python with GDAL/OGR are required. No network is needed.

## Deliberate preparation commands

Set these paths for this machine. Keep them outside the checked-in documentation;
none is a product default. The output must be a new disposable directory.

```sh
export BC_REPO=/absolute/path/to/better-cartography
export BC_ENGINE_PACKAGE=/absolute/path/to/accepted/app/Packages/CartoEngine
export BC_CLI=/absolute/path/to/accepted/carto
export BC_REFERENCE_ROOT=/absolute/path/to/retained/qa-reference-bundle
export BC_PRODUCT_RECEIPT=/absolute/path/to/verified-product-receipt.json
export BC_ATTEMPT=/absolute/path/to/new-human-attempt
export BC_HELPER_DIR="$(mktemp -d "${TMPDIR:-/tmp}/terrain-starter.XXXXXX")"
cp -R "$BC_REPO/docs/qa/terrain-authoring-starter/." "$BC_HELPER_DIR/"
python3 - <<'PY'
import json, os, pathlib
root = pathlib.Path(os.environ["BC_HELPER_DIR"])
template = (root / "Package.swift.in").read_text()
value = json.dumps(str(pathlib.Path(os.environ["BC_ENGINE_PACKAGE"]).resolve()),
                   ensure_ascii=False)
(root / "Package.swift").write_text(
    template.replace('"ACCEPTED_CARTO_ENGINE_PACKAGE_PATH"', value))
PY
swift build --package-path "$BC_HELPER_DIR" -c release --jobs 2
```

Retain that build log and hash the resulting Starter executable. The Swift
package links the prebuilt accepted XCFramework; this recipe does not build Rust
or seed/share a Cargo cache. Independently verify the CLI/helper hashes below,
then run ordinary Python, **without `-O`**, because input refusal uses assertions.

```sh
python3 "$BC_HELPER_DIR/prepare.py" \
  --out "$BC_ATTEMPT" --repo "$BC_REPO" \
  --reference-root "$BC_REFERENCE_ROOT" \
  --cli "$BC_CLI" --cli-sha256 VERIFIED_CLI_SHA256 \
  --engine-helper "$BC_HELPER_DIR/.build/release/Starter" \
  --helper-sha256 VERIFIED_HELPER_SHA256 \
  --accepted-product-receipt "$BC_PRODUCT_RECEIPT"
```

Existing output directories are refused. Failed setup is retained for inspection;
use a fresh directory for another attempt. The helper writes a one-feature
`lake-mask.gpkg` without reprojection and copies the DEM as `Mattertal.tif`.
Engine `newProject`, `setCrs`, `importVector`, `setLayerVisibility`, `setViewExtent`,
`savePackage` and a fresh `openPackage` create/verify the starter. It does not write
project JSON directly. CLI SQL checks a **copy** of the package database. The
original package, source files and before/after inventories are compared.

The package must contain exactly one hidden vector layer named **Lake mask**,
EPSG:2056, zero rotation, the fixed view, no terrain/presets/terrain assets. It
creates a separate identical `rehearsal/` copy and an empty `output/` folder.
`setup-result.json` retains commands, hashes, layer identity and selected geometry.
UUIDs/database bytes can differ between runs; semantic content is fixed and each
run's exact bytes are recorded. Never treat managed source files as disposable
caches.

## Rehearsal and handoff

On the separate rehearsal copy, verify native import fits **368 × 528 at 30 m**,
EPSG:2056, origin **[2604720,1120560]** for these exact inputs/settings. This is the
October 12 observed grid, not a hard-coded helper output. If a different accepted
build produces another grid, retain it and investigate before changing the card;
do not patch the package to hide the difference. The human starter has no terrain.

Copy [ACTION-CARD.txt](ACTION-CARD.txt), replace `<attempt directory>` with the
actual absolute directory, and let the participant read it before timing. The
current card is revision 2, prepared after attempt 01 stopped at the Lake step
without row 7 in the shade menu. The first corrected app completed all six steps,
including Save As/reopen and the saved preset; comparison was visible only in the
right strip of the canvas. Extra checks then found disabled editor Undo, while
main-window Undo restored the exact completed project. The final correction passed
114 app tests and native immediate Undo/Redo, Cancel/Escape focus and stale-shade
selection checks, restoring that exact project again. Those targeted final checks
do not claim a second full six-step replay.
[PR #484](https://github.com/johnymontana/better-cartography/pull/484) then merged
with exact CI passing 1,271 Rust, 114 app and 21 Python tests. Attempt 02 used a
fresh starter and that accepted source; the owner reported three minutes. Its
[receipt and recorded variations](../terrain-authoring-walkthrough.md#human-attempt-02-reported-result-and-artifact-audit)
distinguish basic-workflow acceptance from a literal card pass. Preserve the
original attempt-01 card, package snapshot and result. For any separately
authorized future attempt, use a new directory and archive
the resolved card/hash and [blank attempt template](attempt-template.json), product
receipt, machine/OS/display/cache state, setup receipt and untouched starter
inventory. Record any primed file chooser. Leave one unoccluded app window and no
competing jobs. Human output belongs in `output/`; never replace the rehearsal
result or suppress a failed human attempt.

The [executed rehearsal record](https://github.com/johnymontana/better-cartography/issues/36#issuecomment-6131029970)
preserves the successful setup and its two deviations: Original was occluded,
and Cmd-Shift-S invoked Duplicate before the actual File → Save As succeeded.
The original helper built against #482's exact-CI Swift bindings/Rust Release
library; its helper binary SHA-256 was
`dc4cfd18ce7461574b4a678f82a155541e057fc533194c14af35d38cdfcd8e0b`.
This historical value is not a requirement that another build produce identical
machine-code bytes. Attempt 01 was incomplete, with elapsed time unreported;
attempt 02 subsequently has a self-reported 180-second basic-workflow result.
The [attempt record](../terrain-authoring-walkthrough.md#human-attempt-02-reported-result-and-artifact-audit)
preserves its variations and unknown friction/help, with technical replay evidence
kept separate. The helper and action card are unchanged by this outcome record.
