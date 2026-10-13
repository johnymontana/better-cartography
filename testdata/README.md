# Test data

Small fixtures are committed. Larger public datasets are fetched by
`fetch.sh` into gitignored directories:

- `natural-earth/` — Natural Earth 1:110m vectors (public domain), from the
  `nvkelso/natural-earth-vector` GitHub mirror.

Terrain fixtures and explicit opt-in DEM recipes are documented in
[terrain/README.md](terrain/README.md). Their small analytical self-tests are
offline; downloaded sources and generated references use `downloads/terrain/`.

- `tetons/` — `tetons-fixture-pack@1`, the M3 Tetons end-to-end pack (#500):
  committed GNIS towns and NHD rivers/lakes subsets (< 120 KB) with
  `derived.json` checksums; the USGS 3DEP DEM window and source archives
  (~85 MB) are fetched explicitly by `fetch.sh --tetons` (or
  `python3 tetons/fetch.py --fetch all`) into `downloads/tetons/`. Recipe,
  licences and golden: [docs/qa/tetons-fixture](../docs/qa/tetons-fixture/README.md).
