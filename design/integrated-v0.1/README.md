> **Historical fixture.** For milestone 20 use [Studio v1](../studio-v1/README.md). The [v0.2 concept](../native-v0.2/README.md) and earlier behavioral requirement IDs remain available for existing work.

# Integrated review v0.1

[Read the review](../../docs/design/reviews/698-integrated-review.md). Open `prototype.html` locally. The file has no runtime dependencies, model or network connection.

Use the workflow tabs in order:

1. Acquire reviewed plan → Advance simulation. Three fictional sources appear in one history entry.
2. Analyze → Prepare result. Edit the legend during work; advance and discard the stale job. Prepare again → advance → Add new derived result.
3. Refine artwork → Nudge. Prepare a proposal, nudge again with the toolbar, and observe staleness. Reprepare/apply; Undo restores your latest manual curve.
4. Refresh → Preview → advance → Accept source update only. Existing artwork stays intact and its derived result becomes stale. Analyze again to add a new result beside the old design.
5. Inspect both results' parent IDs. Save fixture snapshot, start another proposal, then Reopen: no job resumes. Enable Offline or No local model and inspect remaining manual controls.

Save/reopen is an in-memory serialization simulation. Reloading the page loses all fixture data; this does not test file persistence. Session Undo history resets on fixture reopen; no change to native history policy is proposed. Source metadata, geometry and outcomes are fictional. Analysis does not compute real buffers/counts. The map is illustrative original SVG artwork; the separate #703 prototype supplies detailed node/handle interactions.

A job is manually stepped with Advance simulation; Stop enters Stopping and the next advance acknowledges it. This is not real asynchronous worker cancellation. Use the condition selector before starting work to test partial acquisition, invalid geometry or failure. Change document while a job is pending to inspect isolation. Provider-request denial has no effect. Offline blocks acquisitions/refresh; model absence disables assistant proposals without disabling manual editing.

`scenarios.svg` and PNG are annotated design drawings, not screenshots. Implementation, native accessibility, real geography and end-to-end data correctness remain unqualified.

```sh
npm install --prefix /tmp/bc-integrated-test jsdom@30.1.3
NODE_PATH=/tmp/bc-integrated-test/node_modules node design/integrated-v0.1/test.cjs
```
