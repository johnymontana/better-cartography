> **Historical fixture.** For milestone 20 use [Studio v1](../studio-v1/README.md). The [v0.2 concept](../native-v0.2/README.md) and earlier behavioral requirement IDs remain available for existing work.

# Collaboration review v0.1

Draft package for #700. Read [the workflow specification](../../docs/design/reviews/700-collaboration-review.md). Open `prototype.html` locally; no server or runtime dependencies are needed. Everything is a scripted in-memory fixture. No inference, network, credentials or real document writes occur.

Try these sequences:

1. Precise direct edit → Send → Finish simulation. No extra Apply step.
2. Broad proposal → Send → Finish → compare A/B → Apply or Revise/Discard. Comparison changes no live value.
3. While preparing, manually set opacity to 85 → Finish → Revalidate → prepare from current state or keep manual work.
4. Rename legend after preparation → Revalidate → Apply. Legend rename survives.
5. Partial completion → Send → Finish → Stop or simulate failure. First change remains. Set opacity to 85 → Revert this agent change: conflict preserves 85.
6. Switch documents during preparation; return to the original to stop or finish its work.
7. Try ambiguity, permission denial and model-unavailable scenarios. Manual editing stays available without a model.

Scenario switching discards pending fixture work but retains live edits. Reset resets only the current fixture document. The scenario chooser and Finish simulation are review controls, not proposed production UI. This prototype does not model feature geometry, full constraints, same-UUID replacement, asynchronous cancellation acknowledgment, real staged rendering or native accessibility.

Artwork is original schematic contour imagery reused from Better Cartography's website/shell design concepts. Numeric style changes are authoritative fixture values; the background map is illustrative and intentionally does not claim to render their visual result. The SVG/PNG scenario board is an annotated design drawing, not an app screenshot.

Optional DOM checks (Node.js; jsdom is test-only):

```sh
npm install --prefix /tmp/bc-collab-test jsdom@30.1.3
NODE_PATH=/tmp/bc-collab-test/node_modules node design/collaboration-v0.1/test.cjs
```

Tests cover interaction semantics only; native evidence and full repository CI remain separate gates.
