> **Historical fixture.** For milestone 20 use [Studio v1](../studio-v1/README.md). The [v0.2 concept](../native-v0.2/README.md) and earlier behavioral requirement IDs remain available for existing work.

# Vector editing review v0.1

Draft #703 package. [Read the specification](../../docs/design/reviews/703-vector-editing-review.md). Download/open `prototype.html` locally; no server, model or runtime dependencies. It edits an actual SVG fixture in memory, not the native application or a geographic dataset.

Try dragging the square node or circular outgoing handle. Symmetric handles move together. Release then Undo: a whole drag is one step. During a drag, Escape cancels. Enable 10 pt snapping, or focus the node and use arrows (1 pt; Shift 10 pt). Numeric fields provide alternative edits.

Prepare proposal → Finish simulation shows an unapplied amber curve. Apply changes the curve and stroke as one fixture edit; Undo restores both. Edit the live curve while preparation is pending, or switch selection away and back: the old proposal cannot apply. Reprepare from the current state. Try protected/mixed selection, lock, unavailable model and Stop.

Only one node, symmetric handles and a simple two-stroke appearance are implemented. Source reference, manual label and legend are fixed. Lock and model controls are fixture conditions, not full native management flows. Each keyboard event is one edit; native continuous-nudge coalescing remains specified. Post-refresh reconciliation, real semantic selection, full appearance/text editing and source-geographic editing are not simulated. Numeric bounds are fixture limits, not product limits.

`scenarios.svg` and its PNG are annotated design drawings; they are not native screenshots. Scripted geometry changes do not establish cartographic quality or real-model ability. All artwork is original schematic fixture art.

Optional DOM/SVG tests:

```sh
npm install --prefix /tmp/bc-vector-test jsdom@30.1.3
NODE_PATH=/tmp/bc-vector-test/node_modules node design/vector-v0.1/test.cjs
```

These exercise synthetic pointer/keyboard events and state transitions. They do not qualify browser rendering, native input latency, VoiceOver, production engine behavior or CI.
