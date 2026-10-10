# Schemas

JSON Schemas (draft 2020-12) generated from the Rust types in `carto-core` with
`schemars`, so the agent's style tools and external tooling validate against
the same definitions the engine uses:

| File | Describes |
|------|-----------|
| `project.schema.json` | `project.json` in a `.bcarto` package |
| `style.schema.json` | a vector layer's style, as `carto style get|set` reads and writes it |
| `preset.schema.json` | a style preset file, `engine/crates/carto-core/assets/presets/*.json` |

Do not edit them by hand. After changing a type they are derived from, run

```sh
cd engine && cargo run -p carto-core --example schemas
```

and commit the result. `cargo test -p carto-core` and CI fail while a committed
schema is stale; `--check` reports staleness without writing.

A schema checks shape, not meaning: most of what the engine checks beyond
deserialization (`VectorStyle::validate`'s non-negative constant widths and
non-empty SQL, the SQL itself) is not in it, so a document that validates can
still be refused.
