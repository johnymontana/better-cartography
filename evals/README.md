# Agent evals

Task files in `tasks/` describe a prompt, a fixture project and assertions.
`carto eval --provider <name>` (M3) runs them headless; CI gates on the
bundled model's pass rate. See `tasks/001-import-and-style.yaml` for the shape.

## Fixture packs

Tasks and demonstrations name a pack by `<id>@<pack_version>`; a change to its
AOI, CRS, sources or derived bytes bumps the version.

- `tetons-fixture-pack@1` (#500): Teton Range relief map inputs, AOI
  −111.00/43.45/−110.50/43.95, EPSG:26912, 1:100,000. Manifest
  `testdata/tetons/sources.json`; committed vectors `testdata/tetons/{towns,rivers,lakes}.geojson`
  (checksums in `testdata/tetons/derived.json`); fetched DEM window
  `testdata/downloads/tetons/tetons-n44w111.tif` (`python3 testdata/tetons/fetch.py --fetch all`);
  reference CLI recipe, licence record and receipt in `docs/qa/tetons-fixture/`; golden
  `engine/crates/carto-render/tests/golden/tetons-relief.png`. The #48 corpus and the #50
  exit demonstration reference this id.
