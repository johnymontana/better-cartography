// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import FoundationModels
import Testing
@testable import CartoAgent

/// Actual SDK sessions with scripted model requests. These isolate orchestration;
/// their roomy test context is not evidence that the default model input fits.
@Suite(.serialized, .timeLimit(.minutes(1)))
struct OrdinaryToolBoundaryTests {
    static let limits = AgentRunLimits(contextTokens: 100_000, reservedOutputTokens: 512)

    @Test func sdkBatchRetainsOnlyDeliveredOutputAndAccountsTheNextActualRequest() async throws {
        let captured = Locked<[Transcript]>([])
        let plan = #"{"version":1,"steps":[{"id":"read","description":"Read actual layers","kind":"inspection","operation_id":"layer.tree.list","arguments":{}},{"id":"answer","description":"Report actual names","kind":"answer"}]}"#
        let fixture = try await AgentRunnerTests.harness([
            GoalScript.plan(plan, reason: "layer_tree_list layer_opacity_set"),
            FakeTurn(steps: [
                .toolCallWithArguments(name: "layer_tree_list", arguments: { transcript in
                    captured.withLock { $0.append(transcript) }; return "{}"
                }),
                .toolCall(name: "layer_opacity_set", argumentsJSON: #"{"layer_id":"45f5fa7b-6d20-4423-8667-2d943607bcb8","opacity":0.6}"#),
            ]),
            FakeTurn(steps: [.toolCallWithArguments(name: "finish", arguments: { transcript in
                captured.withLock { $0.append(transcript) }
                return #"{"summary":"Stopped after the actual read; no opacity change was requested.","outcome":"blocked"}"#
            })]),
        ], outcomes: ["layer.tree.list": [.success(revision: 0, result: .array([]), summary: "Actual empty tree")],
                      "layer.opacity.set": [.success(revision: 1, result: .null, summary: "This proposed effect must not execute")]],
           capabilityScope: .interactivePreview)
        let events = fixture.runner.subscribe()
        let run = try await fixture.runner.start(goal: "List actual layer names", profile: AgentRunnerTests.profile, limits: Self.limits)
        let (summary, _) = try await AgentRunnerTests.ended(events)
        #expect(summary.stage == .failed && summary.completion == .blocked)
        #expect(fixture.host.calls.map(\.operationID) == ["layer.tree.list"])
        #expect(summary.finalRevision == 0 && fixture.provider.model.turnsPlayed == 3)
        let requests = captured.withLock { $0 }
        #expect(requests.count == 2)
        let next = try #require(requests.last)
        let proposed = next.flatMap { entry -> [Transcript.ToolCall] in
            if case .toolCalls(let calls) = entry { return Array(calls) }; return []
        }
        #expect(proposed.contains { $0.toolName == "layer_tree_list" })
        #expect(!proposed.contains { $0.toolName == "layer_opacity_set" }, "An unanswered proposal must not survive handoff")
        let outputs = next.compactMap { entry -> Transcript.ToolOutput? in
            if case .toolOutput(let output) = entry { output } else { nil }
        }
        let read = try #require(outputs.first { $0.toolName == "layer_tree_list" })
        #expect(proposed.first { $0.toolName == "layer_tree_list" }?.id == read.id)
        let instructions = next.compactMap { entry -> Transcript.Instructions? in
            if case .instructions(let instruction) = entry { instruction } else { nil }
        }
        #expect(instructions.count == 1)
        let conversation = try #require(fixture.store.run(run)?.conversationID)
        let auditPrefixes = fixture.store.events(conversationID: conversation).compactMap { event -> JSONValue? in
            guard let json = event.payload?.json else { return nil }
            return (try? JSONValue.parse(json))?["input_context_prefix"]
        }
        #expect(auditPrefixes.count == 3, "Plan, ordinary result, and finish each receive fresh admission")
        let prefix = try #require(auditPrefixes.last)
        let audited = try GenerationInputContextTests.transcript(from: prefix)
        let expected = try #require(audited.compactMap { entry -> Transcript.Instructions? in
            if case .instructions(let value) = entry { value } else { nil }
        }.first)
        #expect(instructions.first?.toolDefinitions == expected.toolDefinitions)
        func text(_ value: Transcript.Instructions?) -> [String] {
            value?.segments.compactMap { if case .text(let text) = $0 { text.content } else { nil } } ?? []
        }
        #expect(text(instructions.first) == text(expected), "Actual SDK request must use exactly the newly accounted instructions")
        let converted = try #require(try MLXInputAccounting.input(next))
        let toolNames = converted.tools.compactMap { ($0["function"] as? [String: any Sendable])?["name"] as? String }
        #expect(toolNames == expected.toolDefinitions.map(\.name))
        let actualTools = try JSONValue.parse(String(decoding: JSONSerialization.data(withJSONObject: converted.tools), as: UTF8.self))
        let expectedTools = try expected.toolDefinitions.map { definition in
            JSONValue.object(["type": .string("function"), "function": .object([
                "name": .string(definition.name), "description": .string(definition.description),
                "parameters": try JSONValue.parse(String(decoding: JSONEncoder().encode(definition.parameters), as: UTF8.self)),
            ])])
        }
        #expect(actualTools == .array(expectedTools), "Pinned adapter must preserve the independently captured SDK tool schemas")
    }

    @Test func toolValidationCanRepairAndNaturalProseStillHasItsCompletionRecovery() async throws {
        let plan = #"{"version":1,"steps":[{"id":"read","description":"Read actual first row","kind":"inspection","operation_id":"layer.tree.query","arguments":{"limit":1}},{"id":"answer","description":"Report actual tree","kind":"answer"}]}"#
        let fixture = try await AgentRunnerTests.harness([
            GoalScript.plan(plan, reason: "layer_tree_query"),
            FakeTurn(steps: [.toolCall(name: "layer_tree_query", argumentsJSON: #"{"limit":0}"#)]),
            FakeTurn(steps: [.toolCall(name: "layer_tree_query", argumentsJSON: #"{"limit":1}"#)]),
            FakeTurn(steps: [.text("The actual tree has no layers.")]),
            GoalScript.finish("The tree has no layers.", witnesses: [("read", 3)], answers: ["answer"]),
        ], outcomes: ["layer.tree.query": [
            .validationError([ValidationProblem(path: "/limit", code: "range", message: "A positive limit is required")]),
            .success(revision: 0, result: .object(["total": .integer(0), "limit": .integer(1)]), summary: "Actual empty tree"),
        ]])
        let events = fixture.runner.subscribe()
        _ = try await fixture.runner.start(goal: "List actual layers", profile: AgentRunnerTests.profile, limits: Self.limits)
        let (summary, _) = try await AgentRunnerTests.ended(events)
        #expect(summary.stage == .completed, Comment(rawValue: summary.message))
        #expect(fixture.provider.model.turnsPlayed == 5)
        #expect(summary.toolCompletions.map(\.outcome.tag) == ["validation_error", "success"])
        #expect(fixture.host.calls.filter { $0.operationID == "layer.tree.query" }.count == 2)
    }
}
