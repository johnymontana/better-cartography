# 0004. Foundation Models framework as the agent runtime

Status: accepted
Date: 2026-10-08

## Context

The agent must run on-device by default, call typed tools, produce structured
output, optionally see rendered previews, and switch between Apple's system
model, a downloaded open-weights model and (opt-in) cloud models. Since
June 2026 the Foundation Models framework exposes a public `LanguageModel`
protocol, `DynamicProfile` for switching tools and instructions mid-session,
`ToolCallingMode`, image prompts, and an official `MLXLanguageModel` bridge in
`mlx-swift-lm`.

## Decision

The agent is written against `LanguageModelSession`, `Tool` and `@Generable`.
Providers: `SystemLanguageModel` (default, no download), `MLXLanguageModel`
with weights downloaded on first run and chosen by RAM tier, and opt-in
`PrivateCloudComputeLanguageModel` or Anthropic's Swift `LanguageModel`
package. Each tool wraps one `carto-session` command and is also exposed as
an App Intent. Every agent turn is one undo transaction.

## Alternatives considered

- Own abstraction over llama.cpp / MLX / HTTP — works on macOS 26 but
  re-implements guided generation, tool parsing and profiles, and sits
  outside Apple's instruments and privacy story.

## Consequences

- Minimum macOS 27 (ADR 0006).
- Small models see 6–10 tools per phase through `DynamicProfile`.
- Apple's system model has a small context; the project card must stay
  compact and the MLX path carries complex tasks.
- Evals (`evals/`) gate the bundled model's pass rate in CI.
