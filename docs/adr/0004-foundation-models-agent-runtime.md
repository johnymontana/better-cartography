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

## Amendment — local-only provider scope (#41, 2026-10-13)

This amendment covers model providers only. The short revision-checked commit
architecture that replaces whole-turn undo is ADR 0012's (#321) and #44's, and is not
described here.

- **Two providers, both on-device.** `SystemModelProvider` wraps
  `SystemLanguageModel.default`; `MLXModelProvider` wraps `MLXLanguageModel`
  (mlx-swift-lm 3.32.3) for an installed text or vision model. Both sit behind one
  typed `AgentModelProvider` protocol (availability, load, warm-up, unload,
  cancellable `GenerationHandle`, lifecycle events, declared and, only when measured
  in this process, measured capabilities) in the `app/Packages/CartoAgent` SwiftPM
  package, which the app and the headless runner (#331) share. There is no
  `PrivateCloudComputeLanguageModel`, no Anthropic or other cloud package, no API-key
  UI, no remote endpoint and no automatic network fallback.
- **No download in the inference path.** Weights live in a store with the Hugging
  Face cache layout under `~/Library/Application Support/Better Cartography/Models`
  (`models--<org>--<name>/refs/<ref>` and `snapshots/<commit>/`). `ModelStore`
  resolves a reference to a complete snapshot (config, tokenizer, every shard the
  index names) or reports `assetsMissing`/`assetsIncomplete` with the expected path;
  `weightsLocation` returns that snapshot or a path that does not exist. The MLX
  loader reads the local directory and is handed a downloader that refuses every
  request. A pinned `revision` (a commit, #42) selects the snapshot for availability
  and load alike; `refs/main` is used only when no revision is given.
- **Consent-gated installer (#42, 2026-10-13; replaces "Install/ compiles into debug
  builds only").** `Install/` is release code: `ModelInstaller` installs only a
  catalog entry (`Catalog/Resources/model-catalog.json` in the signed bundle: Hugging
  Face repo + commit + per-file SHA-256) and only with an `InstallConsent` equal to the
  entry's id, commit and size. It downloads from Hugging Face at the pinned commit
  (`HubTransport`, never `main`) or copies from an offline bundle
  (`OfflineBundleImporter`), stages under `staging/` (never read by `ModelStore`),
  checks free space first, hashes every file, and moves the snapshot live with one
  rename before writing `verified/<commit>.json` and `refs/main`; a known-good commit
  is never touched by a failed update. `ModelManagement` is the one facade for the
  native UI (#503) and the agent's Model-domain tools (#502). Inference still never
  installs; only the probe's `-AgentProbePrepare YES` (`Install/ModelFetch`, still
  `#if DEBUG`) stands in for the user's consent.
- **System-model preconditions are user-visible.** `deviceNotEligible`,
  `appleIntelligenceNotEnabled`, `modelNotReady` and an unsupported locale are
  reported as unavailable reasons, never retried or worked around.
- **Model switching** happens only at a quiescent boundary: `ConversationHandoff`
  refuses while a generation is in flight, drops reasoning entries, keeps
  instructions, prompts, tool calls, tool outputs and responses verbatim (so committed
  outcomes and call ids survive and nothing is re-executed), replaces images for a
  target without vision, and compacts by whole turns for the target's budget. A
  cancelled or failed turn keeps what it did (`.preserveTranscript`): its handle
  exposes the session transcript and the committed tool calls with their call ids,
  so a switch after an interruption carries them over too. Compaction cannot
  recognise a confirmed constraint; the caller pins the entries that state one
  (`pinnedEntryIDs`) or restates them from the dropped entries (#324, #44). Failed
  generations are reported, never moved to another provider by this layer (#325
  decides what happens next).
- **Guard.** `scripts/check-agent-local-only.sh` (CI's Engine job, `make test`) fails
  if Private Cloud Compute (any `PrivateCloudCompute…`/`privateCloudCompute…` spelling),
  Anthropic, a Hugging Face download API (`HubClient`, `HubDownloader`, `HubApi`,
  `downloadSnapshot`, `snapshot(from:`, `from(pretrained:`, `#hubDownloader`),
  networking (`URLSession`, `URLRequest`, `NWConnection`) or an import of `HuggingFace`,
  `Hub`, `Network` or `MLXHuggingFace` appears in the package's inference directories or
  the app's sources; if `ModelFetch` is used outside `Install/` and `Probe/`; if
  `Install/ModelFetch.swift` is not wrapped in `#if DEBUG`; if `ModelInstaller`,
  `ModelManagement`, `OfflineBundleImporter` or `HubTransport` is named in `Providers/`,
  `Conversation/`, `Store/`, `Catalog/` or `Testing/`; or if a manifest references an
  Anthropic package or the `MLXHuggingFace` product. `Install/` is the only directory
  allowed to import HuggingFace.
- **Test subjects** are #499's (`mlx-community/Qwen3-4B-Instruct-2507-4bit` for
  text/tools, `mlx-community/Qwen3-VL-4B-Instruct-4bit` for vision,
  `SystemLanguageModel.default`), not qualified defaults; #42's catalog replaces them.
  The MLX configurations are built by hand because neither subject is in the
  mlx-swift-lm registries, and `.reasoning` is not declared for the non-thinking
  Instruct-2507. Measured results are in `docs/m3-status.md`.
- The #4 spike (`AgentSpike`, `ListLayersTool`, the `/tmp` log) is removed; the
  addendum below stays as its historical record. The `MLXHuggingFace` macro finding
  still holds: the package never links `MLXHuggingFace` (the local-folder tokenizer
  loader is written out in `Providers/`; since #42, downloads go through
  `HubClient.downloadFile` in `Install/HubTransport` and no `Downloader` adapter remains).
- **Generation ids** are `GenerationHandle.ID`, not a top-level `GenerationID`: a
  top-level type of that name shadows FoundationModels' own `GenerationID` and breaks
  every `@Generable` expansion in a module that imports both.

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


## Amendment 2026-10-16 (#48): exact request budgets

Keep the shipped configured 4,096-token context and 512-token output reserve.
The outer runner estimate/compaction is a conservative handoff aid, not authority
to start an oversized request. Each actual SDK executor request, including internal
tool continuations, carries its configured budget and clamps the forwarded output
cap to the minimum of the reserve, an explicit lower request and the provider's
known output ceiling. A smaller output request does not reduce reserved headroom.

The MLX provider wraps the loaded `ModelContainer`'s original `UserInputProcessor`
and checks the resulting `LMInput.text.tokens.size` after the real tokenizer,
chat template, typed schemas and retained result text are prepared. The outer
executor installs the task-local attempt immediately around each actual SDK call;
a missing scope or missing installed processor refuses. A tool-free baseline
preparation is recorded separately and is not evidence for a selected tool-aware
input. The system provider uses `SystemLanguageModel.tokenCount` on the current
transcript, actual enabled definitions and output schema. No character estimator,
truncation or remote fallback substitutes for these boundaries.

For pinned mlx-swift-lm 3.32.3, tool calling combined with an output schema can
fall back to an unselected baseline; reasoning with required tools can construct
another input and raise a phase-two output floor without preparing again. These
combinations refuse before any forward pass pending their own exact boundary proof.
Ordinary non-reasoning MLX tool calls remain enabled. Overflow after a real tool
keeps its committed outcome, correlation key and partial transcript; it never retries
that effect. Request metadata records exact counts and refusal separately from
SDK usage snapshots. Infrastructure controls with scripted output are not model
success, configured-performance or hardware qualification.
