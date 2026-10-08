# 0008. Direct distribution first, Mac App Store later

Status: accepted
Date: 2026-10-08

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
