// Better Cartography — proprietary, see app/LICENSE.
import Foundation
import FoundationModels
import Testing
@testable import CartoAgent

/// A generation that ends early after a tool ran: the committed call survives on the
/// handle, carries over in a handoff and never runs again; a failure is surfaced, not
/// retried on another provider.
struct InterruptedGenerationTests {
    static let roomy = ContextBudget(contextTokens: 100_000, reservedOutputTokens: 1_000)
    static let committed = [CommittedToolCall(callID: "fake-call-0-0", toolName: "countLayers")]

    @Test(.timeLimit(.minutes(1)))
    func aCancelAfterAToolCallKeepsTheCommittedCallForTheHandoff() async throws {
        let tool = CountingTool()
        let words = (0..<200).map { FakeTurn.Step.text("word\($0) ") }
        let source = Fixtures.textProvider([
            FakeTurn(steps: [.toolCall(name: "countLayers", argumentsJSON: "{}")]),
            FakeTurn(steps: words),
        ], fragmentDelay: .milliseconds(10))
        let handle = source.generate(GenerationRequest(instructions: "Help.", prompt: Prompt("How many layers?"), tools: [tool]))
        var canceled = false
        for await event in handle.events {
            switch event {
            case .partialText: handle.cancel()
            case .canceled:
                canceled = true
                // Readable as soon as the terminal event arrives.
                #expect(handle.committedToolCalls == Self.committed)
            case .completed: Issue.record("completed despite cancel")
            default: break
            }
        }
        #expect(canceled)
        await #expect(throws: CancellationError.self) { try await handle.result() }
        #expect(tool.counter.count == 1)

        let partial = try #require(handle.partialTranscript)
        #expect(Self.callIDs(in: partial) == ["fake-call-0-0"])
        #expect(partial.contains { if case .toolOutput(let output) = $0 { output.toolName == "countLayers" } else { false } })

        // Hand the interrupted conversation to another provider and go on.
        let target = Fixtures.visionProvider([FakeTurn(steps: [.text("Three, as counted.")])])
        let plan = try ConversationHandoff.prepare(transcript: partial, from: source, to: target,
                                                   budget: Self.roomy, inFlight: handle)
        #expect(Self.callIDs(in: plan.transcript) == ["fake-call-0-0"])
        let next = target.generate(GenerationRequest(transcript: plan.transcript, prompt: Prompt("So how many?"), tools: [tool]))
        let result = try await next.result()
        #expect(tool.counter.count == 1)
        #expect(result.toolCallNames.isEmpty)
        #expect(next.committedToolCalls.isEmpty)
        #expect(Self.callIDs(in: result.transcript) == ["fake-call-0-0"])
        #expect(result.text == "Three, as counted.")
    }

    @Test func aFailedGenerationKeepsItsCommittedCallsAndIsNotRetriedElsewhere() async throws {
        let counting = CountingTool()
        let failing = FailingTool()
        let source = Fixtures.textProvider([
            FakeTurn(steps: [.toolCall(name: "countLayers", argumentsJSON: "{}")]),
            FakeTurn(steps: [.toolCall(name: "applyStyle", argumentsJSON: "{}")]),
            FakeTurn(steps: [.text("unreachable")]),
        ])
        let fallback = Fixtures.textProvider([FakeTurn(steps: [.text("fallback")])])
        let handle = source.generate(GenerationRequest(instructions: "Help.", prompt: Prompt("Restyle the map."),
                                                       tools: [counting, failing]))
        let events = await Fixtures.events(handle)
        guard case .failed(let failure) = try #require(events.last) else {
            Issue.record("expected a failed terminal event, got \(events.map(\.tag))")
            return
        }
        #expect(failure == .generationFailed("toolCallFailed: applyStyle"))
        #expect(!"\(failure)".contains(FailingTool.secret))
        await #expect(throws: ProviderError.generationFailed("toolCallFailed: applyStyle")) { try await handle.result() }

        // countLayers ran and stays committed; applyStyle has no output, so it is not.
        #expect(handle.committedToolCalls == Self.committed)
        #expect(counting.counter.count == 1)
        let partial = try #require(handle.partialTranscript)
        #expect(Self.callIDs(in: partial).first == "fake-call-0-0")

        // The provider layer never moves a failed turn to another model: the fallback
        // saw no request, and the source was asked for no further turn.
        #expect(fallback.model.turnsPlayed == 0)
        #expect(source.model.turnsPlayed == 2)
    }

    @Test func aRefusedRequestLeavesNoPartialTranscript() async {
        let model = FakeLanguageModel(script: [], capabilities: [.guidedGeneration])
        let provider = FakeModelProvider(model: model, identity: Fixtures.textIdentity)
        let handle = provider.generate(GenerationRequest(prompt: Prompt("Count."), tools: [CountingTool()]))
        _ = await Fixtures.events(handle)
        #expect(handle.partialTranscript == nil)
        #expect(handle.committedToolCalls.isEmpty)
    }

    @Test func committedCallsNeedAnOutput() throws {
        let call = Transcript.ToolCall(id: "c1", toolName: "countLayers", arguments: try GeneratedContent(json: "{}"))
        let pending = Transcript.ToolCall(id: "c2", toolName: "applyStyle", arguments: try GeneratedContent(json: "{}"))
        let transcript = Transcript(entries: [
            .toolCalls(Transcript.ToolCalls(id: "tc", [call, pending])),
            .toolOutput(Transcript.ToolOutput(id: "c1", toolName: "countLayers", segments: [])),
        ])
        #expect(CommittedToolCall.committed(in: transcript) == [CommittedToolCall(callID: "c1", toolName: "countLayers")])
    }

    static func callIDs(in transcript: Transcript) -> [String] {
        transcript.flatMap { entry -> [String] in
            if case .toolCalls(let calls) = entry { return calls.map(\.id) }
            return []
        }
    }
}

/// A tool whose call always fails, with text in its error that must not reach logs.
struct FailingTool: Tool {
    static let secret = "SECRET-RESPONSE-TEXT"
    let name = "applyStyle"
    let description = "Apply a style."

    @Generable
    struct Arguments {}

    struct Failure: LocalizedError {
        var errorDescription: String? { FailingTool.secret }
    }

    func call(arguments: Arguments) async throws -> String {
        throw Failure()
    }
}
