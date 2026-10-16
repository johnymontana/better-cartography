# Beta 0.5 — controlled tester build

Release preparation for five to ten invited testers on Apple silicon, macOS 27 or later.
The target is October 29, 2026. The signed download, final build identity and installation
instructions are pending #73; no notarized artifact or clean-Mac installation is claimed here.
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
- **Constraints:** retaining confirmed constraints across Revert, reopen and conversation
  compaction remains unfinished (#554). Full-scope label/style edits do not yet enforce all
  `preserve_manual_labels` and `restrict_region` constraints (#602); a stored constraint is
  not a guarantee that an edit will respect it. Interactive Preview retains its refusal of
  mutations when unfinished constraints are active. Review label/style changes and use Undo
  when needed; manual label overrides can still be replaced or removed by an explicit edit.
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
  Foreign-process CLI cancellation is unavailable (#683). Cancellation acknowledgement and
  native worker settlement are distinct, and an already completed effect remains completed.
  Detailed History can show an unreadable-result message for some export progress records;
  check the final Engine result and the output file. A previously unknown effect still
  requires inspection before continuing; reopening does not turn it into a success.
- **Collaboration and automation:** proposal/variant UI, visual collaboration, expanded skills,
  the command bar and App Intents/Shortcuts remain post-beta (#501/#330/#508, #46/#47,
  #507/#49). Conversation retention/export/privacy hardening and policy cleanup remain
  #540/#555. Their absence is not full-agent qualification.
- **Later cartography features:** dataset catalog/provider workflows and Terrain v2 retouch,
  source replacement/relinking and automatic offline preparation are unavailable. Linked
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
| Terrain jobs not admitted to controlled dispatch (#720) | `terrain.benchmark.run`, `terrain.classes.run`, `terrain.contours.run`, `terrain.layer.import`, `terrain.layer_url.import`, `terrain.mask.verify`, `terrain.pipeline.run`, `terrain.source.verify` |
| Terrain presentation/cancellation actions not admitted to controlled dispatch | `terrain.compare.toggle`, `terrain.editor.preview`, `terrain.operation.cancel`, `terrain.render.cancel`, `terrain.render.retry` |
| Internal native synchronization/render entry points; not model actions | `host.canvas.render`, `host.settings.set_package_location`, `host.terrain_authoring.close`, `host.terrain_authoring.set` |
| Dataset catalog is later scope (M4) | `data.catalog.query` |
| Terrain v2 is later scope (M3.5) | `terrain.offline.run`, `terrain.retouch.apply`, `terrain.retouch.remove`, `terrain.source.set`, `terrain.source_conflict.list`, `terrain.source_link.set` |

This list combines the [capability manifest](../../schemas/capabilities.json), the controlled
engine's [action/job admission lists](../../engine/crates/carto-session/src/agent_control.rs)
and the actual [native router](../../app/Packages/CartoAgent/Sources/CartoAgent/Host/NativeHostRouter.swift)/[document callbacks](../../app/Sources/Document/DocumentNativeHostAdapter.swift).
Native document Open, Save and New/replace paths are included when their supported host
callback exists; a `host-only` manifest entry alone does not make a Chat operation available.

## Pending release and qualification steps

- **Signing and distribution (#73):** signing/notarization scripts and DMG preparation are
  engineering work; the owner must supply the Developer ID certificate and notarization
  credentials. Signed artifact production and a clean-Mac install without a Gatekeeper
  override remain pending. These notes do not authorize an override.
- **Tester journey (#733):** another person must complete the bundled sample and Tetons
  workflows, attach screenshots and provide owner acceptance. Welcome/sample work (#76),
  Save-hang disposition (#293), Finder-copy identity (#537) and bounded conversation
  behavior (#682) retain their beta tracking until completed. No tester delivery or
  human/cartographer review is claimed by these notes.
- **Hardware/model qualification:** actual 16 GB Apple silicon qualification (#509) remains
  unmet. Forced memory policies on a larger Mac do not qualify that hardware. Frozen
  three-run/100-task corpus, performance, integrity, visual/skills and accessibility
  qualification remain later work (#511/#48/#510/#46/#47/#402). No model-quality or
  other-Mac performance guarantee follows from exposing full scope.

Record unavailable hardware, credentials and human steps as pending; they do not block an
implementation pull request. Beta acceptance and the final shipped artifact remain the owner's.
Feedback goes to [the beta triage issue #731](https://github.com/johnymontana/better-cartography/issues/731).
