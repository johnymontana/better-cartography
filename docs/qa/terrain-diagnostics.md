# Terrain diagnostic readability — #426

This is the native handoff for [#426](https://github.com/johnymontana/better-cartography/issues/426)
and the diagnostics gate in [#36](https://github.com/johnymontana/better-cartography/issues/36).
It does not establish the #313 terrain canvas/export gate. Build, local CI and native
outcomes must be recorded separately; the steps below are not claimed as passed.

## Start state

Use the exact locally validated app staged by the coordinator at the existing M2 QA
identity. Do not create a new bundle identity or replace a running app. Preserve the
user's unrelated documents. Record app commit, macOS version, fixture hashes, window
size and screenshots with the results.

The #313 native handoff provides these disposable packages:

- `/tmp/m2-426-native/missing-lake-reference.bcarto`: fresh missing terrain vector
  reference, with an **independent valid** `QA · Lake mask 60 m` repair preset.
- `/tmp/m2-313-native/lake-mask.bcarto`: valid control, with the same source/grid/assets.

Do not use the original `missing-lake-reference.bcarto` to test repair: its first recipe
aliased the preset and terrain pipeline before changing the missing reference. That
fixture defect is documented in `/tmp/m2-313-native/qa.md`; it is not a product failure.
The successful #313 run already repaired its working copy
`missing-lake-reference-repair.bcarto`. The #426 preparation clones that package and
restores its captured `broken-repair-before.json` only in the fresh copy above.
`/tmp/m2-426-native/prepare_fixture.py` verifies the broken live reference, valid
repair preset and unchanged original bytes; `missing-fixture-provenance.json` records
the inputs and hashes. Do not assume a package remains broken after a prior QA run.
Work on new copies and record their before/after hashes, never modify the originals.

## Native checks

1. Open the missing-reference copy. Select **Mattertal — lake mask + 60 m feather**.
   At the sidebar's supported minimum width, read the complete diagnostic using the
   normal inspector scroll. The prefix, missing-layer identifier and **“restore it or
   choose another source”** must all be reachable; no ellipsis or horizontal clipping.
2. Click **Terrain Settings…**. At its default width, verify that the entire warning
   wraps across lines, including the repair instruction. Select/copy the text and compare
   it with the engine diagnostic. Record a screenshot showing the actual visible text;
   accessibility inspection alone does not establish readability.
3. Navigate with the keyboard. Confirm the full text is available to accessibility,
   including when scrolling is needed. Repeated accessibility reads must not recurse or
   crash (#299). **Cancel**, **Done**, the scale control and preset controls stay visible
   and usable. Escape dismisses normally.
4. Apply **QA · Lake mask 60 m** from the independent repair preset. Confirm the warning
   disappears in both Settings and the sidebar. Done → Undo restores the missing reference
   and warning; Redo repairs both. This checks rendering of current engine diagnostics,
   not a new source refresh behavior.
5. Undo back to the missing reference, Save As a new QA package, close and reopen it.
   Confirm that the complete warning remains readable. Apply the repair again, Save,
   close and reopen; confirm the warning stays absent. Compare terrain/source/grid and
   managed asset hashes with the corresponding pre-close state; no unrelated model
   changes are expected.
6. Open the valid control. Confirm that no empty diagnostic region consumes space in
   Settings or the sidebar, and ordinary scale/preset controls remain in their normal flow.
7. Click **Verify Sources** in the valid control. After the asynchronous success message
   appears, inspect the whole sheet: its title, padding, scale/preset controls and footer
   must remain visible. Repeat with the missing-file fixture below to check the failure
   status. Inspect again after the resize settles; an accessible control outside the
   visible sheet does not pass. This catches the dynamic ideal-height mismatch found
   during the first #426 native run.

## Long lists and long identifiers

Prepare a separate disposable stress fixture from the **valid** control (not from the
user's document). This recipe refuses to overwrite an existing destination, preserves
all source metadata and the current output, and adds 24 unused mask nodes. The shared
summary reports structural mask diagnostics even for unused nodes.

```sh
python3 - <<'PYTHON'
import hashlib, json, pathlib, subprocess, uuid
source = pathlib.Path('/tmp/m2-313-native/lake-mask.bcarto')
folder = pathlib.Path('/tmp/m2-426-native')
target = folder / 'many-diagnostics.bcarto'
folder.mkdir(exist_ok=True)
if target.exists():
    raise SystemExit(f'Refusing to overwrite {target}')
def inventory(root):
    result = {}
    for path in sorted(root.rglob('*')):
        if path.is_file():
            digest = hashlib.sha256()
            with path.open('rb') as stream:
                for chunk in iter(lambda: stream.read(65536), b''):
                    digest.update(chunk)
            result[str(path.relative_to(root))] = digest.hexdigest()
    return result
before = inventory(source)
subprocess.run(['/bin/cp', '-cR', str(source), str(target)], check=True)
project = json.loads((target / 'project.json').read_text())
terrain = next(layer for layer in project['layers'] if layer['type'] == 'terrain')
for i in range(24):
    node = str(uuid.uuid5(uuid.NAMESPACE_URL, f'm2-426-node-{i}'))
    missing = str(uuid.uuid5(uuid.NAMESPACE_URL, f'm2-426-layer-{i}'))
    assert all(item['id'] != node for item in terrain['document']['pipeline']['nodes'])
    terrain['document']['pipeline']['nodes'].append({
        'id': node, 'enabled': True, 'bypass': None,
        'operation': {'type': 'vector_mask_v1', 'layer': missing, 'filter': None}
    })
(target / 'project.json').write_text(json.dumps(project, indent=2, allow_nan=False) + '\n')
assert inventory(source) == before
(folder / 'fixture-hashes.json').write_text(json.dumps({
    'source': str(source), 'source_files': before,
    'stress': str(target), 'stress_files': inventory(target),
    'terrain_layer': terrain['id']
}, indent=2) + '\n')
print(terrain['id'])
PYTHON
"$CARTO" terrain project /tmp/m2-426-native/many-diagnostics.bcarto validate c90d7e7e-d31e-4f25-8cab-db4eda18f056
"$CARTO" terrain project /tmp/m2-426-native/many-diagnostics.bcarto masks c90d7e7e-d31e-4f25-8cab-db4eda18f056
```

Use the exact validated CLI supplied by the coordinator as `CARTO`. Capture both commands'
output and exit code: structural validation must succeed, and metadata must list all 24
missing references. Root executed this recipe with the #428 candidate CLI: both the
single-warning and 24-warning fixtures passed structural validation; metadata reported
exactly 1 and 24 missing references. Project bytes were unchanged. The command outputs
and CLI hash are retained in `/tmp/m2-426-native/cli-fixture-checks.json`. Native layout
and interaction checks remain pending; these CLI checks do not establish readability.

Open the stress fixture and repeat steps 1–3. Settings must cap the diagnostic list height
and scroll to the final message; its action buttons and form remain outside that scroll.
The sidebar must use its existing inspector scroll rather than nesting another scroll
region. Resize the main window narrower and shorter within its supported minimum size;
all text remains reachable without overlapping controls. Include a screenshot of both
the first and last warning. Duplicate message text must not disappear because of reused
SwiftUI item identity.

For a long path, use a separate linked-source package whose missing file lives under a
long directory name, then click **Verify Sources**. If the engine includes that path in
its response, the status uses the same wrapping and bounded-height presentation. Do not
expose credentials or alter the error meaning to manufacture the test. Record the actual
returned message, and similarly check a real failed Settings action if available.

## Pass record

Record visible multiline text, full accessible text, scrolling, keyboard behavior,
repair/Undo/Redo and Save/reopen separately. Include precise failures or remaining
unexecuted cases. No new automated test merely asserts SwiftUI modifiers: the original
failure already had correct accessible text and requires an actual layout check.
