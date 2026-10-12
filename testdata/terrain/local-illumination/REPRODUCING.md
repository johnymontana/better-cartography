# Repeatable inputs, commands and native steps

The existing repository recipe is authoritative: `testdata/terrain/illumination-reference/README.md` and its Classic/Local/Sky JSONs; `testdata/terrain/sources.json` and `fetch.py` pin the two original windows. `carto-data/tests/terrain_illumination.rs` emits the ten comparison pictures and complete records. Do not substitute the export grid for that numerical fixture grid.

## Recreate the two-region comparisons

Run these only in an allocated correctness window; this bundle preparation ran no Cargo/build/render command.

```sh
python3 testdata/terrain/fetch.py --fetch alps-mattertal
python3 testdata/terrain/fetch.py --fetch coast-somme
python3 testdata/terrain/fetch.py --verify all
cd engine
CARGO_BUILD_JOBS=2 CARTO_REQUIRE_GPU=1 CARTO_REQUIRE_TERRAIN_FIXTURES=1 \
  CARTO_ILLUMINATION_OUTPUT_DIR=/tmp/illumination-comparisons-new \
  cargo test --workspace --test terrain_illumination -- --nocapture
```

Use the repository's pinned GDAL 3.13.1 extraction tools. Actual-device flags prevent a missing fixture/device from becoming a passing skip. Fresh run metadata, not old images, establishes a new head's result. The committed recipe's documented strict admission/Auto fallback remains unchanged.

## Standalone native/export fixture

`prepare.py` uses the same pinned Mattertal source, exact 129×131 grid/preprocessing, and the original three complete typed preset records. It creates a terrain-only package through CLI `new`, `terrain project add`, three `preset-put` calls and `validate`; it does not hand-edit durable project JSON. Unrelated vectors and old QA preset libraries are unnecessary for selected-terrain export. UUIDs, package timestamps and a freshly generated preparation receipt may differ. The helper requires exact numeric source metadata, operation pipeline/AOI, grid, preprocessing, graphs and asset hash integrity before accepting the package.

Python 3.10+ standard library is sufficient. macOS/APFS is required for the original `cp -cR` clone protocol used by `export.py`. Choose a CLI with independently verified source/build provenance; the helper verifies its SHA-256 but cannot infer source code from an arbitrary executable.

```sh
REPO="$PWD"
EVIDENCE="$REPO/testdata/terrain/local-illumination"
CARTO=/absolute/path/to/verified/carto
CARTO_SHA=40735306a2ea099767dc2d659bae7d9b610b635e34547287e86aea3c86bce394
CARTO_COMMIT=cd6496ac254fdb0a2ed7108165407174ee045351

# Omit --create to emit only a typed import spec/receipt, with no CLI invocation.
python3 "$EVIDENCE/prepare.py" --repo "$REPO" \
  --dem "$REPO/testdata/downloads/terrain/alps-mattertal.tif" \
  --out /tmp/illumination-fixture-new \
  --cli "$CARTO" --cli-sha256 "$CARTO_SHA" --create

# These commands perform real exports. Schedule outside quiet benchmark windows.
python3 "$EVIDENCE/export.py" \
  --project /tmp/illumination-fixture-new/fixture.bcarto \
  --cli "$CARTO" --cli-sha256 "$CARTO_SHA" --cli-commit "$CARTO_COMMIT" \
  --out /tmp/illumination-final-export-new
python3 "$EVIDENCE/analyze.py" --run /tmp/illumination-final-export-new
```

The two new orchestration scripts are **unexecuted source-only recipes** at this preparation checkpoint. Their CLI shape is inspected against accepted source and their underlying commands were exercised by earlier separate runs; that does not claim this whole reconstruction ran. A later authorized smoke must retain its own receipt instead of modifying historical evidence.

`export.py` reproduces the five cases through the same typed calls, with fresh packages/processes, complete source/package inventories and failure logs. The baseline is Sky32/30 with Preview8/60. The negative control changes only `preview.directions` to16; the discriminating control changes only `final_sampling.directions` to8 and `final_sampling.sample_spacing_m` to60. Local/Combined use the supplied named presets. Every case runs `validate` then:

```sh
carto export <package> --out <output.png> \
  --extent 2608731.6749807,1111122.39397941,2611731.6749807,1114122.39397941 \
  --page 120x120 --dpi 300 --terrain-layer <layer-id> --transparent --world-file
```

`analyze.py` preserves the original decoder, literal metadata checks and difference statistics. In addition to portable run paths, it verifies every actual PNG/PGW/PRJ byte count and SHA against its case receipt and asserts that normalized document changes are exactly the declared Preview or Final schedule fields and values. These additional admission checks are source-reviewed but unexecuted; the historical analyzer and its results remain unchanged. It writes `analysis.json` in the selected run, so copy historical evidence before reanalysis. The original `historical/final-export/{run,analyze}.py`, command receipts and measurements remain exact and should not be executed in place. No `-O`/`PYTHONOPTIMIZE`: assertions enforce the recipe. Failed work stays in the new run directory; no tolerance is fitted or automatically relaxed.

## Native #465 regression recipe

Use a disposable reconstructed Sky fixture and the verified app at the existing QA identity. Native execution belongs to the coordinator; these steps do not launch it.

1. Open the package, select its terrain layer and Zoom to All. Open Terrain Settings and select Sky. Wait for the initial Final result; confirm stored radius300, Preview8 directions/60 m and Final32/30.
2. Focus radius and replace300 with310 **without Return**. Without panning, resizing or committing, wait for a visibly labeled Preview result. Capture the window and package inventory while focused; no durable bytes should change.
3. Escape the valid draft. Confirm radius300 and Final refresh without unrelated navigation. This is the valid-number path, not the separately failing #466 invalid `-` lifetime path.
4. Enter320 as another focused valid draft. Confirm Preview, then Done→Save. Read the saved typed graph: radius320, both schedules retained. One Undo→Save must restore the original parsed project and managed terrain hashes; ordinary DuckDB/manifest saves need not be byte-identical.
5. Preserve app source/binary provenance and exact CI/merge tuple before attributing acceptance to an integrated build. Do not interpret executed Metal-node count as the number of rays.

The original candidate observation is preserved in `historical/native465/native-result.json`. The original app used an earlier QA package with overlays; the reconstructed terrain-only package exercises the same typed Sky/edit/render mechanism, but it is not claimed as the exact original native input bytes.
