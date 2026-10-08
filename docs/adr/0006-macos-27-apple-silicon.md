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
