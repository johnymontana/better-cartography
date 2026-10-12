# Executed #312 portable-helper closeout

On 2026-10-12 the full portable recipe completed successfully using the verified, retained #315 CLI from `cd6496ac254fdb0a2ed7108165407174ee045351`. Helpers and all 132 existing evidence-manifest entries matched PR474 head `884189f35efcf48b122e1ee1bc31420365198e42` before and after execution. This records an actual helper run; it does not rewrite the earlier preparation-time statements or historical results.

The coordinator ran `bash /tmp/m2-312-portable-smoke.sh all` and reported exit 0. Independent read-only closeout verified **six preparation commands and 18 export commands, all exit 0**, their actual output hashes, and unchanged input/package inventories. Exact commands are retained in `receipts/fixture/receipt.json` and `receipts/exports/commands.json`. See the existing `testdata/terrain/local-illumination/REPRODUCING.md` for portable `prepare.py --create`, `export.py`, and `analyze.py` invocations. No helper, export, build or render was rerun during this audit.

The input is the pinned geographic Mattertal window, SHA-256 `0ee8f04da39053d213332b5f4762e4ac319069af7690c790e768f7d03c94a27e`; it is not the separately projected human-review DEM. Typed CLI commands recreated a terrain-only package with the explicit 129×131, 30 m EPSG:2056 processing grid and stored scale 25,000. The five exports use the exact 3,000 m square extent, 120×120 mm page and 300 DPI declared in the recipe, producing 1417×1417 images. UUIDs and package timestamps are fresh; historical whole-package byte identity is not claimed.

## Executed checks

- Local, Sky, Combined, Sky with Preview directions8→16, and Sky with Final32/30→8/60 all validate and export.
- The actual normalized Sky documents differ only in those declared schedule fields. Sources, processing grid, preprocessing, managed assets and stored scale stay exact across cases. The original recreated package and each exported package have exact before/after/current inventories.
- Preview-only output is byte-for-byte and decoded-pixel identical to baseline Sky. Changed Final parameters alter **1,498,102 of 2,007,889 pixels** (0.7461079770843906), with maximum difference 11 RGB codes. Alpha and georeferencing are exact.
- All five PGW files contain exactly six finite coefficients and match the literal extent/pixel-centre equation with zero observed error. All five PNGs have the declared dimensions and density, opaque alpha and grayscale RGB. Actual PNG/PGW/PRJ bytes match all 15 case receipts.

`result.json`, `source-integrity.json`, `world-file-check.json` and the retained raw analysis describe these checks. These are the existing within-run Preview-invariance/Final-sensitivity gates; the difference statistics are descriptive, not a new numerical tolerance or shading reference.

## Historical comparison and storage

None of the five new PNGs is byte- or decoded-pixel identical to its corresponding historical PNG. Independent standard-library decoding found the following differences out of 2,007,889 pixels per image:

| Case | Changed pixels | Maximum RGB-code difference | Changed alpha pixels |
| --- | ---: | ---: | ---: |
| Local | 18 | 1 | 0 |
| Sky | 1 | 1 | 0 |
| Combined | 10 | 1 | 0 |
| Preview-only16 | 1 | 1 | 0 |
| Final8/60 | 3 | 1 | 0 |

`decoded-comparison.json` retains both file/decoded hashes, PNG metadata and example coordinates. No acceptance tolerance or cause is assigned to these historical differences. Historical files remain untouched.

Four unique new PNG payloads are retained in `images/`; the Preview-only case aliases the exact new baseline Sky payload. All ten new PGW/PRJ files are byte-identical to their committed historical counterparts, so `artifacts.json` references those existing repository payloads rather than copying them. The map retains exact hashes and byte counts for every newly produced artifact, including aliases.

## Provenance and limits

The executable SHA-256 is `40735306a2ea099767dc2d659bae7d9b610b635e34547287e86aea3c86bce394`. The original helper-bundle manifest SHA-256 is `9111a790354dab29b2b0d8dd35f255eab2dbb6c78e91cda7206be5e57b54cae9`. `provenance.json` records exact helper, recipe, wrapper, CLI and DEM identities.

All five new export stderr files are empty. **This run does not establish a CPU or Metal backend**, and historical backend observations must not be projected onto it. It establishes portable recreation and actual Final schedule selection on the retained accepted #315 executable. It is not a later-head binary, performance, memory, cancellation, native Preview or human-review qualification. Existing pinned two-region algorithm evidence and accepted native #465 Preview proof remain separate; the evidence PR's current-base CI/merge gate is recorded in its PR.

`receipts/` contains publication copies of the command receipts, analysis, metadata and logs. Only machine-local path prefixes were replaced by `${REPOSITORY}`, `${RUN}`, `${CLI}` and `${PINNED_DEM}`. `receipt-transforms.json` records exact original and published hashes; local originals remain byte-exact in the sibling `raw/` directory of the handoff. This substitution changes no numerical value, UUID, outcome, artifact hash or diagnostic. No DEM, project database or executable is included.
