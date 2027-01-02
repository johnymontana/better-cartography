# Schemas

JSON Schemas (draft 2020-12) generated from the Rust types in `carto-core` with
`schemars`, so the agent's style tools and external tooling validate against
the same definitions the engine uses:

| File | Describes |
|------|-----------|
| `art-freeze.schema.json` | A freeze request, review report and result for [freezing a live layer](../docs/freeze-to-art.md) (#905) |
| `art-library.schema.json` | Document symbol definitions, instance placement, graphic style commands and affected pages (#890) |
| `ArtGradientStop.swatch` | Optional global sRGB swatch ID. Version 19 is required only while a stop follows a swatch. Its saved color must match the swatch. Unlinked stops retain their previous reader requirements (#880). |
| `coverage.schema.json` | Named polygon [scale representations](../docs/scale-representations.md), coverage checks and review receipts (#448) |
| `editable.schema.json` | Geographic edit operations, review receipts, lineage and [source comparisons](../docs/geographic-editing.md) (#446) |
| `project.schema.json` | `project.json` in a `.bcarto` package. 3D scenes without saved views require reader version 32. A saved view registry requires reader version 33. It stores orthographic camera parameters in grid metres and degrees, crop and color visibility, plus the original pose for restoration. Projects without scenes omit the registry and retain their existing reader requirements. Scene appearance overrides require reader 34. Ordered scene feature bindings require reader 35. Scene publishing profiles require reader 36. Reviewed fingerprints exclude output locations and build history. Reader publish profiles require version 40. Empty registries are omitted and impose no version requirement. Scene crops use metres in the bound terrain grid, independent of the map projection and any page. |
| `style.schema.json` | a vector layer's style, as `carto style get|set` reads and writes it |
| `preset.schema.json` | a style preset file, `engine/crates/carto-core/assets/presets/*.json` |
| `capabilities.json` | the capability manifest (#321, [ADR 0012](../docs/adr/0012-capability-registry-and-operation-contract.md)): every app operation with its stable id, arguments, units, availability, effect class and bindings |
| `capabilities.schema.json` | the shape of `capabilities.json` |
| `catalog.schema.json` | the data catalog (#51, [ADR 0014](../docs/adr/0014-catalog-descriptors-and-provider-contract.md)): dataset descriptors, search pages, acquisition plans, frozen areas and source snapshots, as `carto catalog --json`, `Engine.catalog_*` and the `catalog.*` capability rows return them |
| `style-patch.schema.json` | one operation of `layer.style.set_patch` (#327): `replace`, `add` or `remove` at a JSON pointer into a vector style |
| `eval-task.schema.json` | an agent eval task, `evals/tasks/*.yaml` (#498; walk-through in [`evals/README.md`](../evals/README.md)) |
| `eval-fixture.schema.json` | an eval fixture recipe, `evals/fixtures/*.fixture.yaml`, which `carto eval fixture` turns into a package (#498) |

Do not edit them by hand. After changing a type they are derived from, run

```sh
cd engine && cargo run -p carto-core --example schemas
```

and commit the result. `cargo test -p carto-core` and CI fail while a committed
schema is stale; `--check` reports staleness without writing.

`capabilities.json` and its schema come from the rows in
`engine/crates/carto-session/src/capabilities/`; after changing a row, run

```sh
cd engine && cargo run -p carto-session --example capabilities
```

(`make schemas` runs both generators). `cargo test -p carto-session` fails while
they are stale, and the capability tests in `carto-session`, `carto-ffi` and
`carto-cli` fail while a Session method, FFI export, CLI subcommand or app menu
action has no row.

A schema checks shape, not meaning: most of what the engine checks beyond
deserialization (`VectorStyle::validate`'s non-negative constant widths and
non-empty SQL, the SQL itself) is not in it, so a document that validates can
still be refused.
