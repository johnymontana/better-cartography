# 0012. Capability registry and operation contract

Status: accepted
Date: 2026-10-13

## Context

M3 ([#50](https://github.com/johnymontana/better-cartography/issues/50)) requires that
every operation the app supports can be completed by the local agent, through a
callable, inspectable and tested path, and that the agent, the native UI, the CLI
and the conformance tests agree on what those operations are. PLAN §4.9 asks for a
complete versioned registry with stable ids, units, availability, inspect/action
schemas, permissions and tests; ADR 0004 (amended 2026-10-12, and by ADR 0011)
keeps the Foundation Models/MLX runtime but forbids cloud inference, turn-long
transactions and fallbacks such as a shell or simulated clicks.

Before this record nothing enumerated the app's operations. The M0 spike's
`ListLayersTool` is a hand-written `@Generable` struct per tool that drops the ids
`LayerSummary` already carries; repeating that pattern for every operation would
produce hundreds of Swift types drifting from the Rust types the engine validates.
The engine had no document revision, no job model and no notion of selection (the
selected layers, feature rows and label are app state in `DocumentState`, the
attribute table and the Labels tool; #323 grounds the agent on them), and
the six architectural choices that depend on them were left to whichever issue
reached them first ([`docs/m3-readiness-review.md`](../m3-readiness-review.md) §3).
This ADR fixes those choices for the M3 issues and records the manifest that
[#321](https://github.com/johnymontana/better-cartography/issues/321) commits.

## Decision

The capability manifest is Rust data in `carto-session`
(`engine/crates/carto-session/src/capabilities/`), one row per user-visible
operation. `cargo run -p carto-session --example capabilities` (run by
`make schemas`) writes it to `schemas/capabilities.json` and its draft 2020-12
JSON Schema to `schemas/capabilities.schema.json`; `--check` exits 1 when either is
stale. Tests in `carto-session`, `carto-ffi` and `carto-cli` fail when a public
`Session` method, a UniFFI export, a `carto` subcommand or an app menu action has no
row, or when a row cites a binding, test or schema that does not exist. CI runs them
as the step "Capability manifest complete".

A row is one operation, not one function: `carto layer --opacity`, the layer
inspector, `Engine.set_layer_opacity` and `Session::set_layer_opacity` are the one
row `layer.opacity.set`; a sheet that prepares on a worker and commits on the main
actor is one row citing every call. The Rust types (all `Serialize + JsonSchema`):

```rust
pub const MANIFEST_SCHEMA_VERSION: u32 = 1;
pub const ID_PATTERN: &str = r"^[a-z][a-z0-9]*\.[a-z][a-z0-9_]*\.[a-z][a-z0-9_]*$";

pub enum Domain { Document, Layer, View, Projection, Data, Table, Style, Label, Asset,
                  Render, Export, Terrain, Tile, Host, Model, Agent, Job, Capability }
pub enum Kind { Inspect, Action, Job }
#[serde(tag = "state", rename_all = "kebab-case")]
pub enum Availability { Implemented, PendingAdapter { owner: &'static str }, HostOnly,
                        Unavailable { milestone: &'static str } }
pub enum Effect { Inspect, ReversibleEdit, StagedDestructiveEdit, FileOverwrite, Download,
                  SettingsChange, HostMediated }
pub enum Unit { None, Pixels, Points, Millimetres, Dpi, MapUnits, Degrees, Metres,
                InternationalFeet, UsSurveyFeet, ScaleDenominator, Fraction, Bytes, Seconds,
                ZoomLevel }
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ValueType { String, Integer, Number, Boolean, Color, Path, Url, Crs, LayerId,
                     FeatureId, NodeId, PresetId, Sql, Bytes, Json { schema: &'static str },
                     Enum { values: &'static [&'static str] }, Array { of: &'static ValueType },
                     Object { #[serde(rename = "shape")] doc: &'static str } }
pub enum Prerequisite { OpenDocument, Database, VectorLayer, RasterLayer, TerrainLayer,
                        Unlocked, TerrainWritable, MetalDevice, Network, FileRead, FileWrite,
                        UserConsent }
pub struct Parameter { pub name: &'static str, #[serde(flatten)] pub value: ValueType,
                       pub unit: Unit, pub required: bool, pub doc: &'static str }
pub struct Bindings { pub session: &'static [&'static str], pub ffi: &'static [&'static str],
                      pub cli: &'static [&'static str], pub native: &'static [&'static str] }
pub struct Capability {
    pub id: &'static str, pub version: u16, pub domain: Domain, pub kind: Kind,
    pub summary: &'static str, pub arguments: &'static [Parameter], pub result: ValueType,
    pub availability: Availability, pub effect: Effect,
    pub prerequisites: &'static [Prerequisite], pub cancellable: bool, pub undoable: bool,
    pub owner: &'static str, pub tests: &'static [&'static str], pub bindings: Bindings,
}
pub fn manifest() -> &'static [Capability];          // sorted by id
pub fn find(id: &str) -> Option<&'static Capability>;
pub fn validate() -> Result<(), Vec<String>>;
pub fn to_json() -> serde_json::Value;               // schemas/capabilities.json
pub fn to_file_contents() -> String;                 // pretty JSON + final newline
```

`ValueType::Object`'s field serializes as `shape` so that, flattened into a
`Parameter`, it never collides with the parameter's own `doc`. The document:

```json
{
  "schema_version": 1,
  "generated_by": "cargo run -p carto-session --example capabilities",
  "units": ["none", "pixels", "points", "millimetres", "dpi", "map_units", "degrees",
            "metres", "international_feet", "us_survey_feet", "scale_denominator",
            "fraction", "bytes", "seconds", "zoom_level"],
  "effects": ["inspect", "reversible_edit", "staged_destructive_edit", "file_overwrite",
              "download", "settings_change", "host_mediated"],
  "availability_states": ["implemented", "pending-adapter", "host-only", "unavailable"],
  "operations": [
    {
      "id": "layer.opacity.set", "version": 1, "domain": "layer", "kind": "action",
      "summary": "Set a layer's opacity; a group's applies to the group drawn as a whole.",
      "arguments": [
        {"name": "layer_id", "type": "layer_id", "unit": "none", "required": true,
         "doc": "The layer's id, as layer.tree.list reports it."},
        {"name": "opacity", "type": "number", "unit": "fraction", "required": true,
         "doc": "0 transparent to 1 opaque."}
      ],
      "result": {"type": "boolean"},
      "availability": {"state": "pending-adapter", "owner": "#326"},
      "effect": "reversible_edit",
      "prerequisites": ["open_document", "unlocked"],
      "cancellable": false, "undoable": true, "owner": "#326",
      "tests": ["opacity_and_blend_composite_the_layer"],
      "bindings": {"session": ["Session.set_layer_opacity"], "ffi": ["Engine.set_layer_opacity"],
                   "cli": ["layer"], "native": ["LayerInspectorView", "LayerListView"]}
    }
  ]
}
```

Binding strings: `session` is `"Session.<method>"` or a free function of
`carto_session` (`"search_crs"`); `ffi` is `"Engine.<method>"`, `"<Object>.<method>"`
(`"PreparedClasses.feature_count"`) or a free export (`"fit_view_extent"`); `cli` is
the space-joined subcommand path without `carto` (`"layer move"`,
`"terrain project parameter"`); `native` is a selector `"MapDocument.importData"`, a
view or sheet type `"ExportSheet"`, or for top-level code a Swift file
(`"main.swift"`). The completeness tests check every one of them against the source
tree: session and FFI names must be declared functions, CLI paths must be clap
subcommands, a native `Type.member` must be a menu selector or a function declared
inside that type or one of its extensions, and a native `Type` must be declared. In
the other direction they require a row for every public `Session` method and public
free function of `carto_session` (the crate root, every module public through
`pub mod` or a glob `pub use`, and named `pub use` re-exports), every UniFFI export,
every runnable `carto` subcommand, every `MainMenu.swift` selector, and one cited
type per sheet (`Document/*Sheet.swift`) and inspector file (`Inspectors/`). These
are text scanners, not compilers; fixture tests pin what each one finds, and they
check that a row exists, not that every control of a sheet is covered by its
arguments. Plumbing that is not an operation is listed with a reason: the
`Session` methods `database`, `project`, `package_dir`, `wait_for_scene`,
`scene_builds` and `layer_builds` and the start-up function
`initialize_bundled_runtime` (in the session and FFI `EXCLUDED` tables), and two
Foundation-only helper files of inspectors (`UNCITED_VIEWS`); nothing else is
exempt.

### Ids, units and versioning

- An id is `domain.object.verb`: three lowercase segments matching `ID_PATTERN`. The
  first segment is the row's `domain`; the last is a verb of `capabilities::VERBS`,
  optionally followed by an underscore qualifier (`set_parameter`, `set_to_data`,
  `open_blank`). The vocabulary is fixed at `get, list, set, add, remove, move,
  rename, group, ungroup, import, export, render, preview, check, apply, save, open,
  close, revert, undo, redo, cancel, retry, verify, begin, commit, query, describe,
  observe, run, pick, toggle, expand`; one meaning has one verb (removal is always `remove`,
  never `delete`; creation is `add`; search is `query`). Extending it changes this
  contract and needs an amendment of this ADR. Examples: `layer.style.set`, `layer.tree.move`, `data.column.add`,
  `label.override.set`, `view.extent.set`, `projection.crs.set`, `export.raster.run`,
  `terrain.node.set_parameter`, `terrain.layer.import`, `terrain.preset.apply`,
  `host.document.open`.
- Amendment for #871 adds `expand` for conversion from a parametric object to
  editable geometry in place. `art.shape.expand` preserves the node ID, appearance
  and transform. The edit requires an unlocked target and undo restores the
  original parameters. This verb confers no additional authority.
- An id never changes meaning and is never reused. `version` starts at 1 and is bumped
  only by an incompatible change of `arguments` or `result` (a renamed or removed
  argument, a changed type or unit, a new required argument). New optional arguments,
  new rows, new bindings and new tests are additive and keep the version.
  `schema_version` versions the document's own shape.
- Every numeric argument carries a `Unit`, and its `type` matches the engine's: an
  argument the engine takes as `u32` or `usize` (page and canvas sizes, indexes,
  limits, zoom levels) is `integer`, so validation never accepts `800.5`. Scale ranges are `scale_denominator`,
  opacity `fraction`, style lengths and canvas coordinates `points`, page sizes
  `millimetres`, resolution `dpi`, extents `map_units`, rotation and class boundaries
  `degrees`, tile zoom `zoom_level`, sizes `bytes`. Where the engine takes a unit flag
  (contour `feet: bool`), the manifest splits the argument (`interval_m`,
  `interval_ft`) so the unit is never implicit, and no argument's unit depends on
  another argument: SVG page sizes are always `points`, and `size_attribute_unit`
  only chooses how the file labels them; terrain vertical units are `metres`,
  `international_feet` or `us_survey_feet`, never "feet".
- #502 names each Foundation Models tool after its row with dots replaced by
  underscores (`layer_opacity_set`); a test keeps those names unique.

### Availability states

| State | Meaning | Who may set it |
|---|---|---|
| `implemented` | callable through `invoke`, with conformance tests listed in `tests` | the adapter issue, in the PR that adds the path |
| `pending-adapter` (`owner`) | the operation exists in the engine, CLI or app; `owner` owes the agent path | #321 for existing operations |
| `host-only` | exists only through AppKit (pickers, panels, window toggles, the canvas draw); reached through the native-host adapter of #326 and reported to the user as a host step | #326 |
| `unavailable` (`milestone`) | not in this build; the agent says so and never fabricates it | the owning later issue |

No row is `implemented` in #321: there is no `invoke` yet. The operations reachable
through the engine, CLI or app are `pending-adapter`, except the AppKit-only flows,
which are `host-only` (#326), and Terrain v2 and catalog search, which are
`unavailable`. The pending rows are owned by #326 (documents, layer tree, view,
projection, host settings), #505 (imports, tiles, table, joins, calculator, assets),
#506 (render and export), #327 (styles, labels, presets, ramps, swatches) or #328
(every Terrain v1 operation, contours, classes, masks, render status, source
verification, kernel info); #41 and #42 own the provider, model profile and weights
rows, #324 the history rows, #323 the selection row; #43, #496 and #497 own the
reserved meta rows. A reserved row (no bindings yet) names an operation its owner
adds; it is pending, not unavailable, because the owner is an M3 issue. Terrain v2 retouch, source replace/relink,
conflict review and automated offline preparation are `unavailable` until
"M3.5 #317/#318/#477"; catalog search is `unavailable` until "M4" (#51). #50's
"no pending supported row" means zero `pending-adapter` rows at qualification.

The native-host adapter (#326) is a contract, not code in #321: a host-only row names
its AppKit selector or view; #326 exposes it to the agent as a typed request that
the app performs and reports (`needs_input`/`needs_approval` while the user acts).
It never bypasses file pickers, OS consent, document locks or user authorization,
and business rules stay in `carto-session`.

### Effect classes (#322)

`effect` is the policy class #322 enforces inside `invoke`:

| Effect | Rows | Default policy (#322 decides) |
|---|---|---|
| `inspect` | reads, checks, previews, verification jobs | allowed; bounded output |
| `reversible_edit` | every `Command`-backed edit, one undo step | allowed within the user's request |
| `staged_destructive_edit` | removing layers, columns, terrain layers, presets; replacing the session (open a package, start a blank project), which discards unsaved edits and is not undoable | staged for approval |
| `file_overwrite` | save, export, package assets written at once, CLI tooling that writes files, model/history removal | scoped to an approved path |
| `download` | XYZ/MVT/PMTiles, remote rasters, model weights | explicit approval; undoable when it adds a layer |
| `settings_change` | session or app state outside the history that writes no file: tile cache directory, package location, terrain authoring permission, the selection, the model profile, the terrain comparison shown, cancelling or retrying a job or render | host or approval |
| `host_mediated` | pickers, panels, window toggles | the user acts in AppKit |

`undoable` is always true for `reversible_edit`, true for `staged_destructive_edit`
except a session replacement, true for a `download` that adds a layer, and false for
every other class; `kind: inspect` implies `effect: inspect`; an `action` row is
never `inspect`, except `capability.registry.run` (`EFFECT_OF_TARGET`), whose runs
#322 classifies by the invoked row; `cancellable` implies `kind: job`. An approval is bound to the SHA-256 of
(operation id, canonical JSON arguments, target ids, expected revision); any change
invalidates it. Refusal reason codes are strings namespaced `policy.<rule>`. The
existing SQL guards in `carto-data/src/db.rs` (single-statement `SELECT`,
`enable_external_access(false)`, scoped write transactions) are reused, not
duplicated.

**Amended 2026-10-13 (#322).** The policy service is `carto_session::policy`,
enforced at the one gate in `Session::dispatch` (after argument validation, before
the `Database` prerequisite and `check_revision`); adapters, Swift and the CLI hold no
policy. Rules by class (`policy::rule_for`): `inspect`, `host_mediated` and
`reversible_edit` run as asked; a protection change (`layer.lock.set`,
`host.terrain_authoring.set`, `policy::PROTECTION_ROWS`, until #519 adds
`UserConsent` to them) is `policy.protection_change`; `download` or any row with
`Prerequisite::Network` is `policy.download` (destination the `Url` argument,
`estimated_bytes` from `Unit::Bytes` arguments); `staged_destructive_edit` is
`policy.staged_destructive_edit`; `file_overwrite` is `policy.file_overwrite`
(destination the `Path` argument); `settings_change` runs as asked when its verb is
`cancel`, `retry` or `toggle` or its object is `selection`, else
`policy.settings_change`; any other row needing `UserConsent` is
`policy.user_consent`. A call those rules allow is still staged with
`policy.protected_layer` (#508) when it is a document edit (`reversible_edit` or
`staged_destructive_edit`) and a `LayerId` argument it writes (not a source it only
reads), or a step of `agent.proposal.begin` or `agent.changeset.begin`, names a
layer the user protected from the assistant
(`Layer::assistant_protected`, or a protected group's child); it is granted and used
once like any approval, the grant never changes the protection, and scope grants and
the #556 trusted-host exact-request authorizations still cover it as the user's own
exact authorization. `capability.registry.run` is classified by the row it
dispatches, inside that dispatch. A call that needs approval ends in
`needs_approval` and is staged (at most 32, oldest dropped); its `approval_id` is
the lowercase hex SHA-256 (64 characters) of `operation_id`, the canonical
arguments (keys sorted recursively, no whitespace, integral floats as integers),
the sorted targets (every `LayerId`, `FeatureId`, `NodeId`, `PresetId`, `Path` and
`Url` argument) and the expected revision (`none`), joined by newlines. Only the
host grants it, from the user's own act (`Session::grant_approval`,
`Engine.grant_approval`), binding the grant to the current revision; the same call
then carries `InvokeRequest.approval_id` and runs once (consumed by `success`,
`unchanged` or `job_started`, kept after `failed`/`cancelled` at the same
revision). Refusals are `denied` with `policy.approval_unknown` (not granted),
`policy.approval_mismatch` (granted for another call) or `policy.approval_stale`
(a commit since the grant); any presented `approval_id`, on any row, must be a
grant. A `ScopeGrant` (exact operations, targets, effects, `max_bytes`, revision)
lets exactly its calls run without staging; only #329/#45 (from the user's
message), the CLI and #331 create one. Approvals live in session memory only.
`capability.policy.check` (inspect) is "preview this" and returns the `Decision`;
"apply this" is `invoke`; "discuss this" calls nothing. `policy::Untrusted<T>`
(`{"untrusted": true, "provenance": {...}, "content": …}`) marks tool results,
imported data and skill text as data; no text path authorises anything. The SQL
boundary is `carto-data`'s `one_select(parser, sql, params, tables)`: one
`json_serialize_sql` round trip, exactly one `SELECT`, the parameter count, and in
the serialized tree no `TABLE_FUNCTION` outside `READ_TABLE_FUNCTIONS` (`range`,
`generate_series`, `unnest`, `duckdb_tables`, `duckdb_columns`, `duckdb_indexes`)
and no `BASE_TABLE` outside the caller's tables or the statement's CTEs in scope
(so `read_csv`, `read_text`, `ST_Read`, `glob`, `query`, a replacement scan of a
path or URL and another catalog are refused), and a `SELECT` the serializer cannot
write is refused rather than let through. `enable_external_access` stays enabled on
the project connection (`import_vector`'s `ST_Read`, saving's `COPY FROM
DATABASE`), since it is global and one-way; those paths are behind `FileRead`,
`FileWrite` and `Download` rows, which the policy stages.

**Amended 2026-10-16 (#555): read-only policy previews and CTE scope.**
`capability.policy.check` / `Session::policy_check` report a hypothetical decision
without staging it. Its binding ID cannot be granted until actual invocation
stages the exact request. Repeated inspections cannot evict a current user
decision. The CLI's explicit `--approval` route invokes once to stage, grants only
the matching actual decision and replays that approved request; an operation that
already completed is returned without a second invocation.

Pending inspection exposes current-revision decisions only. Mutable invocation,
grant and change-event drain boundaries physically retire obsolete ordinary
pending/granted approvals and scope grants, including unused failed-call grants.
These cleanups never reset trusted-event watermarks or transfer run ownership.
JSON replacement's ordinary-authority reset is implemented separately by #744;
the invalidated trusted-event history remains necessary to prevent replay (#556).

The linked DuckDB v1.5.6 actually reads an owned CSV through forward and self CTE
names that the earlier guard wrongly accepted. The shared `one_select` guard now
checks each CTE body before adding its name to the scope, in pinned declaration
order. A recursive name is visible only in the recursive right term, never its
anchor. Earlier siblings and valid recursive queries remain allowed. Deterministic
tests pin the serialized order/nodes, independently execute those shapes against
the linked library, and verify that the guard rejects external reads. No SQL runs
on user or system files in these tests.

### Document revision contract (#496)

Implemented by [#496](https://github.com/johnymontana/better-cartography/issues/496);
this ADR fixes the shape.

- `project.json` (schema version 5) gains `"document_id": "<uuid>"`,
  `"parent_document_id": "<uuid>" | null` and `"revision": <u64>`; a v≤4 file loads with
  a fresh id, no parent and revision 0.
- `Session::revision(&self) -> u64` is 0 on a new document and increases by exactly 1
  on every committed non-empty History transaction, every undo and every redo; never
  on a no-op, a read, a failed transaction or a rejected command. `data_revision` is
  unrelated. `Session::layer_revision(&self, id: &str) -> Result<u64, SessionError>`
  is the revision of the last commit that touched the layer.
- `Session::check_revision(expected: Option<u64>)` and `check_layer_revision` return
  `SessionError::StaleRevision { expected, actual }`.
- A change event, drained in commit order by `Session::take_change_events()` and
  delivered by `Engine.set_change_observer(observer: Option<Arc<dyn ChangeObserver>>)`
  (`fn document_changed(&self, event: ChangeEvent)`) after the engine lock is
  released, and printed by the CLI's `--events` flag:

  ```json
  {"revision": 12, "origin": "agent", "kind": "apply", "label": "Change projection",
   "document": ["document", "view"],
   "layers": [{"id": "<uuid>", "revision": 12, "facets": ["style"]}]}
  ```

  `origin` is `manual | agent | cli`, declared by the caller (`set_change_origin`),
  never inferred; `kind` is `apply | undo | redo`; facets are `tree, style, labels,
  terrain, data, view, document`.
- `carto describe <package>` prints `document_id`, `parent_document_id`, `revision`,
  `schema_version`, `name`, `crs` and one `layer <uuid> revision <n> <name>` line per
  layer; `--json` prints the `DocumentInfo` record.
- Manifest rows: `document.identity.get`, `document.revision.get`,
  `document.changes.observe` are reserved now (owner #496, no bindings).

**Amended 2026-10-13 (#496, PR #514), to match the code as merged:**

- Reopening or reverting the same document (`open_package`, `load_project_json`)
  continues its revision at max(current, saved) + 1, as one change event (kind `apply`,
  label "Replace document", every document facet, no layer list: re-read everything).
  Opening a different document keeps its saved revision and is no event. A layer no
  commit touched reports the revision the session loaded it at. An undo, redo or
  aborted transaction that fails part way still counts as a commit.
- Save As does not fork before writing: it writes
  `PreparedPackageContents.withNewDocumentIdentity()` (new id, the current one as
  parent) and calls `Engine.adoptDocumentIdentity(contents:) -> Bool` only after the
  write succeeded, so a failed Save As leaves the identity unchanged. Save To copies get
  their own id; Duplicate calls `fork_document_identity()`; Save, autosave and the first
  save of an untitled document keep the id. Forking or adopting bumps the revision with
  one event (document facet `document`) and records no undo step.
  `document_info()` and `fork_document_identity()` do not throw.
- Events are queued in commit order while the engine lock is held and delivered in
  revision order on the thread of a mutating engine call: the committing thread, unless
  another call is already delivering, which then delivers them after its own. A commit
  made from inside the observer is delivered after the callback returns.
- `carto --events` prints each event line just before the save, so before the line a
  command prints once the save succeeded (and after what it prints before saving).
- Manifest rows: `document.identity.get`, `document.revision.get`,
  `document.revision.check`, `document.info.describe` (`carto describe <package>`) and
  `document.changes.observe` cite the real bindings, `pending-adapter` on #43; the
  identity fork and adoption are bindings of `host.document.save_as`.
  `set_change_origin`/`change_origin` have no row (excluded with the reason): the
  runtime declares the origin, an agent never sets it. `history_is_open` and
  `continue_revision` are excluded as plumbing.

### Structured outcome enum (#43)

[#43](https://github.com/johnymontana/better-cartography/issues/43) implements
`Session::invoke(&mut self, request: InvokeRequest) -> Outcome` with

```rust
pub struct InvokeRequest { pub operation_id: String, pub arguments: serde_json::Value,
                           pub expected_revision: Option<u64>, pub origin: Origin,
                           pub idempotency_key: Option<String> }
```

and the one typed FFI entry `Engine.invoke(operation_id: String, arguments_json: String,
expected_revision: Option<u64>) -> Result<String, EngineError>` returning the Outcome
as JSON, tagged by `outcome`:

```json
{"outcome": "success", "revision": 13, "result": true, "summary": "Opacity of Rivers 0.6"}
{"outcome": "unchanged", "revision": 12}
{"outcome": "validation_error", "errors": [{"path": "/opacity", "message": "must be 0 to 1"}]}
{"outcome": "stale_revision", "expected": 11, "actual": 12}
{"outcome": "denied", "reason_code": "policy.download", "scope": "tile.xyz.add"}
{"outcome": "needs_input", "field": "layer_id", "question": "Which layer named Rivers?"}
{"outcome": "needs_approval", "approval_id": "<uuid>", "effect": "staged_destructive_edit", "scope": "layer.tree.remove"}
{"outcome": "unavailable", "state": "unavailable", "milestone": "M3.5 #317/#318/#477"}
{"outcome": "unavailable", "state": "pending-adapter", "owner": "#328"}
{"outcome": "cancelled", "job_id": "<uuid>"}
{"outcome": "job_started", "job_id": "<uuid>", "kind": "export.raster.run"}
{"outcome": "job_progress", "job_id": "<uuid>", "stage": "tiles", "done": 12, "total": 40}
```

Arguments are validated against the row's `arguments` before dispatch: unknown fields
are errors, never dropped; non-finite numbers are `validation_error`; `invoke` calls
`check_revision(expected_revision)` first and returns the commit's change events with
the outcome. The CLI gains `carto capability list [--json] | describe <id> |
invoke <package> <id> --args <json|-> [--expected-revision N]`. Runtime conformance
helpers (fake primitives, per-row conformance tests that a row must list before it is
`implemented`) are #43's; #321 ships only the static completeness tests.

**Amended 2026-10-13 (#43), to match the code as merged:**

- `InvokeRequest` is `{operation_id, arguments, expected_revision, idempotency_key}`, with
  no `origin`: the caller declares the origin with `set_change_origin` (#496), never per
  call. `InvokeRequest::from_json(operation_id, arguments_json, expected_revision)` turns
  text that is not JSON (`NaN`, `Infinity`, `1e400`, a truncated object) into a
  `validation_error` with code `invalid_json` at path `""`; `Engine.invoke` returns that
  outcome, never an error (it fails only on a poisoned engine lock).
- Every validation problem carries a `code` beside `path` and `message`:
  `unknown_field`, `missing_required`, `type`, `range`, `enum`, `format`, `nonfinite`,
  `invalid_json`, `unknown_operation` (at `/operation_id`), `missing_target` (a layer id
  the engine did not find, at the argument that held it), `not_dispatchable`, `engine`.
  Since #844 (2026-10-28) a `validation_error` problem may also have the code
  `unavailable`: a well-formed value of an implemented row that asks for what is not
  implemented yet (a turned map frame), its message naming the owning issue (#895). It is
  a problem code, not the `unavailable` outcome, which stays a row's availability.
  Since #853 (2026-10-31) a problem may also have the code `linked`: `art.tree.remove` of a
  map frame that a scale bar not removed with it is linked to, at `/art_ids`; its message
  names the frame, the bars and the two choices, which the row's optional `linked`
  argument takes (`"remove"`, or `{"retarget": "<frame id>"}` for another map frame on the
  bars' page), in the same one undo step.
  Since #865 (2026-10-31) a north arrow is linked the same way and its frame's removal
  takes the same `linked` choice.
  A missing or unknown field's path is `/<field>`. The example's message is jsonschema's:
  `"1.5 is greater than the maximum of 1"`.
- A twelfth outcome `{"outcome": "failed", "message": "…"}` reports an engine error that
  is none of the others. The spelling is `cancelled`; a cancelled call that started no
  job has `"job_id": null`. `job_progress.total` is `null` when unknown.
- Change events are not returned with the outcome: they reach the observer
  (`Engine.set_change_observer`, `carto --events`, `take_change_events`) exactly as other
  commits' do, so each commit is seen once; correlate by `revision`.
- `unchanged` is derived: an `action` row whose handler succeeds and leaves the revision
  where it was. Inspections never bump it.
- Order inside `invoke`: row lookup, availability (a row that is not `implemented` is
  `unavailable` with its `state` and `owner` or `milestone`, whatever its arguments),
  argument validation, the #322 policy gate (`registry::policy_gate`, no rule yet), the
  `database` prerequisite, `check_revision(expected_revision)`, the handler. Engine
  refusals map to `denied` with `prerequisite.unlocked`, `prerequisite.database`,
  `prerequisite.vector_layer` or `prerequisite.raster_layer` (`scope` the operation id).
- Argument schemas (`capabilities::registry::argument_schema`) are draft 2020-12 objects
  with `additionalProperties: false`, one property per argument with `description` and
  `x-unit`; `fraction` is bounded 0 to 1, `dpi` and `scale_denominator` above 0,
  `zoom_level`, `bytes` and the added unit `revision` (every `expected_revision`
  argument) at 0 or above; colours, layer ids (UUIDs) and URLs
  (`^https?://`; `format: uri` is an annotation, a template's `{z}` is not a URI) have
  patterns. A `json` argument refers into its schema file embedded under `$defs` as
  `<file>.<Name>` (`#/$defs/project.Bbox`), so each schema is self-contained.
- An integral float in an `integer` argument (`1.0`, `1e2`, which draft 2020-12 counts as
  integers) is passed to the handler as the integer it is. A given value the schema
  accepts but the handler's type cannot hold (`1e30` or `-5` for a `u64`) is a
  `validation_error` at its pointer (`range` for a number, `type` otherwise), never
  `failed`: a caller's mistake is not reported as an engine failure.
- A handler reads the request's `idempotency_key` through `Arguments::idempotency_key()`
  (#497 maps it to `JobRequest.idempotency_key`), and `capability.registry.run` forwards
  it to the inner call. Two revision checks can apply to `run`, the request's and the
  `expected_revision` argument; both are against the same revision.
- `capability.registry.describe` (`Engine.describe_capability`, `carto capability
  describe --json`) returns `{"capability": <row>, "argument_schema": <schema>}`;
  `capability.registry.list` takes an optional `domain`, and the CLI also `--state`.
  `capability.registry.run` dispatches one level only (`run` of `run` is
  `not_dispatchable` at `/id`). `carto capability invoke` saves the package only after a
  `success` that committed, and exits 1 for every outcome but `success` and `unchanged`.
- `document.changes.observe` stays `pending-adapter`, now owned by #323: it is the
  observer stream the context work consumes, not an `invoke` row. `layer.tree.list` moved
  from #326 to #43 and is implemented here with the four `document.*` inspections and the
  four `capability.*` rows.

### Jobs and cancellation (#497)

[#497](https://github.com/johnymontana/better-cartography/issues/497) owns one session job
registry over exports, terrain rendering and imports. `JobId` is a UUID string;
`JobState` is `queued | running | cancelling | completed | failed | cancelled |
unknown_effect`. Events:

```json
{"job_id": "<uuid>", "kind": "export", "operation_id": "export.raster.run",
 "state": "running", "stage": "tiles", "done": 12, "total": 40, "outputs": []}
```

`Engine.cancel_job(job_id)` acknowledges at once (state `cancelling`); teardown
completion is a later event, and `unknown_effect` reports a job whose external effect
cannot be proven absent. A retried `idempotency_key` returns the existing job. The CLI
gains `carto job list | cancel`. Rows with `kind: job` are the operations that will run
under it; `job.registry.list` and `job.registry.cancel` are reserved (owner #497).
Until then the ad hoc controls stay cited as they are (`MapExportControl.cancel`,
`TerrainOperationControl.cancel`, `cancel_terrain_render`).

**Amended 2026-10-13 (#497, PR #533), to match the code as merged:**

- `carto_session::JobRegistry` (module `jobs`), one per `Session` (`Session::jobs()`),
  `Arc`-shared with its own mutex, never the engine lock. Records: live jobs in
  registration order, then the terminal ones in the order they ended, kept in two rings
  of 64: exports and imports, and mirrored terrain renders, so canvas churn (one job per
  pan or zoom) never evicts the record an idempotency key returns; nothing is
  persisted.
  `JobRecord {id, kind, operation_id, idempotency_key, label, state, cancel_requested,
  progress: {stage, done, total|null}|null, outputs: [{path, published}], result,
  diagnostic, recovery_directory}`; every event is a full snapshot,
  `JobEvent {sequence, ..record}` (flattened), so the event JSON has `id`, not the
  `job_id` sketched above; `sequence` is monotonic per registry and events are delivered
  in sequence order. `schemas/jobs.schema.json` (a job list, `$defs` `JobRecord`,
  `JobEvent`) is generated by the capabilities example.
- Starting a job: `register_job(JobSpec) -> JobTicket::{New(JobHandle), Existing(JobRecord)}`;
  job-aware entry points return `Started::{New(T), Existing(JobRecord)}`
  (`capture_map_export_job`, `snapshot_terrain_import_job`, `import_prepared_raster_job`),
  each taking a `JobRequest {idempotency_key, label}`; the existing entry points delegate
  with `JobRequest::default()`, so every export and prepared import is a job without a
  caller change. `RasterExportJob::run_job`/`SvgExportJob::run_job` wrap `run` (stages
  `strips`/`files`); `run_registered(&JobRegistry, JobRequest, path, listener) ->
  Started<…>` registers (`JobRegistry::register_export`, label `Export <file>`) and runs,
  the one entry point the session, FFI and CLI use; a map export's handle rides capture → prepared → job (stages
  `prepare`, `rows`) and its outcome is the publication's (committed → completed with the
  published files; uncommitted → cancelled or failed; recovery required →
  `unknown_effect` with `recovery_directory`; publication is not a reported stage, its
  outcome is the terminal event). Terrain imports report `prepare` and `commit`; a raster
  import reports `commit` only (its preparation runs before the job is registered); a
  completed import's `result` is `{"layer_id": …}`. Raster imports use operation id
  `data.raster.import` (or `data.raster_url.import`), an action row, since no job row
  exists for them.
- Cancel: `Session::cancel_job` → queued jobs are `cancelled` at once, running ones
  `cancelling` (`on_cancel` runs: the export or terrain read control), `true`; a
  terminal job `false`; an unknown id `JobNotFound`. `finish` records `cancelled` only for
  a cancellation error (`SessionError::Cancelled`, `Terrain(Cancelled)`) with nothing
  published; any other error is `failed` with its text, also after a cancel request (a
  world-file or disk-full failure is not a clean cancel), and a cancellation error that
  still reports a published output is `failed` too, so `cancelled` always means no effect.
  The FFI's `Engine.cancel_job` cancels exports and imports through the registry alone,
  without the engine lock, so the acknowledgement is immediate; only a live terrain render
  takes the lock to reach its controller. Dropping a handle unfinished records
  `cancelled` if cancel was requested, else `failed` ("job handle dropped before
  completion"). Admission (#325): `JobAdmission::admit(spec, live) -> Admit | Refuse
  {reason} | Hold`, called under the registry lock; `Refuse` is
  `SessionError::JobRefused`, `Hold` keeps the job queued until `JobRegistry::release`.
  A job marked inline (`JobSpec::inline`, `run_inline()`: `import_prepared_raster_job`,
  which runs inside `&mut Session` under the app's engine lock) cannot wait, so a `Hold`
  for it is refused (`JobRefused`) rather than block every engine call; #325 should answer
  inline jobs with `Admit` or `Refuse`.
- Terrain renders are mirrored, not re-implemented: `terrain_render_status` (and
  `job_list`/`job_record`/`cancel_job`) reconcile the controller's statuses, one job per
  (layer, request id), events only on change. Idle and first-seen terminal statuses are
  no job; a retry is a new job; a request the controller renames on cancel (a `cancelled`
  status of the same layer under a request id no job has) ends the same job; a request
  replaced by another ends `cancelled` ("superseded"), never with the newer request's
  `ready` or `failed`; a live job whose request goes idle under the same id (the
  controller retired it on a model, visibility or CRS change) ends `cancelled`. Cancelling
  a queued render (waiting for capacity) records `cancelled` at once, a running one
  `cancelling` until the reconcile `cancel_job` runs after the acknowledgement. With no controller (terrain authoring closed) the statuses are
  empty and every live terrain job ends `cancelled`. Cancel routes to
  `cancel_terrain_render`. A render seen queued and then `ready` (it ran between two
  reconciles) is recorded `running` and then `completed`, never `queued → completed`.
- Transitions: queued → running | cancelled | failed; running → cancelling | completed |
  failed | cancelled | unknown_effect; cancelling → cancelled | completed | failed |
  unknown_effect (`JobState::can_become`). The registry refuses any other change of
  state; a handle finished without `start` passes through `running` first.
- Session close (`Drop for Session`, which is also how the FFI's `replace_session`
  closes the old session): queued and terrain jobs `cancelled`, running ones
  `unknown_effect`; the work is not stopped (an export published from a closed session
  still writes, as before), its later report is ignored. A closed registry refuses
  `register` (`JobRefused { reason: "session closed" }`) and keeps no observer; the FFI's
  export job objects resolve the engine's current registry when they run, so an export
  prepared before a revert or open is a job of the new session.
- Observers (`Session::set_job_observer`, FFI `Engine.set_job_observer`, kept across
  sessions): called on the thread that changed the job, or the one already delivering,
  possibly with the engine lock held; they must not call into the engine synchronously.
  No outbox in the FFI. CLI: `carto job list <package> [--json]`, `carto job cancel
  <package> <job_id>` (process-local: a freshly opened package has no jobs, so these see
  no job of another process, the app's included; cross-process visibility is #538),
  `carto export --idempotency-key` (keys likewise per process), and
  `carto --events export` prints each `JobEvent` as a JSON line.
- Manifest: `job.registry.list`, `job.registry.cancel` and the new `job.registry.observe`
  cite the bindings, `pending-adapter` on #43 with owner #43 (as #496's rows; the
  validator requires the owner to be the pending issue). `Session.set_job_admission`
  and `Session.jobs` are excluded as plumbing.

**Amended 2026-10-14 (#538):** cross-process job visibility is a job journal, not an IPC
endpoint.

- Mechanism: an append-only JSONL journal per document, outside the `.bcarto` package
  (ADR 0003: `NSDocument` writes packages atomically, so a journal inside one would be
  replaced by the app's next save), keyed by #496's `document_id` as #324 keys
  `Conversations/<id>.sqlite`:
  `<root>/<document_id>/<started_unix_ms>-<pid>-<nonce8>.jsonl`, root
  `~/Library/Application Support/Better Cartography/Jobs` (`default_job_journal_directory()`;
  `CARTO_JOB_JOURNAL_DIR` set to a path overrides it, set to an empty value turns
  journaling off). One file per (process, session), created on its first event, written
  only by its owner, read by everyone. Line 1 is `JournalHeader {journal: 1, document_id,
  pid, started_unix}` (`schemas/jobs.schema.json#/$defs/JournalHeader`); every later line
  is one `JobEvent` exactly as `carto --events export` prints it. A file's records are its
  last event per job id; unparsable and incomplete (no trailing newline) lines are
  skipped.
- Liveness: the writer holds `flock(LOCK_EX)` on its file until its session closes; a
  reader that obtains `LOCK_SH | LOCK_NB` knows the writer is gone (the kernel releases
  the lock when a process dies, so pid reuse does not matter), checked before the file is
  read. A gone writer's non-terminal records read `unknown_effect` with diagnostic `the
  process that ran this job (pid N, started T) is gone before it reported an end`, the
  #497 crash contract; terminal records read as written. A session that closes normally
  has already journaled its close events. Opening a journal prunes gone writers' files
  older than 7 days and beyond the 64 newest of the document.
- `carto_session::JobJournal` (module `job_journal`) is a `JobObserver` that the registry
  feeds through its outbox, outside the registry lock, best effort (a failed write disables
  it once with a warning and releases its lock), and a reader (`read_others`, `record`,
  `find_key`, static `read_all(root, document_id)` for #540). `JobRegistry::set_journal`;
  `Session::set_job_journal_directory(Option<PathBuf>)` (`None`, the default, journals
  nothing, so tests stay hermetic) re-keys the journal when the document id changes
  (`load_project_json`, `fork_document_identity`, `adopt_document_identity`). FFI:
  `Engine.set_job_journal_directory(path: Option<String>)`, `None` = the default root,
  applied to every later session; the app calls it once in `MapDocument.init()`. The
  CLI applies `default_job_journal_directory()` in `open_cli_session`. Manifest row
  `host.settings.set_job_journal_directory` (pending #326).
- `JobRegistry::list` / `Session::job_list` / `Engine.job_list`: own live, own terminal
  (unchanged), then other files' records (per file in name order: live, then terminal; at
  most 64 others' terminal records), de-duplicated by id, own wins. `record` falls back to
  the journal. `register` with an idempotency key: own table first, then the journal
  (`JobTicket::Existing`, nothing started). The admission hook sees own live jobs only.
- Cross-process cancel is **not supported**: cancel of a journaled id is `false` once it
  is terminal; a live one is refused, `job <id> was started by another process (pid N);
  cancelling it from here is not supported (#538): cancel it where it runs`; an unknown id
  is `JobNotFound`. `carto job cancel --help` and the `job.registry.cancel` row say so.
  `carto export --idempotency-key K` with a recorded K prints `existing job <id> <state>`
  and `wrote <path>` per published output; exit 0 for completed/queued/running/cancelling,
  exit 1 (diagnostic on stderr) for failed/cancelled/unknown_effect.
- Not journaled: mirrored canvas terrain renders (no external effect, no key, cancelled
  through the controller only; their per-pan churn would grow the file without bound).
- Known limits: two processes racing the same new key both run (no cross-process lock);
  `flock` on a network home directory may misreport liveness (a lock error other than
  "would block" counts as alive, so no job is declared lost on a guess); a Save As while a
  job runs leaves that job's earlier events under the old document id, where they read
  `unknown_effect` once the old journal is closed.

**Amended 2026-10-14 (#325):** the admission hook reaches Swift, and its policy lives in
the app's resource coordinator (CartoAgent `Coordination/`), the single policy owner (M6
#70 extends it; the engine keeps none).

- FFI (`carto-ffi/src/jobs.rs`, appended): `JobAdmissionRequest {kind, operation_id,
  idempotency_key, label, inline}` (`JobSpec` without its cancel hook), `Admission ::
  Admit | Refuse {reason} | Hold` (mirrors `carto_session::Admission`), the foreign
  callback trait `JobAdmission::admit(request, live: Vec<JobRecord>) -> Admission`
  (adapted by `AdmissionRelay`, as `Relay` adapts `JobObserver`), `Engine.set_job_admission(
  Option<JobAdmission>)` (kept across sessions like `set_job_observer`: `replace_session`
  re-installs it on open, new and revert) and `Engine.release_job(job_id) -> bool`
  (registry only, no engine lock; `true` when the job was held). Swift:
  `setJobAdmission(admission:)`, `releaseJob(jobId:)`. Both exports are EXCLUDED plumbing
  in the manifest completeness check, like `Session.set_job_admission`.
- `admit` runs under the registry lock on the registering thread, possibly with the engine
  lock held: it decides from a snapshot and never calls the engine. An inline job gets
  `Admit` or `Refuse` only (the registry still refuses a `Hold` of it).
- Mirrored terrain renders never pass through `admit`: `reconcile_terrain_jobs` inserts
  them without it, and the render controller's own `WaitingForCapacity`/`capacity_epoch`
  scheduling and `process_terrain_budget` ledger (engine-internal, unchanged) decide when
  they run. The coordinator records them as live jobs (`kind: terrain_render`) and counts
  the running ones: at warning pressure a running render holds new exports and imports.
  No rule holds, refuses or cancels a render, and nothing reserves `.terrainRender` or
  `.kvCache` yet. The reservation interface exists; its declaring call sites belong to #329 (KV cache
  per generation) and M6 #70 (renderer, terrain and database budgets). A caller that must
  stop a render uses `EngineJobBridge.cancel(jobID:)` (`Engine.cancel_job`).
- A held job is never out of reach of its Cancel: the UI's cancels are not the
  registry's, so the held runner polls its own one while it waits
  (`JobHandle::start_unless_cancelled`, every 5 ms, without the registry lock) and a
  `true` cancels the queued job through the registry. The probe is the new
  `ExportListener.cancel_requested()` for SVG/raster exports (`run_registered_unless_cancelled`)
  and the `TerrainReadControl` token for map exports (`MapExportControl.cancel`) and
  terrain imports (`TerrainOperationControl.cancel`). `release_job` answers `false` for a
  job cancelled while held.
- Policy (Swift `AdmissionDecider`), process-wide (one coordinator for every open
  document): critical pressure refuses every job; warning pressure holds an export or
  import while another export or import is in flight (admitted or released and not ended)
  or a terrain render runs, in any engine; otherwise admit. The coordinator releases held
  jobs (`release_job`), oldest first across engines, one at a time at warning once nothing
  heavy is in flight, all of them when pressure returns to normal, none at critical. A
  bridge's detach releases the jobs still held for its engine.

**Amended 2026-10-14 (#565):** warning-pressure admission closes two races and the
pressure level is seeded at launch. Swift only (CartoAgent `Coordination/`); no engine,
FFI, CLI, JSON, operation-id or job-event change.

- Held count: `AdmissionSnapshot.heldExportOrImportCount` (additive, init default 0) is
  the process-wide number of exports and imports the hook held and the coordinator has
  not released, including one whose `queued` event has not reached the coordinator yet.
  `AdmissionBox.admit` counts a held export or import in the same critical section as an
  admitted one, so two engines' hooks cannot interleave a hold and an admit. At warning
  pressure `AdmissionDecider` holds a new export or import while
  `runningExportOrImportCount + runningTerrainRenderCount + heldExportOrImportCount`
  (each maxed with `live`) is above 0: a new job never passes a held one (FIFO across
  engines, oldest released first). Critical still refuses; an inline job is still never
  held.
- Release rule: at warning the coordinator releases the oldest held job only when its
  own view (no heavy job in flight in any bridge it has heard from) and the bridges'
  `AdmissionBox.current` (`runningExportOrImportCount == 0 &&
  runningTerrainRenderCount == 0`) agree. The box already counts a job admitted on
  another engine whose `queued` event has not reached the actor; the actor still counts
  a job whose end it has not handled. A released job counts in flight from its release.
  All held jobs are released at normal, none at critical (unchanged).
- Seed: `SystemMemoryPressureSource` starts at the kernel's current level, read in init
  through an injectable reader (`init(queue:kernelPressure:)`, default
  `readKernelPressure()` = `sysctlbyname("kern.memorystatus_vm_pressure_level")`): 1 →
  normal, 2 → warning, 4 → critical, unknown or unreadable → normal. A coordinator
  created over it starts at that level (`snapshot().pressure`, the admission snapshot)
  without a `pressureChanged` event; `levels` still streams changes only.
- Render-hold rule (provisional): At warning pressure a running terrain render holds new
  exports and imports until that render ends; the coordinator never holds, refuses,
  pre-empts or cancels a render. The delay bound is one render's duration; nothing
  bounds a continuous stream of renders, which can starve a held export (its Cancel
  still works). Provisional until the owner rules on the #325 terrain-render hook, which
  may replace this rule.
- Contract break already on main (PR #561, `4a7f6ce`): the foreign UniFFI trait
  `ExportListener` (`carto-ffi/src/lib.rs`, `#[uniffi::export(with_foreign)]`) gained the
  required `fn cancel_requested(&self) -> bool` (Swift `func cancelRequested() -> Bool`).
  Every Swift conformer must implement it, returning its own Cancel flag; it is polled
  about every 5 ms on the export thread only while the admission hook holds the job,
  before any `progress`, and must not call the engine. Conformers on main:
  `ExportProgressRelay` (`app/Sources/Export/ExportRunner.swift`) and `CancellingListener`
  (`app/Tests/JobObserverTests.swift`); a branch adding a conformer (export UI, #329's
  runner listeners) adds the method.
**Amended 2026-10-14 (#563):** the journal's reader race, list cost and re-key outcome,
to match the code as merged. File names, `JournalHeader`, `JobEvent`, `JobRecord`, the
FFI, the CLI and the `job.registry.*` rows are unchanged.

- Creation is staged: a journal file is created as `<stem>.tmp` (`create_new`), locked
  `flock(LOCK_EX)`, given its header, then renamed to `<stem>.jsonl`. The lock rides the
  inode, so a reader never sees a `.jsonl` before its writer holds the lock or without
  its header, and never reads a `.tmp`. Opening a journal also prunes every `.tmp` whose
  writer is gone (a crash between staging and renaming), whatever its age; a staged file
  pruned in the instant before its lock fails to rename and is restaged under a new name
  (up to three times).
- Reads are incremental: each `JobJournal` caches, per file path, the header, the byte
  offset after the last complete line parsed and the last record per job id. Files are
  append-only, so the length validates the entry: a longer file is parsed from the cached
  offset only, a shorter one from scratch, an unchanged one not at all (no mtime is
  needed). Liveness is rechecked on every call, before the read. A call costs one
  `read_dir` and, per journal file of the document (64 gone ones at most, plus live
  ones), one `open`, one non-blocking `flock`, one `stat` and the parse of the bytes
  appended since the previous call. `read_all` uses a throwaway cache.
- Host-context job cards (`ContextSnapshot.jobs`, `ContextSection::Jobs`, shape
  unchanged) hold this session's jobs plus other processes' live jobs of the document;
  other processes' terminal and `unknown_effect` records are only in `job.registry.list`
  (`Session::job_list`, `Engine.job_list`, `carto job list`).
- Re-key rule: when `set_journal` replaces the journal (Save As, adopt, another project)
  while exports or imports are live, the old journal is retired for exactly those jobs:
  their later events, the terminal one and `close()`'s `unknown_effect`/`cancelled`
  included, are written to the file they started in, which keeps its lock until the last
  of them is written. A job's events go to the journal it started in, never to two; jobs
  registered after the re-key go to the new journal only. This supersedes the #538 limit
  above: a job running at a Save As stays `running` under the original document id and
  then reads its real outcome there (a keyed retry against the original returns it as
  `Existing`); it is not listed under the copy's id by other processes, though the
  app's own list has it.
- Unchanged: cross-process cancel is refused, naming the pid; it is not transported.

**Amendment source draft 2026-10-15 (#683; acceptance pending):** an explicit CLI
host command may deliver exact-owner cancellation over a bounded local Unix
socket. This supersedes the cross-process refusal above only for
`carto job cancel <package> <job-id> [--json]`. Controlled capability invocation,
`Session::cancel_job` and FFI cancellation retain their existing policy and
process-local authority; neither journal metadata nor a tool argument grants
cross-process permission.

- The authentication boundary is the local OS account: both connected peers must
  have the same kernel-reported effective UID. A fresh `/tmp/carto-job-<random>`
  directory is 0700 and its `cancel.sock` is 0600. The short random path avoids
  macOS `sockaddr_un` limits without a shared fixed socket or reliance on long
  `TMPDIR` paths. Client checks reject symlinks, nonprivate ownership/modes and
  device/inode replacement across connect. This boundary trusts same-UID code;
  it does not claim isolation from malicious code already running as that user.
- An optional `JournalHeader.cancel` supplies protocol-v1 address facts: endpoint,
  original document/session incarnation, registry UUID and journal owner nonce.
  Legacy headers remain readable. A bounded inspect-target roundtrip obtains the
  owner's immutable registration UUID and fresh entry nonce. The cancel roundtrip
  repeats that exact target, including the job UUID. Owner validation and the
  existing registry cancellation transition share one critical section; original
  controller/observer hooks run after releasing the lock. A UUID collision across
  journal owners is refused instead of selecting another registry. PIDs are
  diagnostics, never authority or signal targets.
- There is at most one listener per existing registry, reused by Save As journal
  generations; it owns no second job registry or agent loop. At most 64 listeners
  per process, each with a 256 KiB stack, kernel backlog 8 and one sequential active
  connection. Frames are strict JSON, at most 4 KiB, with version and echoed request
  UUID. Connect/read/write use nonblocking sockets and an absolute two-second
  roundtrip deadline (at most two roundtrips per CLI request). Descriptors are
  close-on-exec; macOS uses `SO_NOSIGPIPE`, Linux `MSG_NOSIGNAL`. There are no
  per-request worker threads, arbitrary invocation, start/retry operations or
  file destinations in this protocol.
- Save As keeps the old job bound to its original journal/nonce and preserves the
  shared physical owner. Close may record `unknown_effect` while work remains
  physically owned. The actual physical lease retains the original journal,
  writer `flock` and endpoint until settlement. `--json` reports acknowledgement,
  logical state and actual physical `pending|settled|unknown` separately. It never
  calls an unknown effect finished. Published output remains an external effect
  and cancellation does not promise to rewind it.
- Same-document JSON replacement/revert also rotates the journal when its actual
  session epoch changes, even if root/document UUID and registry remain equal.
  Original live jobs keep their original journal and physical writer lock; new
  jobs bind the new incarnation/nonce.
- Per-request unwind containment preserves the single listener. Exact-owner
  cancellation contains observer callbacks individually and invokes its hook
  independently once, so observer panic cannot skip cancellation. Callback panic
  returns unknown acknowledgement; an optional observed target/state/physical
  snapshot is explicitly `owner_memory_snapshot` at its captured registry
  sequence, without an acknowledged boolean or claim of journal durability.
  Unexpected handler panic without provable facts includes no observation. A
  possibly executed hook is never automatically retried. Ordinary in-process
  observer propagation outside this boundary stays unchanged.
- A timeout or lost reply after cancellation may mean acknowledgement is unknown;
  the client never retargets another owner, restarts/retries the effect, or writes
  a terminal journal event. Dead owners retain the existing unknown-effect/key
  inspection contract. Known terminal legacy records may report physical unknown.
  Normal endpoint cleanup checks its pinned directory/socket identities and never
  recursively removes replacement contents. Process death may leave private
  endpoint/staging artifacts; these are not clean-cancel evidence.
- Endpoint creation or capacity failure leaves ordinary jobs and their journal
  functional, with no advertised cancellation endpoint. The existing deny-network
  confinement profile is unchanged. If it denies Unix socket creation/connect,
  cross-process cancellation is unavailable; existing owned pipe Stop and exports
  retain their contracts. Actual sandbox compatibility and different-UID tests must
  be recorded explicitly; source presence or a same-UID mock does not qualify them.
- The distinct `job.owner.cancel` row records this implemented CLI/shared-host
  behavior but remains `pending-adapter`, owner #629. Controlled dispatch cannot
  call it. #629 owns typed native authorization and actual owner-fact capture,
  #326 the full capability inventory, and #691 full native activation. The model
  supplies only the existing job UUID; hidden incarnation/registration values are
  obtained and validated by the host client. #683 does not complete that exposure
  gap or the overall full-agent capability gate.

The source design and pending exact two-process/CI evidence are in
[`docs/m3/683-owner-bound-cancel.md`](../m3/683-owner-bound-cancel.md). This amendment
does not claim #683, #497's retained cancellation acceptance, or #50 passed.

**Amended 2026-10-16 (#629): typed native owner cancellation.** The distinct
`job.owner.cancel` row is host-only. The targeted document's native adapter asks
for an explicit user decision; ordinary controlled `invoke` remains unavailable
and ordinary `cancel_job` retains its process-local authority. The model supplies
only the existing job UUID. An opaque native proof captures the original run,
document/incarnation, revision and registry. Off MainActor and outside the session
lock, it prepares one actual local or authenticated remote owner/registration/entry
target, then claims the original Stop/lifecycle/revision admission immediately
before cancelling that exact target. No later journal resolution or automatic
effect retry occurs. Missing exact identities, ambiguous owners and unavailable
transport refuse; a nonjournaled local job remains accessible only through its
existing local registry path.

The proof serializes concurrent callbacks and retains its first actual outcome,
including preparation failures and unknown acknowledgements. A successful request
receipt can say `cancelling` with physical `pending`; it never means the worker has
settled. An authenticated `unknown_effect` observation is a denied outcome with
the actual receipt diagnostic, never success. Known terminal observations preserve
their true acknowledgement and physical state. Stop or replacement before issuance
prevents cancellation; after issuance the original callback facts are retained.
Save As keeps original live jobs under their original document identity, Close
cannot erase physical ownership, and already published output is not undone.
Actual separate-process staged exports exercise this native proof alongside CLI
observations; AppKit/FFI tests additionally traverse the typed document adapter.
These tests do not substitute for full-agent model, sandbox or hardware qualification.

### Registry ownership and `invoke`

The registry and the dispatcher are Rust-owned, in `carto-session`, so that `cargo
test`, the CLI and the headless runner (#331) exercise exactly what the app does.
Swift does not keep a second list: #502 builds each Foundation Models `Tool` at
runtime from `schemas/capabilities.json` with `DynamicGenerationSchema` (tool name =
id with dots replaced by underscores) and forwards it to `Engine.invoke`; the control
tools `discover_capabilities`, `inspect`, `switch_phase`, `ask_user` and `finish` are
never routed away by `DynamicProfile`. The policy service lives in
`carto-session::policy` and is enforced inside `invoke` (#322); the approval UI and OS
consent are Swift.

**Amended 2026-10-16 (#48): bounded compound layer presentation.** A phase is a
ranking/presentation boundary, not permission to dispatch. When a request names
implemented layer work in the active phase, its explicitly cited or ordinary
hinted implemented operations requiring the shared `layer_id` target type may
also compete for the same five domain-tool slots. This allows a stroke edit and
an opacity edit to remain available together with the real layer-ID prerequisite
read. All five controls and the ten-tool total remain unchanged. Rows come only
from the same host-filtered catalog; unknown identifiers, unrelated operations,
unavailable operations and other target families are not added by this rule.
Other work retains phase switching. This changes no engine capability scope,
permission, approval, idempotency, revision or Stop admission, and performs no
automatic SDK retry or effect replay. Actual-model completion still requires
separate observed effects, complete results and a correct final answer.

**Amended 2026-10-16 (#48), simple-style presentation:** actual local-model feedback
showed an unused whole-style schema contributing 24.6 KB of a 31.5 KB tool list for
simple stroke/width edits. For ordinary supported simple fields, present the narrow
implemented setters and actual reads from the same host-filtered catalog, plus other
explicitly requested or hinted work, instead of unrelated default fillers. Explicit
full-style IDs and advanced rules/SQL/symbol intent retain the complete typed tools.
Missing or unavailable shorthand does not hide an available full tool. The existing
five domain/five control budget, typed schemas and dispatch authority do not change.
The model is directed to use already exposed tools, perform requested verification reads
and invoke the real `finish` tool. JSON prose is not a control call, and no continuation
replays a mutation. Actual provider outcomes and qualification remain separate gates.

A schema-validated, policy-checked dispatch by stable operation id is the intended
mechanism, not the forbidden generic escape hatch. What remains forbidden is an
unvalidated JSON/SQL mutation, a `configure_*` tool without tested parameter coverage,
a broad exclusion such as "advanced styling", and any shell or computer-click fallback
that masks a missing API.

**Amended 2026-10-13 (#535):** the FFI entry is `Engine.invoke(operation_id: String,
arguments_json: String, expected_revision: Option<u64>, idempotency_key: Option<String>)
-> Result<String, EngineError>` (Swift `invoke(operationId:argumentsJson:expectedRevision:idempotencyKey:)`),
and the CLI's is `carto capability invoke <package> <id> [--args <json|->]
[--expected-revision N] [--idempotency-key KEY]`, the same flag name as `carto export
--idempotency-key` (#497). The key is #324's `OperationKey.description` of the tool call,
request metadata rather than an argument: the engine passes it opaque and unchanged (it
never parses, trims, length-checks or rejects it) through
`InvokeRequest::with_idempotency_key`. #502 passes it on every tool call, not only job rows,
and reuses it when it retries after a crash or timeout. `capability.registry.run` forwards
the outer key to the inner request, handlers read `Arguments::idempotency_key()`, and #497
maps it to `JobRequest.idempotency_key`, so a repeated key returns the existing job; rows
that start no job ignore it. The parameter is last so approval parameters (#322) append
after it.

### Host context, CartoAgent package and proposal staging (cross-references only)

- Host context (#323): the app pushes `Session::set_host_context(HostContext {
  document_id, selected_layer_ids, selected_feature_ids: Vec<(String, i64)>,
  selected_label_ids, view_extent: Bbox, canvas_size: (u32, u32), revision })`; the CLI
  and #331 set it from a flag or script step.
- Agent package (#41): `app/Packages/CartoAgent`, a SwiftPM target depending on
  `CartoEngine`, `mlx-swift-lm` and `swift-transformers`, used by the app and the #331
  headless executable. Local inference only; no cloud provider,
  `PrivateCloudComputeLanguageModel` or network fallback.
- Proposal staging (#501/#330): `Session::fork_for_proposal(&self, revision: u64) ->
  Result<ProposalSession, SessionError>`, a shadow project sharing the database
  read-only, at most three live variants, replayed through #44's commit.

**Amended 2026-10-13 (#323).** `HostContext` (in `carto_session::host_context`, schema
`schemas/context.schema.json#/$defs/HostContext`) has exactly the fields `document_id`,
`revision`, `selected_layer_ids`, `selected_feature_ids` and `selected_label_ids`
(`[layer_id, feature_id]` pairs), `view_extent` (`{min_x, min_y, max_x, max_y}`) and
`canvas_size` (`[width, height]`); a context for another document is refused, one read at
an older revision is reported as `host_is_stale`, and a push commits nothing. The app
pushes it from `HostContextSync` on every selection, view or revision change, the CLI
from `carto capability invoke --host-context <file>`. `document.changes.observe` is now
an implemented, non-draining inspection over the events `take_change_events` has
delivered (at most 64, `since_revision`); the FFI change observer stays the push channel
and still sees each event once. New rows, all `implemented` and owned by #323:
`host.context.set`, `host.context.get`, `agent.context.get` (the budgeted project card),
`agent.context.list` (paged inspection), `agent.reference.query` (deterministic
resolution to a target scoped to `(document_id, revision)` or one `needs_input`),
`agent.constraint.list`, `agent.constraint.add`, `agent.constraint.set` and
`agent.constraint.remove` (user constraints, session state whose provenance has no
agent value); `host.selection.get` is implemented too.

**Amended 2026-10-16 (#554): same-document context replacement.** Revert and
package reopen in an existing session retain the same document UUID's confirmed
constraint records, host context, stale references and bounded change ring.
Selection and constraint scopes are checked against the replacement contents:
removed layers become stale rather than acquiring a new target, and the old host
revision stays visibly stale until the host supplies a fresh context. Replacement
with a different document clears this state. Context copying/invalidation precedes
the publication permit; authorization and run controls are never adopted.

JSON replacement also discards ordinary pending/granted approvals and scope grants,
including equal-revision different-UUID replacements. Trusted receipts and the
user-event watermark remain invalidated so replacement cannot re-attest an old
event; a bare default policy state would incorrectly revive that event (#556).
The prepared policy candidate is published with the replacement, outside which
no decision is transferred. #555 still owns post-commit pruning, inspection staging
bounds and the CTE safety tests.

The project card retains every current-revision pending approval even when the
required sections exceed its budget. This is context, never permission to resume
an action. The `user_explicit`/`user_confirmed` provenance enum is a factual claim,
not authentication: all constraint mutations retain #322's settings-change gate
unless #556/#329 supply an exact one-use request authorization from an actual fresh
user event. A model-selected event ID, restored record or compacted summary cannot
mint that authorization. Keep that gate if constraint wording or routing changes.

The remaining #323 fresh-process structured-constraint persistence/replay and
goal/constraint/unresolved-question compaction integration remain open under
#323/#540 and #50. The production runner already restates its current goal and
stored confirmed constraint facts for every generation; this does not establish
automatic engine-record persistence or replay. Those runtime integrations must
restore facts only, preserve document/scope/lifetime and invalidate removed targets,
and never replay approvals, leases or effects. #554's same-session replacement
tests do not establish those gates or close #323.

### Automated label/style constraints (#602, engineering contract)

Capability invocation (including ordinary CLI capability calls), change-set begin,
commit and agent selective revert enforce live `preserve_manual_labels` and
`restrict_region` constraints through shared preparers with explicit capability
intent. Direct native manual setters and chronological Undo remain available;
`ChangeOrigin` and an agent-control token never supply an exemption. Commit
re-preparation checks constraints added without a project revision change.

The stable refusal is `denied` with `reason_code: policy.constraint`, operation-ID
`scope`, and an optional bounded `diagnostic` (768 Unicode scalars) naming the
constraint/layer, fixed cause and explicit revise/rebind/revoke remedy. Diagnostic
text is evidence, never authority. Ordinary approval/scoped grants cannot bypass
it. #556's trusted-user authorization remains the only existing path to revise
constraints; no one-use override is introduced. Absent diagnostics retain the old
wire shape and decode compatibility. Existing edit Boolean results remain;
change-set `/labels/<feature_id>`, `/labels`, `/style` records are the diff surface.

Preservation protects existing overrides; exact no-ops and absent-to-new overrides
remain allowed under preservation alone. Regional preservation protects possible
feature-bounds intersection or an old/proposed explicit position inside its region;
unknown membership stays protected. A restrict-region rule refuses layer-wide
styles and requires whole transformed feature bounds plus old/proposed explicit
positions inside every applicable region for feature-wide label edits. Bounds are
conservative, inclusive and have no tolerance expansion; no representative anchor,
partial style or automatic placement footprint is invented. Unknown/local-unavailable
geometry or failed transforms refuse without source acquisition. A strict local
data proof requires equality with the projection-domain-clipped original and finite
full transformed bounds through the existing SQL transform. The existing WKB reader
verifies every original/mapped XY coordinate, bounded to 65,536 points, 4 MiB WKB
and 32 collection levels. Any invalid/empty/null/clipped/oversized proof refuses;
visible-render extent semantics are not broadened. Bulk clear is atomic. `view.feature.query` is unchanged/unclipped and gains no read authority.

The proof admits only stored columns of a verified noninternal, nontemporary
`main` base table in the original project catalog. Parameterized system metadata
precedes source-named SQL; verified catalog/schema/table identifiers are explicitly
qualified. The catalog name/OID survives clone/read capture, so search paths,
`USE`, attached databases, views and path replacement scans cannot select a new
source. Additional noninternal catalogs and generated/default expressions on
geometry or an explicit row ID conservatively make proof unavailable. Target-only
column metadata avoids binding unrelated views. Shared transform/domain SQL gains
explicit system function selection for this proof; project macros cannot supply
spatial predicates or transforms. Native default SQL construction is unchanged.

The engine captures optional `ConstraintRecord.region_crs` from the actual project
on region creation or explicit region/scope rebind; model-supplied CRS cannot select
authority. Wording/active/expiry updates do not rebind. Historical missing metadata
and current CRS mismatches refuse relevant automated writes until an explicit
authorized rebind/revoke; restored facts never silently acquire a CRS. A group scope
covers descendants; stale-only scoped IDs never become document-wide, and exact
restored IDs regain protection. `is_live` remains authoritative. #554 owns context
persistence across same-document replacement; the #672 preview guard and #691
activation gate stay intact. This is an engineering implementation/review contract,
with source/runtime/native/model acceptance recorded separately in #602 evidence.

## Alternatives considered

- A Swift-owned registry (one `@Generable` tool per operation, as the M0 spike) —
  untestable from `cargo test`, the CLI or the headless runner without the app, and
  hundreds of Swift types drifting from the Rust validation.
- Generating the manifest from code annotations (a proc macro on `Session` methods) —
  rows are user operations spanning several functions and three surfaces; an
  annotation per function would recreate the per-function list this ADR avoids.
- A script (grep/ripgrep) for the completeness check instead of tests — tests run in
  `cargo test --workspace` and `make test` without extra tooling, read the real clap
  tree (`Cli::command()`), and fail with the missing names.
- `carto capability list --json` as the generator — #43 adds that command; generating
  from an example keeps #321 free of CLI surface and mirrors `carto-core`'s schemas.

## Consequences

- `schemas/capabilities.json` is the one list of what the app can do; the matrix in
  `docs/m3-status.md` is computed from it.
- Every later PR that adds a public `Session` method, a UniFFI export, a `carto`
  subcommand, a menu action, a sheet or an inspector must add or extend a row in the
  same PR, or CI fails.
  In particular whichever of #496, #43 and #497 merges after #321 adds rows (or
  bindings on the reserved rows) for its new exports and subcommands:
  `document.identity.get`, `document.revision.get`, `document.changes.observe` plus
  rows for `set_change_origin`, `fork_document_identity` and `check_revision`;
  `capability.registry.list|describe|run` (`run` is the `invoke` entry); and
  `job.registry.list|cancel`.
- An adapter issue moves a row to `implemented` only with its conformance tests in
  `tests`; `validate()` refuses an `implemented` row without tests.
- Terrain v2 (#477), M4 and later milestones extend the manifest in their own
  implementation work, changing `unavailable` rows to real ones.
- ADR 0004's "each tool wraps one `carto-session` command" is refined: tools are
  derived from manifest rows and dispatched through `invoke`.

**Amended 2026-10-14 (#519).**

- Effect table: a protection change (`layer.lock.set`, `host.terrain_authoring.set`, the
  ids of `policy::PROTECTION_ROWS`) carries the `user_consent` prerequisite whatever its
  effect class, and `capabilities::validate()` refuses a row in `PROTECTION_ROWS` without
  it. Their reason code stays `policy.protection_change`: `rule_for` tests
  `PROTECTION_ROWS` before the generic `policy.user_consent` rule. Adding a protection row
  means adding its id to `PROTECTION_ROWS` and `user_consent` to the row.
- `export.raster.run`'s `bits` is an `integer` argument documented "8 or 16", not a string
  enum. The row keeps `version: 1`: it is `pending-adapter` with no handler, so no caller
  could invoke it, and a type correction on such a row is not an incompatible change. The
  version rule applies once a row is `implemented`. The 8/16 range check belongs to the
  handler #506 adds (`validation_error` code `range` at `/bits`).
- `capabilities::RESERVED` lists the `pending-adapter` rows that name an operation their
  owner has yet to add, so they cite no binding. `validate()` refuses a pending row with no
  bindings that is not in `RESERVED`, a reserved row that is not pending or cites bindings,
  and a `RESERVED` id that is not a row. A reserved row that gains a binding leaves the list
  in the same change. The list is empty today: #496, #43, #497, #324 and #502 gave every
  former reserved row bindings.
- `pending-adapter` therefore means that the operation exists in the engine, CLI or app,
  or is reserved (`RESERVED`) for the M3 issue `owner` that adds it, and `owner` owes the
  agent path. Its serialization is unchanged.
- `edited_state_has_inspection_rows` is a heuristic, not a proof of inspection coverage. It
  checks available undoable rows only. An edit passes when its `INSPECTED_BY` entry names an
  available inspect row or, without an entry, when any available inspect row shares its
  `domain.object` prefix. It does not check that the inspect row reads the edited field.
  Extending it to non-undoable rows would pull in the settings rows; that is left to the
  issues that add their inspections.
- #496's shipped names (`Session::revision`, `ChangeEvent`,
  `ChangeObserver::document_changed`, `Session::take_change_events`,
  `Engine.set_change_observer`) supersede the #321 summary names (`project_revision`,
  `ChangeObserver::changed`).
- `carto --events` prints each change event line immediately before the package save
  (`carto-cli/src/main.rs::save_cli_session`). That is after anything the command printed
  before saving and before the post-save success line, which a failed save never prints.
  Test: `events_print_each_commit_before_the_saved_line_and_describe_reports_revisions`.
  This restates the PR #514 amendment as the contract.
**Amended 2026-10-14 (#44).** Agent edits are prepared change-sets, never a History
transaction held across a turn. `carto_session::changeset` holds the types (schema
`schemas/changeset.schema.json`, `$defs` `ChangeSetSpec`, `ChangeStep`, `ReadScope`,
`Precondition`, `Conflict`, `ChangeSetRecord`, `ChangeSetState`) and
`Session::{begin,commit,revert,cancel}_change_set`, `change_set`, `change_sets`.

- Spec: `{"operation_id", "label" (1–80 chars), "expected_revision"?, "reads"?: [{"kind":
  "document"} | {"kind": "layer", "layer_id"}], "steps": [{"operation", "arguments"}]}`.
  `operation` is one of `changeset::STEP_ROWS` (`layer.opacity.set`, `layer.blend.set`,
  `layer.visibility.set`, `layer.name.set`, `layer.scale_range.set`, `layer.style.set`,
  `label.override.set`, `label.override.remove`, `view.extent.set`); `arguments` are
  validated against that row's argument schema (problems at
  `/steps/<i>/arguments/<field>`), then the row's preparer runs the direct call's own
  checks (`Session::prepare_<name>`: ranges, parsing, style validation, locks, the
  unchanged test). Every `prepare_<name>` has the one signature `pub(crate) fn
  prepare_<name>(&self, …) -> Result<Option<Box<dyn Command>>, SessionError>`;
  `prepare_layer_visibility` and `prepare_view_extent` always return `Some`, because
  their direct calls record a step even when nothing changes, and the change-set
  preparer makes the unchanged test for them. The change-set preparer
  (`changeset::Preparer = fn(&Session, &mut Arguments) -> Result<PreparedStep, _>`)
  wraps `prepare_<name>` and adds the target, path and value before; `PreparedStep.command`
  is that `Option<Box<dyn Command>>`. A `view.extent.set` step requires a finite
  extent with min < max on both axes; invalid input is `range` at
  `/steps/<i>/arguments/extent`. A step row must run without approval or consent of its
  own (`policy::rule_for` is `Allow`, no `user_consent`, not a protection row), since it
  commits under `agent.changeset.commit`'s policy; `begin` refuses any other row and a
  test pins `STEP_ROWS` to such rows. One step per value (`duplicate_target`). Other rows (data, tree moves,
  grouping, CRS, terrain) are refused at `begin` (`enum` at `/steps/<i>/operation`) until
  their adapter adds a preparer and extends `STEP_ROWS`; the adapters' invoke handlers of
  these rows call the same `prepare_<name>`.
- `begin` records the document id, the revision, each write target's layer revision and
  value before, and each read scope's revision; it opens no transaction, commits nothing
  and emits no event. A repeated `operation_id` with the same canonical spec returns the
  existing record; another spec is `validation_error` `operation_id_reused`.
- `commit` checks, under the session (the app's engine lock): the document is the one
  prepared against (a different `document_id`, or a revert to the saved file through
  `continue_revision`, is `document_replaced`); when the revision moved, a `document`
  read is `read_changed`, a read layer whose revision moved is `read_changed`, a removed
  target is `target_removed`, and a target whose value is no longer `before` is
  `value_changed` — while an unrelated edit of the same layer (its revision moved, the
  value did not) is preserved. Conflicts apply nothing. Then every step is prepared again
  (a lock taken since is `SessionError::Locked`, the record stays `prepared`) and all
  commands run in exactly one `History::transaction_for(label, Some(operation_id))`:
  one undo step, one revision, one change event. A failed command reverts the others
  (`failed`); a failed revert as well moves the revision and the record is
  `integrity_error`, the steps' `after` values and `diagnostic` its evidence.
- `revert` restores `before` only where the current value equals `after` (what the
  change-set wrote); a value changed since is `value_changed` and nothing is reverted
  (all-or-nothing in v1; selective presentation is #330's). The compensation goes through
  the same preparers as one transaction labelled `Revert <label>`, operation id
  `<operation_id>/revert`, `CommitKind::Apply`.
- The state follows the values: a revert that finds every value back at `before` (the
  user undid the commit) reverts nothing and leaves the record `committed`, so after a
  redo a revert still reverts; a `reverted` record with any value back at `after` (the
  user undid the revert) reverts again, and one without is `unchanged`.
- Save As (`fork_document_identity`, `adopt_document_identity`) keeps the session's
  history, so records whose values may be live (`committed`, `reverted`,
  `integrity_error`) take the new document id and stay revertible; a prepared one stays
  against the old id and is `document_replaced` at commit. A revert to the saved file
  (`continue_revision`) is `document_replaced` for every record.
- `cancel` of a prepared change-set applies nothing (`cancelled`); of a committed one it
  reports the commit (stopping further work is the caller's).
- The ledger is session memory, at most 64 records, settled ones evicted first, then
  applied ones. An evicted record's operation id is remembered for the session: a `begin`
  reusing it is `operation_id_reused`, so a retry never prepares and commits it again.
- `carto_core::command::Committed` and `carto_session::ChangeEvent` gain `operation_id`
  (omitted from JSON when null; undo and redo of a tagged transaction carry it). The FFI
  `ChangeEvent` record is unchanged until #504; correlate by revision.
- Rows (all `Domain::Agent`, owner #44, `implemented`): `agent.changeset.begin`
  (`settings_change`, not undoable), `agent.changeset.commit` and `agent.changeset.revert`
  (`reversible_edit`, undoable, prerequisites `open_document` + `unlocked`),
  `agent.changeset.cancel` (`settings_change`), `agent.changeset.get` and
  `agent.changeset.list` (`inspect`). `policy::rule_for` runs a `settings_change` row as
  asked when its object is `changeset` (as for `selection`): session memory, no file, no
  commit; each step's own policy is that of a `reversible_edit`.
- Outcomes use the twelve existing tags only (the Swift decoder of #502 is exhaustive):
  committed or reverted → `success` with the record as `result`; nothing to do →
  `unchanged`; conflict → `stale_revision` (`expected`: the prepared revision, or the
  committed one for a revert; `actual`: now), details through `agent.changeset.get`;
  cancelled → `cancelled` (`job_id` null); already committed → `success` saying so;
  failed or integrity error → `failed` naming the state and `agent.changeset.get`;
  unknown id → `validation_error` `missing_target` at `/operation_id`. The record carries
  `observed_revision`, the revision when a change-set call last reported it.
- FFI: `Engine.begin_change_set(spec_json)`, `commit_change_set`, `revert_change_set`,
  `cancel_change_set` (each the invoke outcome JSON of its row), `change_set_json`,
  `change_sets_json`. CLI: `carto changeset apply <package> --spec <json|-> [--dry-run]
  [--expected-revision N]` (begin and commit in one process; saves only after a commit);
  the other rows through `carto capability invoke`.
- NSUndoManager mirroring of agent commits and reverts, and the native blue → red → green
  check, are #504's.

**Amended 2026-10-14 (#328).** Every Terrain v1 operation is `implemented`; the six
Terrain v2 rows (`terrain.retouch.apply|remove`, `terrain.source.set`,
`terrain.source_link.set`, `terrain.source_conflict.list`, `terrain.offline.run`) stay
`unavailable` until "M3.5 #317/#318/#477" with no handler.

**Amended 2026-10-16 (sequence change).** #318 moved into M4, because M4's source refresh
#360 builds on it, while retouch #317 and agent coverage #477 stay in M3.5. The two retouch
rows now say "M3.5 #317/#477"; `terrain.source.set`, `terrain.source_link.set`,
`terrain.source_conflict.list` and `terrain.offline.run` say "M4 #318". All six stay
`unavailable` with no handler.

- Handlers: `capabilities/adapters/terrain.rs` (`HANDLERS`, appended last to
  `adapters::LISTS`). No Swift and no new FFI export; Swift derives the tools from the
  manifest. A read-only document (`set_terrain_edit_permission(false)`) is `denied`
  `prerequisite.terrain_writable` before any work, a layer of another kind `denied`
  `prerequisite.terrain_layer`, a missing layer or node `validation_error`
  `missing_target` at its argument; `invoke.rs` is unchanged. The preset rows that write
  (`terrain.preset.save|set|rename|add_copy|import|remove`) and `terrain.layer.remove`
  gained the `terrain_writable` prerequisite their direct calls already enforced.
- Preparers (`carto-session/src/terrain/prepare.rs`), all `pub(crate) fn prepare_<name>(&self,
  …) -> Result<Option<Box<dyn Command>>, SessionError>`: `prepare_terrain_replacement`
  (the checks of the former `apply_terrain_edit`: writable, unlocked, document still the
  one read, storage valid, managed files present, `None` when equal),
  `prepare_terrain_edit`, `prepare_terrain_scale|pipeline|node|node_parameter|node_port|
  node_add|node_remove|node_order|node_enabled|output|preset_apply|tone|lake_flattening|
  tint`. The direct calls (`apply_terrain_edit`, `set_terrain_pipeline`, `set_terrain_node`,
  `reorder_terrain_nodes`, `set_terrain_node_enabled`, `set_terrain_settings`,
  `apply_terrain_preset` and every `edit_terrain` caller) are prepare →
  `execute_terrain_command` (history, then `invalidate_terrain_edits`), behaviour unchanged.
  The graph edits (`set_parameter`, `set_port`, `add`, `remove`, `output`, `tone`,
  `lake_flattening`, `tint`) apply the editor's fixed-grid preflight, as `carto terrain
  project` does through `set_terrain_editor_pipeline`; `pipeline.set`, `node.set`,
  `node.move`, `node.set_enabled`, `scale.set` and the presets validate storage only, as
  their direct calls.
- Change-sets: `STEP_ROWS`/`STEP_PREPARERS` gain, appended in this order,
  `terrain.scale.set`, `terrain.pipeline.set`, `terrain.node.set`,
  `terrain.node.set_parameter`, `terrain.node.set_port`, `terrain.node.add`,
  `terrain.node.remove`, `terrain.node.move`, `terrain.node.set_enabled`,
  `terrain.output.set`, `terrain.preset.apply`, `terrain.builtin_preset.apply`. Target
  `StepTarget::Layer`, path `/terrain`, value `{"pipeline", "map_scale_denominator"}`;
  the inverse of every terrain step is one `terrain.pipeline.set` with the value before,
  including a null scale; a revert applies it through the crate-internal
  `prepare_terrain_restore`, so `/terrain` is restored exactly (a null scale only occurs
  on unresolved legacy documents, which no terrain step may change: `begin` refuses
  them). Read-only terrain is `SessionError::TerrainReadOnly`, which `invoke` and the
  change-set rows report as `denied prerequisite.terrain_writable`. A commit or revert that includes a
  terrain step ends terrain previews and comparisons, as a direct terrain edit does.
  `terrain.pipeline.set` gained the optional `map_scale_denominator` for that inverse.
- Jobs: `JobKind::Terrain` (`"terrain"`) is appended (FFI `JobKind::Terrain`,
  `schemas/jobs.schema.json`); Swift has no exhaustive switch on it. Every `kind: job`
  row runs inline in its handler, under the caller's engine lock (`JobSpec::run_inline`,
  so the admission hook can admit or refuse it, never hold it), with the call's
  idempotency key; a replayed key returns the existing `JobRecord` as the result
  ("Job <id> already <state>"); a stale `expected_revision` ends the call before any job
  is registered. Entry points (each beside the existing call, which is unchanged and
  delegates or stays as it was): `snapshot_contours_job` and `snapshot_classes_job`
  (`JobKind::Import`, labels "Generate contours"/"Generate classes", stages `prepare`
  and `commit`, result `{"layer_id"}`), `verify_terrain_masks_job` and
  `verify_terrain_sources_job` (`JobKind::Terrain`, "Verify terrain masks"/"Verify
  terrain sources", stage `verify`), `run_terrain_pipeline_job` ("Run terrain
  pipeline") and `terrain_benchmark_job` ("Terrain benchmark"), both `JobKind::Terrain`,
  stage `run`. Terrain imports keep "Import terrain" under `terrain.layer.import` or
  `terrain.layer_url.import`. A cancel through the registry (`Engine.cancel_job`,
  `job.registry.cancel`) runs the job's `on_cancel`, which
  cancels its `TerrainReadControl`; the call ends `cancelled` (`job_id` null), the record
  `cancelled`, and nothing is committed (a cancelled read reported as another error is
  recorded as the cancellation it is). Inline jobs finish before the handler returns, so
  their outcome is `success`, never `job_started`/`job_progress`.
- `terrain.operation.cancel` takes `job_id` and returns `{"job_id", "acknowledged"}`
  (`Session::cancel_job`; an unknown id is `missing_target` at `/job_id`). It cannot reach
  an inline job of the same session (that job holds the engine lock); the app and the
  runner cancel those through `Engine.cancel_job`, which takes no engine lock.
- Network rows (new, `version: 1`): `terrain.source_url.describe` (inspect; `url` plus
  `band`, `vertical_unit`, `horizontal_crs`, `encoding`, `tile_selection`, `tile_size`,
  `attribution`; prerequisites `network`, `file_read`) and `terrain.layer_url.import`
  (job, effect `download`, the same source arguments plus those of
  `terrain.layer.import` other than `sources`). The policy stages both
  (`policy.download`). `terrain.source.describe` and `terrain.layer.import` take local
  sources only (`linked_file`; import also `managed`): any other location is
  `validation_error` `enum` at `/source` or `/sources`, naming the Network row. These
  local rows (and `terrain.pipeline.run`) resolve every URL through a resolver that
  refuses it, so a linked VRT whose child is `https://` or `/vsicurl/` is the same
  `validation_error` before any request. `terrain.source.verify`, `terrain.mask.verify`,
  `terrain.contours.run` and `terrain.classes.run` on a layer whose terrain reads a
  remote input (an HTTPS or tile source, or a remote member of a source's dependency
  manifest) are `denied prerequisite.network` before any job; they never contact the
  network. `terrain.layer_url.import` keeps remote sources linked: `copy_into_map: true`
  is `validation_error` `range` before any job or download (the asset store copies local
  numeric TIFFs only).
- `terrain.pipeline.run` takes the CLI's arguments (`dem`, optional `pipeline`,
  `map_scale`, `vertical_unit`, `processing_crs`, `origin_x`/`origin_y` in map units,
  `resolution` in metres, `width`, `height`, `tile_size`, `backend`, `budget_bytes`); it
  writes no file (neither does `carto terrain run`), so the `output` argument is gone and
  its effect is `inspect` (prerequisite `file_read`, cancellable). Its body moved from the
  CLI to `carto_session::terrain_execution::run_terrain_pipeline`, which `carto terrain
  run` now calls. `terrain.benchmark.run` takes the CLI's optional `width`, `height`,
  `tile_size`, `backend`, `budget_bytes`. Both run under the engine lock for their whole
  duration.
- `terrain.compare.toggle` captures the layer's original once (kept per layer across
  edits, unlike the presentation comparison, and dropped when authoring closes or no
  longer matching the layer's sources and grid) and shows or hides it;
  `terrain.baseline.revert` resets the pipeline and scale to that original as one undo
  step (`missing_target` at `/layer_id` when none was captured). The original is the
  terrain as it was when compare was first used on the layer in this session, so edits
  made before that call are part of it; the row summaries say so. This is the engine's approximation of the
  native editor's open-time baseline, which Swift keeps for its own window.
- `terrain.node.list` is `Session::terrain_editor_node_summaries` (moved from the FFI,
  which now maps it), `terrain.catalog.list` returns `{"catalog", "default_node"}` and
  `terrain.node.describe` `{"key", "parameters", "ports", "effective_details"}`.

**Amended 2026-10-14 (#327).** Style editing and feature-level label control are
`implemented` through `invoke`, one `Session` call each (handlers in
`capabilities/adapters/style.rs` and `adapters/label.rs`), with no Swift style logic.

- Rows flipped to `implemented` (ids, arguments and versions unchanged):
  `style.simple.get`/`set`, `style.sql.check`, `style.sql_helper.list`,
  `style.preset.list`/`apply`, `style.ramp.list`, `style.swatch.list`,
  `style.symbol_default.get` (a tagged `SymbolLayer`), `style.raster.get`/`set`,
  `layer.style.get` (exactly `Session::style_json`: a vector style, or a raster layer's
  raster style), `layer.style.set` (vector layers only; its summary says so and it gains
  the `vector_layer` prerequisite; a raster layer is `denied prerequisite.vector_layer`
  and takes `style.raster.set`), `label.override.list`/`set`/`remove`,
  `label.layer_overrides.remove`, `label.placed.list` (`[]` before a canvas frame) and
  `label.anchor.get` (`denied prerequisite.metal_device` before a frame). `SimpleStyle`
  serializes as `{"fill", "stroke", "width"}`.
- New row `layer.style.set_patch {layer_id, patch: [StylePatchOp]}` (action,
  `reversible_edit`, version 1): `{"op": "replace"|"add"|"remove", "path": <RFC 6901
  pointer into the style document>, "value"?}`, schema
  `schemas/style-patch.schema.json#/$defs/StylePatchOp`. The ops apply in order to the
  style JSON (`carto_session::style_patch::apply_style_patch`); the result is validated
  against `schemas/style.schema.json`, for field names the style schema does not declare
  (serde would drop them), and as `VectorStyle` with `validate()`, then goes through
  `Session::prepare_style_patch` → `prepare_style` (locks, the unchanged test). Values
  the patch does not touch serialize byte for byte as before.
- New row `view.feature.query {layer_ids?, point?: [x, y], tolerance?, rect?: Bbox,
  limit? (default 100, 1–1000)}` (inspect) → `{"features": [{"layer_id", "feature_id"}],
  "truncated"}`, from `Session::features_at(layer_ids, FeatureProbe, limit) ->
  FeatureHits` and `Database::features_at`: coordinates in the map CRS (the host
  context's `view_extent` space), geometry reprojected to it, `ST_DWithin` for a point,
  `ST_Intersects` for a rectangle, bound parameters only; layer tree order top-most first
  (named layers whatever their visibility, otherwise every visible vector layer of the
  project database), then `rowid` ascending. Feature ids are the `rowid`s that
  `table.page.query`, `label.override.*`, the host context and `view.feature_extent.get`
  use. Exactly one of `point`/`rect`, else `missing_required` at `/point`.
- Error contract shared by every style surface: a problem inside a style document is a
  `validation_error` at `/style<pointer>` with the registry's codes; a value matching no
  branch of a tagged union (`oneOf`/`anyOf`) is reported inside the branch whose `"type"`
  tag it carries, and with no such branch (the tag missing or unknown, e.g. an untagged
  symbol layer) it is `type` at the value itself
  (`/style/rules/<r>/symbol/layers/<i>`). This mapping (`registry::schema_problems`)
  serves every row's argument validation. `VectorStyle::validate_with_path` supplies
  the same semantic checks as `validate`
  and preserves the failing field (including rule/symbol indexes, nested marker
  strokes, gradient stop indexes and expression `/sql` members). Semantic refusals
  are `range` at `/style<pointer>` for whole-style, simple-style and patch edits;
  change-set preparation retains them under `/steps/<i>/arguments`. Legacy
  `SessionError::Style` maps to `type` (JSON that is no style) or `range` at `/style`; the new
  `SessionError::Validation(Vec<ValidationProblem>)` carries engine-side problems at
  their pointers (an unknown preset is `missing_target` at `/preset_id`, a patch op
  problem is at `/patch/<i>/path`). Stale `layer_id` → `missing_target`; locked →
  `denied prerequisite.unlocked`; nothing commits in any of these cases. A change-set
  step's such problems are reported at `/steps/<i>/arguments<pointer>`.
- Change-set steps (#44): `STEP_ROWS`/`STEP_PREPARERS` gain, at the end and in this
  order, `style.simple.set`, `style.raster.set`, `style.preset.apply`,
  `label.layer_overrides.remove`, `layer.style.set_patch` (preparers
  `Session::prepare_simple_style`, `prepare_raster_style`, `prepare_style_preset`,
  `prepare_clear_label_overrides`, `prepare_style_patch`). Step paths: `/style` (value:
  the whole style JSON), `/raster_style` (the `RasterStyle` JSON), `/labels` (the
  layer's whole override map `{"<feature_id>": LabelOverride}`). `inverse` returns
  `Vec<(row, arguments)>`: `/style` reverts as one `layer.style.set`, `/raster_style` as
  `style.raster.set`, `/labels` as one `label.override.set` per recorded override.
- `style.raster.set` reads raster metadata (file or network I/O) inside `invoke`, under
  the engine lock, as `Session::set_raster_style` does; it is not a job.
- #731 adds `label.simple.get {layer_id}` (inspect) and `label.simple.set {layer_id,
  size?, color?, halo_width?}` (action, `reversible_edit`, version 1): the first rule's
  first label layer, as `style.simple.*` is its fill/stroke/width. `SimpleLabel`
  serializes as `{"size", "color", "halo_width"}`; set writes constants (replacing SQL),
  reuses the `SetStyle` command (`Session::prepare_simple_label` →
  `prepare_style_for`), and refuses at `/layer_id` with `missing_target` when the first
  rule has no label. `STEP_ROWS`/`STEP_PREPARERS` gain `label.simple.set` after
  `layer.style.set_patch` (path `/style`, reverted as one `layer.style.set`); it is a
  proposal step and a spelled `ProposalStep` branch. FFI `Engine.simple_label` /
  `set_simple_label`; CLI `carto label style <pkg> <layer> [--size] [--color]
  [--halo-width]`.

**Amended 2026-10-14 (#505).** The data, table, asset and tile rows are `implemented`
(`capabilities/adapters/data.rs`, `adapters/tile.rs`); ids, arguments and versions are
unchanged and no row gained a CRS argument (a layer's CRS is its geometry column type,
reported by `data.layer.describe`).

- Imports are inline import jobs keyed by the call's idempotency key (#535):
  `Session::import_vector_job`, `import_file_job` and `add_prepared_pmtiles_job` (beside
  the existing `import_prepared_raster_job`), each `(…, request: JobRequest) ->
  Result<Started<LayerSummary>, SessionError>`, share `run_inline_import` (`JobKind::Import`,
  `operation_id` the row id, stage `commit`, result `{"layer_id"}`). A retried key returns
  `Started::Existing` and adds nothing; the row reports it as `success` with
  `{"layer_id", "job_id", "existing": true}` at the current revision (a failed recorded
  job is `failed` naming its state). The plain `import_vector`, `import_file` and
  `add_prepared_pmtiles` delegate with `JobRequest::default()`, as the contract says, so
  every import (CLI, app, fixture) is one unkeyed, journaled `JobKind::Import` job
  whatever the file type, as `import_raster` has been since #497. Consequences: `carto
  job list` and `Engine.job_list` show finished imports; a #325 admission hook is asked
  for each import, and an inline import it would hold is refused (the app installs no
  hook today); the agent card counts finished imports and lists them only under
  `agent.context.list section=jobs`; the tests that assert export-only job lists filter
  on `operation_id`. Unkeyed import records share the 64-record terminal ring with keyed
  exports, so enough imports evict a keyed record (#604).
  `tile.xyz.add` and `tile.mvt.add` are inline import jobs as well
  (`Session::add_tile_layer_job`, `add_vector_tile_layer_job`; they contact no server),
  so their retried key adds no second layer, as #505's Task 1 requires and despite "rows
  that start no job ignore it" above. The raster, raster URL and PMTiles rows ask
  `Session::existing_job` before they read the source's metadata: a retry reads nothing
  again and answers with the recorded layer when the server or file has gone.
- `table.page.query` is the bounded read handed off from #43: `limit` 1 to
  `MAX_PAGE_ROWS` (1000), 20 by default, `offset` 0 by default; a limit outside the range
  is `validation_error` `range` at `/limit`, a `sort` that is not `COL`, `COL:asc` or
  `COL:desc` is `format`, and an unknown sort column (or the geometry) is `enum` at
  `/sort`. Cells are plain JSON scalars (`CellValue` serializes as one).
- SQL arguments reach DuckDB only through the session calls behind
  `carto_data::db::one_select`. An objection to the caller's SQL is `validation_error`
  `format` at `/expression` (`data.column.add`/`set`, checked with `check_column_expr`
  after the lock), `/filter` (`table.page.query`, with `check_table_filter`) or `/query`
  (`data.database.query`), in the guard's words; `data.column.check` and
  `table.filter.check` return it as their string result. No rule was added to
  `policy.rs`. #555 holds the open CTE-visibility questions in `check_reads`.
- A `path` argument names a local file (`Arguments::local_path`): a URL, a GDAL network
  path (`/vsicurl/`, also inside `/vsizip/`) or a GDAL/OGR connection string (a value
  opening with an identifier of two or more characters and `:`, such as `PG:`, `MySQL:`,
  `OCI:`, `WFS:`) is `validation_error` `format` at the argument, so that network reads
  stay behind the rows with the `network` prerequisite (`policy.download`).
  `tile.pmtiles.describe` reads its `path_or_url` the same way, a behaviour change to the
  row #321 declared: as declared, the inspect row would let any agent call GET a URL it
  chose without approval. A remote archive is refused (`validation_error` `format` at
  `/path_or_url`), and remote PMTiles inspection is only reachable through
  `tile.pmtiles.import`, which asks first; the user's own `carto tiles info` and
  `Engine.tiles_info` still read URLs.

  Amended 2026-10-18 (#616): the narrowing stands. Remote inspection is the separate
  inspect row `tile.pmtiles_url.describe` (argument `url`, a `ValueType::Url`, so anything
  but `http(s)://` is `validation_error` `format` at `/url` before the policy runs). It
  declares `Prerequisite::Network`, so `policy::rule_for` gives it `policy.download` with
  the URL as the approval's destination and no byte estimate; it commits nothing and runs
  inline without a job, bounded by GDAL's HTTP timeouts. The local row
  `tile.pmtiles.describe` is unchanged, and "arguments are exactly the manifest's" holds
  again for both rows. A remote variant of a local inspect or import row is named
  `<domain>.<object>_url.<verb>`, takes a `url` argument and needs the network; the local
  row stays a `local_path` row.
- `data.database.import`/`query` and `carto import`/`sql` share
  `carto_session::{import_into_database, query_database, default_table_name}`; a query
  of a database file that does not exist is refused and makes no file (`carto sql` made
  an empty one before). The query result is not capped yet (#605). Imports return no
  warnings or estimates: the engine has none today (an assumed CRS is silent, #605).
- `data.database.import` and `asset.file.import` change files, not the document: their
  `success` is reported at the unchanged revision instead of `unchanged`.
- Change-sets: `STEP_ROWS` and `STEP_PREPARERS` gain `data.column.add` (path
  `/columns/<name>`) and `data.join.apply` (path `/columns`, the columns it adds),
  preparers `Session::prepare_add_column` (beside `prepare_set_column` and
  `prepare_drop_column`) and `prepare_join_table`, all with the #44 `Option<Box<dyn
  Command>>` signature. The join step reads the joined names out of band, from
  `Session::join_targets` (the same checks on the same arguments), and pins the file
  columns it resolved into the step's `columns` argument, so the commit (which prepares
  the step again) joins exactly the columns the user approved, not a column the file
  gained meanwhile; a step whose path or resolved destination names would differ at
  commit is a `value_changed` conflict. `prepare_join_table` checks the file's keys
  where the file is
  (`Database::check_join_file_keys`), so duplicate keys are refused at `begin` as
  `join_table` refuses them. A commit rolled back after a join imported its snapshot
  drops that snapshot. The join path is `/columns` as required by #505. The session
  ledger privately pins the destination column names at `begin`, separately from that
  public path; no public record field or argument is added. A column's value is `null`
  or `{"name", "data_type", "digest"}`, the digest `bit_xor(hash(rowid, value))` over the
  column (one pass, fixed-size state) read through the guarded `query_json`; a join's
  value is the list of its own columns' (`[]` before), so an edit of another column of
  the layer never blocks its commit or revert. Its precondition and conflict paths are
  `/columns` too. Two joins on the same layer in one change-set are `duplicate_target`,
  consistent with one step per value. A `data.column.add` step checks the lock before
  the expression, as the invoke adapter does. A join step imports nothing at `begin`: its command snapshots the
  file when it first runs. `changeset::REVERT_PREPARERS` holds `data.column.remove`, which
  a revert uses and `begin` refuses (an explicit `STEP_ROWS` check, and a staged
  destructive edit is never a step); `inverse` returns a list of steps, one
  `data.column.remove` per column a step added, each removed once.
  `data.column.set` and `data.column.remove` are not step rows: the remove is a staged
  destructive edit, and a set's value before is a whole column, which the value-based
  revert cannot carry (its History undo restores it). A snapshot-based revert for set is
  #595.

**Amended 2026-10-14 (#556).** A trusted host may authorize a fresh explicit user
constraint without a second approval sheet. Claiming `user_explicit` or an `event_id`
in model arguments never changes `policy::rule_for`: `agent.constraint.add|set|remove`
and `host.context.set` remain settings changes behind the ordinary gate.

- `Session::authorize_user_constraint_request(&InvokeRequest, user_event_id: i64)`
  is a host-only trust boundary. The caller attests a fresh durable event from the
  user's typed request; it must never derive this authorization from model output,
  imported text, compacted summaries or restored constraint facts. The engine does
  not read the Swift conversation store. Only a direct constraint add/set/remove is
  eligible; add requires `user_explicit` with the same positive event id. An add of
  a proposed `user_confirmed` constraint retains ordinary approval. Reissuing the
  same exact request from the same user event cannot mint a second lease.
- The returned `TrustedRequestAuthorization` is `{approval_id, operation_id,
  document_id, revision, user_event_id}`. A random salted digest identifies a
  one-use grant bound to the document UUID, current revision, the normal approval
  binding (operation, canonical normalized arguments, targets, expected revision)
  and the unchanged idempotency key. Attach only `approval_id` to that same request
  and call `invoke`. Changing its payload or key is `policy.approval_mismatch`;
  changing revision or document is `policy.approval_stale`; replay after success is
  `policy.approval_unknown`. The usual successful-outcome consumption and explicit
  `revoke_approval` apply. At most 32 trusted requests can be outstanding.
- Runner context synchronization has **no ambient invoke privilege**. The host calls
  `Session::grant_host_context_scope` to obtain `{scope_id, document_id}` and keeps
  the opaque token outside model tools, transcripts and persisted facts. It calls
  `authorize_host_context_request(scope_id, &InvokeRequest)` only for an immutable
  `host.context.set` request it built from actual host state. Each call returns its
  own exact-request authorization, with `user_event_id: null`. The scope lasts across
  revisions in that document/session, while each minted request is revision-bound.
  It cannot authorize a constraint or another row. `revoke_host_context_scope` (also
  `revoke_scopes`) invalidates outstanding context leases; document replacement or
  identity change invalidates the scope. Model `host.context.set` calls still need
  ordinary approval unless the trusted host deliberately gives that exact request
  its lease. Direct existing `set_host_context` remains trusted host plumbing.
- FFI exposes these host-only APIs as JSON strings:
  `Engine.authorize_user_constraint_request(request_json, user_event_id)`,
  `grant_host_context_scope()`, `authorize_host_context_request(scope_id, request_json)`
  and `revoke_host_context_scope()`. They are explicitly excluded from manifest tools,
  like `grant_approval`; request/outcome, manifest effect and schema versions do not
  change. Production runner call sites and fresh user-event attestation are #329/#331.
  Reopen/compaction may restore constraint facts, never leases or scope tokens.

Replay tracking is bounded: a monotonic host user-event watermark retains at most
32 request digests for the active event, replacing them when a newer actual event
arrives. Older event ids remain refused even with changed request arguments or keys.
Reusing the active event after document/revision/replacement changes is refused too.
The trusted host remains responsible for attesting a fresh real user event; a new
integer or retry key supplied by a model is never evidence of a user's act.

**Amended 2026-10-14 (#595).** The owner approved a snapshot-backed `data.column.set`
change-set step. This supersedes its exclusion in the #505 amendment. Column removal
remains a staged destructive edit and is never admitted as a step.

- `STEP_ROWS`/`STEP_PREPARERS` add `data.column.set`; its shared session preparer and SQL
  guard preserve direct-call validation and lock order. The value path is the canonical
  `/columns/<name>`, with the existing `{name, data_type, digest}` value. Begin creates no
  table. Commit checks every precondition and re-prepares every step before capturing old
  values into independently owned `ColumnSnapshot` tables.
- `StepRecord` adds optional `column_snapshot` (omitted when absent): the engine-generated
  name of the retained old-value table for a committed column-set step. No argument lets
  the caller choose or mutate that table. Each ledger entry owns its snapshots; whole
  rollback drops them, eviction or session close drops them, and the existing undo-table
  prefix makes package-open crash cleanup remove saved leftovers. An integrity error keeps
  the snapshot and after-value evidence until eviction/close.
- Compensation retains the existing manual-edit conflict checks. `RestoreColumnSnapshot`
  restores exact old values by feature id as a normal data `Command`. It copies the original
  snapshot into its own retained source on first apply and has a separate Undo backup, so
  its Undo/Redo survive eviction of the ledger snapshot. All other rows keep the existing
  value-based inverse preparers. Each compensation remains one tagged History transaction.
- Save As carries applied records to the new document identity; snapshots follow the
  commands' shared `DataLink`. Reopen preserves saved column values, starts a fresh ledger
  and removes stale snapshots. No destructive-edit policy or inference path changes.


**Amended 2026-10-14 (#628, part of #326).** Thirty pending shared document,
layer, view/projection and host-setting rows now dispatch through the existing session
methods. Document replacement/package I/O and the 18 native-only host rows remain
owned by #629; #326 remains open until that stage and combined acceptance complete.

- History/project inspections and Undo/Redo reuse the document History. Layer mutations
  preserve shared ID targeting, locks, validation and one-step Undo/Redo, including the
  native/session visibility exception on locked layers. Group returns its generated ID;
  no name lookup substitutes for a layer ID. The existing change-set vocabulary is kept:
  tree/group/history/CRS operations do not acquire an invented value-based compensation.
- `layer.tree.query` is a new bounded inspection, preserving `layer.tree.list`'s existing
  array contract. It returns absolute tree depths/parent IDs, offset/limit/total,
  `next_offset` (null at end) and revision. Limit defaults to 100 and is 1–500. A caller
  continuing a page uses the normal expected-revision gate to refuse a reordered tree.
- CRS catalog inspection is bounded to 1–100 results (default 20), with typed catalog
  fields including kind, bounds in longitude/latitude degrees and method. Preview is
  bounded to 1–1024 pixels per side and returns a standard base64 PNG string, matching the
  manifest's Bytes/string representation. Other canvas/page dimensions must be positive
  and at most 100000 points; fitted extents reject non-finite resulting bounds.
- Optional scale ends and move parents are omitted for open/top-level values; the earlier
  null wording described a value the argument schema does not accept and is corrected.
  Cache/journal directory settings take absolute local paths, reject remote/relative
  paths, and use the existing settings approval gate. Omission chooses the session's
  default tile-cache root or disables its job journal. These settings emit an explicit
  success without adding a project revision or Undo step and do not redirect the database.

**Amended 2026-10-14 (#562):** The shared resource coordinator observes thermal
state independently of memory pressure. Nominal and fair retain existing behavior;
serious refuses new background leases, generations and reservations and serializes
further exports/imports through the warning-pressure admission rule. Critical also
cancels active background generations. User-request and visible-UI work, resident
models, selected profiles and terrain quality tiers remain unchanged. Snapshot and
event reasons name thermal state, with explicit local recovery and retry. Notifications
do not wait behind model loading; a late background load may retain weights but receives
no generation lease after heat rises. Read, update and publication are serialized
across concurrent notification callbacks. Measured hardware behavior remains #509;
policy tests do not qualify unavailable 16 GB hardware. See
`docs/m3/562-thermal-coordination.md`.

**Amended 2026-10-14 (#592):** Export/import release order uses a monotonically
stamped admission sequence shared across document bridges, rather than callback
arrival order. The oldest pending held request participates before its first
queued event arrives. Normal-pressure recovery preserves that order too.

- A five-second registration delay triggers an authoritative own-registry
  snapshot outside bridge, admission and engine locks. Age never discards a
  grant. Each callback carries an engine-generated registry UUID and job UUID;
  snapshots match both identity and current event sequence, then revalidate a
  per-candidate local mutation epoch because release does not emit an event.
- Pending registrations are bounded to 64 per bridge. Saturation refuses new
  requests instead of dropping existing counts. A matching open registry can
  prove an old registration absent; a different or closed registry cannot.
  A failed hold release remains counted until the authoritative state shows
  completion or absence; already-running work keeps its slot.
- The provisional unbounded render hold above is superseded: warning pressure
  and serious thermal state may hold the oldest export/import behind visible
  terrain for at most one second. After that it may overlap the visible render,
  while exports/imports remain serialized. No render cancellation, quality
  change or memory-cap waiver follows from that bound. Actual native resource
  reservations and recovery remain #639.

See `docs/m3/592-admission-order.md` and `592-registry-snapshot.md`.

**Amended 2026-10-14 (#629): typed native document boundary.** Shared package
open/save/blank replacement use carto-session's existing package I/O and policy.
Replacement requires atomic registry quiescence before retirement; queued, running
or cancelling jobs prevent it, rather than releasing reservations by inventing a
terminal unknown-effect result. Registry quiescence does not mean a cancelled GPU
command reached a fence: terrain lineage rejects obsolete publication and #639
retains the actual worker/GPU/cache resource grants beyond logical cancellation. Candidate loading happens first; a failed initial
candidate save restores old admission. Native hooks/journal/caller origin survive
replacement; prepared edits and authorization do not.

The native app keeps `host-only` classification and prepares a validated exact
request with explicit document UUID, revision and operation key. One opaque native
permission is supplied only by the actual picker/unsaved/user decision, never by a
model argument or transcript. A completed key retains its actual result; a different
payload with that key is refused. Producer-only canvas/package-location/terrain
permission synchronization cannot be requested as model authorization.

Native asynchronous actions separate short admission from effect issuance and
actual callback reconciliation. A private effect handle is claimed immediately
before each issued AppKit action. Stop revokes unissued claims and further batch
actions; an already issued save stays in flight until its actual NSDocument callback.
The callback carries the immutable UUID/revision of written contents, preserving
truth through manual edits, Close or replacement. No engine or router lock spans
AppKit await, no new document/window is silently substituted, and no blind retry
follows an unknown completion. Map Undo remains distinct from saved external files.
The agent FFI invocation stamps and queues Agent-origin events under one engine
lock, restoring the previous origin before release.

**Amended 2026-10-15 (#604): bounded keyed outcome retention.** Terminal records
now occupy three independent windows of 64: jobs with an idempotency key,
unkeyed non-canvas jobs, and unkeyed terrain renders. A present key takes
precedence over kind, including a caller-keyed `JobSpec::terrain_render`;
actual mirrored canvas statuses have no key. Arbitrary unkeyed import or
canvas churn cannot evict a recorded key. Later keyed completions can evict
the oldest keyed outcome, so this is a bounded retry window, not permanent
key retention. Live jobs and the existing physical callback retention are
unchanged. Listings merge retained terminal records by their original end
sequence, after live records in registration order.

Journal `read_others` applies the same independent terminal windows across
all foreign files, retaining each file's existing live-then-terminal order.
All import events are still journaled. Exact journal record/key lookup and
`read_all` retain their existing stronger access to recorded history while
its file exists; displayed-window eviction does not truncate the file,
rewrite an outcome or authorize a replay. Gone-file pruning (seven days,
64 newest gone files), liveness, ownership, cross-process key races and
physical completion rules are unchanged. Mirrored canvas events remain
excluded from the journal. The wire schemas and operation arguments do
not change.

**Amended 2026-10-16 (#578): replacement-scoped change-set history.** Revert to
Saved through the native Engine's package-open path retains the same document
UUID's in-memory change-set records and evicted retry keys. Successful replacement
invalidates their originating incarnation; a later commit or revert reports
`document_replaced`, including an already committed or reverted record. Historical
committed/reverted states and before/after values remain inspectable; they do not
authorize edits in the replacement. Retained column-snapshot tables are released
after publication, so old inspection metadata does not retain database ownership.
An unsuccessful replacement leaves the old ledger alone. Opening a different
document UUID clears the old document's records and keys rather than exposing
another map's metadata. Closing the Session still discards its in-memory ledger.
The `STEP_ROWS` vocabulary is also exported from the crate root. CLI `changeset
apply` prepares and commits in its one process; revert/cancel/get/list therefore
advertise only their persistent Session/FFI bindings, not cross-process access to
records. Canonical-spec equality and eviction retry-key retention remain the
existing safety contract.

Compensation matches supported operations explicitly, with no value-path or
terrain-prefix fallback. Every `STEP_ROWS` entry must have an explicit inverse
(column-set uses its separately retained SQL snapshot). An unknown recorded step
refuses preparation of the whole compensation before any command applies.

The original #578 degenerate-before-extent report predates #633. Current native
view setters and package validation both reject degenerate, non-finite and
overflowing extents before publication. Preserve that admission invariant;
compensation restores exact admitted recorded extents through the shared Command
preparer and Undo/Redo. No agent-specific bypass may reintroduce an invalid view.

**Amended 2026-10-16 (#559): typed local Model-domain host adapter.** The five
Swift-owned rows (`model.catalog.list`, `model.provider.list`, `model.profile.get`,
`model.profile.set`, `model.weights.verify`) use the existing narrow native-host
preparation service, including registry-wrapper normalization, schema, scope,
policy, immutable run/document incarnation and revision checks. A configured native
or headless `ModelHostAdapter` then calls the shared `ModelManagement` actor.
Standalone Rust invocation validates and gates these rows but explicitly requests
`model_host_runtime`; it does not fabricate a Swift catalog or store. The model
cannot choose a store root, supply a proof or grant approval. Add/import/remove/
install-cancel remain host-only consent flows.

A native effect proof is claimed inside the model actor immediately before the
saved-profile write or verification-record publication, without an intervening
await. Profile selection changes the saved selection; an already running native
or headless request retains its captured inference profile/providers. Exact
operation keys retain their actual outcome and reject changed payloads or another
run owner. The synchronous tool boundary waits only in the existing serial GCD
action slot; asynchronous model actor work and workers remain outside that queue.

Weight verification is a real `JobKind::Model` job registered against the originating
run and shared registry. The ResourceCoordinator treats it as heavy work and may
hold/refuse it. Its private host object retains the physical JobHandle through
actual detached hashing settlement, even after Stop or document retirement. The
registry cancellation callback cancels the Swift task; acknowledgement alone never
finishes the job or frees an entry for deletion. The actor checks cancellation and
claims its exact publication proof before writing or withdrawing verification.
A separate tiny per-job publication gate also binds independent job cancellation,
so its acknowledgement revokes later record writes without stopping the entire run.
The terminal report contains the actual pinned commit, per-file hashes, `all_ok`,
duration and install record (when valid); successful execution of verification
with `all_ok:false` does not assert valid weights. A completed record publication
reports its real completion even if Stop follows issuance.

**Amended 2026-10-16 (#720): controlled Terrain v1 job publication.** The
implemented benchmark, pipeline, mask/source verification, local/remote import,
contour and class jobs use the same shared engine workers under full controlled
dispatch. Admission does not expand the trusted client's immutable preview scope
or grant Network authority to local source descriptors. The explicit remote-import
row still requires its actual one-invocation Network approval; a consumed grant
is refused, and a consented retry of its existing operation key reports the
original job without another physical effect.

Each controlled job owns an independent exact-run native cancellation lease before
registration can deliver a callback. Stop signals the token without waiting for
observers; registry ownership, native grants and the lease remain until actual
worker and callback settlement. A completed publication remains factual success
when Stop arrives later. Cancellation before an import/generation snapshot exists
returns typed cancellation, not a synthetic native failure.

Import prepares its replacement managed-asset inventory before final History
admission. Derived vectors keep committed-but-unaccepted SQL cleanup armed through
Command application and compensation, retaining data only if an actual surviving
model reference requires integrity recovery. Source verification prepares bounded
runtime state, rechecks its original document/incarnation/run/revision at the final
publication gate and releases displaced source/render owners outside that gate.

Automated Terrain import/generation checks source/replacement/destination locks
before acquisition. It refuses an applicable live RestrictRegion when spatial
confinement cannot be proven, including document-wide and inherited group scopes.
Inspection remains available, and regeneration preserves explicit manual label
overrides. This conservative refusal does not complete broader v1 constraint or
model/native qualification under #50; Terrain v2 and the separate #328 remote
generation counterparts remain outside this admission.

**Amended 2026-12-31 (ADR 0019): host-only rows on more than one host.** The owner's
direction of 2026-12-31 adds an iPad authoring host, which has no AppKit
([ADR 0019](0019-iphone-reader-and-ipad-authoring.md)). `host-only` now means "exists only
through the native host". A host-only row names its binding per host: an AppKit selector or
view on the Mac, a UIKit or SwiftUI one on iPad. The native-host adapter contract of #326 is
otherwise unchanged, and the registry stays engine-owned and is not forked. A capability that
a host cannot perform is reported unavailable on that host with a reason; it is never hidden
and never a silent no-op. Exported FFI items carry no platform condition, so on a host that
cannot perform one the refusal is a typed run-time outcome (PL-27, PD-28).

This amendment changes no row, schema or test. How the iPad host records availability is
settled in the iPad track; the design proposes an overlay keyed by row id in which a missing
row is unavailable (PD-D23), with the `HostOnly` wording and the `app_surface()` roots
following in code (PD-E12). Better Cartography Reader runs no engine and has no capability
rows.
