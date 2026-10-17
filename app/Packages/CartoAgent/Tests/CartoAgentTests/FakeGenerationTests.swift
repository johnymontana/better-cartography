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

    @Test func anOpaquePromptWithAnImageNeedsVisionBeforeAnyBaseTurn() async throws {
        let model = FakeLanguageModel(script: [FakeTurn(steps: [.text("unreachable")])], capabilities: [.toolCalling, .guidedGeneration])
        let provider = FakeModelProvider(model: model, identity: Fixtures.textIdentity)
        let prompt = try Prompt { "Describe this map."; Attachment(try Fixtures.image()) }
        let handle = provider.generate(GenerationRequest(prompt: prompt))
        let events = await Fixtures.events(handle)
        if case .failed(let failure) = try #require(events.last) {
            #expect(failure == .capabilityMismatch(required: "vision"))
        } else {
            Issue.record("The image prompt did not produce the typed vision refusal")
        }
        await #expect(throws: ProviderError.capabilityMismatch(required: "vision")) { try await handle.result() }
        #expect(model.turnsPlayed == 0 && handle.committedToolCalls.isEmpty)
        #expect(!events.contains { if case .partialText = $0 { true } else { false } })
    }

    @Test func expandedOpaquePromptRefusesTheHostVisionMismatchBeforeAccountingOrBaseExecution() async throws {
        // The base advertises vision so the real SDK can expand the opaque
        // Prompt. Only our captured host declaration must stop its executor.
        let model = FakeLanguageModel(script: [FakeTurn(steps: [.text("unreachable")])], capabilities: [.toolCalling, .guidedGeneration, .vision])
        let declared = ProviderCapabilities(toolCalling: true, guidedGeneration: true, vision: false, reasoning: false)
        let counted = CountingTool.Counter()
        let prompt = try Prompt { "Describe this map."; Attachment(try Fixtures.image()) }
        let handle = SessionRunner.generate(model: model, declared: declared,
            request: GenerationRequest(prompt: prompt), inputAccounting: .systemSDK(count: { request in
                let hasExpandedAttachment = request.transcript.contains(where: \.hasAttachment)
                #expect(hasExpandedAttachment, "SDK expanded the real Prompt")
                counted.increment()
                return 1
            }))
        let events = await Fixtures.events(handle)
        if case .failed(let failure) = try #require(events.last) {
            #expect(failure == .capabilityMismatch(required: "vision"))
        } else {
            Issue.record("The owned expanded-prompt guard did not refuse; accounting=\(counted.count), base turns=\(model.turnsPlayed)")
        }
        await #expect(throws: ProviderError.capabilityMismatch(required: "vision")) { try await handle.result() }
        #expect(counted.count == 0, "refuse before the actual accounting callback")
        #expect(model.turnsPlayed == 0 && handle.committedToolCalls.isEmpty)
        #expect(!events.contains { if case .partialText = $0 { true } else { false } })
        #expect(!events.contains { if case .toolCalled = $0 { true } else { false } })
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
