> **Historical fixture.** For milestone 20 use [Studio v1](../studio-v1/README.md). The [v0.2 concept](../native-v0.2/README.md) and earlier behavioral requirement IDs remain available for existing work.

# Catalog review v0.1

Draft #701 package. [Read the workflow specification](../../docs/design/reviews/701-catalog-review.md). Download/open `prototype.html` locally; no server or runtime dependencies are needed. All provider names, metadata, estimates and outcomes are fictional; no network, inference, credentials or filesystem access occurs. Reload resets the fixture.

Try source comparison by switching cards, choose Selected valley, Use this source → Allow → Start → simulated transfer/validation → Add prepared layer. Inspect provenance, then Undo. Change area after authorization, or rename the legend while preparing: an obsolete plan cannot publish. Reprepare to retain the manual edit.

Use Test condition before preparing to demonstrate partial transfer, failed transfer, offline, missing credentials or unknown terms. Keep completed is explicit and creates an incomplete layer. Outside coverage blocks acquisition. Search an unmatched string for an empty result; choose trails to see unknown estimates. Cancel, then review a retry plan.

Allow/Start and Add prepared layer expose boundaries for review. Production may reuse scoped authorization and publish an unchanged validated authorized plan automatically, as the specification recommends. Simulation advance buttons are not proposed app controls. Test-condition switching invalidates pending fixture work; it does not implement real asynchronous cancellation. No refresh, real polygon editing, side-by-side comparison, provider validation or offline qualification is simulated.

The schematic contour art is original Better Cartography website/shell concept artwork. `scenarios.svg` is editable; its PNG is an annotated drawing, not an application screenshot.

Optional state checks:

```sh
npm install --prefix /tmp/bc-catalog-test jsdom@30.1.3
NODE_PATH=/tmp/bc-catalog-test/node_modules node design/catalog-v0.1/test.cjs
```

DOM checks do not qualify native behavior, geographic correctness, provider terms, or production CI.
