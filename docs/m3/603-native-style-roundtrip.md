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

Running-app evidence is pending the coordinated computer-use check on an accepted
build. #603 and #327 Acceptance 3 remain open until that receipt is recorded.
These checks qualify schema, session and native data/inspector integration, not
real-model or hardware-profile qualification under #47/#509/#511.
