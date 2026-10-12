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
