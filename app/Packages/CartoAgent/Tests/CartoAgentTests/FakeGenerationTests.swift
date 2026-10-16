// Better Cartography — proprietary, see app/LICENSE.
import Foundation
import FoundationModels
import Testing
@testable import CartoAgent

struct FakeGenerationTests {
    static let script = [
        FakeTurn(steps: [.toolCall(name: "countLayers", argumentsJSON: "{}")]),
        FakeTurn(steps: [.text("There are "), .text("three layers.")]),
    ]

    @Test func eventsArriveInOrderWithTheToolCallBeforeText() async throws {
        let provider = Fixtures.textProvider(Self.script)
        let tool = CountingTool()
        let handle = provider.generate(GenerationRequest(instructions: "Help.", prompt: Prompt("How many layers?"), tools: [tool]))
        let tags = await Fixtures.events(handle).map(\.tag)
        #expect(tags.first == "started")
        #expect(tags.last == "completed")
        #expect(tags.dropFirst().first == "progress.waitingForFirstOutput")
        let toolIndex = try #require(tags.firstIndex(of: "tool:countLayers"))
        let textIndex = try #require(tags.firstIndex { $0.hasPrefix("text:") })
        #expect(toolIndex < textIndex)
        #expect(tags.contains("progress.streaming"))
        #expect(tags.contains("text:There are three layers."))
        #expect(try #require(tags.firstIndex(of: "progress.finishing")) > textIndex)
        #expect(tags.filter { $0 == "tool:countLayers" }.count == 1)
        #expect(tool.counter.count == 1)
        #expect(handle.isFinished)
    }

    @Test func theCompletedTranscriptIsTheScript() async throws {
        let provider = Fixtures.textProvider(Self.script)
        let result = try await provider.generate(GenerationRequest(instructions: "Help.", prompt: Prompt("How many layers?"),
                                                                   tools: [CountingTool()])).result()
        #expect(result.transcript.map(\.kindName) == ["instructions", "prompt", "toolCalls", "toolOutput", "response"])
        #expect(result.toolCallNames == ["countLayers"])
        #expect(result.text == "There are three layers.")
        guard case .toolCalls(let calls) = result.transcript[2], case .toolOutput(let output) = result.transcript[3] else {
            Issue.record("expected a tool call and its output")
            return
        }
        #expect(calls.map(\.toolName) == ["countLayers"])
        #expect(calls.map(\.id) == ["fake-call-0-0"])
        #expect(output.toolName == "countLayers")
        #expect(result.firstVisibleOutput != nil)
        #expect(result.structured == nil)
    }

    @Test func terminalAnswerRequiresANewTypedResponseRatherThanResultTextOrEarlierHistory() async throws {
        let provider = Fixtures.textProvider(Self.script)
        let handle = provider.generate(GenerationRequest(prompt: Prompt("How many layers?"), tools: [CountingTool()]))
        let result = try await handle.result()
        #expect(handle.terminalResponseText(in: result) == "There are three layers.")
        let throughOutput = Transcript(entries: Array(result.transcript.dropLast()))
        let toolEnding = GenerationResult(transcript: throughOutput, text: "Earlier prose must not be a fallback", total: .zero)
        #expect(throughOutput.last?.kindName == "toolOutput")
        #expect(handle.terminalResponseText(in: toolEnding) == nil)
        let emptyEnding = GenerationResult(transcript: Transcript(entries: Array(throughOutput) + [
            .response(Transcript.Response(segments: [Fixtures.text("empty", " \n\t ")]))]), text: result.text, total: .zero)
        #expect(handle.terminalResponseText(in: emptyEnding) == nil)
        // The existing handle metadata marks all of this transcript as history.
        // Its formerly valid terminal response is no new response for that turn.
        handle.recordTranscript(result.transcript, turnStart: result.transcript.count)
        #expect(handle.terminalResponseText(in: result) == nil)
    }

    @Test func terminalMetricsKeepReportedNullAndZeroWithoutContentOrInventedUsage() throws {
        let id = GenerationHandle.ID()
        let result = GenerationResult(transcript: Transcript(entries: []), text: "PRIVATE response", total: .milliseconds(40),
            usage: GenerationUsage(inputTokens: nil, outputTokens: 0, reasoningTokens: 3))
        let payload = try #require(GenerationEvent.completed(result).metricsPayload(generationID: id, elapsed: .milliseconds(45)))
        let metrics = try JSONValue.parse(payload.json)["generation_metrics"]
        #expect(metrics?["generation_id"] == .string(id.rawValue.uuidString))
        #expect(metrics?["usage_status"] == .string("reported") && metrics?["input_tokens"] == .null)
        #expect(metrics?["output_tokens"] == .integer(0) && metrics?["reasoning_tokens"] == .integer(3))
        #expect(metrics?["sdk_total_ms"]?.doubleValue == 40 && metrics?["observed_elapsed_ms"]?.doubleValue == 45)
        #expect(!payload.truncated && payload.bytes <= 1024 && !payload.json.contains("PRIVATE"))
        let missing = [GenerationEvent.failed(.generationFailed("PRIVATE error")), .canceled(latency: .milliseconds(7))]
        for event in missing {
            let absent = try #require(event.metricsPayload(generationID: id, elapsed: .milliseconds(50)))
            let values = try JSONValue.parse(absent.json)["generation_metrics"]
            #expect(values?["usage_status"] == .string("unavailable"))
            #expect(values?["input_tokens"] == .null && values?["output_tokens"] == .null && values?["reasoning_tokens"] == .null)
            #expect(values?["sdk_total_ms"] == .null && !absent.json.contains("PRIVATE"))
            if case .canceled = event { #expect(values?["cancellation_latency_ms"]?.doubleValue == 7) }
            else { #expect(values?["cancellation_latency_ms"] == .null) }
        }
        #expect(GenerationEvent.progress(.streaming).metricsPayload(generationID: id, elapsed: .zero) == nil)
    }

    @Test func cancelEndsTheStreamWithinFiftyMilliseconds() async throws {
        let fragments = (0..<200).map { FakeTurn.Step.text("word\($0) ") }
        let provider = Fixtures.textProvider([FakeTurn(steps: fragments)], fragmentDelay: .milliseconds(10))
        let handle = provider.generate(GenerationRequest(prompt: Prompt("Write a lot.")))
        var latency: Duration?
        var sawText = false
        for await event in handle.events {
            switch event {
            case .partialText:
                if !sawText { sawText = true; handle.cancel(); handle.cancel() }
            case .canceled(let measured): latency = measured
            case .completed: Issue.record("completed despite cancel")
            default: break
            }
        }
        let measured = try #require(latency)
        #expect(measured < .milliseconds(50), "cancel latency \(measured)")
        #expect(handle.isFinished)
        await #expect(throws: CancellationError.self) { try await handle.result() }
    }

    @Test func cancelAfterCompletionIsANoOp() async throws {
        let provider = Fixtures.textProvider([FakeTurn(steps: [.text("Done.")])])
        let handle = provider.generate(GenerationRequest(prompt: Prompt("Hi")))
        let result = try await handle.result()
        _ = await Fixtures.events(handle)
        handle.cancel()
        #expect(result.text == "Done.")
        #expect(handle.isFinished)
    }

    @Test func toolsOnAModelWithoutToolCallingFailExplicitly() async throws {
        let model = FakeLanguageModel(script: Self.script, capabilities: [.guidedGeneration])
        let provider = FakeModelProvider(model: model, identity: Fixtures.textIdentity)
        let handle = provider.generate(GenerationRequest(prompt: Prompt("How many?"), tools: [CountingTool()]))
        let tags = await Fixtures.events(handle).map(\.tag)
        #expect(tags.last == "failed:capabilityMismatch(required: \"toolCalling\")")
        #expect(model.turnsPlayed == 0)
        await #expect(throws: ProviderError.capabilityMismatch(required: "toolCalling")) { try await handle.result() }
    }

    @Test func aTranscriptWithAnImageNeedsVision() async throws {
        let provider = Fixtures.textProvider([FakeTurn(steps: [.text("ok")])])
        let handle = provider.generate(GenerationRequest(transcript: try Fixtures.conversation(), prompt: Prompt("And now?")))
        await #expect(throws: ProviderError.capabilityMismatch(required: "vision")) { try await handle.result() }
    }

    @Test func aFakeProviderNeverReportsMeasurements() async {
        let report = await Fixtures.textProvider([]).capabilityReport()
        #expect(report.measured == nil)
        #expect(report.declared.toolCalling && report.declared.guidedGeneration && !report.declared.vision)
    }

    @Test func missingAssetsFailToLoad() async {
        let provider = FakeModelProvider(model: FakeLanguageModel(script: [], capabilities: []), identity: Fixtures.textIdentity,
                                         availability: .unavailable(.assetsMissing(repo: "test/text", expectedPath: "/x")))
        await #expect(throws: ProviderError.assetsMissing(repo: "test/text", expectedPath: "/x")) {
            try await provider.load { _ in }
        }
    }
}
