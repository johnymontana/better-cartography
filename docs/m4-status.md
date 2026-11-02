# M4 Data acquisition — delivery and handoff

**M4 implementation is complete, 2026-11-01.** GitHub milestone
[M4 Data acquisition](https://github.com/johnymontana/better-cartography/milestone/5) has
**30 closed issues and one open**: the acceptance epic
[#58](https://github.com/johnymontana/better-cartography/issues/58) (`needs-human`), which
waits for the owner's acceptance walk. The internal prerelease
[`v0.5.0-m4`](https://github.com/johnymontana/better-cartography/releases/tag/v0.5.0-m4)
(2026-10-26) is the build that walk and invited testers use; its
[release notes](releases/m4-preview.md) carry the click path and the known limitations.
Read [AGENTS.md](../AGENTS.md) and [the M1 handoff](m1-status.md) first. M5 Illustration and
layout is now the active milestone ([M5 status](m5-status.md)).

On 2026-10-24 the owner scoped M4 to hardening the existing sources, the catalog planning
experience and the assistant. New elevation providers #355, #356 and #357 moved to milestone
16, M8 Catalog v2. Release qualification (bounded benchmarks, named hardware, live fault
sweep) is [#363](https://github.com/johnymontana/better-cartography/issues/363) in M6. The
design reference is [the catalog review](design/reviews/701-catalog-review.md)
(acceptance ids CAT-01 to CAT-07) and concept boards 04–06 and 14–17.

## What M4 delivered

| Area | Issues |
|---|---|
| Catalog foundation | #51 descriptors, plans and the provider contract; #335 deterministic provider fixtures, protocol fault server and conformance harness; #52 Catalog workspace (browse and plan before anything is fetched); #336 Add to Map as a cancellable network job; #57 every catalog layer shows its source |
| Vector and elevation sources | #339 Natural Earth; #340 Overture Places, Buildings and Transportation; #353 Copernicus GLO-30; #352 AWS Terrain Tiles; #354 USGS 3DEP through The National Map; #338 providers that need a key |
| Standards and services | #347 STAC discovery and imagery composites; #348 WMS/WMTS; #349 WFS and OGC API Features; #616 remote `tile.pmtiles.describe` |
| Finding data | #56 find a place by name; #777 plain-language search; #778 area choices; #779 compare up to three sources; #361 suggested basemap; #835 Sentinel-2 found with networking denied |
| Keeping data | #359 prepare a catalog layer for offline use; #360 refresh with a preview; #318 replace or relink a DEM and prepare terrain offline (moved in from M3.5) |
| Tiles (M1 deferrals) | #272 asynchronous vector tiles with bounded fetching; #273 read-only vector-tile attributes |
| Assistant | #362 the assistant proposes catalog plans |

The delivery indexes #53, #54 and #55 were closed on 2026-10-16; #58 now groups the work as
three slices (A: #51 #52 #336 #57 #340; B: #339 #353 #352 #777
#778 #779; C: #338 #360 #318 #359 #361 #362 #616).

## What remains

- **#58, owner acceptance.** On the owner's Mac a tester discovers with networking denied,
  plans (area, destination, what is sent, credentials, estimates), acquires with real stages
  and Cancel, keeps (provenance, Save/reopen, offline preparation, refresh), and reaches the
  same plan from `carto catalog` and the assistant; Overture, Natural Earth and Copernicus
  end to end; owner sign-off. None of these boxes is ticked yet.
- **#363 in M6:** integrated acquisition qualification.

## Retained limitations

The [M4 release notes](releases/m4-preview.md#known-limitations) list the product limits
known at tag time: no live provider qualification, stub-model-only assistant checks, the
Overture Buildings size cap, whole-tile Copernicus downloads, refresh that cannot tell user
edits from provider changes, and the M3 limits that carry over.

Since 2026-10-30 triage issue [#731](https://github.com/johnymontana/better-cartography/issues/731)
records one M4-area item: the acquisition test `usgs_tetons_benchmark_known_points_and_units`
(`carto-session/src/acquisition/usgs_3dep_tests.rs`) failed several times in full parallel
test runs on a loaded Mac (a `GDALOpenEx` null pointer) and passed on every rerun. It needs
the fetched Tetons download, so CI skips it.

## Merge policy

Unchanged from AGENTS.md: a reviewed pull request gets the `approved` label, hosted CI runs on
the self-hosted runners, and `scripts/merge-queue.sh` merges it when green;
`scripts/local-ci.sh` is the fallback, or the way to test a batch together as a train. M4 issues were implemented with
`scripts/roadmap/m4-round.js` ([roadmap scripts](../scripts/roadmap/README.md)).
