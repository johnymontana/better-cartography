# Test data

Small fixtures are committed. Larger public datasets are fetched by
`fetch.sh` into gitignored directories:

- `natural-earth/` — Natural Earth 1:110m vectors (public domain), from the
  `nvkelso/natural-earth-vector` GitHub mirror (`fetch.sh --10m` adds three
  1:10m files).

### Natural Earth scale and registration examples

The 38,087-byte public-domain Rivers file in `natural-earth-examples/`
is the complete 1:110M layer, byte-for-byte as pinned below. It seeds the
Mac smoke test's isolated cache. The same folder's `scales.json` drives
the Rust, CLI, UniFFI and Swift comparison tests. Neither file belongs to
the generated synthetic catalog pack.

To exercise two 1:50M world-pack requests, assembly with networking denied,
refresh and the real shaded relief controls on a development Mac, run

```sh
testdata/fetch.sh --natural-earth-world
export NATURAL_EARTH_DIR="$PWD/testdata/natural-earth"
cd engine
cargo test --locked -p carto-catalog -p carto-data -p carto-session natural_earth
```

The optional fetch adds five 1:50M vectors and the public SR_50M 2.0.0
ZIP. The script and catalog pin the ZIP digest independently of the vector
manifest. The tests serve the local bytes over loopback and never contact
a provider themselves.

### Natural Earth revision

`fetch.sh` reads Natural Earth from one pinned natural-earth-vector commit,
`ca96624a56bd078437bca8184e78163e5039ad19` (`REV` in the script; master head
of 2022-06-02, byte-identical to tag `v5.1.2` for these files), never from a
branch. The SHA-256 of each of the 28 catalog vectors is committed in
`natural-earth.sha256`, in `shasum -a 256 -c` format with names relative to
`natural-earth/` (that format allows no comments, hence this paragraph).
Every run checks every requested file against the record, whether it was
already present or just downloaded. A download is written to
`.<name>.geojson.part` and renamed only once it verifies. A mismatch exits 1
and prints the expected and actual hashes. A present file that does not
match (fetched before the pin, or edited) is reported and left alone: delete
it and rerun. The script never deletes or overwrites a present file. Three
environment overrides exist for the tests
(`scripts/tests/test_natural_earth_fetch.py`) and byte-identity checks only:
`NATURAL_EARTH_DIR` (target directory), `NATURAL_EARTH_BASE` (source URL,
`file://` accepted) and `NATURAL_EARTH_SUMS` (checksum record).

Eval tasks pin their Natural Earth inputs by the same hashes
(`evals/tasks/*.yaml` `inputs[].sha256`), and the goldens' projection corpus
is rendered from these files. Moving the pin is therefore deliberate, and
this is the only way the values change:

1. Edit `REV` in `fetch.sh`.
2. Delete `testdata/natural-earth/` and download the seven files from the new
   revision into it with plain `curl -fsSL
   https://raw.githubusercontent.com/nvkelso/natural-earth-vector/<REV>/geojson/<name>.geojson
   -o testdata/natural-earth/<name>.geojson` (`fetch.sh` itself refuses bytes
   the record does not hold yet, which is the point).
3. From inside `testdata/natural-earth/`, run
   `shasum -a 256 ne_110m_admin_0_countries.geojson ne_110m_populated_places.geojson ne_110m_rivers_lake_centerlines.geojson ne_110m_lakes.geojson ne_10m_admin_0_countries.geojson ne_10m_rivers_lake_centerlines.geojson ne_10m_populated_places.geojson > ../natural-earth.sha256`
   (this order, 110m first, is what the test expects), then rerun
   `testdata/fetch.sh --10m`: every line must say `verified`.
4. Update every `evals/tasks/*.yaml` `sha256` for a Natural Earth input to the
   new record's line, deliberately, and check that each task still means what
   it says on the new data.
5. `cd engine && cargo run -p carto-cli -- eval validate` and
   `cargo test -p carto-cli --test eval` must pass.
6. `cargo test -p carto-render --test golden` must pass. If a projection-corpus
   golden differs, re-render it knowingly with `UPDATE_GOLDEN=1` and look at
   the new PNGs before committing them.
7. If the scene bench inputs changed, re-run `make bench-scene-baseline`.
8. `python3 -m unittest discover -s scripts/tests -k natural_earth` checks the
   record's shape and that eval task checksums agree with it.

Terrain fixtures and explicit opt-in DEM recipes are documented in
[terrain/README.md](terrain/README.md). Their small analytical self-tests are
offline; downloaded sources and generated references use `downloads/terrain/`.

- `tetons/` — `tetons-fixture-pack@1`, the M3 Tetons end-to-end pack (#500):
  committed GNIS towns and NHD rivers/lakes subsets (< 120 KB) with
  `derived.json` checksums. `fetch.sh --tetons` fetches only the pinned USGS
  3DEP DEM tile (~51 MB) and derives its window into `downloads/tetons/`.
  The committed vectors suffice for rendering. Re-deriving them explicitly needs
  `python3 testdata/tetons/fetch.py --fetch gnis-wy nhd-17040101 nhd-17040103`
  (~34 MB); republished upstream bytes refuse rather than changing the pin. Recipe,
  licences and golden: [docs/qa/tetons-fixture](../docs/qa/tetons-fixture/README.md).

- `catalog-fixtures/` — `catalog-fixture-pack@1`, the M4 provider test pack
  (#335): synthetic (CC0-1.0) vector, raster, tile, AOI and paged-result
  fixtures, under 256 KiB, generated byte for byte by
  `python3 scripts/catalog-fixtures.py --write` with literal expected counts,
  ids, extents and sha256 identities in its `manifest.json`;
  `--check` must pass and `UPDATE_GOLDEN` does not apply. The loopback fault
  server and conformance suite that use it are `carto_testkit::catalog`
  (feature `catalog`). Live provider results are opt-in
  (`CARTO_LIVE_PROVIDERS=1`), go to `engine/target/catalog-live/` and are never
  committed here. Details: [catalog-fixtures/README.md](catalog-fixtures/README.md).

- `m5/` — `m5-fixture-pack@1`, the M5 seed fixtures (#839): a blank A4 page,
  an analytic Bezier/hole set, a two-frame A2 recipe and four malformed pages,
  synthetic (CC0-1.0), under 64 KiB, generated byte for byte by
  `python3 scripts/m5-fixtures.py --write`. Its `manifest.json` records each
  fixture's id, recipe, licence, sha256 and expected result (literals in the
  script, checked by an independent computation) and the frozen comparison
  tolerances of `carto_testkit::tolerance`. `testdata/fetch.sh --m5` fetches
  the recipe's Natural Earth input and reproduces every hash. The rule for
  this pack and the ones after it: small synthetic fixtures are committed;
  anything larger or licensed (the real-file corpus of #365, owner decision
  D-3) is fetched into a gitignored directory, named under a fixture's
  `inputs` with its pinned sha256, and a test that needs it prints `skipped`
  with the reason when it is absent (`CARTO_REQUIRE_M5_FIXTURES=1` makes that
  a failure). Details: [m5/README.md](m5/README.md).
