# Better Cartography for iOS · Design v1

These SwiftUI studies use fictional places and scripted states. The apps never read a
document, fetch data, use a model or call the engine. A button may illustrate a destination
without opening it. Use the demo keys to see different points in a flow. The studies target
iOS 26 for design work only. The product minimum remains 27.0 under
[ADR 0019](../../docs/adr/0019-iphone-reader-and-ipad-authoring.md).

## Run a state

On an Apple silicon Mac with Xcode, Python 3 and an iOS simulator runtime, boot the desired
simulator. Run these commands from this directory. If one iOS simulator is booted, omit
`--device`. Otherwise, pass its UDID. The runner builds a temporary simulator app and launches
it under a separate concept bundle identifier. It leaves the concept installed for inspection.

```sh
xcrun simctl list devices booted
./run.sh --help
python3 verify.py
```

Each product directory in this checkout has a README with every `--demo` key, a description
of its scripted state and links to the boards. The corresponding `states.json` is the source
for that index. The two studies can land separately and share the same runner.

| Study | State index | Example |
| --- | --- | --- |
| Reader | `Reader/README.md` | `./run.sh --demo reader-03-map` |
| iPad authoring | `Authoring/README.md` | `./run.sh --demo ipad-05-workbench-compact` |

Pass `--width 834` with an authoring demo to examine the narrow tier. Without a width, the
Workbench examples choose their own tier. For a draft across tiers, compare the
`-narrow-draft` state of the medium Workbench with the compact Workbench's `-draft` state.
These scripted stills specify what to retain. They do not exercise a live resize.

## Capture and check

Use dedicated booted simulators. Capture replaces the named study's boards and contact
sheet in `boards/`. The Reader uses an iPhone and a regular-width iPad. Authoring needs
a 13-inch iPad Pro with a landscape viewport of at least 1366 pt at 2×. Use the commands
for the installed study. Increase `--settle` on a slow host if a launch is still animating.

```sh
./run.sh --capture reader --device "$PHONE_UDID" --ipad "$PAD_UDID"
./run.sh --capture ipad --device "$LARGE_PAD_UDID"
python3 verify.py --index
python3 verify.py
```

The tool runs each canonical state with `simctl launch` and captures it with
`simctl io screenshot`. It fits the full Reader screenshots by pixel aspect ratio,
including 3× phone captures. For iPad authoring it turns the landscape-right
framebuffer upright when necessary and removes the gutters around the centered
375, 678, 1024 and 1366 pt views. Each board names its runtime and cites the
[contract](../../docs/design/ios.md). The contact sheets are `reader-contact.jpg`
and `ipad-contact.jpg` for their respective studies.

Use [the token sheet](tokens.md) when comparing native screens. These are design references.
The simulator does not qualify location, background work, storage, Pencil or device performance.
