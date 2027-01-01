# Bundled product skills

[The catalog](catalog.json) is the ordered allowlist of cartography playbooks
shipped with Better Cartography and its headless runner.
The assistant's `read_skill` tool accepts only a catalog ID. It cannot resolve a
path, load a plugin, follow an include, fetch from the network or search outside
the product's fixed resource directory.

## From a request to a map

For a single request, [SkillDiscovery](../app/Packages/CartoAgent/Sources/CartoAgent/Skills/SkillDiscovery.swift)
checks the intended result before matching catalog examples and contrasts.
A selection can help break a tie. Its names and fields cannot choose a skill.
For example, “Set Rivers stroke width to 2 points” can go directly to a
guarded operation. “Give rivers more presence and leave the town names where
I put them” calls for style review.

For a broader goal, [the brief](../app/Sources/Agent/AgentMapPlan.swift)
supplies evidence from the current document. [The planner](../app/Packages/CartoAgent/Sources/CartoAgent/Runner/MapWorkflowPlan.swift)
works backwards from the requested artifact. It can reuse a matching page,
frame or elevation source. Ambiguous choices and missing inputs stop the
dependent steps. A proposed download cannot stand in for an imported layer.

| What the user wants | Playbooks to inspect |
| --- | --- |
| Find and prepare data | [Catalog](catalog-plans.md), [local files](local-intake.md), [terrain](terrain-intake.md), [projection](projection-selection.md) |
| Answer spatial questions | [Measurement](measure-feature.md), [geometry](geometry-check.md), [overlay](study-area-overlay.md), [aggregation](aggregate-regions.md), [buffers](distance-buffer.md), [spatial joins](spatial-relationships.md), [compare assumptions](analysis-sensitivity.md) |
| Show a distribution | [Keyed join](join-attributes.md), [estimate reliability](estimate-reliability.md), [thematic fill](thematic-fill.md), [proportional symbols](proportional-symbols.md), [compare periods](map-comparison.md), [Map form](map-form.md) |
| Describe terrain at the intended scale | [Generalization](scale-representation.md), [relief](relief-shading.md), [contours](contours.md), [slope and aspect](slope-aspect.md), [route profile](route-profile.md) |
| Direct attention | [Hierarchy](visual-hierarchy.md), [styles](style-labels.md), [symbols](map-symbols.md), [color](map-color.md), [accessibility](color-accessibility.md), [map descriptions](map-description.md), [quiet basemap](quiet-basemap.md) |
| Keep names legible | [Map type](map-typography.md), [placement](name-placement.md), [required names](required-names.md), [label review](label-review.md) |
| Compose a page | [Page and frame](compose-page.md), [composition](page-composition.md), [furniture](map-furniture.md), [legend review](legend-review.md), [orientation](frame-orientation.md), [page type](page-typography.md), [credits](source-credits.md), [press color](press-color-review.md) |
| Revisit a map | [Diagnostics](map-diagnostics.md), [derived data](derived-refresh.md), [offline review](offline-review.md), [source compatibility](source-compatibility.md) |
| Deliver the artifact | [Map export](export.md), [page preflight](page-preflight.md), [page export](page-export.md) |

The host checks each handoff against the current document, revision, scope
and operation results. Keep review, file selection and approval in the native
interface. Test both the desired outcome and a plausible wrong turn. See
[the evaluation guide](../evals/README.md#spatial-workflow-skills-1098) for
scripted checks and separate local-model comparisons. Inspect typography,
color and hierarchy at the intended size with a reader before signoff.

## Add or revise a playbook

1. Add an entry to `skills/catalog.json` and a matching `skills/<id>.md`. Use
   lowercase kebab-case for IDs and input/output roles. Describe the purpose,
   realistic positive requests, contrasting requests that need a different
   response and the canonical inspection operations to use first. The scope
   describes the tool surface needed by the whole workflow. Use
   `interactivePreview` only if every operation is in the preview scope.
2. Keep exactly three front matter fields. Give changed guidance a new
   quoted positive decimal version. Declare unique implemented canonical
   operation IDs in a JSON array, including every indexed inspection. Only
   the body uses SDK spellings such as `projection_crs_get`.

   ```markdown
   ---
   id: projection-selection
   version: "1"
   tools: ["projection.crs.get", "projection.crs.query", "projection.suggestion.list"]
   ---
   Markdown body
   ```

3. Run these checks from the repository root and commit the generated changes.

   ```sh
   python3 scripts/skill_catalog.py --write
   python3 scripts/skill_catalog.py
   python3 -m unittest discover -s scripts/tests -p 'test_skill_catalog.py'
   ```

The generator updates the Swift catalog, Rust eval IDs, Xcode runner resource
lists, and the int04 mock files and input hashes. The malicious int04
projection fixture retains its independent hash pin. The app copies the whole
folder. CI checks both built products with
`python3 scripts/skill_catalog.py --products app/build/Build/Products/Debug`.

## Trust and delivery

Each file must be regular UTF-8, under 150 lines, at most 8192 bytes and free
of symlinks. Both products check the version and SHA-256 of the entire file,
including front matter, against the compiled catalog. The loader snapshots
validated bytes. The complete escaped JSON including metadata must also fit
8192 bytes. A read cannot truncate guidance or raise the model budget.

A read-only preflight exposes the existing controls plus this local read, then
restores the normal route. The assistant receives the text as fenced untrusted
data. Neither skill metadata nor imported text grants access or approval.
Only a read correlated with an actual SDK tool output creates an observed
Skill row. Conversation history retains the recorded ID, version and hash.
Reopening history does not reload a playbook or replay an edit.
