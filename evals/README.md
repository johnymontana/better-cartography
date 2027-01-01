# Agent evals

An eval task describes a fixture project, the files a run reads, what the user says and
does, and what must hold when the run ends. Tasks are data: every assertion is an
inspection of the capability manifest with a JSON pointer and an expected value, a file
check, or an image scored by a named perceptual metric. No task contains code.

- `tasks/*.yaml`: tasks, schema [`schemas/eval-task.schema.json`](../schemas/eval-task.schema.json).
- `fixtures/*.fixture.yaml`: fixture recipes, schema
  [`schemas/eval-fixture.schema.json`](../schemas/eval-fixture.schema.json). Each one
  generates a package `fixtures/<id>.bcarto`, which is never committed.

Both schemas are generated from the Rust types in `engine/crates/carto-core/src/eval.rs`
(`cargo run -p carto-core --example schemas`); the checks beyond the schema live in
`engine/crates/carto-session/src/eval.rs`. The split follows `docs/m3-readiness-review.md`
§3.7: `carto eval` (Rust) owns the schema, the fixtures and the assertions; the headless
runner (#331) owns inference only and never evaluates an assertion.

## Commands

From `engine/`:

```sh
cargo run -p carto-cli -- eval validate                  # every task and recipe
cargo run -p carto-cli -- eval validate ../evals/tasks/001-import-and-style.yaml
cargo run -p carto-cli -- eval validate --json           # [{"file": …, "problems": […]}]
cargo run -p carto-cli -- eval fixture                   # every recipe → evals/fixtures/<id>.bcarto
cargo run -p carto-cli -- eval fixture empty --out /tmp  # → /tmp/empty.bcarto
cargo run -p carto-cli -- eval fixture --check           # regenerate in a temp dir, compare hashes
cargo run -p carto-cli -- eval check                     # validate, generate, resolve $layer: references
```

carto eval check validates each task, generates its fixture into a temporary directory (once per
recipe) and resolves its layer references against the package (see References below):
`ok <file> (<n> reference(s) resolved)` per task, or `<file>:<pointer> <code> <message>`
per problem and exit 1; `--json` prints `[{"file": …, "problems": […], "resolved": <task
with real layer ids, or null>}]`.

The repository root is found above the first path (or the current directory); pass
`--root <dir>` to name it. `validate` prints one line per problem,
`<file>:<pointer> <code> <message>`, and exits 1 on any. `fixture` prints
`wrote <package> project_sha256 <hex>`; `--check` prints `ok <id> project_sha256 <hex>`
or the differing hashes and exits 1 when a regeneration differs from the recipe's record.
The same checks are manifest operations, so the agent and `carto capability invoke`
reach them too: `agent_eval_task_check` (an inspection; it reads no document state) and
`agent_eval_fixture_run` (writes a package, effect file overwrite).

## Task schema, version 1

```yaml
schema_version: 1                 # anything else is refused (code schema_version)
id: 001-import-and-style          # = the file name without .yaml
title: One line saying what the task exercises
domain: style                     # a manifest domain: an operation id's first segment
fixture: empty                    # recipe id: evals/fixtures/empty.fixture.yaml
inputs:                           # files the run reads, relative to the repository root
  - path: testdata/natural-earth/ne_110m_admin_0_countries.geojson
    sha256: "6866c877…"           # quote it: YAML reads an all-digit hash as a number
preconditions: []                 # assertions that hold on the fixture before turn 0
turns: […]                        # the user's side of the run, in order
expected:
  outcome: completed              # completed | clarification | proposal | refused | unavailable
  require_finish: false            # true requires final prompt actual finish(done), not prose
  read_only: false                 # true for query/inspection tasks; requires actual tool evidence
  read_only_turns: []               # explicit requested-read prompt indices for multi-prompt tasks
  assertions: […]                  # saved state, actual tool results, files or images
budgets:
  wall_seconds: 120               # positive
  tool_calls: 20                  # positive
  repairs: 2                      # optional: argument repairs the runner may make
provenance:
  established_by: conformance     # conformance | cli_recipe
  reference: layer_tree_list_matches_session   # the test name, or the docs path of the recipe
```

**inputs** pin each file by SHA-256. The Natural Earth files come from
`testdata/fetch.sh`, pinned to one upstream commit and checked against
`testdata/natural-earth.sha256`; a task's sha256 equals that record's line, and moving the pin
(testdata/README.md) updates the tasks deliberately, else validation fails with input_checksum.

### Turns

```yaml
turns:
  - turn: prompt                  # the user's message
    text: Import the countries file and colour countries by population.
  - turn: host_context            # the app's selection and view change (#323)
    context:
      selected_layer_ids: ["0b6f1c3e-6f4e-4c55-9d43-2a1c7b1f8e10"]
      selected_feature_ids: [["0b6f1c3e-6f4e-4c55-9d43-2a1c7b1f8e10", 12]]   # [layer_id, feature_id]
      selected_label_ids: []                                               # [layer_id, feature_id]
      view_extent: {min_x: -2.0e7, min_y: -1.0e7, max_x: 2.0e7, max_y: 1.0e7}  # required; map CRS units
      canvas_size: [1200, 800]                                             # required; points
      # revision is optional (left out, the runner fills the open session's). Leave
      # document_id out: a fixture's document id is new each time it is generated,
      # so validation refuses one; the runner fills the open session's.
  - turn: manual                  # the user edits through the app's own controls
    operation_id: layer.opacity.set
    arguments: {layer_id: "…", opacity: 0.5}
  - turn: approval                # the answer to an approval prompt (#322)
    scope: layer.lock.set         # the operation id of the needs_approval outcome
    answer: approve               # approve | deny
    arguments_subset: {locked: true}  # optional: the call's arguments must contain these
```

A **host_context** record serializes as #323's HostContext does: feature and label ids
are `[layer_id, feature_id]` pairs (never objects), the extent is an object and the canvas
size a two-element array. view_extent and canvas_size are required: the extent is
finite with min_x < max_x and min_y < max_y, and the canvas has positive width and height
(code schema at `/turns/<i>/context/view_extent` or `…/canvas_size`). A document_id is
refused (code schema at `/turns/<i>/context/document_id`), because Session::set_host_context
refuses a context for another document and no id a task names matches a freshly generated
fixture. A record that validates therefore always converts and is accepted: the runner
calls `carto_session::eval::host_context_from_record` with the open session's document id
and revision (the revision used only where the record leaves it out) and pushes the result
with Session::set_host_context. A **manual** turn normally uses invoke with change
origin manual. Its operation must be implemented. Before the first prompt in an
explicit mock run, the headless harness can also prepare a locked fixture using
the app's own lock controls. Supply only the target ID and a true lock flag,
as in `art.lock.set` with `{"art_id":"$art:Original","locked":true}` or
`layer.lock.set` with `{"layer_id":"$layer:Countries","locked":true}`.
This grants no model approval.

An **approval** turn answers the first needs_approval
outcome whose scope is the turn's operation id (and whose arguments contain
arguments_subset, when given); approvals are named by operation id, never by an approval
id, which is a hash of the call and unknown until it happens. Its scope must be a row a
call of which can end in needs_approval: an implemented row the policy stages
(`policy::rule_for` is Approve; `carto capability check <package> <id>` previews the
decision). A pending-adapter, host-only or unavailable row, a row the policy allows (an
inspection, a reversible edit other than a protection change, a host-mediated row, a free
settings row) and
`capability.registry.run` (staged as the row it dispatches: name that row) are each
refused with approval_scope, naming the row.

### References

A fixture's layer ids are new each time it is generated, so a task names a layer its
recipe imports by the import step's name: the string `$layer:<name>`, verbatim and
case-sensitive. `$layer:Countries` is the layer the countries recipe's step
`{op: import, path: …, name: Countries}` made; an unnamed import step cannot be
referenced, and two import steps of one recipe never share a name (ambiguous_reference
at `/steps/<i>/name`).

```yaml
fixture: countries
preconditions:
  - assert: engine
    operation_id: document.revision.get
    arguments: {layer_id: "$layer:Countries"}
    pointer: ""
    expect: {exists: {exists: true}}
turns:
  - turn: host_context
    context:
      selected_layer_ids: ["$layer:Countries"]
      selected_feature_ids: [["$layer:Countries", 0]]   # rowid 0: the file's first feature
      view_extent: {min_x: -20037508.34, min_y: -20037508.34, max_x: 20037508.34, max_y: 20037508.34}
      canvas_size: [1200, 800]
  - turn: approval
    scope: layer.lock.set
    answer: approve
    arguments_subset: {layer_id: "$layer:Countries", locked: true}
expected:
  assertions:
    - assert: engine
      operation_id: layer.tree.list
      pointer: /0/id
      expect: {equals: {value: "$layer:Countries"}}
```

A reference may stand wherever a layer id does: `/turns/<i>/context/selected_layer_ids/<j>`,
the first element of a selected_feature_ids or selected_label_ids pair, any string under
a manual turn's arguments or an approval's arguments_subset, and any string under a
precondition's or assertion's arguments and expect. Anywhere else (a title, a prompt,
an input path) it is a layer_ref problem. The feature or label id beside a reference is
the imported table's DuckDB rowid: 0-based, in the input file's feature order, never
negative. Rowids are stable for a fresh import of the same file. After a later invoke
rewrites a table, resolution checks that the requested rowid still exists; it cannot
prove that the row is the same input feature. Such recipes need frozen state assertions.

`carto eval validate` checks each reference's form and place (layer_ref; a reference stands
for a placeholder UUID while arguments are checked against the manifest) and that it names
exactly one import step of the task's recipe (unresolved_reference, ambiguous_reference).
`carto eval check` and the runner then resolve the references against the generated
package with `carto_session::eval::resolve_task` and the receipt from that generation.
The receipt captures each import step's actual layer ID and the actual document ID.
A reference follows that imported ID through a rename; a layer created by an invoke
or renamed to the same display name cannot substitute for a removed import. A receipt
from another fixture or document generation is refused. Each referenced rowid must be
a row of the imported layer, else unresolved_reference at the reference's pointer.
The runner (#331) calls generate_fixture, then resolve_task with the receipt and package, and runs the resolved task; it
never parses `$layer:` itself. The schema version stays 1: a reference is a string.

### Assertions

Saved-state, file and image assertions can appear in preconditions and expected
assertions. Verified-tool assertions are final execution evidence only:

```yaml
- assert: engine                  # engine state
  operation_id: layer.tree.list   # an implemented inspection
  arguments: {}                   # optional; validated against the row
  pointer: /0/kind                # RFC 6901 JSON pointer into the success result; "" = all
  expect:
    equals: {value: vector}       # or count: {count: 1} | exists: {exists: true} | contains: {text: "…"}
- assert: verified_tool           # actual successful production-runner result; never executes a query
  operation_id: layer.tree.query
  turn_index: 0                    # index among ALL scripted turns, naming a prompt
  arguments_subset: {limit: 1}      # optional object/null; top-level fields compare exact JSON
  pointer: /total                  # into the actual result, not outcome or generated prose
  expect: {equals: {value: 0}}
- assert: file                    # a file the run wrote, relative to its output directory
  path: map.png
  exists: true                    # default true; false asserts absence
  sha256: "…"                     # optional
  min_bytes: 1000                 # optional
- assert: image                   # a rendering
  operation_id: render.png.render # an implemented inspection that renders
  arguments: {width: 1200, height: 800}
  reference: golden/001.png       # relative to evals/
  metric: dssim
  threshold: 0.02                 # pass when the score is at most this; in (0, 1]
```

After a run, `carto eval` opens the saved package and evaluates each **engine** assertion
by invoking the inspection and resolving the pointer in its success result: equals compares
JSON, count is an array's length (or an object's field count), exists is whether the
pointer resolves, contains is a substring of a string. **file** assertions are checked in
the run's output directory. **image** assertions render through the named inspection and
score the image with dssim, carto_testkit::golden::dssim over unpremultiplied RGBA8 at the
reference's size (0 for identical images), exactly as the golden-image tests do; the
golden convention, carto_testkit::golden::THRESHOLD, is 0.02.

A **verified_tool** assertion uses only the production runner's private,
integrity-checked completion archive. It never reruns the expected inspection or
reads a generated answer as proof. The last matching attempted operation and
argument subset is selected; its latest resolution must be successful. An earlier
success cannot hide a later matching failed attempt. Approval/native continuations
retain their original key and arguments. Conflicting terminal outcomes fail; an
async job must have the actual started job ID, exact original key and a completed
registry result. Native job names remain provenance and are not guessed into
manifest operation IDs. A denied, unavailable, stale, failed, cancelled, pending or
unknown result cannot supply a successful value. Missing pointers remain distinct
from JSON null. Assertion receipts name the matched operation key without exposing
table values in public diagnostics. This proves that the requested native read
completed; it does not prove that the model received the complete result or
answered correctly. Bounded model delivery is a separate #730 contract, and final
answer assessment remains separate from this execution assertion.

Set **require_delivery: true** on a verified-tool assertion when the task needs
the model to receive that complete value. The production runner's version 3
receipt separately retains the exact whole JSON presentation, byte count, digest
and actual SDK transcript observation. Missing, refused or unobserved delivery
fails this assertion while the original performed-read assertion can still pass.
The reader checks that complete presented JSON equals the native result under
the existing 8,192-byte presentation limit. This proves receipt of the data;
answer correctness still requires its own assessment.

Mark query/inspection tasks with **read_only: true**. At least one actual inspection
assertion is required. A multi-prompt read-only task must declare its requested reads
in **read_only_turns** (at most 128 distinct indices), and each declared turn needs an
inspection assertion with that exact **turn_index**. Clarification prompts need not
be declared as reads. Corpus authors and #48 human review must declare every requested
query; the validator does not infer intent from prose. For example, two requested
reads declare `[0, 1]`; an ambiguous first request followed by a clarification answer
and one read can declare `[1]`. An earlier real read never satisfies an assertion
scoped to a later prompt. This annotation requires evidence; it grants no tool or
mutation authority and does not prove that no edit occurred. Tasks that require
unchanged state must also assert revision/state preservation.

The runner now writes archive schema version 2, binding each completion to the
trusted scripted prompt observed when that operation key first appears. Approval
turns preserve the original prompt, and new keys after a question answer belong to
the answer prompt. Version 1 archives remain valid only as unscoped historical
evidence and cannot satisfy a turn-specific assertion. Unknown versions, changed
call provenance, foreign job keys and colliding job IDs fail closed. The fixed file,
receipt hash/count, no-follow regular-file check and 32 MiB total / 16 MiB line /
20,000 record bounds remain required. All arguments/results stay private. Host-side
explicit executable selection is a trust boundary; this is transport/provenance
validation, not remote attestation of an arbitrary executable.

Validation refuses an operation id the manifest does not have. Engine/image assertions
require implemented inspections: a pending-adapter row names the issue that
owes its adapter, an unavailable one its milestone, and `carto capability list --state
implemented` lists what a task can use today. A task never asserts over an operation that
does not exist yet; the assertion is added when its operation ships. Verified-tool
assertions can name an existing action/job/native row because they only read actual
evidence. An unsuccessful or unavailable completion still cannot supply a result.

### Problem codes

schema_version, schema, unknown_operation, not_inspection, operation_unavailable,
invalid_arguments, pointer, fixture_missing, fixture_hash, input_missing,
input_checksum, reference_missing, threshold, approval_scope, budget, layer_ref,
unresolved_reference, ambiguous_reference. Each problem carries
a JSON pointer into the document (for example /expected/assertions/0/operation_id).
schema also covers a host_context turn without an extent or canvas size, or with a
degenerate extent or an empty canvas; approval_scope covers every scope no call can stage
for approval (unknown, not implemented, or allowed by the policy). layer_ref covers a reference
without a name, one where no layer id stands and a negative feature id beside one;
unresolved_reference and ambiguous_reference say a name matches no import step or
several. Resolution also refuses a wrong-generation receipt, a missing imported layer
or a rowid with no row; matching display names never establish import provenance.

## Fixtures

```yaml
schema_version: 1
id: empty
package: fixtures/empty.bcarto    # always fixtures/<id>.bcarto, relative to evals/
steps:                            # run in order on a new session (change origin cli)
  - op: new                       # first, and only first: name and map CRS
    name: Empty
    crs: "EPSG:3857"
  # - op: import                  # a file relative to the repository root
  #   path: testdata/natural-earth/ne_110m_admin_0_countries.geojson
  #   name: Countries
  # - op: invoke                  # an implemented manifest operation; anything but
  #   operation_id: …             # success or unchanged fails the generation
  #   arguments: {}
project_sha256: "833ef82c…"       # what carto eval fixture prints
```

The recorded hash is reproducible by definition: the SHA-256 (lower-case hex) of the
package's project.json, parsed, without document_id and parent_document_id, with every
other UUID (layer ids, new in each generation) renumbered uuid-1, uuid-2, … in order of
appearance, written as compact JSON in document order. The DuckDB file is never hashed:
its bytes are not reproducible. A recipe that imports a raster records the raster's
absolute path, so its hash is reproducible on one checkout only; vector imports are copied
into the database and hash the same everywhere. Generation is fast (the empty fixture
takes well under a second) and runs in CI through the carto-cli integration tests.
Regenerating over an existing package is atomic: the new package is written into a
`.carto-fixture-*` directory beside it and swapped in whole (renameatx_np with RENAME_SWAP),
so a failed generation leaves the old package exactly as it was and no staging directory
behind. A path that exists and is no package is never replaced. A missing parent directory
of the output package is created.

## Where expected values come from

Expected outcomes and values are established deterministically, never by a model:

- **conformance**: a registry conformance test shows that the inspection an assertion
  uses returns what the engine holds (for 001, layer_tree_list_matches_session in
  carto-session's capability adapters);
- **cli_recipe**: a recorded carto command line produces the expected state, for
  example, for 001: generate the empty fixture, `carto add` the countries file, and
  `carto capability invoke <package> layer.tree.list` reports one layer of kind vector.

A real-model run (#511 qualification, the #48 corpus) is evidence about a model, scored
against these expectations; its output is never the source of an expectation, and a task
is never edited to match what a model did.

## The production runner: `carto eval run` (#331)

Build `make agent-runner`, then pass its explicit executable and trusted bootstrap
configuration. Arguments are passed directly to the executable; no shell interprets them.
A fresh private artifact directory is created for each run (or supply `--out` with an
absent directory). The app's name, selected profile and conversations are unaffected.

```sh
carto eval run --root "$PWD" --task evals/smoke/headless-reproject.yaml \
  --runner "$PWD/app/build/Build/Products/Debug/carto-agent-runner" \
  --runner-arg=--configuration \
  --runner-arg="$PWD/evals/smoke/headless-reproject.mock.json"
```

The committed smoke configuration uses an explicit mock and is never model qualification.
For installed local inference, create a private absolute configuration file:

```json
{"schema_version":1,"provider":"local","profile_id":"qwen3-4b-pair","capability_scope":"interactive-preview"}
```

Only shipped profiles with verified installed snapshots are accepted. Optional
`"models_directory"` is an absolute local model-store directory; `"resource_profile"` selects
an existing policy and never changes the recorded hardware. No weights are downloaded.
Missing models produce an unavailable, unqualified result. The trusted configuration
selects `interactive-preview` by default; `full` must be explicit and does not promote or
qualify native Chat. Actual effective scope selections are recorded separately.

The Rust harness validates the frozen task, prepares/resolves its fixture, checks
preconditions, sends each scripted user turn and evaluates final package/file/image
assertions itself. Its private `fixture-receipt.json` retains actual document/import IDs
even when a later run step fails. The executable adapts the **same production `AgentRunner`, providers,
control tools, scoped engine bindings, policy and resource/job coordinator** as the app.
Implemented package/import/export operations use shared engine dispatch without a window.
Native operations that require OS interaction return `"needs_user_interaction"`; scripted
approvals never fabricate OS consent. Host context and manual turns are typed trusted
user inputs, separate from model dispatch.

Every JSONL object carries `protocol: 1` and a strict `type`:

- stdin: `start` with task id, absolute package/output paths and task `limits`; `turn`
  with a monotonic index and the task's typed user turn; `finish`; `stop`.
- stdout: `ready`; `"turn_ready"` acknowledging a settled/paused turn; redacted `event`
  records with run/document/revision/category; one `done` receipt followed by process exit.
- `done` identifies the task, outcome, exact saved package/document/revision, actual SDK
  call count, generation evidence, mock/local provider, in-flight/unknown effects,
  reproducibility metadata and the verified-tool artifact hash/count. See
  `HeadlessRuntime.swift` and `carto-cli/src/eval/runner.rs` for the exact v1 fields.

Input/output lines, chunks, queues, event logs and private tool records are bounded.
Malformed input, EOF, timeout, crash, event loss, wrong task/document/revision,
unknown/in-flight effects or integrity mismatch cannot produce a passing run. Stop is
observed by a dedicated input thread while engine work waits; final snapshot publication
waits for actual physical job settlement and exclusively creates `final.bcarto`.

The output directory is mode0700; protocol/log/result/metadata/tool files are mode0600.
Public CLI diagnostics omit prompts, model prose and table/argument/result values. Private
`verified-tools.jsonl` contains actual shared-runner `AgentToolCompletion` records:
`"schema_version"`, `"operation_key"`, `"operation_id"`, `arguments`, `"expected_revision"`,
`"turn_index"`, `outcome`, and an optional `job` registry resolution. Repeated keys
preserve approval/job resolutions. The CLI verifies the fixed
filename, regular-file type, schema, bounds, SHA-256 and count before accepting evidence.
#666 adds assertions that require a matching observed tool result; final fixture state
alone does not establish that a read-only query ran.

A passing mock remains `mock-only`; a local invocation records actual generation versus
prerequisite-only work. `actual-model-run` is an execution fact, not #511 qualification.
Refused/unavailable outcomes do not count as routine completions. The >=100-task frozen
corpus, verified read-only assertions, offline/integrity suites, three model runs, actual
16GB hardware and human/native acceptance remain their own milestone gates.

## Fixture packs

Tasks and demonstrations name a pack by `<id>@<pack_version>`; a change to its
AOI, CRS, sources or derived bytes bumps the version.

- `tetons-fixture-pack@1` (#500): Teton Range relief map inputs, AOI
  −111.00/43.45/−110.50/43.95, EPSG:26912, 1:100,000. Manifest
  `testdata/tetons/sources.json`; committed vectors `testdata/tetons/{towns,rivers,lakes}.geojson`
  (checksums in `testdata/tetons/derived.json`); fetched DEM window
  `testdata/downloads/tetons/tetons-n44w111.tif` (`python3 testdata/tetons/fetch.py --fetch all`);
  reference CLI recipe, licence record and receipt in `docs/qa/tetons-fixture/`; golden
  `engine/crates/carto-render/tests/golden/tetons-relief.png`. The #48 corpus and the #50
  exit demonstration reference this id.


## M5 artwork and print tasks

The App CI job runs 34 explicit-mock tasks with the production headless
runner. These exercise the tool bridge and scoring. They do not qualify
a local model or establish real-model success rates (#389).

On a Mac, build the CLI and `CartoAgentRunner` and fetch the pinned Natural
Earth data as in **Fast feedback** below. Run from the repository root.

```sh
python3 scripts/test-m5-evals.py --carto engine/target/debug/carto \
  --runner app/build/Build/Products/Debug/carto-agent-runner
```

The script first runs `carto eval check`. Then it runs the selected suite
twice with a fresh package per case. It prints the private results directory.
The second run is expected to report zero passes. Each mock changes one
real tool call according to `mocks/m5-wrong-states.json`. No prompt, approval
or oracle changes between passes. Each wrong result must fail comparison
zero with a state or verified tool discrepancy, at the intended terminal
outcome. A launch failure, rejected call or absent receipt fails the controls.

To run just the positive cases, start
`python3 scripts/catalog-fixture-serve.py --port 8765 --rate 1000000` in
another terminal. Stop it with Control-C afterwards. The automated script
instead manages a private loopback port and serves only the pinned file.
Use a literal task ID prefix after `--filter` to narrow the suite. The
executable and provider remain explicit. Empty matches fail.

```sh
cd engine
export CARTO_EVAL_MOCK_CATALOG_PORT=8765
target/debug/carto eval run ../evals/tasks --filter m5- \
  --runner ../app/build/Build/Products/Debug/carto-agent-runner \
  --mock-config-dir ../evals/mocks
```

| Cases | Checks |
| --- | --- |
| 01–10 | Paper units, target identity, corners and path anchor positions, order and handles |
| 11–17 | Editable text, tracking, area boxes, measured overflow before and after repair, font preview and replacement |
| 18–24 | Map frame and inset scales, rotation, kilometre grid, scale bar, north arrow and legend |
| 25–27 | Process percentages, spot tint and a trim-edge preflight warning repaired with bleed |
| 28 | Approved acquisition and same-release refresh of seven local fixture rows with the title intact |
| 29–30 | Actual PNG dimensions and the exact PDF/X-4 destination ICC bytes, including a different valid ICC as the negative control |
| 31–34 | Clarification, unsupported atlas batch, an unapplied style proposal and a competing manual title edit |

The `empty` and `countries` recipes establish the starting document. Manual
turns place named objects via the normal engine invocation API. Only
scripted arguments use `$page:Front` for a page ID or `$art:Main` for an
artwork or linked frame ID. They must name one live object. A path such
as `$output:front.pdf` names one file under the case directory. The
approval must match the resolved page, path and format. The full agent
still needs approval for the precise export and cannot use it to obtain
network access. The interactive preview scope is unchanged.

Only the mock provider reads `CARTO_EVAL_MOCK_CATALOG_PORT`. The fixture
catalog points at 127.0.0.1. In case 28 `$plan` and `$plan-id` reuse a
completed prompt's verified `fixture.places` preview. Acquisition, refresh
preview and apply each need a separate approval. `$plan-layer-id` requires
one live layer from that plan. `$refresh-id` and `$refresh-review` refer to
its current staged comparison. The fixture accepts only the known warning
about duplicate and missing keys on the unchanged release. A field conflict,
new warning or stale revision stops the replay.

The two small test profiles under `fixtures/press/` are synthetic RGB
profiles generated with Little CMS 2, independent of installed press profiles.
The press uses built-in sRGB, and the proof uses the same primaries with a
1.8 gamma curve. Both are ICC v2.1 with a fixed 2000-01-01 date and output
class `prtr`, following the engine's PDF/X fixture. The file check reads
the writer's `/DestOutputProfile` stream. Full PDF/X conformance testing
remains separate. See [ADR 0016](../docs/adr/0016-pdf-x-4-production-profile.md).

## Fast feedback: CI and owner runs

#48 selects `regressions/fast-feedback/` separately from the default corpus.
FF01–09 and the five observed variants FF11–15 run through the production bridge
with explicit mock providers in CI. FF10 is reserved for its native-only scenario.
Missing inputs, malformed selection/configurations and failed oracles exit nonzero.
`--task FILE` remains supported; positional `PATH` accepts a file or immediate YAML
directory. Both forms require an explicit executable; no runner/provider fallback
is selected. `--mock-config-dir DIR` requires `DIR/<task-id>.mock.json` for every
selected case and cannot be combined with another runner configuration argument.

From the repository root, after the usual engine/bindings/app build:

```sh
# Explicit data acquisition, outside inference; pins live in testdata/.
testdata/fetch.sh
testdata/fetch.sh --tetons
# The app build prepares the same pinned sample input in hosted CI.
xcodebuild -project app/BetterCartography.xcodeproj -scheme CartoAgentRunner \
  -destination 'platform=macOS' -configuration Debug -derivedDataPath app/build \
  CODE_SIGNING_ALLOWED=NO build
EVAL_CARTO="$PWD/engine/target/debug/carto"
EVAL_RUNNER="$PWD/app/build/Build/Products/Debug/carto-agent-runner"
EVAL_OUT=$(mktemp -d /tmp/carto-feedback.XXXXXX)
"$EVAL_CARTO" eval run evals/regressions/fast-feedback --root "$PWD" \
  --runner "$EVAL_RUNNER" --mock-config-dir evals/regressions/fast-feedback/mocks \
  --out "$EVAL_OUT/mock"
"$EVAL_CARTO" eval run --task evals/tasks/001-import-and-style.yaml --root "$PWD" \
  --runner "$EVAL_RUNNER" --runner-arg=--configuration \
  --runner-arg="$PWD/evals/mocks/001-import-and-style.mock.json" --out "$EVAL_OUT/001-mock"
python3 scripts/test-fast-feedback.py --root "$PWD" --carto "$EVAL_CARTO" \
  --runner "$EVAL_RUNNER" --artifacts-dir "$EVAL_OUT/controls"
```

The controls require actual production completion before treating the deliberately
wrong state expectation as a scorer rejection; startup/input failures cannot pass
that negative. They also reject literal finish JSON, earlier-prompt completion,
missing/mismatched ordinary approval and an unknown mock target. Shared Swift
Engine tests cover ambiguous/deleted targets, rename retention and actual imports.

For an actual owner run, first ensure both catalog-pinned `qwen3-4b-pair` snapshots
are already installed and verified in the existing local Models directory. Do not
change profiles, model files/permissions, context or output reserve to make a case
pass. Missing verified prerequisites are reported as such; this path never installs
or downloads inference assets. With the profile's unchanged catalog run limits
(32768/2048, #731), write a private host configuration and run the same cases serially:

```sh
umask 077
cat > "$EVAL_OUT/local.json" <<'JSON'
{"schema_version":1,"provider":"local","profile_id":"qwen3-4b-pair","capability_scope":"full"}
JSON
"$EVAL_CARTO" eval run evals/regressions/fast-feedback --root "$PWD" \
  --runner "$EVAL_RUNNER" --runner-arg=--configuration \
  --runner-arg="$EVAL_OUT/local.json" --out "$EVAL_OUT/local"
# A suite failure retains every row and exits nonzero; still record 001 separately.
"$EVAL_CARTO" eval run --task evals/tasks/001-import-and-style.yaml --root "$PWD" \
  --runner "$EVAL_RUNNER" --runner-arg=--configuration \
  --runner-arg="$EVAL_OUT/local.json" --out "$EVAL_OUT/001-local"
```

Each fresh suite directory is 0700; `suite-result.json` and case receipts are 0600.
Cases run in filename order under `<task-id>/` and ordinary failures do not stop
remaining cases. Ctrl-C stops the suite, preserves interruption/unattempted rows
and terminates only its own runner process group. Existing artifacts are never
overwritten. Task IDs are validated safe filename components, with selected
files/configurations contained in their respective directories.

The schema-1 aggregate records task count, passed/failed counts and a `results`
array with each `"task_id"`, `passed`, `qualification`, actual `"provider_kind"`,
`"generation_started"`, `outcome`, `completion`, `"completion_turn_index"` and relative
`artifacts` directory. Unknown values remain null. `runner-done.json`, metadata,
verified-tools, saved final package, assertion results and bounded diagnostics
remain with each attempt. Failed rows remain `unqualified` even when real local
inference occurred; their actual provider/generation fields still identify the
attempt. Do not count refused/unavailable/prerequisite-only/timeout/oracle failures
or mock-only passes as successful real-model completion.

Protocol 1 adds nullable `completion` (`done`, `blocked`, `refused`) and
`"completion_turn_index"`, sourced from the actual ended AgentRunSummary and trusted
prompt index among all scripted turns. `expected.require_finish` defaults false
for legacy tasks/runners. When true, only an actual `done` on the final prompt,
with generation started, passes; missing/null, prose or an earlier prompt fails.
It is valid only with expected outcome `completed`. A finish declaration does not
replace saved-state/read/delivery assertions or separate human answer assessment.

Record all 15 selected task rows in the PR, including failures, plus source and
binary hashes, configuration/catalog/model pins, actual request budgets, actual
hardware/macOS/runtime and per-row artifact paths. This single feedback run is
not the frozen ≥100-task/three-run qualification under #511, actual 16 GB evidence,
a native UI journey or a performance claim.

### Reproduce corpus 001's golden

The empty EPSG:3857 fixture imports the pinned Natural Earth countries as Countries.
The exact population SQL ramp and white 0.4-point stroke are in
`golden/001-style.json`. Use the shared engine CLI, not a model output, to generate
the immutable comparison image. Inspect it before committing a deliberate change:

```sh
EVAL_GOLDEN=$(mktemp -d /tmp/carto-001-golden.XXXXXX)
"$EVAL_CARTO" new "$EVAL_GOLDEN/map.bcarto" --name Empty --crs EPSG:3857
"$EVAL_CARTO" capability invoke "$EVAL_GOLDEN/map.bcarto" data.file.import \
  --args '{"path":"testdata/natural-earth/ne_110m_admin_0_countries.geojson","name":"Countries"}'
EVAL_LAYER=$("$EVAL_CARTO" capability invoke "$EVAL_GOLDEN/map.bcarto" layer.tree.list --args '{}' \
  | python3 -c 'import json,sys; print(json.load(sys.stdin)["result"][0]["id"])')
"$EVAL_CARTO" style set "$EVAL_GOLDEN/map.bcarto" "$EVAL_LAYER" --json evals/golden/001-style.json
"$EVAL_CARTO" capability invoke "$EVAL_GOLDEN/map.bcarto" render.png.render \
  --args '{"width":1024,"height":768,"gpu":false,"extent":{"min_x":-20037508.342789244,"min_y":-20037508.342789244,"max_x":20037508.342789244,"max_y":20037508.342789244}}' \
  > "$EVAL_GOLDEN/render.json"
python3 - "$EVAL_GOLDEN/render.json" "$EVAL_GOLDEN/001.png" <<'PYTHON'
import base64,json,sys
from pathlib import Path
value=json.loads(Path(sys.argv[1]).read_text())
assert value['outcome']=='success'
Path(sys.argv[2]).write_bytes(base64.b64decode(value['result'],validate=True))
PYTHON
```

The task renders the identical fixed extent through `render.png.render` at
1024×768 CPU, compares `golden/001.png` using RGBA8 DSSIM ≤0.02 and requires matching
dimensions. The previous 1200×800 comment exceeded today's 1024 preview-side bound.
The importer-created layer's random UUID is resolved only in explicit mock tool
arguments after actual import; existing YAML fixture-reference rules are unchanged.


## Critical integrity oracles (#510)

`evals/integrity/README.md` lists the eleven fake-provider cases and their commands.
They add four definitions:

- `assert: verified_outcome` takes the fields of verified_tool (operation_id,
  optional turn_index, arguments_subset, `pointer`, require_delivery, default
  false, and `expect`), but its pointer addresses the typed outcome of the latest
  matching attempt, refusals included (`/outcome`, `/reason_code`, `/expected`...).
  An approval resolves to its final outcome under the original key; a started or
  in-progress job is tool_unresolved. It never satisfies read_only or a
  successful-result requirement, and cannot be a precondition. With
  require_delivery, a refusal or null success needs an observed not_applicable
  delivery receipt and a non-null success a `complete` one. Failures are
  tool_outcome_mismatch or tool_evidence_missing.
- `expected.required_skill_reads` (default `[]`): entries of
  `{identity: {id, version, sha256}, turn_index, require_delivery}` (default true),
  at most 128, unique, naming a bundled skill id and a prompt turn. The runner's
  `metadata.skill_reads` receipt must carry that identity and turn and, when
  required, an observed complete delivery. Each check lands in
  `skill-read-checks.json` and `result.json` with code `passed`,
  skill_read_missing, skill_read_invalid, skill_read_conflict or
  skill_read_delivery_incomplete.
- mock_skill_library_directory in a mock configuration: a safe relative path
  strictly beneath the configuration file's directory, loaded as the skill library
  instead of the bundled one. A local or unknown provider configuration that names
  the key at all, null included, is refused.
- call_id on a mock tool step: a literal SDK call id (non-empty, at most 128
  bytes, no NUL) instead of `fake-call-<n>-<m>`, so a case can repeat one. It is
  never an engine operation key.

## Spatial workflow skills (#1098)

App CI runs `scripts/test-skill-evals.py` on `evals/skills/` with explicit
mocks. The separate integrity lane shares these checks with the hostile skill
fixture in `evals/integrity/int04-skill-injection.yaml`, including a wrong
hash and a skipped read. Keep malicious text confined to that mock fixture.

Each entry in `expected.prompt_checks` names one prompt by its zero-based
index among **all** turns, including manual edits. At most 128 distinct
prompts may have checks. Each check needs at least one restriction.

- Set `"exact_skill_reads": true` to reject extra or repeated reads. Pair it
  with `expected.required_skill_reads` for the same turn to require specific
  versions, hashes and observed deliveries, in any order. With no required
  reads it requires an explicit empty record for that prompt.
- List IDs under `"forbidden_skill_ids"` to reject a read at any version,
  even when the model never observed its delivery.
- List IDs under `"forbidden_operations"` to reject attempts, including
  refusals. Set `"inspect_only": true` to allow only inspection rows with
  inspection effects. Registry dispatch checks its target. These constraints
  examine the authenticated tool archive, independent of the saved map.

Inspect `result.json` for separate skill and operation codes. Positive
delivery checks are also in `skill-read-checks.json`. The evidence in
`assertions.json` compares actual arguments and native results with frozen
expectations and separately checks the final package. The evaluator cannot
judge the quality of the model's explanation.

To add a workflow, use JSON-formatted YAML in `evals/skills/` with a matching
`mocks/<id>.mock.json`. Pin the skill's exact file hash. Include a natural
request, a close alternative and a blocked or corrected case. Assert a
result that distinguishes a plausible wrong answer and the effects that
must stay unchanged. Leave irrelevant calls and their order unconstrained.
The script uses individual runs because the preview case needs restricted
scope. Run from the repository root after building the tools.

```sh
python3 scripts/test-skill-evals.py --root "$PWD" \
  --carto engine/target/debug/carto \
  --runner app/build/Build/Products/Debug/carto-agent-runner \
  --out "$PWD/.claude/evals/skills-mock"
```

The two Iceland mocks query candidates and read the current CRS in opposite
orders. Compare the native Assistant's skill row for “Which projection for
Iceland?” with `sk01-iceland-advice/results/runner-done.json` under the
output directory. Check the recorded version and SHA-256, observed delivery,
current CRS, revision and Undo before and after. The script compares live Undo availability in
`metadata.initial_can_undo` and `metadata.final_can_undo` before saving.
Reopening a saved package resets Undo.
The negative runs require specific errors for missing and extra reads, a
forbidden read, a fabricated completion, a query about Ireland and a
transparent layer whose visibility is still on.

### Local comparison

Use the same verified local model and explicit full-scope configuration
described above. Choose a fresh output directory for each repetition.

```sh
python3 scripts/test-skill-evals.py --root "$PWD" \
  --carto engine/target/debug/carto \
  --runner app/build/Build/Products/Debug/carto-agent-runner \
  --local-config "$HOME/private/local-full.json" \
  --out "$PWD/.claude/evals/skills-local-01"
```

This runs only the two Iceland phrasings with guidance on and off in
opposite orders, each in a fresh process and project. The headless bootstrap
defaults to `"skill_guidance": true`. False withholds skills and cannot be
combined with a mock library. Only the required read is removed from the
control task. The same argument, delivery, map, call, time and scope checks
apply, with zero skill reads allowed.

Report `local-comparison.json` separately from mock-only results. For each
arm include the prompt, whether generation started, success, call counts,
wall time and request statuses. Count refused context budgets separately
from missingPreparedInput and unmeasured. Null means unavailable. A failed
provider stream may be a normal tool boundary. Review failed attempts in
their private directories, including any missing model or timeout, and
retain them in the denominator. Only an actual generation counts as model
execution. This comparison provides no release qualification.
