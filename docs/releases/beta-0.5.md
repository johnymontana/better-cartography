# Beta 0.5 — controlled tester build

> **Not published.** This build was prepared and never released as a signed download. The first
> signed release will be [0.6.0-beta.1](0.6.0-beta.1.md). The notes below are kept as a record.

Release preparation for five to ten invited testers on Apple silicon, macOS 27 or later.
The target is October 29, 2026; the current release configuration is **0.5.0-beta.1**,
application version **0.5.0**, build **5**. Internal engineering artifacts are labelled
**INTERNAL AD-HOC — NOT NOTARIZED** and are not the trusted invited-tester release.
The final signed download and clean-Mac installation remain pending both the owner's
Apple credentials and the retained DuckDB production trust path (#71/#72). Credentials
alone do not resolve that software constraint. No notarized artifact or clean-Mac
installation is claimed here.
The [beta definition](../beta-0.5.md) and [acceptance epic #733](https://github.com/johnymontana/better-cartography/issues/733)
track the tester journey and owner acceptance.

## Chat scope

Chat defaults to the implemented v1 operations that already have controlled dispatch paths:
style and SQL properties, labels, layer/view changes, data inspection/import, terrain inspection
and supported exports. Choose **Better Cartography → Settings… (⌘,) → Chat → Chat mode**
to select **Full beta** or the narrower **Interactive preview**. Changes apply to the next
Chat request.

![Chat mode in the native Settings window](images/beta-0.5-chat-settings.png)

Full scope preserves the existing document binding, permissions, revision checks, Undo/Redo and
Stop admission controls; it does not enable the unavailable operations listed below.

Inference stays on this Mac. Model installation is optional and happens separately in
**Better Cartography → Models…**. A missing or unavailable local model is reported as such.
Check the **Engine result** and the map after an operation; generated prose alone is not a
completion receipt. Native file pickers and confirmation dialogs still require the user's decision.

![An exact export request awaiting its user's decision in native Chat](images/beta-0.5-chat-approval.png)

## Known limitations

- **Local-model requests:** full scope makes controlled operations reachable; it does not
  qualify a model's choice of action. Native checks have observed rejected label tool calls
  and a label-hide request that changed whole-layer visibility instead. Inspect the Engine
  result and canvas, use Undo for an unintended edit, and use native controls when a request
  fails. Chat now bounds discovery attempts and separates recorded action results from
  generated text, but actual System checks still failed compound edits and long explanations:
  some requests returned Apple error 4050000 before any tool call; a list-then-rename request
  only listed layers and redundantly asked for known facts; explanatory requests attempted
  an invalid edit, asked an irrelevant question or exhausted discovery without an answer.
  A direct unavailable-terrain reply and direct renames succeeded in these diagnostic checks;
  they do not qualify compound/long-form behavior. Read the recorded results and request one
  bounded action at a time. These are observed limits, not repeated model/corpus qualification.
  Factual host status separates recorded changes, unavailable work and no
  effects from generated prose. Correctly reporting a failed or unanswered request is not successful
  execution of that request or model-quality qualification.
- **Constraints:** retaining confirmed constraints across Revert, reopen and conversation
  compaction remains unfinished (#554). Common region restrictions and manual-label guards
  are enforced in controlled label/style edits (#602 / PR #724); this does not qualify every
  constraint form or persistence path. Check the actual edit and use Undo when needed.
- **Save history:** the bounded investigation (#293 / PR #739) is integrated. The historical
  Save freeze was not reproduced in its Beta checks;
  its original capture was unavailable and its cause remains unidentified (#293). Immediate
  Save, delayed Save, Undo/Redo, uncommitted SQL drafts and Save As/reopen were exercised without
  a freeze. This is a reproduce-or-rule-out disposition, not a claimed causal fix.
- **Finder copies:** the durable copy change (#537 / PR #740) is integrated.
  Opening a physically different copy gives it a durable fresh map identity
  and parent link before History is exposed; its history starts empty and importing the
  parent's history remains explicit (#537). Provenance begins when this build opens or saves
  a package; unseen older copies are not retrospectively identified. Same-volume rename/move
  and ordinary atomic Save retain identity. Cross-volume moves, unavailable volumes and
  unresolvable bookmarks can remain ambiguous and conservatively receive a new identity.
- **SQL Stop:** an external `data.database.query` can hold the document mutex while DuckDB
  executes. Stop does not yet interrupt that native query before it returns, and result-size
  bounds do not bound query execution memory (#728). Use bounded queries. A Stop request
  must not be interpreted as proof that physical work has finished.
- **Terrain:** the eight terrain jobs listed below remain unavailable to controlled Chat
  (#720). Existing native Terrain v1 controls remain the way to import DEMs and generate
  contours/derived vectors. The callable `terrain.source.describe` and
  `terrain.source_url.describe` inspections do not yet connect independent Stop to their
  native source-reading token (#721); underlying work may continue after Stop.
- **Results and cancellation:** the native bounded database result and the model's presentation
  prefix are separate limits; complete, faithful bounded delivery to the model remains #730.
  Foreign-process CLI cancellation can submit a request to the owning process (#683 / PR #723).
  Request acknowledgement and native worker settlement remain distinct: acknowledgement is
  not proof that physical work has stopped, and an already completed effect remains completed.
  Detailed History can show an unreadable-result message for some export progress records;
  check the final Engine result and the output file. A previously unknown effect still
  requires inspection before continuing; reopening does not turn it into a success.
- **Collaboration and automation:** proposal/variant UI, visual collaboration, expanded skills,
  the command bar and App Intents/Shortcuts remain post-beta (#501/#330/#508, #46/#47,
  #507/#49). Conversation retention/export/privacy hardening and policy cleanup remain
  #540/#555. Their absence is not full-agent qualification.
- **Later cartography features:** the dataset catalog is offline inspection only: Chat and
  `carto catalog` can search, describe and plan (`catalog.dataset.query`,
  `catalog.dataset.describe`, `catalog.acquisition.preview`) over descriptors bundled with
  the build, but no plan can be run, and nothing is downloaded or added (acquisition is
  #336). There is no Catalog tab yet (#52). Terrain v2 retouch, source replacement/relinking
  and automatic offline preparation are unavailable. Linked
  inputs still require their recorded paths and bytes; transfer the whole `.bcarto` package
  with managed inputs when moving a map. See [Terrain v1 moving-map guidance](m2-preview.md).

### Operations unavailable through Chat

The following is the complete static exclusion list for this beta scope: **41 operations**.
Availability, permissions and valid inputs are separate: an operation outside this list may
still be denied, need approval/input or fail for its actual document/source state. Switching
to Interactive Preview additionally restricts the offered tools.

| Reason | Operations |
|---|---|
| Conversation/diagnostics adapters pending | `agent.diagnostics.export`, `agent.history.export`, `agent.history.list`, `agent.history.remove`, `agent.retention.set` |
| Model-management Chat adapters pending; use Models… | `model.catalog.list`, `model.profile.get`, `model.profile.set`, `model.provider.list`, `model.weights.verify` |
| Model-install native callbacks unavailable to Chat; use Models… | `model.weights.add`, `model.weights.cancel`, `model.weights.import`, `model.weights.remove` |
| No controlled dispatch for eval generation or host cache/journal settings | `agent.eval_fixture.run`, `host.settings.set_job_journal_directory`, `host.settings.set_tile_cache_directory` |
| Cross-process cancellation needs a typed host adapter; use the explicit local CLI command | `job.owner.cancel` |
| Terrain jobs not admitted to controlled dispatch (#720) | `terrain.benchmark.run`, `terrain.classes.run`, `terrain.contours.run`, `terrain.layer.import`, `terrain.layer_url.import`, `terrain.mask.verify`, `terrain.pipeline.run`, `terrain.source.verify` |
| Terrain presentation/cancellation actions not admitted to controlled dispatch | `terrain.compare.toggle`, `terrain.editor.preview`, `terrain.operation.cancel`, `terrain.render.cancel`, `terrain.render.retry` |
| Internal native synchronization/render entry points; not model actions | `host.canvas.render`, `host.settings.set_package_location`, `host.terrain_authoring.close`, `host.terrain_authoring.set` |
| Terrain v2 is later scope (M3.5) | `terrain.offline.run`, `terrain.retouch.apply`, `terrain.retouch.remove`, `terrain.source.set`, `terrain.source_conflict.list`, `terrain.source_link.set` |

This list combines the [capability manifest](../../schemas/capabilities.json), the controlled
engine's [action/job admission lists](../../engine/crates/carto-session/src/agent_control.rs)
and the actual [native router](../../app/Packages/CartoAgent/Sources/CartoAgent/Host/NativeHostRouter.swift)/[document callbacks](../../app/Sources/Document/DocumentNativeHostAdapter.swift).
Native document Open, Save and New/replace paths are included when their supported host
callback exists; a `host-only` manifest entry alone does not make a Chat operation available.

## Installing a verified production candidate

These steps apply only after its release manifest reports production signing and
accepted notarization, and the owner has qualified the final downloaded artifact.

1. Download the explicitly named DMG, ZIP, release manifest and `SHA256SUMS`. Check the downloaded bytes
   with `shasum -a 256 --check SHA256SUMS` in the directory containing all listed
   assets (DMG, ZIP and release manifest).
2. Open the DMG. Drag **Better Cartography.app** onto its **Applications** link.
3. Eject the DMG, then open Better Cartography from Applications. Do not launch
   from the read-only image. Normal Gatekeeper approval must suffice.
4. In Welcome, choose **Open Sample**, then use File → Export for the first PNG.
   Window → Welcome reopens the introduction. Save map edits with File → Save.
5. Installing an on-device model is optional. Models are downloaded only through
   the explicit Models workflow; inference remains local. A prepared offline
   installation needs its verified model already installed.

The ZIP contains the same app as the DMG and is retained as a signed app archive.
Automatic updating and an appcast are not part of this beta.

## Building and packaging

Welcome/sample (#76 / PR #738) and the bounded Save investigation (#293 / PR #739)
are integrated, together with Finder-copy identity (#537 / PR #740) and bounded Chat
behavior (#682 / PR #741). Build from current main with the release preparation change.
The packager refuses an app without the bundled sample. Internal artifact checks do not
qualify the production trust path or the remaining human and hardware steps below.

Commit source before building. Run `scripts/build-preview.sh` for a fresh Release
arm64 build and its source/executable/lockfile receipt. A completed curated native
prefix and pinned upstream notice cache may be reused read-only:

```sh
scripts/build-preview.sh --native-prefix /path/to/completed/preview/install \
  --notice-cache /path/to/completed/preview/license-sources --offline-notices
python3 scripts/package-beta.py --mode internal --output dist/0.5.0-beta.1-internal \
  --native-prefix /path/to/completed/preview/install \
  --native-archives /path/to/completed/preview \
  --notice-cache /path/to/completed/preview/license-sources \
  --spatial-extension /path/to/duckdb-1.5.6/extensions/spatial.duckdb_extension
```

The packager checks the clean source, Release build receipt, lockfiles, native
closure, notices and exact official spatial bytes. It creates the ZIP and DMG in
private staging, extracts the ZIP, mounts the actual DMG read-only, and rechecks
their app contents before promoting a new output directory. Existing output
directories are refused. Failures preserve diagnostic logs, never partial assets.
No live Cargo/Xcode build directory is copied or shared.

The owner-prepared production command additionally takes explicit
`--identity 'Developer ID Application: …' --team-id TEAMID --keychain-profile PROFILE`.
It never creates credentials or accepts passwords/private keys as command arguments.
It first requires the unchanged spatial payload to pass Apple verification and
the host's Team ID requirement; **the current pinned payload fails this check**.
There is no bypass flag and the payload is never re-signed.

The [DuckDB 1.5.6 verifier](https://github.com/duckdb/duckdb/blob/v1.5.6/src/main/extension/extension_load.cpp#L297-L311)
authenticates all bytes except its final signature, including Mach-O signing data.
[Apple's signing guidance](https://developer.apple.com/library/archive/technotes/tn2206/_index.html)
explains why signing changes an executable and appended data fails validation.

After an approved trust path exists, the production workflow signs nested code in
dependency/containment order and the app last, with secure timestamps. It requires
accepted app and DMG notarization, retrieves the logs, staples/validates tickets,
assesses the results and verifies the mounted image before promotion. Its empty
release entitlement set grants no debugging, library-validation, DYLD, JIT or
unsigned-memory exception. Swift, native dependencies and MLX/Metal must qualify
with those protections intact. Actual production inference/import remains pending.

## Pending release and qualification steps

- **Signing and distribution (#73):** internal ZIP/DMG packaging and reusable signing/notary
  scripts do not establish a trusted tester release. The exact official DuckDB spatial
  payload passes its pinned checksum but fails Apple code validation; its authenticated bytes
  include the embedded Mach-O signature, so replacing that signature breaks DuckDB trust.
  The production workflow refuses it unchanged, without a library-validation or unsigned-extension
  bypass. The retained production dependency/trust path (#71/#72) and the owner's
  Developer ID certificate/notarization credentials are separate pending steps. Accepted
  notarization, stapling, production hardened-runtime inference/import and clean-Mac install
  without a Gatekeeper override remain pending. These notes do not authorize an override.
- **Tester journey (#733):** another person must complete the bundled sample and Tetons
  workflows, attach screenshots and provide owner acceptance. Welcome/sample, Save and
  Finder-copy checks and bounded conversation smoke tests do not establish tester delivery,
  production installation, human/cartographer review or repeated model qualification.
- **Hardware/model qualification:** actual 16 GB Apple silicon qualification (#509) remains
  unmet. Forced memory policies on a larger Mac do not qualify that hardware. Frozen
  three-run/100-task corpus, performance, integrity, visual/skills and accessibility
  qualification remain later work (#511/#48/#510/#46/#47/#402). No model-quality or
  other-Mac performance guarantee follows from exposing full scope.

Record unavailable hardware, credentials and human steps as pending; they do not block an
implementation pull request. Beta acceptance and the final shipped artifact remain the owner's.
Feedback goes to [the beta triage issue #731](https://github.com/johnymontana/better-cartography/issues/731).
