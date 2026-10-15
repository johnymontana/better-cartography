// Better Cartography — proprietary, see app/LICENSE.
import Foundation
import FoundationModels

struct GenerationInputContext: Sendable {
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
        struct Measurement { let value: TokenEstimate?; let failure: String? }
        func measure(_ input: Transcript) async -> Measurement {
            do {
                if let provider = provider as? any InputTokenCountingProvider,
                   let measured = try await provider.inputTokenEstimate(input) { return Measurement(value: measured, failure: nil) }
                var total = 0
                for entry in input { total += try ConversationHandoff.estimate(entry, count: counter ?? { ($0.count + 3) / 4 }) }
                // Raw fragments/image allowances do not measure template/media
                // expansion, even when their text uses the actual tokenizer.
                return Measurement(value: TokenEstimate(tokens: total, method: counter == nil ? .approximate : .tokenizerEstimate), failure: nil)
            } catch {
                // Avoid materializing an SDK error's possibly large input body.
                return Measurement(value: nil, failure: String(String(reflecting: type(of: error)).prefix(256)))
            }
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
}
