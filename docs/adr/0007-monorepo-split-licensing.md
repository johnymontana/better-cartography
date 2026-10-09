# 0007. Monorepo with Apache-2.0 engine and proprietary app

Status: accepted
Date: 2026-10-08

## Context

The engine, CLI, schemas, skills, evals and ML code should be open source; the
Mac app is a paid product. Two repos keep licenses clean but add version
skew and release choreography.

## Decision

One repository. The root `LICENSE` (Apache-2.0) covers every directory
except `app/`, which carries its own proprietary license and per-file
headers. The app builds the engine from the same commit; engine releases are
git-tagged for external users. If the repo is public, the app source is
visible but not open-source licensed (source-available).

## Alternatives considered

- Two repos (public engine, private app) — cleaner licensing, but the app
  pins engine tags and every cross-cutting change becomes two PRs.
- Private monorepo with a CI-mirrored public engine — keeps the app source
  private; available as a fallback (`git subtree split` on tags).

## Consequences

- GEOS (LGPL-2.1) is linked as a dynamic library inside the app bundle so the
  proprietary app meets the LGPL's relinking requirement simply.
- Generated engine bindings under `app/Packages/CartoEngine` remain
  Apache-2.0; `app/LICENSE` says so.
- Decide at M0 whether the repo is public; default is public.

## Addendum 2026-10-09

`vendor/` holds third-party crates the engine patches and substitutes for the
crates.io release through `[patch.crates-io]`: first `skia-bindings` 0.153.3,
whose build script is changed so that DuckDB's exception handling survives
linking Skia (#95, `vendor/skia-bindings/PATCH.md`). That code stays under its
upstream license (MIT for `skia-bindings`), kept next to it. The root `LICENSE`
therefore covers every directory except `app/` and the third-party code in
`vendor/`; `README.md` and `AGENTS.md` say so. The decision itself is unchanged.
