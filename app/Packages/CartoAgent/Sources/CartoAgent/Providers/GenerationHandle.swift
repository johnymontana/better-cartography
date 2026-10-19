// Better Cartography — proprietary, see app/LICENSE.
import Foundation
import FoundationModels
import struct MLXLMCommon.RejectedToolCallError
import Synchronization

/// A running generation: its events, its result and cancellation.
///
/// `events` has a single consumer and ends after exactly one terminal event:
/// `.completed`, `.failed` or, once `cancel()` was called before the generation
/// finished, `.canceled(latency:)` with the time from `cancel()` to the end of
/// the generation task. Reasoning text never appears in an event.
///
/// A generation that ends early (cancelled or failed) may already have run tools.
/// Those effects are committed and must not run again, so the handle keeps what the
/// session recorded: `partialTranscript` (the session's transcript when it ended,
/// tool calls and their outputs included) and `committedToolCalls` (each call whose
/// output is in it, with its call id). Both are set before the terminal event is
/// sent, so a consumer that sees `.canceled` or `.failed` can read them at once and
/// hand the conversation on (`ConversationHandoff`) without re-executing anything.
public final class GenerationHandle: Sendable {
    /// One generation. Nested rather than a top-level `GenerationID`, which would
    /// shadow FoundationModels' own `GenerationID` and break every `@Generable`
    /// expansion in a module that imports both.
    public struct ID: Hashable, Codable, Sendable {
        public let rawValue: UUID
        public init(rawValue: UUID = UUID()) { self.rawValue = rawValue }
    }

    public let id: ID
    public let events: AsyncStream<GenerationEvent>

    private let continuation: AsyncStream<GenerationEvent>.Continuation
    private let state = Mutex(State())

    private struct State {
        var task: Task<GenerationResult, any Error>?
        var cancelRequestedAt: ContinuousClock.Instant?
        var finished = false
        var transcript: Transcript?
        var turnStart = 0
        var sampledMeasurement: SampledMeasurement?
        var measurement: GenerationMeasurement?
        var requestBudgets: [RequestBudgetMeasurement] = []
    }

    private struct SampledMeasurement {
        let firstVisibleOutput: Duration?
        let total: Duration
        let snapshotCount: Int
        let lastSDKUsage: GenerationUsage?
    }

    private init(id: ID) {
        self.id = id
        (events, continuation) = AsyncStream.makeStream(of: GenerationEvent.self, bufferingPolicy: .unbounded)
    }

    /// Start `body` in a task; it reports progress through `emit` and returns the result.
    static func start(declaredToolNames: Set<String> = [],
                      _ body: @escaping @Sendable (GenerationHandle) async throws -> GenerationResult) -> GenerationHandle {
        let handle = GenerationHandle(id: ID())
        let task = Task { try await handle.drive(body, declaredToolNames: declaredToolNames) }
        let cancelEarly = handle.state.withLock { state in
            state.task = task
            return state.cancelRequestedAt != nil
        }
        if cancelEarly { task.cancel() }
        return handle
    }

    /// True once the terminal event was sent.
    public var isFinished: Bool { state.withLock { $0.finished } }

    /// The session's transcript when the generation ended, whatever the outcome: the
    /// request's history plus every entry this turn added (prompt, tool calls, tool
    /// outputs, any response). nil while running, and when no session started (a
    /// request refused before inference, such as a capability mismatch), in which
    /// case the caller's transcript is unchanged.
    public var partialTranscript: Transcript? { state.withLock { $0.transcript } }

    /// Set before the terminal event, also after failure/cancellation. Nil if no
    /// SessionRunner stream started (for example, capability preflight refused).
    public var measurement: GenerationMeasurement? { state.withLock { $0.measurement } }

    /// The tool calls of this turn whose outputs the session recorded, in order: those
    /// tools ran and their effects are committed, also after a cancel or a failure.
    /// Calls from earlier turns of `partialTranscript` are not listed.
    public var committedToolCalls: [CommittedToolCall] {
        let (transcript, turnStart) = state.withLock { ($0.transcript, $0.turnStart) }
        guard let transcript else { return [] }
        return CommittedToolCall.committed(in: Transcript(entries: Array(transcript.dropFirst(turnStart))))
    }

    /// Record the session's transcript and where this turn's entries start; the
    /// runner calls it before the turn ends.
    func recordTranscript(_ transcript: Transcript, turnStart: Int) {
        state.withLock {
            $0.transcript = transcript
            $0.turnStart = turnStart
        }
    }

    /// Called by the shared SessionRunner's defer, while its actual SDK snapshots
    /// and timings are still available, even when a tool boundary throws.
    func recordMeasurement(firstVisibleOutput: Duration?, total: Duration,
                           snapshotCount: Int, lastSDKUsage: GenerationUsage?) {
        state.withLock {
            guard !$0.finished else { return }
            $0.sampledMeasurement = SampledMeasurement(firstVisibleOutput: firstVisibleOutput,
                total: total, snapshotCount: snapshotCount, lastSDKUsage: lastSDKUsage)
        }
    }

    func recordRequestBudgets(_ measurements: [RequestBudgetMeasurement]) {
        state.withLock {
            guard !$0.finished else { return }
            $0.requestBudgets = measurements
        }
    }

    /// Idempotent; a no-op once the generation finished.
    public func cancel() {
        let task: Task<GenerationResult, any Error>? = state.withLock { state in
            guard !state.finished, state.cancelRequestedAt == nil else { return nil }
            state.cancelRequestedAt = .now
            return state.task
        }
        task?.cancel()
    }

    /// The result; throws `CancellationError` after `cancel()`, else a `ProviderError`.
    public func result() async throws -> GenerationResult {
        guard let task = state.withLock({ $0.task }) else { throw ProviderError.notLoaded }
        return try await task.value
    }

    func emit(_ event: GenerationEvent) {
        continuation.yield(event)
    }

    private func drive(_ body: @Sendable (GenerationHandle) async throws -> GenerationResult,
                       declaredToolNames: Set<String>) async throws -> GenerationResult {
        emit(.started(id, at: .now))
        do {
            let result = try await body(self)
            if let latency = finishIfCanceled() { finish(.canceled(latency: latency), state: .cancelled); throw CancellationError() }
            finish(.completed(result), state: .completed)
            return result
        } catch {
            if let latency = finishIfCanceled() { finish(.canceled(latency: latency), state: .cancelled); throw CancellationError() }
            let failure = ProviderError(error, declaredToolNames: declaredToolNames)
            finish(.failed(failure), state: .failed)
            throw failure
        }
    }

    /// The cancel latency when `cancel()` was called before the generation ended.
    private func finishIfCanceled() -> Duration? {
        let requested = state.withLock { $0.cancelRequestedAt }
        return requested.map { $0.duration(to: .now) }
    }

    private func finish(_ terminal: GenerationEvent, state terminalState: GenerationMeasurement.Terminal) {
        let firstTerminal = state.withLock {
            guard !$0.finished else { return false }
            if let sampled = $0.sampledMeasurement {
                $0.measurement = GenerationMeasurement(generationID: id, terminal: terminalState,
                    firstVisibleOutput: sampled.firstVisibleOutput, total: sampled.total,
                    snapshotCount: sampled.snapshotCount, lastSDKUsage: sampled.lastSDKUsage,
                    actualRequests: $0.requestBudgets)
            }
            $0.finished = true
            return true
        }
        guard firstTerminal else { return }
        continuation.yield(terminal)
        continuation.finish()
    }
}

extension ProviderError {
    /// Map a Foundation Models or loader error onto the provider vocabulary. The
    /// messages use fixed error kinds and trusted declared tool names, never prompt
    /// or response text. Other associated values and descriptions can carry
    /// generated JSON or file contents and are not interpolated.
    init(_ error: any Error, declaredToolNames: Set<String> = []) {
        switch error {
        case let error as ProviderError:
            self = error
        case let error as LanguageModelError:
            switch error {
            case .contextSizeExceeded: self = .contextExceeded
            case .unsupportedCapability(let detail): self = .capabilityMismatch(required: detail.capability.name)
            case .unsupportedLanguageOrLocale: self = .generationFailed("unsupportedLanguageOrLocale")
            case .unsupportedTranscriptContent: self = .generationFailed("unsupportedTranscriptContent")
            case .unsupportedGenerationGuide: self = .generationFailed("unsupportedGenerationGuide")
            case .guardrailViolation: self = .generationFailed("guardrailViolation")
            case .refusal: self = .generationFailed("refusal")
            case .rateLimited: self = .generationFailed("rateLimited")
            case .timeout: self = .generationFailed("timeout")
            @unknown default: self = .generationFailed("languageModelError")
            }
        case let error as LanguageModelSession.ToolCallError:
            self = .generationFailed("toolCallFailed: \(error.tool.name)")
        case let error as RejectedToolCallError:
            // The SDK's raw preview, detail, call ID and arguments can contain
            // private model/user data. Retain only its fixed reason and a bounded
            // identifier from this request's trusted declarations. A syntactically
            // valid model-provided name can itself be private data.
            let name = error.rejection.toolName.flatMap { value -> String? in
                guard declaredToolNames.contains(value), !value.isEmpty, value.utf8.count <= 128,
                      value.unicodeScalars.allSatisfy({ scalar in
                          ("a"..."z").contains(scalar) || ("A"..."Z").contains(scalar)
                              || ("0"..."9").contains(scalar) || scalar == "_" || scalar == "."
                      }) else { return nil }
                return value
            }
            self = .generationFailed("toolCallRejected: \(error.rejection.reason.rawValue) tool=\(name ?? "unknown")")
        case let error as LanguageModelSession.Error:
            switch error {
            case .concurrentRequests: self = .generationFailed("session.concurrentRequests")
            case .transcriptMutationWhileResponding: self = .generationFailed("session.transcriptMutationWhileResponding")
            @unknown default: self = .generationFailed("session")
            }
        default:
            self = .generationFailed(Self.kind(of: error))
        }
    }

    /// The type of an error and its bridged domain and code; never its description.
    static func kind(of error: any Error) -> String {
        let bridged = error as NSError
        return "\(String(describing: type(of: error))) (\(bridged.domain) \(bridged.code))"
    }
}

/// A tool call whose output the session recorded: the tool ran.
public struct CommittedToolCall: Sendable, Equatable {
    /// The call id the model's tool-call entry carries; the output entry answers it.
    public var callID: String
    public var toolName: String

    public init(callID: String, toolName: String) {
        self.callID = callID
        self.toolName = toolName
    }

    /// Every call in `transcript` that has an output entry, in call order. An output
    /// answers the call with the same id, or else the next unanswered call of the same
    /// tool (executors that give outputs their own ids).
    public static func committed(in transcript: Transcript) -> [CommittedToolCall] {
        var calls: [CommittedToolCall] = []
        var answered: [Bool] = []
        for entry in transcript {
            switch entry {
            case .toolCalls(let toolCalls):
                for call in toolCalls {
                    calls.append(CommittedToolCall(callID: call.id, toolName: call.toolName))
                    answered.append(false)
                }
            case .toolOutput(let output):
                if let index = calls.indices.first(where: { !answered[$0] && calls[$0].callID == output.id })
                    ?? calls.indices.first(where: { !answered[$0] && calls[$0].toolName == output.toolName }) {
                    answered[index] = true
                }
            default:
                break
            }
        }
        return calls.indices.filter { answered[$0] }.map { calls[$0] }
    }
}

extension LanguageModelCapabilities.Capability {
    /// The `ProviderCapabilities` field name of a capability.
    var name: String {
        switch self {
        case .toolCalling: "toolCalling"
        case .guidedGeneration: "guidedGeneration"
        case .vision: "vision"
        case .reasoning: "reasoning"
        default: "unknown"
        }
    }
}

/// Runs one turn through a `LanguageModelSession` on any `LanguageModel`, the same
/// code for every provider (and the fakes), so events and results agree.
enum SessionRunner {
    static func generate(model: some LanguageModel, declared: ProviderCapabilities,
                         request: GenerationRequest,
                         inputAccounting: RequestInputAccounting = .unqualified) -> GenerationHandle {
        let ledger = RequestBudgetLedger(configured: request.contextBudget, declaredContextTokens: declared.contextTokens,
                                         declaredMaxOutputTokens: declared.maxOutputTokens)
        let checkedModel = BudgetedLanguageModel(base: model, ledger: ledger, accounting: inputAccounting, declared: declared)
        return GenerationHandle.start(declaredToolNames: Set(request.tools.map(\.name)).union(request.catalogToolNames)) { handle in
            defer { handle.recordRequestBudgets(ledger.measurements) }
            try preflight(declared: declared, request: request)
            let session: LanguageModelSession
            let observedOutputs = Locked<[(call: Transcript.ToolCall, output: Transcript.ToolOutput)]>([])
            if let profile = request.profile {
                let dynamic = LanguageModelSession.Profile {
                    Instructions(request.instructions ?? "")
                    request.tools
                }
                .model(checkedModel)
                .onToolCall { call in try profile.willCall(call) }
                .onToolOutput { call, output in
                    // macOS 27 calls this hook before appending the output. A thrown
                    // pause boundary must still retain the tool that really ran.
                    observedOutputs.withLock { $0.append((call, output)) }
                    try profile.didOutput(call, output)
                }
                // This turn's current instructions replace older instructions, while
                // tool calls and outputs remain paired in the history.
                let history = (request.transcript.map { Array($0) } ?? []).filter {
                    if case .instructions = $0 { return false }
                    return true
                }
                session = LanguageModelSession(profile: dynamic, history: history)
            } else if let transcript = request.transcript, !transcript.isEmpty {
                session = LanguageModelSession(model: checkedModel, tools: request.tools, transcript: transcript)
            } else {
                session = LanguageModelSession(model: checkedModel, tools: request.tools,
                                               instructions: request.instructions.map { Instructions($0) })
            }
            // Keep what a cancelled or failed turn already did (tool calls and their
            // outputs) instead of reverting to the transcript before the prompt.
            session.transcriptErrorHandlingPolicy = .preserveTranscript
            let turnStart = session.transcript.count
            defer {
                let retained = retainingObservedOutputs(session.transcript, turnStart: turnStart,
                                                        observed: observedOutputs.withLock { $0 })
                handle.recordTranscript(retained, turnStart: turnStart)
            }
            return try await run(session: session, request: request, handle: handle)
        }
    }

    /// SDK pause/error hooks may precede transcript append. Restore only outputs
    /// actually delivered by the SDK, paired by its callback call id. Unanswered
    /// proposals of the interrupted turn are removed so handoff cannot replay them.
    static func retainingObservedOutputs(_ transcript: Transcript, turnStart: Int,
        observed: [(call: Transcript.ToolCall, output: Transcript.ToolOutput)]) -> Transcript {
        guard !observed.isEmpty else { return transcript }
        var entries = Array(transcript)
        var calls = Set(entries.flatMap { entry -> [String] in
            if case .toolCalls(let group) = entry { return group.map(\.id) }
            return []
        })
        var outputs = Set(entries.compactMap { entry -> String? in
            if case .toolOutput(let output) = entry { return output.id }
            return nil
        })
        for (call, output) in observed {
            if calls.insert(call.id).inserted { entries.append(.toolCalls(Transcript.ToolCalls(id: "observed-" + call.id, [call]))) }
            if outputs.insert(output.id).inserted { entries.append(.toolOutput(output)) }
        }
        let answered = Set(observed.map { $0.call.id })
        let paired = entries.enumerated().compactMap { index, entry -> Transcript.Entry? in
            guard index >= turnStart, case .toolCalls(let group) = entry else { return entry }
            let kept = group.filter { answered.contains($0.id) }
            return kept.isEmpty ? nil : .toolCalls(Transcript.ToolCalls(id: group.id, kept))
        }
        return Transcript(entries: paired)
    }

    /// Requests that need a capability the provider lacks fail before any inference.
    static func preflight(declared: ProviderCapabilities, request: GenerationRequest) throws(ProviderError) {
        if !request.tools.isEmpty, !declared.toolCalling { throw .capabilityMismatch(required: "toolCalling") }
        if request.schema != nil, !declared.guidedGeneration { throw .capabilityMismatch(required: "guidedGeneration") }
        if !declared.vision, let transcript = request.transcript, transcript.contains(where: \.hasAttachment) {
            throw .capabilityMismatch(required: "vision")
        }
    }

    private static func run(session: LanguageModelSession, request: GenerationRequest,
                            handle: GenerationHandle) async throws -> GenerationResult {
        let before = session.transcript.count
        let start = ContinuousClock.now
        var firstVisible: Duration?
        var text = ""
        var structured: GeneratedContent?
        var usage: LanguageModelSession.Usage?
        var lastSDKUsage: GenerationUsage?
        var snapshotCount = 0
        var seenCalls = Set<String>()
        var names: [String] = []
        defer {
            handle.recordMeasurement(firstVisibleOutput: firstVisible, total: start.duration(to: .now),
                                     snapshotCount: snapshotCount, lastSDKUsage: lastSDKUsage)
        }

        func observe(_ entries: some Sequence<Transcript.Entry>) {
            for case .toolCalls(let calls) in entries {
                for call in calls where seenCalls.insert(call.id).inserted {
                    names.append(call.toolName)
                    handle.emit(.progress(.callingTool(name: call.toolName)))
                    handle.emit(.toolCalled(name: call.toolName))
                }
            }
        }
        func visible() {
            guard firstVisible == nil else { return }
            firstVisible = start.duration(to: .now)
            handle.emit(.progress(.streaming))
        }

        handle.emit(.progress(.waitingForFirstOutput))
        if let schema = request.schema {
            let stream = session.streamResponse(to: request.prompt, schema: schema, options: request.options)
            for try await snapshot in stream {
                observe(snapshot.transcriptEntries)
                usage = snapshot.usage
                snapshotCount += 1
                if let reported = GenerationUsage(snapshot.usage) { lastSDKUsage = reported }
                structured = snapshot.rawContent
                if !snapshot.rawContent.jsonString.isEmpty { visible() }
            }
            text = structured?.jsonString ?? ""
        } else {
            let stream = session.streamResponse(to: request.prompt, options: request.options)
            for try await snapshot in stream {
                observe(snapshot.transcriptEntries)
                usage = snapshot.usage
                snapshotCount += 1
                if let reported = GenerationUsage(snapshot.usage) { lastSDKUsage = reported }
                if !snapshot.content.isEmpty, snapshot.content != text {
                    visible()
                    text = snapshot.content
                    handle.emit(.partialText(text))
                }
            }
        }
        try Task.checkCancellation()
        handle.emit(.progress(.finishing))
        let transcript = session.transcript
        observe(transcript.dropFirst(before))
        return GenerationResult(transcript: transcript, text: text, structured: structured,
                                toolCallNames: names, firstVisibleOutput: firstVisible,
                                total: start.duration(to: .now), usage: usage.flatMap(GenerationUsage.init))
    }
}

extension GenerationUsage {
    /// nil when the executor reported no counts; reasoning tokens only when reported.
    init?(_ usage: LanguageModelSession.Usage) {
        guard usage.input.totalTokenCount > 0 || usage.output.totalTokenCount > 0 else { return nil }
        self.init(inputTokens: usage.input.totalTokenCount,
                  outputTokens: usage.output.totalTokenCount,
                  reasoningTokens: usage.output.reasoningTokenCount > 0 ? usage.output.reasoningTokenCount : nil)
    }
}

extension Transcript.Entry {
    /// The entry's segments, for every kind that has them.
    var segments: [Transcript.Segment] {
        switch self {
        case .instructions(let value): value.segments
        case .prompt(let value): value.segments
        case .toolOutput(let value): value.segments
        case .response(let value): value.segments
        case .reasoning(let value): value.segments
        case .toolCalls: []
        @unknown default: []
        }
    }

    var hasAttachment: Bool {
        segments.contains { if case .attachment = $0 { true } else { false } }
    }

    /// A stable name of the entry kind, for logs that must not carry content.
    public var kindName: String {
        switch self {
        case .instructions: "instructions"
        case .prompt: "prompt"
        case .toolCalls: "toolCalls"
        case .toolOutput: "toolOutput"
        case .response: "response"
        case .reasoning: "reasoning"
        @unknown default: "unknown"
        }
    }
}
