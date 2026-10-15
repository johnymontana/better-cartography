# M3 Interactive Agent Preview

A local model can now inspect an open map and make simple reversible layer/view
changes from that map's Chat. This is the owner-approved interactive preview;
Full Agent work continues in M3.1.

## Try the app

The prepared local build is in the main checkout at
`app/build/M3-Interactive-Preview-464000a4/Better Cartography.app`.
`Tetons Demo.bcarto` beside it is an owned public-data sample. The app's name and
bundle identity are unchanged. This build uses normal local model/conversation
storage; it contains no temporary QA storage override.

1. Open **Better Cartography**, then **Better Cartography → Models…**.
2. Choose **Apple's on-device model** in Profile, or the first-run on-device button
   if shown. This requires the OS model to be available; its prerequisite is shown
   if unavailable. There is no automatic provider switch. An explicitly selected
   verified local MLX profile can also be used; MLX qualification remains M3.1.
3. Open the sample or an owned existing map, then click the **Chat** toolbar button.
4. Ask **“List the layers.”** Then use an exact layer name, for example
   **“Set Tetons Lakes opacity to 60 percent.”** Another example is
   **“Set Waterways stroke color to #1D4ED8 and width to 2 points.”**
5. Compare the **Engine result** with the canvas/inspector. Generated explanations
   are displayed separately and do not establish that a change happened.
6. Click the canvas, then use **Edit → Undo/Redo**. A focused text editor has normal
   text Undo. Use **File → Save**, close and reopen the map.
7. Use **Stop** during a request, then send a fresh direct request. An already
   issued outcome remains visible. Each map keeps its own Chat and changes.

## Scope and limits

The preview permits bounded map/layer/style/view inspection and simple layer name,
visibility, opacity, blend, scale range, first-rule constant fill/stroke/width, and
view-extent edits. Existing retained constraints with unfinished enforcement make
agent edits unavailable; inspection remains available. Native user controls still
use their normal authorization and history path.

Full style/SQL/label/data/terrain automation, agent export/file/lifecycle actions,
proposals, visual collaboration, expanded skills, command bar, Shortcuts and full
qualification remain M3.1. Use direct requests and inspect actual outcomes: observed
long-form/compound-goal quality limitations are tracked in #682. The preview is not
a qualified default model or the full-agent acceptance result.

All 1,886 engine tests, 219 native tests and 425 agent tests passed in the final
implementation CI train. Computer use recorded 18 actual on-device model runs,
Stop/failure/recovery, manual/Agent native Undo/Redo, Save/reopen/Save As and
independent documents on an M3 Max 64 GiB Mac. Actual 16 GiB qualification remains
**UNMET**. [Evidence and exact binary/source receipt](../m3/685-preview-closeout.md).
