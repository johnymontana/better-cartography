# 0008. Direct distribution first, Mac App Store later

Status: accepted
Date: 2026-10-08

## Current release amendment — 2026-10-12

The owner-approved commercial policy ([#407](https://github.com/johnymontana/better-cartography/issues/407))
and [ADR 0011](0011-approved-release-baseline.md) amend the original provider and
App Store assumptions below:

- Direct notarized distribution and qualified Sparkle channels remain the launch
  path. Use standard Stripe Payments/Billing under the business's own account,
  with hosted Checkout/Customer Portal and the business as merchant of record.
  Do not use Stripe Connect or Stripe Managed Payments.
- An existing merchant bank account supplies payout-onboarding information; it
  does not establish payment-account activation or completed tax obligations.
- Pro is USD 149 and Studio USD 299 per named seat/year. M6 [#395](https://github.com/johnymontana/better-cartography/issues/395) owns local signed
  entitlement verification; M7 owns verified paid grant delivery and lifecycle.
  The local no-card 14-day trial does not create a Stripe subscription. Paid
  rights support offline use with the specified 30-day renewal grace and no
  mandatory heartbeat; expiry preserves free existing-document read/export.
- Mac App Store work is a bounded Post-1.0 feasibility candidate ([#83](https://github.com/johnymontana/better-cartography/issues/83)/[#420](https://github.com/johnymontana/better-cartography/issues/420)),
  not a committed point release or a prerequisite for direct launch.
- [#82](https://github.com/johnymontana/better-cartography/issues/82) retains explicit live-commerce and release-promotion gates. This
  documentation does not authorize a charge, account change or deployment.

The original distribution rationale below remains; its open payment-provider
selection and promised App Store point release are superseded.

## Current release amendment — 2026-12-31 (iOS and iPadOS apps)

By owner direction of 2026-12-31 ([ADR 0019](0019-iphone-reader-and-ipad-authoring.md)) the
project adds Better Cartography Reader for iPhone and iPad and Better Cartography for iPad.
This amendment covers their distribution only:

- Direct distribution first remains the decision for the Mac app. Nothing in the amendment
  above or the text below changes for it, and the Mac App Store stays a Post-1.0 feasibility
  candidate ([#83](https://github.com/johnymontana/better-cartography/issues/83)).
- iOS and iPadOS have no Developer ID path. Both apps are distributed only through TestFlight
  and the App Store, as two App Store records under the owner's Apple Developer Program
  membership. There is no DMG and no Sparkle for them.
- The Reader is free and has no purchase path. The iPad app is free and ungated in
  TestFlight; its pricing is undecided and is an owner gate before any App Store release. The
  commercial policy ([#407](https://github.com/johnymontana/better-cartography/issues/407)) is
  not changed by inference.
- File access on iOS gets its own implementation behind the abstraction the consequence below
  asks for: the security-scoped bookmark options the Mac uses do not exist on iOS.
- No signing identity or team identifier is in the repository. The owner supplies them when
  device builds start; until then iOS work is accepted in the simulator. This documentation
  authorizes no upload, account change or release.

## Amendment, 2027-01-02 (the distributed Mac app)

The distributed Mac app links a static DuckDB with `core_functions`, `json`, `parquet` and
`spatial` compiled in, and carries no DuckDB extension file. DuckDB's official extension files
end in DuckDB's own signature. Apple's code validation rejects that, and signing the file again
breaks DuckDB's check, so a notarized app cannot load them under the hardened runtime.

- `deps/native/build.sh macosx` builds GDAL, PROJ, GEOS and their codecs as shared libraries from
  the pins the iOS build uses. GEOS stays a separate library that a user can replace.
- `deps/duckdb/build-macos.sh` builds DuckDB and spatial against them, with the patches in
  `deps/duckdb/patches/`. One GDAL, one PROJ and one GEOS are in the process.
- `--cfg carto_duckdb_static` selects it. Development builds and the CLI still use DuckDB's
  official files.
- The app no longer carries `httpfs`. Overture downloads already use the engine's own HTTP client.

## Context

The app needs unrestricted file access, bundled DuckDB extension files, large
model downloads and Sparkle-style updates. App Store sandboxing adds
security-scoped bookmarks, extension signing constraints and review time.

## Decision

1.0 ships as a notarized DMG with Sparkle updates and a Sparkle beta channel
during M6. A sandboxed Mac App Store build is a post-1.0 point release. The
payments provider (Paddle, Lemon Squeezy or similar) is chosen in M6.

## Alternatives considered

- Both at 1.0 — maximum reach, but sandboxing on the critical path.
- App Store only — simplest payments, but sandbox from day one and no
  Sparkle.

## Consequences

- Hardened runtime and notarization from the first external build.
- Keep file access behind one `FileAccess` abstraction so bookmarks can be
  added without touching call sites.
