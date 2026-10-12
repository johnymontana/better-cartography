# 0004. Foundation Models framework as the agent runtime

Status: accepted
Date: 2026-10-08

## Current release amendment — 2026-10-12

The owner-approved M3 contract ([#50](https://github.com/johnymontana/better-cartography/issues/50))
and [ADR 0011](0011-approved-release-baseline.md) amend the original scope below:

- Agent v1 and 1.0 use local models only. Cloud providers and remote inference
  fallback are excluded. The Foundation Models/MLX adapter direction remains;
  actual runtime, device and text/vision profiles require qualification.
- Every implemented app capability and parameter family must have typed,
  inspectable access and deterministic coverage. Model context may select a
  bounded subset without restricting overall app coverage.
- Prepare/preview and short revision-checked commits replace the original
  whole-turn undo transaction. Inference and approval waits never hold a document
  transaction; selective revert must preserve subsequent manual edits.
- Native UI, agent and automation share commands. App Intents expose appropriate
  safe workflows; the capability registry, not one App Intent per internal command,
  establishes complete agent access.
- Qualify at least 100 representative tasks with at least 95% correctness on each
  of three actual-model runs, plus separate critical safety/integrity suites and
  production Swift execution. The historical single-tool spike is not this gate.

The original decision and measured spike below remain historical evidence; their
cloud and transaction wording does not define the current release contract.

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

## Addendum: spike results (#4, 2026-10-10)

Apple M3 Max, 64 GB, macOS 27.0.1, Xcode 27.0, debug build. One
`LanguageModelSession` with one tool, `ListLayersTool` (wraps
`Engine.listLayers()`, `@Generable` output), asked “What layers are in this
map?” about a package with three layers, the second hidden. Run it with
`-AgentSpike mlx` or `-AgentSpike system` (`app/Sources/Agent/AgentSpike.swift`);
the log goes to `/tmp/BetterCartography-agent.log`. The session code is the same
for both models; only the `model:` argument differs.

| | `MLXLanguageModel`, Qwen3-4B-4bit | `SystemLanguageModel.default` |
|---|---|---|
| Weights | 2.28 GB in Application Support/Better Cartography/Models | none (OS) |
| First run, download + load | 338 s | — |
| Warm load (`preload()`) | 1.2 s | — |
| First token, warm | 7.1–7.2 s | 1.1–1.8 s |
| Whole answer, warm | 7.1–7.2 s (first run 52.7 s, shader JIT included) | 2.1–2.8 s |
| Tool call parsed | yes, `listLayers: {}` | yes, `listLayers: {}` |
| Answer | all three layers, lakes hidden | all three layers, lakes hidden |

Findings:

- Both models called the tool once and answered correctly from its output; the
  transcripts are the acceptance evidence.
- Qwen3 reasons before the tool call and the stream yields no visible text until
  the end, so its “first token” equals the whole answer. The agent UI needs a
  progress state for the MLX path rather than relying on streamed text.
- The download is the cold-start cost: 2.3 GB took 5.6 min here. It belongs in
  onboarding with progress (`MLXLanguageModel.availability` reports
  `modelNotDownloaded`), not on the first prompt.
- `MLXHuggingFace`'s package macros make `xcodebuild` (and CI) require
  `-skipMacroValidation`; the app writes the two adapters they generate instead
  (`app/Sources/Agent/HuggingFaceBridge.swift`), so only `MLXFoundationModels`,
  `MLXLLM`, `MLXLMCommon`, `HuggingFace` and `Tokenizers` are linked.
- The app now targets macOS 27.0. The engine stays at 26.0 until its CI job
  moves off the macOS 26 runner; objects built for 26 link into the app
  without warnings. Resolved by #148: the engine targets 27.0 too, and since #175
  so do its Swift package and the static dependencies.
