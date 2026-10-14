# #603 — agent/session/native style roundtrip

## Fixture and integration checks

`NativeStyleRoundTripTests` extends #327's three-square complex-style fixture with
all seven symbol variants and imported PNG/SVG assets. It includes SQL filters,
SQL fill color and stroke width, a gradient fill, hatch/pattern settings, a marker
with a dashed outline and interval placement, an SVG marker, and a label with SQL
text/priority, font, halo and placement. Style-level options, rule scale bounds,
three manual label overrides and a second locked layer are retained.

Scripted `GeneratedContent` uses the real manifest tools and engine:

- `layer.style.get` → `layer.style.set` returns `unchanged`. The exact
  `styleRules`/`setStyleRules` records used by `StyleEditor` also return unchanged.
  The JSON, revision, all symbol tags and manual overrides remain equal.
- Replacing `/rules/0/symbol/layers/1/width` with `3` changes exactly that field.
  Substituting its former `0.5` in the serialized result equals the original style
  byte for byte. The other layer and every manual override are unchanged. Native
  records and a subsequent tool read return that result; undo restores the original.
- Saving and reopening a `.bcarto` package preserves the edited native records,
  manual overrides, both assets and the tool's style result.

On Apple M3 Max / Mac15,8 / 64 GB / macOS 27.0.1 (`26A434`), with engine bindings
from accepted main `0c50f64` and schema bridge PR #632 (`e03094a`): focused
`xcodebuild test` **3 passed**, zero failures. The preceding unchanged production
tree passed the full **457-test** hostless suite for #588. Local-only and diff
guards pass. Exact-merge local CI remains the merge gate.

## Running-app walkthrough

The focused test can export a fixture by setting
`CARTO_STYLE_ROUNDTRIP_FIXTURE_PATH` in the test host's environment to an absolute
output path. Xcode requires an enabled test-action environment variable (with
`shouldUseLaunchSchemeArgsEnv="NO"`) or an `.xctestrun` `EnvironmentVariables`
entry; a plain shell variable is not forwarded. Default tests write only in their
temporary directories. Explicit test-action environment export succeeded with
**3 tests passed**. The verified fixture is
`/private/tmp/bcarto-style603-fixture.bcarto`; it contains every symbol tag, width
`3`, the three manual overrides, both assets and the locked other layer. Expected
native-export style JSON is `/private/tmp/bcarto-style603-expected.json`.
It contains the agent's edited stroke width `3`; no model inference is required to
reproduce the inspector check.

1. Open the fixture using the accepted native app build. Select **Places** in the
   layer list. **Other Places** remains locked.
2. In the **Style** inspector, confirm **Symbol levels** is on, **Simplify when
   zoomed out** is off, and **Blocks labels** is **Outlines only**.
3. Select rule **big**. Confirm filter `pop > 10` and the scale bounds `1` and
   `1000000`. Select its **Stroke** symbol; width is `3`, with round cap, bevel
   join and dash `[2, 1]`. Its **Fill** retains the SQL color expression.
4. Select rule **small**. Its fill retains the linear gradient at `90°` with the
   two stops; its stroke retains SQL width `pop / 10.0`.
5. Select rule **symbols**. Its stack contains **Label**, **SVG Marker**,
   **Marker**, **Pattern** and **Hatch**. Inspect their controls without editing.
   The label retains SQL text `name`, size `9`, halo width `1.25`, and point
   placement offset `3`; the marker retains its outline and interval placement.
6. Use the Style header's ellipsis menu → **Export Style…**. Export to a temporary
   JSON file. Compare it structurally to the **Places** style in the fixture's
   `project.json`; every field, including the edited width, must match.

Running-app checks passed on the accepted round 9 bundle; the receipt below records
the exact build, hardware and observed results. #603 and #327 Acceptance 3 remain
open until the schema bridge and integration PRs pass exact current-main CI and merge.
These checks qualify schema, session and native data/inspector integration, not
real-model or hardware-profile qualification under #47/#509/#511.

## Native receipt — October 14, 2026

Computer-use testing completed on Apple M3 Max, 64 GiB, macOS 27.0.1 (26A434). The running app was an immutable copy of the accepted round 9 local-CI bundle at `/private/tmp/bcarto-native-ci9/Better Cartography.app`, confirmed by its running process path. Main was `0c50f64a8350d018b94da6f08d0e795d74b2b901`; tested merge `b4d573b`; tree `35f5cf64c0763728a0b7f2ca664713fc02a51a7f`. The executable is a debug launch shim: the actual `Better Cartography.debug.dylib` SHA-256 was `002f630d442353ebdcb673be9ecc00585b76ecd98e390fff8accc46fc989b83b`. Provenance: `/tmp/bcarto-native-ci9-bundle.json`.

The fixture was exported by PR #634's real-engine/tool bridge round-trip test using an explicit Xcode test environment (`CARTO_STYLE_ROUNDTRIP_FIXTURE_PATH`). Native checks exercised the accepted inspector and engine; PR #632/#634 app tests cover the updated guided-generation bridge. Merge acceptance still requires their exact current-main local-CI train.

1. Open `/private/tmp/bcarto-style603-fixture.bcarto` and select **Places**. Confirm Symbol levels on, Simplify off and Blocks labels set to Outlines only. **Other Places** remains locked.
2. Select **big**, then **Stroke**. Confirm SQL filter `pop > 10`, scales 1 to 1,000,000, width 3, dash `2, 1`, Round cap, Bevel join, offset 0.25, smoothing 1, both arrows enabled, head size 3 and filled heads off.
3. Select **small**, then **Stroke**. Confirm width SQL `pop / 10.0` is valid. The native fill editor does not expose gradient controls; preservation is verified by exact JSON export.
4. Select **symbols**. Confirm Label, SVG Marker, Marker, Pattern and Hatch are present. Select Label and confirm text SQL `name`, size 9, Helvetica Bold (700), italic, halo enabled with width 1.25, point placement offset 3, leader 12, custom leader colour and priority SQL `pop`.
5. Use Style **More → Export Style…**, saving `/private/tmp/bcarto-style603-native-export.json`. Parsed JSON equals `/private/tmp/bcarto-style603-expected.json` in full, including gradient stops, SQL colour/width, marker outline and placement, both asset references, all seven variants and every non-targeted field.
6. Select big/Stroke and edit Width from 3 to 4; Return, then Save. The saved package reports width 4 with the rest of the style retained. Undo, then Save restores width 3. Exact package checks confirm the original full style, all three manual label overrides, the other locked layer's distinct width 0.5, and both `tile.png`/`pin.svg` assets.
7. Close and reopen the package. Select Places/big/Stroke: width 3 and all rule/arrow/scale settings are restored. The canvas renders the three styled polygons, hatch pattern, interval markers, SVG vertices and retained label. Package revision is 14; the reopened style remains exactly equal to the expected original.

Local receipt files are disposable test artifacts, not committed datasets. This check verifies native style preservation; it does not claim the separate visual design qualification in #47 or the unavailable 16 GB gate.
