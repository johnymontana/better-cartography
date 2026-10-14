# #588 — tagged reference schemas in guided style tools

## Behavior

`SchemaBridge` resolves object `$ref` uses with sibling `properties` or `required`
before conversion. New properties and identical overlapping schemas are merged at
each alias level and required lists are unioned. Each tagged use receives its own
generated name; the referenced
definition remains unchanged for other uses, including an untagged nested stroke.
Ordinary references keep their existing dependency caching and recursive-object
support.

Alias resolution is bounded and refuses cycles. Unsupported intersections such as
`allOf`, unions with sibling object fields, unequal overlapping property schemas,
closed-object extensions, and incompatible sibling types retain a
documented JSON-text fallback. The engine continues to validate the original JSON;
this change does not add Swift business validation or a provider.

## Verification

Regressions inspect the actual SDK-encoded generation schema:

- All seven real `SymbolLayer` variants retain their one-value `type` enumeration,
  referenced properties, and required fields. The marker's nested `StrokeSymbol`
  remains untagged.
- Repeated aliases with different tags retain distinct names and do not change a
  plain use of the referenced definition. Nested aliases preserve additive fields
  and required lists; required-only siblings are supported.
- Alias cycles, incompatible types, type/enum property overlaps, closed-object
  extensions, required names without schemas, and nested `allOf` produce explicit
  fallbacks.
- Scripted `GeneratedContent` calls through `Tool.call` apply a fill and a label to
  a real imported engine layer. The label tag survives normalization while optional
  null size and placement offset are removed before invoke.

Verified against main `0c50f64a8350d018b94da6f08d0e795d74b2b901` on a MacBook Pro
`Mac15,8`, Apple M3 Max, 64 GB, macOS 27.0.1 (`26A434`), Xcode 27 SDK:

- Fresh debug engine bindings built successfully in this checkout.
- Focused `xcodebuild test`: **15 passed**, including nine reference-schema
  regressions, two real-engine `Tool.call` roundtrips and four manifest tests.
- Full `xcodebuild test-without-building`: **457 passed** (156 native tests and
  301 CartoAgent tests), zero failures.
- `ManifestFixtureTests.theFallbackListIsPinned` passes with the existing list.
  No real-manifest typed argument becomes a JSON-text fallback.
- `scripts/check-agent-local-only.sh`, `scripts/check-deployment-target.sh` and
  `git diff --check` pass.
- Independent Swift reading review found no must-fix after intersection safeguards
  were added. No Rust behavior changed; exact-merge local CI remains the merge gate.

These regressions qualify schema/tool integration. They do not claim a real model
generated the calls or complete the separate native style walkthrough in #603.
