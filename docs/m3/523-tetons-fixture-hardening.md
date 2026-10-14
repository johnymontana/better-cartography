# #523 Tetons fixture hardening

The normal `testdata/fetch.sh --tetons` route now acquires only the stable pinned
3DEP DEM; the tiny GNIS/NHD subsets are already committed. Raw vector archives
are an explicit fetch for offline derivation, so an upstream monthly republish
cannot break ordinary map/golden setup. Checksums still refuse changed sources.

The tamper regression now uses a 14-byte payload against the 14-byte pin. It
therefore reaches checksum verification rather than failing the length check.
Removing checksum verification caused `ValueError not raised`, proving the
regression detects that change. The normal route regression simulates vector
archive refusal and verifies only the DEM request is made.

Both terrain-map golden tests require a usable Metal executor while CPU terrain
parity remains #513. Missing devices print an explicit skip; GPU-required runs
fail instead. The CLI test has an explicit terrain dev dependency for this probe.

Recipes now record actual chip and Metal device names. Binary build commit/tree
come only from explicit `CARTO_BUILD_COMMIT`/`CARTO_BUILD_TREE`, with null when
unknown; recipe checkout provenance is separate from external binary provenance.
The historical receipt is preserved, and a new dated receipt records an actual
accepted-build reproduction with the same golden pixels.

## Local evidence

- All **114 infrastructure tests** passed, including 12 Tetons tests.
- `testdata/fetch.sh --tetons` completed successfully using verified Natural Earth
  fixtures and only the pinned DEM.
- The owner-approved **84,967,556 source bytes** downloaded and verified; the
  12,971,409-byte DEM window verified as well. Offline `--verify all` and
  `--derive` passed, matching the committed vector subsets byte for byte.
- All 17 CLI recipe steps succeeded using accepted train
  `ebd5ecaf1a2b2c14f9123517ad049e7dbba31fd2`, tree
  `f78d0533f1086d2ec3ca53bfa7a5a89bd69f1646`. Binary SHA-256 is recorded in
  `docs/qa/tetons-fixture/receipt-2026-10-14.json`.
- Actual chip and Metal device both reported **Apple M3 Max**. PNG terrain
  timings reported 990 Metal nodes, zero CPU nodes; **zero RGBA pixels** differed
  from the retained 800 × 1000 golden. Different compressed-file hashes preserve
  the existing encoding distinction. The PNG was visually inspected.

The owner approved the baseline AOI/CRS, public-domain USGS GNIS/NHD substitution
and download; Natural Earth was not used for these vectors. The issue's original
pending-confirmation changelog wording is superseded by those approvals. The
issue fragment records the current ruling; shared CHANGELOG close-out is made
only at merge, per AGENTS.md. Cartographic review, CPU parity and the real-agent
demo remain #47/#513/#50. The actual 16 GB qualification remains UNMET under
#509. After stacking the separately reviewed #644 extent fix, format, strict
workspace Clippy and full GPU-required workspace tests passed: **1,721 passed,
zero failed, eight retained ignored**. Both actual terrain capability sequences
and both Metal Tetons goldens ran with the real DEM and passed. Exact merge
local CI and new native click-through remain pending. The computer-use server
timed out during new app launch/routing; no GUI pass is invented.
