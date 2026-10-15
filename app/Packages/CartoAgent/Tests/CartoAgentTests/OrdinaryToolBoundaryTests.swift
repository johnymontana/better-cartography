// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import FoundationModels
import Testing
@testable import CartoAgent

/// Actual SDK sessions with scripted model requests. These isolate orchestration;
/// their roomy test context is not evidence that the default model input fits.
@Suite(ConversationFixtureLifetime(), .serialized, .timeLimit(.minutes(1)))
struct ActualModelInputAdmissionTests {
    static let limits = AgentRunLimits(contextTokens: 100_000, reservedOutputTokens: 512)

    static func hasPlanSchema(_ request: LanguageModelExecutorGenerationRequest) throws -> Bool {
        let tool = try #require(request.enabledToolDefinitions.first { $0.name == "switch_phase" })
        return try SchemaBridgeTests.encoded(tool.parameters)["properties"]?["goal_plan"] != nil
    }

    static func optionsJSON(_ request: LanguageModelExecutorGenerationRequest) -> JSONValue {
        .object([
            "maximum_response_tokens": request.generationOptions.maximumResponseTokens.map { .integer(Int64($0)) } ?? .null,
            "temperature": request.generationOptions.temperature.map(JSONValue.number) ?? .null,
            "sampling_option_present": .bool(request.generationOptions.samplingMode != nil),
            "tool_calling_mode": .string(request.generationOptions.toolCallingMode.map { String(describing: $0.kind) } ?? "provider_default"),
            "reasoning_option_present": .bool(request.contextOptions.reasoningLevel != nil),
            "include_schema_in_prompt": request.contextOptions.includeSchemaInPrompt.map(JSONValue.bool) ?? .null,
            "output_schema_present": .bool(request.schema != nil),
        ])
    }

    @Test func inspectedMissingToolIsPromisedAndPresentedByTheNextActualSDKWindow() async throws {
        let seen = Locked<[LanguageModelExecutorGenerationRequest]>([])
        let capture: @Sendable (LanguageModelExecutorGenerationRequest) -> Void = { request in seen.withLock { $0.append(request) } }
        let fixture = try await AgentRunnerTests.harness([
            FakeTurn(steps: [.observeRequest(capture), .toolCall(name: "inspect", argumentsJSON: #"{"tool_name":"style_simple_get"}"#)]),
            FakeTurn(steps: [.observeRequest(capture), .toolCall(name: "finish", argumentsJSON: #"{"summary":"Only the tool schema was inspected; map values were not read.","outcome":"blocked"}"#)]),
        ])
        let events = fixture.runner.subscribe()
        _ = try await fixture.runner.start(goal: "List the layers", profile: AgentRunnerTests.profile, limits: Self.limits)
        let (summary, _) = try await AgentRunnerTests.ended(events)
        let requests = seen.withLock { $0 }
        try #require(requests.count == 2)
        #expect(!requests[0].enabledToolDefinitions.contains { $0.name == "style_simple_get" })
        #expect(requests[1].enabledToolDefinitions.contains { $0.name == "style_simple_get" })
        #expect(requests.allSatisfy { $0.enabledToolDefinitions.count == 7 })
        let inspected = try #require(GoalScript.outputs(requests[1].transcript).last)
        #expect(inspected.name == "inspect" && inspected.text.contains("tools: " + requests[1].enabledToolDefinitions.map(\.name).joined(separator: ", ")))
        #expect(summary.stage == .failed && fixture.host.engine.revision() == 0 && !fixture.host.engine.canUndo())
        #expect(!fixture.host.calls.contains { $0.operationID == "style.simple.get" }, "Schema discovery neither reads map facts nor invokes its described capability")
    }

    @Test func planPresentationTransitionsOnlyBetweenOuterSessionsAndRestoresAfterRealClarification() async throws {
        let seen = Locked<[LanguageModelExecutorGenerationRequest]>([])
        let capture: @Sendable (LanguageModelExecutorGenerationRequest) -> Void = { request in seen.withLock { $0.append(request) } }
        let plan = try JSONValue.parse(GoalScript.answerPlan())
        let fixture = try await AgentRunnerTests.harness([
            FakeTurn(steps: [.observeRequest(capture), .toolCall(name: "switch_phase", argumentsJSON: JSONValue.object([
                "phase": .string("document_data"), "reason": .string("layer_tree_query layer_tree_list"), "goal_plan": plan]).jsonText)]),
            // A whole SDK batch and its internal continuation keep the same
            // immutable phase-only schema; presentation is not a mutable getter.
            FakeTurn(steps: [.observeRequest(capture), .toolCall(name: "layer_tree_query", argumentsJSON: #"{"limit":1}"#),
                .toolCall(name: "layer_tree_list", argumentsJSON: "{}")]),
            FakeTurn(steps: [.observeRequest(capture), .toolCall(name: "ask_user", argumentsJSON: #"{"question":"Which explanation do you want?","field":"explanation"}"#)]),
            FakeTurn(steps: [.observeRequest(capture), .toolCall(name: "switch_phase", argumentsJSON: JSONValue.object([
                "phase": .string("document_data"), "reason": .string("Answer actual clarification"), "goal_plan": plan]).jsonText)]),
            GoalScript.finish("The clarified explanation is model-authored.", witnesses: [], answers: ["answer"]),
        ])
        let waiting = fixture.runner.subscribe()
        _ = try await fixture.runner.start(goal: "Explain the map; ask which explanation I want", profile: AgentRunnerTests.profile, limits: Self.limits)
        _ = try await AgentRunnerTests.wait(waiting) { if case .question = $0.value { true } else { false } }
        let terminal = fixture.runner.subscribe()
        try await fixture.runner.answer("Explain the current layer names")
        let (summary, _) = try await AgentRunnerTests.ended(terminal)
        let actual = seen.withLock { $0 }
        try #require(actual.count == 4, Comment(rawValue: summary.message))
        #expect(summary.stage == .completed, Comment(rawValue: summary.message))
        #expect(try actual.map(Self.hasPlanSchema) == [true, false, false, true])
        #expect(actual.allSatisfy { $0.enabledToolDefinitions.count == 7 }, "The host-selected two-domain window stays fixed through actual SDK requests")
        #expect(actual[1].enabledToolDefinitions == actual[2].enabledToolDefinitions)
        #expect(CommittedToolCall.committed(in: actual[2].transcript).count == 3,
            "Both actual read calls and the earlier plan control remain paired, never clipped/replayed")
        #expect(fixture.host.calls.filter { ["layer.tree.query", "layer.tree.list"].contains($0.operationID) }.count == 2)
        #expect(summary.goalEvidence?.isComplete == true)
    }

    @Test func runnerAuthorsDefaultOutputReserveOnFirstAndInternalRequests() async throws {
        #expect(AgentRunLimits().contextTokens == 4096 && AgentRunLimits().reservedOutputTokens == 512)
        let seen = Locked<[LanguageModelExecutorGenerationRequest]>([])
        let capture: @Sendable (LanguageModelExecutorGenerationRequest) -> Void = { request in seen.withLock { $0.append(request) } }
        // Only the mechanism's input window is roomy. No caller supplies output
        // options: this is the real runner path that formerly forwarded nil and
        // selected the provider's 4096-token default despite reserving only 512.
        let fixture = try await AgentRunnerTests.harness([
            FakeTurn(steps: [.observeRequest(capture), .toolCall(name: "layer_tree_list", argumentsJSON: "{}")]),
            FakeTurn(steps: [.observeRequest(capture), .text("The actual tree has no layers.")]),
        ])
        let events = fixture.runner.subscribe()
        let run = try await fixture.runner.start(goal: "List actual layers", profile: AgentRunnerTests.profile, limits: Self.limits)
        let (summary, _) = try await AgentRunnerTests.ended(events)
        let requests = seen.withLock { $0 }
        #expect(summary.stage == .completed && summary.completion == nil)
        #expect(requests.count == 2, "The actual read and its terminal answer need no completion-recovery request")
        #expect(requests.first?.generationOptions.maximumResponseTokens == 512)
        #expect(requests.allSatisfy { request in
            guard let cap = request.generationOptions.maximumResponseTokens else { return false }
            return (0...512).contains(cap)
        }, "SDK continuations may lower the remaining cap, never select the nil/provider default")
        let second = try #require(requests.dropFirst().first)
        #expect(CommittedToolCall.committed(in: second.transcript).count == 1,
                "The second actual request is the SDK's internal tool-result continuation")
        let conversation = try #require(fixture.store.run(run)?.conversationID)
        let reports = fixture.store.events(conversationID: conversation).compactMap { event -> JSONValue? in
            guard let payload = event.payload, !payload.truncated else { return nil }
            return (try? JSONValue.parse(payload.json))?["input_context"]
        }.filter { $0["stage"] == .string("actual_executor_request") }
        #expect(reports.count == requests.count)
        #expect(reports.allSatisfy { $0["reserved_output"] == .integer(512) })
        for (report, request) in zip(reports, requests) {
            let cap = try #require(request.generationOptions.maximumResponseTokens)
            #expect(report["maximum_response_tokens"] == .integer(Int64(cap)))
        }
    }

    @Test func publicExecutorGatePreservesActualBatchRequestsAndToolWindow() async throws {
        let admitted = Locked<[LanguageModelExecutorGenerationRequest]>([])
        let forwarded = Locked<[LanguageModelExecutorGenerationRequest]>([])
        let tool = CountingTool()
        let capture: @Sendable (LanguageModelExecutorGenerationRequest) -> Void = { request in forwarded.withLock { $0.append(request) } }
        let provider = Fixtures.textProvider([
            FakeTurn(steps: [.observeRequest(capture), .toolCall(name: tool.name, argumentsJSON: "{}"),
                             .toolCall(name: tool.name, argumentsJSON: "{}")]),
            FakeTurn(steps: [.observeRequest(capture), .text("Two actual reads returned three layers.")]),
        ])
        let profile = GenerationProfile(willGenerate: { request in admitted.withLock { $0.append(request) } })
        let options = GenerationOptions(temperature: 0.4, maximumResponseTokens: 64, toolCallingMode: .allowed)
        let handle = provider.generate(GenerationRequest(instructions: "Read actual state", prompt: FoundationModels.Prompt("Count layers twice"),
            tools: [tool], options: options, profile: profile))
        let result = try await handle.result()
        let actual = forwarded.withLock { $0 }, checked = admitted.withLock { $0 }
        #expect(actual.count == 2 && checked.count == 2 && provider.model.turnsPlayed == 2)
        #expect(tool.counter.count == 2, "Actual SDK batches are preserved, never silently clipped or replayed")
        for (a, b) in zip(actual, checked) {
            #expect(a.id == b.id && a.generationOptions == b.generationOptions && a.contextOptions == b.contextOptions)
            #expect(a.enabledToolDefinitions == b.enabledToolDefinitions)
            let forwardedTranscript = try JSONValue.parse(String(decoding: JSONEncoder().encode(a.transcript), as: UTF8.self))
            let admittedTranscript = try JSONValue.parse(String(decoding: JSONEncoder().encode(b.transcript), as: UTF8.self))
            #expect(forwardedTranscript == admittedTranscript)
            #expect(a.schema == nil && b.schema == nil && a.metadata == b.metadata)
        }
        let next = try #require(actual.last)
        #expect(next.generationOptions == options)
        #expect(next.enabledToolDefinitions == [Transcript.ToolDefinition(tool: tool)])
        let calls = CommittedToolCall.committed(in: next.transcript)
        #expect(calls.count == 2 && Set(calls.map(\.callID)).count == 2)
        #expect(CommittedToolCall.committed(in: result.transcript).count == 2)
        let converted = try #require(try MLXInputAccounting.input(GenerationInputContext.countingTranscript(next)))
        let projected = try JSONValue.parse(String(decoding: JSONSerialization.data(withJSONObject: converted.tools), as: UTF8.self))
        let expected = try next.enabledToolDefinitions.map { definition in JSONValue.object([
            "type": .string("function"), "function": .object(["name": .string(definition.name),
                "description": .string(definition.description), "parameters": try SchemaBridgeTests.encoded(definition.parameters)])]) }
        #expect(projected == .array(expected), "Projection preserves independently captured SDK definitions")
    }

    @Test func internalContinuationRefusalNeverReachesUnderlyingExecutorAndRetainsActualResults() async throws {
        let admitted = Locked(0)
        let tool = CountingTool()
        let provider = Fixtures.textProvider([
            FakeTurn(steps: [.toolCall(name: tool.name, argumentsJSON: "{}")]),
            FakeTurn(steps: [.toolCall(name: tool.name, argumentsJSON: "{}"), .text("Unreachable replay")]),
        ])
        let handle = provider.generate(GenerationRequest(instructions: "Read actual state", prompt: FoundationModels.Prompt("Count once"), tools: [tool],
            profile: GenerationProfile(willGenerate: { _ in
                let count = admitted.withLock { $0 += 1; return $0 }
                if count == 2 { throw ProviderError.contextExceeded }
            })))
        do { _ = try await handle.result(); Issue.record("The second actual request must be refused") }
        catch { }
        #expect(admitted.withLock { $0 } == 2 && provider.model.turnsPlayed == 1)
        #expect(tool.counter.count == 1)
        let partial = try #require(handle.partialTranscript)
        #expect(CommittedToolCall.committed(in: partial).count == 1, "Retain the real first result, never invent no effect or replay it")
    }

    @Test func toolValidationCanRepairAndNaturalProseStillHasItsCompletionRecovery() async throws {
        let requests = Locked<[LanguageModelExecutorGenerationRequest]>([])
        let capture: @Sendable (LanguageModelExecutorGenerationRequest) -> Void = { request in requests.withLock { $0.append(request) } }
        let plan = #"{"version":1,"steps":[{"id":"read","description":"Read actual first row","kind":"inspection","operation_id":"layer.tree.query","arguments":{"limit":1}},{"id":"answer","description":"Report actual tree","kind":"answer"}]}"#
        let fixture = try await AgentRunnerTests.harness([
            GoalScript.plan(plan, reason: "layer_tree_query"),
            FakeTurn(steps: [.observeRequest(capture), .toolCall(name: "layer_tree_query", argumentsJSON: #"{"limit":0}"#)]),
            FakeTurn(steps: [.observeRequest(capture), .toolCall(name: "layer_tree_query", argumentsJSON: #"{"limit":1}"#)]),
            FakeTurn(steps: [.text("The actual tree has no layers.")]),
            GoalScript.finish("The tree has no layers.", witnesses: [("read", 3)], answers: ["answer"]),
        ], outcomes: ["layer.tree.query": [
            .validationError([ValidationProblem(path: "/limit", code: "range", message: "A positive limit is required")]),
            .success(revision: 0, result: .object(["total": .integer(0), "limit": .integer(1)]), summary: "Actual empty tree"),
        ]])
        let events = fixture.runner.subscribe()
        let run = try await fixture.runner.start(goal: "List actual layers", profile: AgentRunnerTests.profile, limits: Self.limits)
        let (summary, _) = try await AgentRunnerTests.ended(events)
        #expect(summary.stage == .completed, Comment(rawValue: summary.message))
        #expect(fixture.provider.model.turnsPlayed == 5)
        #expect(summary.toolCompletions.map(\.outcome.tag) == ["validation_error", "success"])
        #expect(fixture.host.calls.filter { $0.operationID == "layer.tree.query" }.count == 2)
        let seen = requests.withLock { $0 }
        #expect(seen.count == 2 && seen.allSatisfy { $0.enabledToolDefinitions.contains { $0.name == "layer_tree_query" } })
        let conversation = try #require(fixture.store.run(run)?.conversationID)
        let records = fixture.store.events(conversationID: conversation).compactMap { event -> JSONValue? in
            guard let payload = event.payload, !payload.truncated else { return nil }; return try? JSONValue.parse(payload.json)
        }
        let prefixes = try GenerationInputContextTests.prefixes(in: records)
        for request in seen {
            let admission = try #require(records.compactMap { $0["input_context"] }.first {
                $0["stage"] == .string("actual_executor_request") && $0["request_id"] == .string(request.id.uuidString)
            })
            let id = try #require(admission["input_id"]?.stringValue)
            let prefix = try #require(prefixes[id])
            let transcript = try GenerationInputContextTests.transcript(from: prefix)
            let definitions = transcript.compactMap { if case .instructions(let value) = $0 { value.toolDefinitions } else { nil } }.flatMap { $0 }
            #expect(definitions == request.enabledToolDefinitions)
        }
    }
}
