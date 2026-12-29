> **Historical fixture.** For milestone 20 use [Studio v1](../studio-v1/README.md). The [v0.2 concept](../native-v0.2/README.md) and earlier behavioral requirement IDs remain available for existing work.

# Shell review v0.1

Draft design package for #699. Start with [the review specification](../../docs/design/reviews/699-shell-review.md).

Open `prototype.html` directly in a browser. It is one self-contained file with no external requests or dependencies. Review controls choose compact/large, appearance and fixture states. The proposal is scripted; “Finish simulation” substitutes for asynchronous preparation. No models, downloads, geographic processing or real document writes occur. Reload resets everything. The pinned inspector is a readout with an action to edit in the shared inspector; simultaneous native inspector editing is specified, not implemented here.

`compact-annotated.svg` and `large-annotated.svg` are editable layout drawings. PNGs are rendered review copies, not native screenshots. The map is schematic original contour artwork adapted from the Better Cartography website concept assets; it is not a real dataset. Source website work: PR #673. Text and control placement describe a future experience.

## Interaction checks

The optional DOM test requires Node.js and jsdom 30.1.3 installed outside this repository:

```sh
npm install --prefix /tmp/bc-shell-test jsdom@30.1.3
NODE_PATH=/tmp/bc-shell-test/node_modules node design/shell-v0.1/test.cjs
```

This tests state transitions only. It cannot qualify browser layout, native focus, menus, accessibility, engine behavior or model output. See the specification for the remaining native review scenarios.
