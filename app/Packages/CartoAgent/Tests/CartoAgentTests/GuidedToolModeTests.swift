// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import FoundationModels
import Testing
@testable import CartoAgent

/// Actual SDK/runner/engine paths with scripted executors. These prove option
/// forwarding and completion admission, not MLX grammar or model task quality.
@Suite(ConversationFixtureLifetime(), .timeLimit(.minutes(1)), .serialized)
struct GuidedToolModeTests {
    @Test(arguments: [ProviderKind.mlx, .system])
    func selectedProviderKeepsDefaultToolModeAndRequestsMLXGreedyAcrossActualReadContinuations(kind: ProviderKind) async throws {
        let directory = try TemporaryDirectory()
        let source = directory.url.appending(path: "guided-read.geojson")
        try BridgeFixtures.squareGeoJSON.write(to: source, atomically: true, encoding: .utf8)
        let engine = Engine()
        _ = try engine.importVector(path: source.path, name: "Tetons Lakes")
        _ = try engine.importVector(path: source.path, name: "Waterways")
        let baseline = engine.revision()
        let answer = "The layers are Tetons Lakes and Waterways."
        let seen = Locked<[LanguageModelExecutorGenerationRequest]>([])
        let capture: @Sendable (LanguageModelExecutorGenerationRequest) -> Void = { request in
            seen.withLock { $0.append(request) }
        }
        let terminal = FakeTurn(steps: [.observeRequest(capture), .text(answer)])
        let script = [
            FakeTurn(steps: [.observeRequest { request in
                capture(request)
                try GoalScript.requireCallable("layer_tree_list", in: request)
            }, .toolCall(name: "layer_tree_list", argumentsJSON: "{}")]),
            terminal,
        ]
        let reference = ModelReference(kind: kind, repo: "test/selected-provider")
        let profile = ModelProfile(id: "selected-provider", name: "Scripted selected provider", text: reference, vision: nil)
        let provider = FakeModelProvider(model: FakeLanguageModel(script: script, capabilities: [.toolCalling, .guidedGeneration]),
            identity: ModelIdentity(reference: reference, runtime: "scripted SDK; no model forward"))
        let (store, _) = try ConversationFixtures.open(ConversationFixtures.service(directory), engine.documentId())
        let conversation = try store.createConversation(title: "Selected-provider observation")
        let coordinator = ResourceCoordinator(profile: .higher, pressure: FakeMemoryPressureSource(), thermal: FakeThermalStateSource())
        await coordinator.register(provider, role: .text)
        let runner = AgentRunner(documentID: engine.documentId(), host: engine, coordinator: coordinator,
                                 store: store, conversationID: conversation, capabilityScope: .interactivePreview)
        ConversationFixtureScope.current?.track(runner, coordinator: coordinator)
        let events = runner.subscribe()
        let run = try await runner.start(goal: "Read layer_tree_list and report layer names", profile: profile)
        let (summary, _) = try await AgentRunnerTests.ended(events)
        let requests = seen.withLock { $0 }
        try #require(requests.count == 2, Comment(rawValue: summary.message))
        #expect(summary.stage == .completed && summary.goalEvidence == nil, Comment(rawValue: summary.message))
        #expect(summary.completion == nil && summary.finishSummary == nil)
        #expect(requests[0].generationOptions.maximumResponseTokens == 512)
        #expect(requests.allSatisfy { request in
            guard let cap = request.generationOptions.maximumResponseTokens else { return false }
            return (0...512).contains(cap)
        }, "Internal SDK requests may lower their remaining cap, never exceed the admitted reserve")
        #expect(requests.allSatisfy { $0.generationOptions.toolCallingMode == nil })
        #expect(requests.allSatisfy { $0.generationOptions.samplingMode == (kind == .mlx ? .greedy : nil) })
        #expect(requests.allSatisfy { $0.generationOptions.temperature == nil },
                "Greedy is requested as a mode; no numeric backend temperature is fabricated")
        #expect(requests[0].enabledToolDefinitions == requests[1].enabledToolDefinitions,
                "An internal SDK continuation retains the actual immutable tool window")
        #expect(CommittedToolCall.committed(in: requests[1].transcript).map(\.toolName) == ["layer_tree_list"])
        let instructions = String(decoding: try JSONEncoder().encode(requests[0].transcript), as: UTF8.self)
        #expect(instructions.contains("then answer in plain text"))
        #expect(!instructions.contains("EDIT_TOOL") && !instructions.contains("READ_TOOL"))
        #expect(summary.toolCompletions.map(\.operationID) == ["layer.tree.list"])
        #expect(summary.toolCompletions.first?.outcome.tag == "success")
        #expect(summary.finalRevision == baseline && engine.revision() == baseline && !summary.hasInFlightEffect)
        #expect(engine.listLayers().map(\.name) == ["Tetons Lakes", "Waterways"])
        #expect(store.effects(runID: run).isEmpty)
        #expect(store.events(conversationID: conversation).filter { $0.kind == .agentResponse }.map(\.text) == [answer])
        let reports = store.events(conversationID: conversation).compactMap { event -> JSONValue? in
            guard let payload = event.payload, !payload.truncated else { return nil }
            return (try? JSONValue.parse(payload.json))?["input_context"]
        }.filter { $0["stage"] == .string("actual_executor_request") }
        #expect(reports.count == requests.count)
        for request in requests {
            let report = try #require(reports.first { $0["request_id"] == .string(request.id.uuidString) })
            #expect(report["sampling_mode"] == .string(kind == .mlx ? "greedy" : "provider_default"))
            #expect(report["sampling_option_present"] == .bool(kind == .mlx))
            #expect(report["temperature"] == .null && report["tool_calling_mode"] == .string("provider_default"))
            #expect(report["reserved_output"] == .integer(512))
            let cap = try #require(request.generationOptions.maximumResponseTokens)
            #expect(report["maximum_response_tokens"] == .integer(Int64(cap)))
        }
    }

    @Test func requiredToolGenerationWithoutGuidedCapabilityFailsBeforeTheExecutorOrTools() async throws {
        let tool = CountingTool()
        let model = FakeLanguageModel(script: [FakeTurn(steps: [.toolCall(name: tool.name, argumentsJSON: "{}")])],
                                      capabilities: [.toolCalling])
        let provider = FakeModelProvider(model: model, identity: Fixtures.textIdentity)
        let handle = provider.generate(GenerationRequest(prompt: Prompt("Count layers"), tools: [tool],
            options: GenerationOptions(maximumResponseTokens: 512, toolCallingMode: .required)))
        let events = await Fixtures.events(handle)
        #expect(events.last?.tag == "failed:capabilityMismatch(required: \"guidedGeneration\")")
        await #expect(throws: ProviderError.capabilityMismatch(required: "guidedGeneration")) { try await handle.result() }
        #expect(model.turnsPlayed == 0 && tool.counter.count == 0)
        #expect(handle.partialTranscript == nil && handle.committedToolCalls.isEmpty)
    }
}
