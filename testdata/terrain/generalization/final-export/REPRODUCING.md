# Reproduce without an ephemeral package

Use a tested CLI whose build provenance is known. This recipe does not build the app/engine, automatically fetch data, or substitute a different DEM. Python 3.10+ standard library is sufficient for the verifier/constructor; the existing fetch script also needs its pinned GDAL 3.13.1 tools. The actual export CLI/macOS dependency requirements remain those of the repository. The frozen runner uses macOS APFS `cp -cR` clones.

From the repository root:

```sh
REPO="$PWD"
EVIDENCE="$REPO/testdata/terrain/generalization/final-export"

# Explicit network opt-in, only if the fixtures are absent. Existing recipe
# pins the 41,776,750-byte source and exact Float32 512x512 extracted window.
python3 testdata/terrain/fetch.py --fetch alps-mattertal
python3 testdata/terrain/fetch.py --verify alps-mattertal

# Choose a previously verified binary. These are the recorded run's identities;
# a newly built binary requires its own verified hash/source provenance.
CARTO=/absolute/path/to/carto
CARTO_SHA=40735306a2ea099767dc2d659bae7d9b610b635e34547287e86aea3c86bce394
CARTO_COMMIT=cd6496ac254fdb0a2ed7108165407174ee045351

python3 "$EVIDENCE/recreate_fixture.py" \
  --repo "$REPO" \
  --dem "$REPO/testdata/downloads/terrain/alps-mattertal.tif" \
  --out /tmp/generalization-fixture-new \
  --cli "$CARTO" --cli-sha256 "$CARTO_SHA" --create

python3 "$EVIDENCE/verify.py" --self-test
python3 "$EVIDENCE/verify.py" \
  --check-project /tmp/generalization-fixture-new/fixture.bcarto

# Fresh output directory required. This performs actual exports; schedule it
# outside any exclusive build/render/benchmark window.
python3 "$EVIDENCE/verify.py" \
  --project /tmp/generalization-fixture-new/fixture.bcarto \
  --cli "$CARTO" --cli-sha256 "$CARTO_SHA" --cli-commit "$CARTO_COMMIT" \
  --execute /tmp/generalization-export-new --assessment-pair
```

Omit `--create` to write only an import spec and recipe receipt; this invokes no CLI. `import-spec.example.json` shows the exact serialized schema, with an intentionally replaceable absolute DEM path. No hand-editing of a durable project is involved. The constructor executes:

```sh
carto new <new-package> --name 'ScaleBlend physical-DPI reference' --crs EPSG:2056
carto terrain project <new-package> add --spec <generated-import-spec> --name 'Pinned Alps Swiss v1'
carto terrain project <new-package> preset-builtin <new-layer-id> swiss-generalization-v1-500000
carto terrain project <new-package> validate <new-layer-id>
```

The live execution of these four commands passed on the recorded immutable CLI. The resulting package passed the adapter's source/grid/preprocessing/graph/asset checks. See `provenance/recreation/fixture-receipt.json` and its stdout/stderr/commands. The fixture creation checked the existing repository recipe against the same SHA-pinned DEM bytes already available locally; no new network fetch was necessary or claimed during this evidence preparation.

Fresh project, source and node UUIDs and package timestamps differ from the historic native-saved package. Typed native construction also records a fresh preparation manifest (729 bytes in this recreation, versus the historical 1,214-byte manifest carrying earlier provenance). Its descriptor/hash is verified, not substituted for the old hash. The raw DEM, numeric source metadata, selected CRS operation/AOI, exact grid, preprocessing and graph parameters/edges must match. The adapter normalizes node IDs only; it rejects any actual graph change, missing asset, changed source hash, different transform, void fill or processing grid. Version/database receipt differences are retained rather than falsely described as historic byte identity.

The verifier records each exact argv, return code and timeout, validates the explicitly supplied CLI hash, refuses existing run directories, compares complete package inventories before/after exports, and preserves failed runs. It does not automatically relax a bound or use a new DEM when an old one is unavailable. A new CLI source commit is an explicit caller assertion backed by that build's independently verified provenance; the script cannot infer source code from an arbitrary executable hash.

To repeat analysis only, copy an existing run to a disposable directory, then use `--analyze <copy>`; no CLI is invoked, but `analysis.json` in that selected directory is rewritten. Keep `historical/` immutable. The original numerical code is byte-identical to the executed frozen script, SHA-256 `99cefbc5db37788a857b5a1592fc7cbd3e80cf5e09ad592140d72e0cb8df41b4`; the original plan SHA-256 is `bd69940c33333bd78cf2123ba2fe49726718ee1f65b5aa4ed101c675de6c778d`.

## Engineering figure repeatability

`historical/engineering-controls.json` contains exact EPSG:2056 R1/R2/V1 control polylines, profile locations/heights and offsets relative to the fixed extent. The generated raw-height lattice is not committed. `sample_dem.py` regenerates `independent-dem.json` in the new run directory from any checked copy of the pinned DEM; `engineering_assessment.py` composes the two existing export images and draws the profile figure. These helpers need GDAL Python bindings with NumPy array support and Pillow respectively; neither invokes the Carto renderer. Their figures supplement the unchanged numeric oracle and #35 native record, not #40 human review.

```sh
python3 "$EVIDENCE/sample_dem.py" --run /tmp/generalization-export-new \
  --dem "$REPO/testdata/downloads/terrain/alps-mattertal.tif"
python3 "$EVIDENCE/engineering_assessment.py" --run /tmp/generalization-export-new
```

The figure helper defaults to the macOS Arial font; `--font /path/to/font.ttf`
changes annotation typography only. No image-byte equivalence is claimed across
font/Pillow versions. Raw export hashes and numeric measurements remain separate.
