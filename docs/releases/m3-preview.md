# M3 Interactive Agent Preview — 0.3.0

An internal prerelease for people with read access to the private
`johnymontana/better-cartography` repository. The app is ad-hoc signed and is not
Apple-notarized, following the existing internal-preview distribution process.
This is not the production notarized release described by ADR 0008.

| Item | Preview |
|---|---|
| Release tag | `v0.3.0-m3` (prerelease) |
| App version / build | `0.3.0` / `3` |
| Supported Mac | Apple silicon, macOS 27 or later; no Intel build |
| Application asset | `Better-Cartography-0.3.0-m3-macos-arm64.zip` |
| Other assets | `SHA256SUMS`, `release-manifest.json` |
| App identity | Better Cartography / `com.bettercartography.app`, unchanged |

## Download and install

Sign in to GitHub with repository read access and open
[the M3 preview release](https://github.com/johnymontana/better-cartography/releases/tag/v0.3.0-m3).
Download the application ZIP and `SHA256SUMS` under Assets into the same folder.
GitHub's Source code archives contain source, not the Mac app. The optional
`release-manifest.json` identifies the build source, toolchain and archive hash.
Sharing a private release URL does not grant repository access.

With authenticated GitHub CLI:

```sh
gh release download v0.3.0-m3 \
  --repo johnymontana/better-cartography \
  --pattern 'Better-Cartography-0.3.0-m3-macos-arm64.zip' \
  --pattern SHA256SUMS --pattern release-manifest.json \
  --dir ./m3-preview
cd m3-preview
shasum -a 256 -c SHA256SUMS
```

Require `OK` for the ZIP. For token authentication, supply `GH_TOKEN` securely;
never place its value in URLs, source files, command arguments or shell history.
The checksum checks the downloaded bytes against the release record, not an
Apple identity signature or notarization.

Quit an older preview, extract the ZIP in Finder, move **Better Cartography.app**
into Applications and open it. If macOS blocks this unnotarized preview, after
attempting to open it use **System Settings → Privacy & Security → Open Anyway**
for Better Cartography and authenticate when requested. Follow
[Apple's per-app approval instructions](https://support.apple.com/guide/mac-help/open-a-mac-app-from-an-unknown-developer-mh40616/mac).
Do not disable Gatekeeper or recursively remove quarantine. Report a checksum
mismatch or damaged-app message instead of bypassing it. Managed Macs may require
administrator approval. Production signing/distribution remain #71/#72/#73.

The ZIP bundles its native libraries, projection resources, terrain shaders,
DuckDB spatial extension and dependency notices. It needs neither Homebrew nor
Xcode on the receiving Mac. No model weights or automatic updater are included.

## Try the local agent

1. Open **Better Cartography → Models…**.
2. Choose **Apple's on-device model** in Profile, or its first-run button if shown.
   The OS model must be available; missing prerequisites remain visible. There is
   no automatic provider switch or inference-path download. An explicitly selected
   verified local MLX profile may also be used; formal MLX qualification remains M3.1.
3. Open an owned existing map and click the **Chat** toolbar button.
4. Ask **“List the layers.”** Then name a layer directly, for example
   **“Set [exact layer name] opacity to 60 percent.”** Another example is
   **“Set [river layer name] stroke color to #E11D48 and width to 3 points.”**
5. Compare the **Engine result** with the canvas/inspector. Generated explanations
   are displayed separately and do not establish that a change happened.
6. Click the canvas, then use **Edit → Undo/Redo**. A focused text editor uses normal
   text Undo. Use **File → Save**, close and reopen the map.
7. Use **Stop** during a request, then send a fresh direct request. Already issued
   outcomes remain visible. Each document keeps its own Chat and changes.

The earlier local CI build and public Tetons sample remain under the main checkout
at `app/build/M3-Interactive-Preview-464000a4/`. They are separate from this packaged
Release download; the ZIP's generated manifest is the distribution provenance.

## Scope and limits

The preview permits bounded map/layer/style/view inspection and simple layer name,
visibility, opacity, blend, scale range, first-rule constant fill/stroke/width and
view-extent edits. Retained constraints whose enforcement is unfinished make agent
edits unavailable; inspection remains available. Native controls retain their
normal authorization/history path. Existing M1/M2 native cartography features remain.

Full style/SQL/label/data/terrain automation, agent export/file/lifecycle actions,
proposals, visual collaboration, expanded skills, command bar, Shortcuts and full
qualification remain in [M3.1](https://github.com/johnymontana/better-cartography/milestone/14).
Use direct requests and inspect actual outcomes: observed long-form/compound-goal
quality limitations remain [#682](https://github.com/johnymontana/better-cartography/issues/682).
Foreign-process CLI job cancellation remains [#683](https://github.com/johnymontana/better-cartography/issues/683).
This is not a qualified default model or Full Agent acceptance.

The feature integration passed 1,886 engine, 219 native and 425 agent tests.
Actual on-device-model smoke testing recorded 18 runs on an M3 Max with 64 GiB
RAM, with successful, failed and cancelled outcomes, including Stop,
failure/recovery, manual/Agent Undo/Redo, Save/reopen/Save As and independent maps.
[Exact implementation evidence](https://github.com/johnymontana/better-cartography/blob/v0.3.0-m3/docs/m3/685-preview-closeout.md) is distinct from the
Release build/package checks recorded by
[#687](https://github.com/johnymontana/better-cartography/issues/687) and its assets.
Actual **16 GB qualification remains UNMET**. Formal model/corpus/latency/memory,
vision/skills/human gates remain M3.1. No other-Mac performance guarantee follows
from this preview. Required Terrain v2 remains M3.5.

For moving terrain maps, use managed elevation copies and transfer the entire
`.bcarto` package. Linked sources still need their recorded paths and bytes;
projection-resource identities must also match. Missing/changed inputs produce
an error, not a silent replacement/download. See the
[M2 moving-map guidance and retained format/terrain limits](https://github.com/johnymontana/better-cartography/blob/v0.3.0-m3/docs/releases/m2-preview.md).
Historical Save #293 and canvas performance #286 remain tracked in M6.

## Build and package

From clean committed source on Apple silicon with Xcode 27 and build prerequisites:

```sh
scripts/build-preview.sh
python3 scripts/package-preview.py --version 0.3.0-m3 \
  --readme docs/releases/m3-preview.md --output dist/0.3.0-m3
```

The build record binds the optimized arm64 app to source, executable, Cargo lock,
Swift pins and toolchain. Packaging stages a copy, bundles the native runtime and
notices, signs ad hoc, audits every Mach-O/load path, re-extracts the actual ZIP and
checks its signature. Outputs are the application ZIP, `SHA256SUMS` and
`release-manifest.json`; final source and archive hashes belong in those generated
assets. Use a new output directory per attempt. The exact metadata/version PR's
local CI and executed Release/package checks are recorded on #687 before publication.
