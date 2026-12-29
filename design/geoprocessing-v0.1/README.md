> **Historical fixture.** For milestone 20 use [Studio v1](../studio-v1/README.md). The [v0.2 concept](../native-v0.2/README.md) and earlier behavioral requirement IDs remain available for existing work.

# Geoprocessing review v0.1

Draft package for #702. Read [the specification](../../docs/design/reviews/702-geoprocessing-review.md). Download/open `prototype.html` locally. No server or runtime dependencies. Every result is an in-memory fixture; no geometry engine, model, network or file operation runs.

Try:

1. Prepare recipe → Finish simulation → inspect counts → Add derived result → Undo.
2. Prepare a result, then “Revise request: only inside the park.” The prior result cannot apply. Rerun to see the revised recipe.
3. Rename the legend or simulate a source revision during preparation. Rerun before adding; a manual legend rename survives result Undo.
4. Change the predicate from covers to contains. Scripted boundary example changes from 3 to 2; unmatched corridor remains 0.
5. Try unknown CRS, angular processing coordinates, invalid geometry, empty result, processing failure, locked destination and unavailable-model fixtures.
6. Stop during preparation, retry, then discard. No result is published.

All map geometry/overlays are schematic original Better Cartography concept artwork. Counts are scripted and do not recompute with distance; they are not numerical evidence. The named processing CRS is a placeholder, not a real recommended CRS. The fixture distance range is 1–2000 m, not a product constraint. Condition switching discards pending fixture work; production cancellation requires the real job contract. Post-publication refresh, real diagnostics/repair, before/after engine renders and cross-document jobs are specified but not simulated.

The annotated SVG/PNG is a design drawing, not a screenshot. Finish simulation and source-revision controls are review aids, not proposed production controls.

Optional checks:

```sh
npm install --prefix /tmp/bc-geo-test jsdom@30.1.3
NODE_PATH=/tmp/bc-geo-test/node_modules node design/geoprocessing-v0.1/test.cjs
```

Tests verify fixture state transitions only. Native, geographic and full repository validation remain separate.
