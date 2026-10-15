// Better Cartography — proprietary, see app/LICENSE.
import Foundation
import FoundationModels

/// Captured admission facts, not a provider error string or an inference about
/// earlier effects. Approximate/private framing methods remain named explicitly.
struct InputContextBudgetRefusal: Error, LocalizedError, Sendable {
    let inputTokens: Int
    let method: TokenEstimate.Method
    let contextTokens: Int
    let reservedOutputTokens: Int

    init?(_ input: GenerationInputContext) {
        guard !input.fits, input.measurementFailure == nil, let estimate = input.estimate else { return nil }
        inputTokens = estimate.tokens; method = estimate.method
        contextTokens = input.contextTokens; reservedOutputTokens = input.reservedOutputTokens
    }

    var errorDescription: String? {
        let basis = [.provider, .modelTemplate].contains(method) ? "reported input count" : "input estimate"
        return "Local input admission refused the next model request: \(basis) \(inputTokens) tokens (\(method.rawValue)), "
            + "\(contextTokens - reservedOutputTokens) allowed; context \(contextTokens), output reserve \(reservedOutputTokens). "
            + "Earlier tool outcomes remain recorded; goal completion was not established."
    }
}

struct GenerationInputContext: Sendable {
    private struct Measurement { let value: TokenEstimate?; let failure: String? }
    let handoff: HandoffPlan
    let input: Transcript
    let minimum: TokenEstimate?
    let estimate: TokenEstimate?
    let measurementFailure: String?
    let prefix: Transcript
    let contextTokens: Int
    let reservedOutputTokens: Int
    var fits: Bool { measurementFailure == nil && estimate.map { $0.tokens <= contextTokens - reservedOutputTokens } == true }

    /// Scalar run event only. Retained history/media are never serialized again
    /// for auditing. The separately bounded prefix artifact identifies live input.
    func auditJSON() -> String {
        var value: [String: JSONValue] = [
            "context_ceiling": .integer(Int64(contextTokens)), "reserved_output": .integer(Int64(reservedOutputTokens)),
            "minimum_tokens": minimum.map { .integer(Int64($0.tokens)) } ?? .null,
            "minimum_method": .string(minimum?.method.rawValue ?? "measurement_failed"),
            "input_tokens": estimate.map { .integer(Int64($0.tokens)) } ?? .null,
            "method": .string(estimate?.method.rawValue ?? "measurement_failed"), "fits": .bool(fits),
            "fit_basis": .string(estimate.map { [.provider, .modelTemplate].contains($0.method) ? "complete_input_count" : "estimate_only" } ?? "measurement_failed"),
            "history_entries": .integer(Int64(handoff.transcript.count)), "history_payload_retained": .bool(false),
        ]
        if let measurementFailure { value["measurement_failure_type"] = .string(measurementFailure) }
        return JSONValue.object(value).jsonText
    }

    /// Uses the actual complete input on fresh and continued generations. Remove
    /// old instruction entries before inserting the live definitions once. Only
    /// existing whole old turns may leave; latest turn/tool pairs remain intact.
    static func prepare(history: Transcript, instructions: String, prompt: String, tools: [any Tool],
                        provider: any AgentModelProvider, contextTokens: Int, reservedOutputTokens: Int) async throws -> Self {
        let clean = Transcript(entries: history.filter { if case .instructions = $0 { false } else { true } })
        let baseline = try ConversationHandoff.prepare(transcript: clean, from: provider, to: provider,
            budget: ContextBudget(contextTokens: Int.max / 4, reservedOutputTokens: 0), inFlight: nil)
        let prefix = Transcript.Entry.instructions(Transcript.Instructions(id: "current-instructions",
            segments: [.text(Transcript.TextSegment(id: "current-instruction-text", content: instructions))],
            toolDefinitions: tools.map { Transcript.ToolDefinition(tool: $0) }))
        let fresh = Transcript.Entry.prompt(Transcript.Prompt(id: "current-prompt",
            segments: [.text(Transcript.TextSegment(id: "current-prompt-text", content: prompt))]))
        let counter = (provider as? any TokenCountingProvider)?.tokenCounter()
        func measure(_ input: Transcript) async -> Measurement {
            await Self.measure(proposedRequest(input, tools: tools.map { Transcript.ToolDefinition(tool: $0) }), provider: provider)
        }
        let prefixInput = Transcript(entries: [prefix, fresh])
        let minimum = await measure(prefixInput)
        var turns: [[Transcript.Entry]] = []
        for entry in baseline.transcript {
            if case .prompt = entry { turns.append([entry]) }
            else if turns.isEmpty { turns.append([entry]) }
            else { turns[turns.count - 1].append(entry) }
        }
        var kept = turns.indices.map { _ in true }
        func retained() -> [Transcript.Entry] { turns.indices.filter { kept[$0] }.flatMap { turns[$0] } }
        var input = Transcript(entries: [prefix] + retained() + [fresh])
        var estimate = turns.isEmpty ? minimum : await measure(input)
        var dropped = baseline.droppedEntryIDs
        for index in turns.indices.dropLast() where (estimate.value?.tokens ?? 0) > contextTokens - reservedOutputTokens {
            kept[index] = false; dropped += turns[index].map(\.id)
            input = Transcript(entries: [prefix] + retained() + [fresh])
            estimate = await measure(input)
        }
        let keptHistory = Transcript(entries: retained())
        var historyTokens = 0
        for entry in keptHistory { historyTokens += try ConversationHandoff.estimate(entry, count: counter ?? { ($0.count + 3) / 4 }) }
        let droppedSet = Set(dropped)
        let handoff = HandoffPlan(transcript: keptHistory,
            droppedEntryIDs: history.map(\.id).filter { droppedSet.contains($0) },
            replacedAttachmentIDs: baseline.replacedAttachmentIDs,
            estimate: TokenEstimate(tokens: historyTokens, method: counter == nil ? .approximate : .tokenizerEstimate))
        return Self(handoff: handoff, input: input, minimum: minimum.value, estimate: estimate.value,
                    measurementFailure: minimum.failure ?? estimate.failure, prefix: prefixInput, contextTokens: contextTokens, reservedOutputTokens: reservedOutputTokens)
    }

    /// Measures the SDK's actual request without rewriting or reranking it.
    /// Outer preparation already performs whole-old-turn compaction. If an
    /// internal continuation no longer fits, refuse before the base executor.
    static func actual(_ request: LanguageModelExecutorGenerationRequest, provider: any AgentModelProvider,
                       contextTokens: Int, reservedOutputTokens: Int) async throws -> Self {
        let input = countingTranscript(request)
        let instructions = input.filter { if case .instructions = $0 { true } else { false } }
        let latestPrompt = input.last { if case .prompt = $0 { true } else { false } }
        let prefix = Transcript(entries: instructions + (latestPrompt.map { [$0] } ?? []))
        var minimumRequest = request; minimumRequest.transcript = prefix
        let minimum = await measure(minimumRequest, provider: provider)
        let full = input.count == prefix.count ? minimum : await measure(request, provider: provider)
        let handoff = HandoffPlan(transcript: request.transcript, droppedEntryIDs: [], replacedAttachmentIDs: [],
            estimate: full.value ?? TokenEstimate(tokens: 0, method: .approximate))
        return Self(handoff: handoff, input: input, minimum: minimum.value, estimate: full.value,
            measurementFailure: minimum.failure ?? full.failure, prefix: prefix, contextTokens: contextTokens,
            reservedOutputTokens: max(reservedOutputTokens, request.generationOptions.maximumResponseTokens ?? 0))
    }

    /// The SDK carries enabled definitions separately. Count those exactly once,
    /// rather than stale/transcript copies. This projection is measurement only;
    /// the executor receives the original request unchanged.
    static func countingTranscript(_ request: LanguageModelExecutorGenerationRequest) -> Transcript {
        let tools = request.generationOptions.toolCallingMode?.kind == .disallowed ? [] : request.enabledToolDefinitions
        var inserted = false
        var entries = request.transcript.map { entry -> Transcript.Entry in
            guard case .instructions(var value) = entry else { return entry }
            value.toolDefinitions = inserted ? [] : tools
            inserted = true
            return .instructions(value)
        }
        if !inserted, !tools.isEmpty {
            entries.insert(.instructions(Transcript.Instructions(id: "counting-live-tools", segments: [], toolDefinitions: tools)), at: 0)
        }
        return Transcript(entries: entries)
    }

    private static func proposedRequest(_ input: Transcript, tools: [Transcript.ToolDefinition]) -> LanguageModelExecutorGenerationRequest {
        LanguageModelExecutorGenerationRequest(id: UUID(), transcript: input, enabledTools: tools,
            generationOptions: GenerationOptions(), contextOptions: ContextOptions(), metadata: [:])
    }

    private static func measure(_ request: LanguageModelExecutorGenerationRequest, provider: any AgentModelProvider) async -> Measurement {
        do {
            if let provider = provider as? any InputTokenCountingProvider,
               let measured = try await provider.inputTokenEstimate(request) { return Measurement(value: measured, failure: nil) }
            let counter = (provider as? any TokenCountingProvider)?.tokenCounter()
            let count = counter ?? { ($0.count + 3) / 4 }
            var total = 0
            for entry in countingTranscript(request) { total += try ConversationHandoff.estimate(entry, count: count) }
            if let schema = request.schema {
                total += count(String(decoding: try JSONEncoder().encode(schema), as: UTF8.self))
            }
            // Options are forwarded unchanged; maximum output affects reserve.
            // Unsupported reasoning/media/schema framing remains estimated.
            return Measurement(value: TokenEstimate(tokens: total, method: counter == nil ? .approximate : .tokenizerEstimate), failure: nil)
        } catch {
            // Avoid materializing an SDK error's possibly large input body.
            return Measurement(value: nil, failure: String(String(reflecting: type(of: error)).prefix(256)))
        }
    }
}
