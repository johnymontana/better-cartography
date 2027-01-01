# 0006. macOS 27 and Apple silicon only

Status: accepted
Date: 2026-10-08

## Context

On-device LLMs and GPU terrain processing want Apple silicon. The public
`LanguageModel` protocol and image prompts in Foundation Models require
macOS 27 (ADR 0004). The 1.0 release is a 2027 event.

## Decision

Deployment target macOS 27, Apple silicon only.

## Alternatives considered

- macOS 26 — larger install base at launch, but a private LLM abstraction
  and a second code path when adopting the protocol later.
- Intel support — no on-device LLM story and a second Metal/GPU profile.

## Consequences

- Development machines must run macOS 27 to exercise the agent. During M0 the
  app skeleton targets macOS 26 so it can run on the current development
  Mac (macOS 26.7); it is raised to 27 before the Foundation Models work
  starts.
- Smaller beta pool; acceptable.

## Amendment — 2026-12-31 (owner): iOS and iPadOS targets

The decision above is unchanged for the Mac. By owner direction of 2026-12-31
([ADR 0019](0019-iphone-reader-and-ipad-authoring.md)) the project adds two apps: Better
Cartography Reader for iPhone and iPad, and Better Cartography for iPad. Both require 27.0
(iOS 27.0 and iPadOS 27.0), equal to the macOS minimum, so one floor holds on every platform.

- The engine is built for Apple silicon only: `aarch64-apple-ios` and
  `aarch64-apple-ios-sim`. No x86_64 simulator, Mac Catalyst or visionOS slice (PL-D2). The
  Reader links no engine.
- Every deployment target stays equal (PL-D3). `scripts/check-deployment-target.sh` checks the
  five macOS entries today; it stays one equality group and gains each iOS entry in the pull
  request that adds it.
- The engine-on-iOS proof on branch `ios/engine-spike` targets iOS 26.0, because only an iOS
  26.5 simulator runtime was installed on the development Mac. That is a stopgap: its results
  are repeated at 27.0 on the iOS 27 runtime before a slice relies on them.
- One consequence reaches the Mac's native dependency work
  ([#72](https://github.com/johnymontana/better-cartography/issues/72)). A terrain layer opens
  only with the PROJ version and `proj.db` that prepared it, so the Mac release and the iOS
  build ship the same `proj.db` file (PL-D5). A source-built Mac PROJ ships that file too, not
  a regenerated one, or both platforms change together. The repository pins no `proj.db` size
  or hash yet.
