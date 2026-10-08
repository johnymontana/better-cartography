# 0002. Skia renderer behind a display-list IR

Status: accepted
Date: 2026-10-08

## Context

A cartography tool must render identically on screen, to a 600-dpi raster, to
SVG and to layered PDF. Interactive rendering needs the GPU; exports need
structured vector output with layer groups, ids, real text and later CMYK.

## Decision

The engine builds a display-list IR (`carto_core::display_list`) and every
backend consumes only that: Skia on Metal for the canvas, Skia CPU raster for
PNG/TIFF, our own SVG writer, our own PDF writer (`pdf-writer`) with optional
content groups, and Skia PDF as the quick path. The IR is also the
representation of frozen vector art, so "convert to editable art" is a copy,
not a re-render.

## Alternatives considered

- Vello — modern GPU compute renderer, but no SVG/PDF export and younger.
- Core Graphics — native PDF, but CPU-bound for interactive maps and would be
  a second renderer next to a Metal one.
- Custom Metal vector renderer — a multi-year project (AA strokes, dashes,
  blend modes, text) before any cartography happens.
- Skia's own SVG canvas — flat output without groups, ids or layer names.

## Consequences

- `skia-safe` 0.153 with the `metal`, `ganesh` and `textlayout` features. The
  crate exposes both engines behind feature flags; we start on Ganesh (mature)
  and can evaluate Graphite by flipping the feature once the Metal canvas exists.
- Golden-image tests of the raster backend are the regression net for all
  backends, since they share the IR.
