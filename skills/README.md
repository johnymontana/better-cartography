# Bundled product skills

[The catalog](catalog.json) is the ordered allowlist of cartography playbooks
shipped with Better Cartography and its headless runner. It covers projection
selection, styles and labels, thematic palettes, raster and SVG export, catalog proposals and page setup.
The assistant's `read_skill` tool accepts only a catalog ID. It cannot resolve a
path, load a plugin, follow an include, fetch from the network or search outside
the product's fixed resource directory.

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
