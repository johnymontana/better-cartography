# 0001. Rust engine with a Swift app

Status: accepted
Date: 2026-10-08

## Context

The product needs a GIS data layer (GDAL, PROJ, GEOS, DuckDB), a 2D renderer
(Skia), label placement, terrain processing and vector export writers, plus a
Mac-native UI, Metal canvas and an on-device LLM agent. Those two halves have
different best-fit languages and ecosystems. The engine must also run headless
for tests, CI, batch export and agent evals.

## Decision

The engine is a Rust workspace (`engine/`) exposed to Swift through UniFFI.
The macOS app (`app/`) is Swift: AppKit for the document, windows, menus and
canvas; SwiftUI for inspectors; the Foundation Models framework for the agent.
`carto-session` is the single place behaviour lives; the FFI and the CLI wrap
it. The UniFFI Swift package is the contract between `engine/` and `app/`.

## Alternatives considered

- All-Swift with C++ interop — one toolchain, but every native library
  (Skia, GDAL, DuckDB) would be bridged by hand, no headless engine, and the
  georust / geoarrow / pdf-writer ecosystem is lost.
- C++ core — natural for Skia and GDAL and familiar to QGIS developers, but
  more unsafe surface on untrusted data and no Rust ecosystem.

## Consequences

- Two toolchains and `scripts/build-engine.sh` producing an XCFramework; CI
  builds both from one commit.
- The engine is reusable for iPad or a server later.
- Metal interop crosses the FFI boundary (device/queue/drawable handles);
  this must be prototyped in M0.

## Studio presentation boundary · 2026-12-30

[Studio](../design/studio.md) keeps one AppKit document and undo history across Workbench, Drawing Board and Proof Room. The active window routes menu commands, keyboard focus and selection. A mode switch preserves the engine session and does not create a project revision. A preview belongs to its captured document and revision. Applying an edit still uses the existing engine command and authorization contracts in [ADR 0012](0012-capability-registry-and-operation-contract.md) and [ADR 0013](0013-revocable-agent-commit-admission.md). The SwiftUI study stays outside the production target.
