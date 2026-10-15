// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import FoundationModels
import Testing
@testable import CartoAgent

/// Shared SDK/control/engine admission mechanisms. Scripted providers establish
/// state-machine behavior only; actual System/MLX compound quality remains open.
@Suite(ConversationFixtureLifetime(), .timeLimit(.minutes(1)), .serialized)
struct CompoundGoalRecoveryTests {
    // Mechanism fixtures only; actual default4096/512 admission is measured separately.
    static let limits = AgentRunLimits(contextTokens: 65_536, reservedOutputTokens: 512)

    @Test func inspectionPresentsAnImplementedToolOutsideTheCurrentWindow() throws {
        let bridge = try ToolBridge(invoker: Engine(), runID: UUID())
        let request = RoutingRequest(text: "Set river stroke color, width and opacity")
        let first = bridge.generationTools(phase: .documentData, request: request)
        #expect(!first.map(\.name).contains("style_simple_set"))
        let inspect = try #require(first.compactMap { $0 as? InspectTool }.first)
        let answer = inspect.inspect(toolName: "style_simple_set")
        let next = try #require(bridge.controls.pendingPhaseSwitch)
        #expect(answer.contains("callable_in_current_turn: false"))
        #expect(next.phase == .styleLabels)
        #expect(next.request.text == request.text)
        #expect(next.request.requestedOperationIDs == ["style.simple.set"])
        #expect(next.toolNames.contains("style_simple_set"))
        let tools = bridge.nextTurnTools(phase: .documentData, request: request)
        #expect(tools.map(\.name) == next.toolNames)
        #expect((6...10).contains(tools.count))
        #expect(Array(tools.prefix(5).map(\.name)) == ControlToolName.all)
        #expect(bridge.controls.pendingPhaseSwitch == nil)
    }

    @Test func inspectionAlsoReranksAnImplementedToolCrowdedOutOfItsOwnPhase() throws {
        let bridge = try ToolBridge(invoker: Engine(), runID: UUID())
        let request = RoutingRequest(text: "list layers, opacity, reproject, visibility and import")
        let tools = bridge.generationTools(phase: .documentData, request: request)
        #expect(!tools.map(\.name).contains("layer_name_set"))
        let inspect = try #require(tools.compactMap { $0 as? InspectTool }.first)
        _ = inspect.inspect(toolName: "layer_name_set")
        let next = try #require(bridge.controls.pendingPhaseSwitch)
        #expect(next.phase == .documentData)
        #expect(next.toolNames.contains("layer_name_set"))
        #expect(next.toolNames.count <= 10)
    }

    @Test func inspectionCannotRestoreAnOperationExcludedFromTheImmutableScope() throws {
        let manifest = try AgentCapabilityScope.interactivePreview.filteredManifestJSON(Engine().capabilitiesJson())
        let invoker = ScriptedInvoker(manifestJSON: manifest)
        let bridge = try ToolBridge(invoker: invoker, runID: UUID())
        let tools = bridge.generationTools(phase: .output, request: RoutingRequest(text: "Export PNG"))
        let inspect = try #require(tools.compactMap { $0 as? InspectTool }.first)
        #expect(inspect.inspect(toolName: "export_raster_run").contains("No tool is named"))
        #expect(bridge.controls.pendingPhaseSwitch == nil)
        #expect(invoker.calls.isEmpty)
        #expect(!tools.map(\.name).contains("export_raster_run"))
    }

    @Test func missingPlanMutationIsNotInvokedAndGetsOnlyOneBoundedRecovery() async throws {
        let args = #"{"layer_id":"45f5fa7b-6d20-4423-8667-2d943607bcb8","opacity":0.6}"#
        let fixture = try await AgentRunnerTests.harness([
            FakeTurn(steps: [.toolCall(name: "layer_opacity_set", argumentsJSON: args)]),
            FakeTurn(steps: [.toolCall(name: "layer_opacity_set", argumentsJSON: args)]),
            FakeTurn(steps: [.text("Unreachable fabricated success")]),
        ], capabilityScope: .interactivePreview)
        let events = fixture.runner.subscribe()
        _ = try await fixture.runner.start(goal: "Set layer opacity to60%", profile: AgentRunnerTests.profile, limits: Self.limits)
        let (summary, _) = try await AgentRunnerTests.ended(events)
        #expect(fixture.host.calls.isEmpty)
        #expect(fixture.host.engine.revision() == 0 && summary.finalRevision == 0)
        #expect(summary.stage == .failed && summary.toolCalls == 2)
        #expect(summary.toolCompletions.map(\.outcome) == [
            .denied(reasonCode: "runner.goal_plan_required", scope: "layer.opacity.set"),
            .denied(reasonCode: "runner.goal_plan_required", scope: "layer.opacity.set")])
        #expect(summary.message.contains("No such effect was invoked"))
        #expect(fixture.provider.model.turnsPlayed == 2)
    }

    @Test func proseAloneNeverEstablishesCompletionOrInventsAnAnswer() async throws {
        let fixture = try await AgentRunnerTests.harness([
            FakeTurn(steps: [.text("Which layer ID and new name?")]),
            FakeTurn(steps: [.text("I still cannot establish completion.")]),
        ])
        let events = fixture.runner.subscribe()
        let id = try await fixture.runner.start(goal: "List layers then rename QA Rivers to Waterways", profile: AgentRunnerTests.profile, limits: Self.limits)
        let (summary, _) = try await AgentRunnerTests.ended(events)
        #expect(summary.stage == .failed && summary.completion == nil)
        #expect(summary.toolCompletions.isEmpty && summary.finalRevision == 0)
        #expect(summary.message.contains("incomplete"))
        #expect(fixture.provider.model.turnsPlayed == 2)
        let conversation = try #require(fixture.store.run(id)?.conversationID)
        #expect(fixture.store.events(conversationID: conversation).filter { $0.kind == .agentResponse }.map(\.text)
                == ["Which layer ID and new name?", "I still cannot establish completion."])
    }

    @Test func readThenStructuredPlanAndAnswerUsesOneActualInspection() async throws {
        let plan = #"{"version":1,"steps":[{"id":"read","description":"Read actual layers","kind":"inspection","operation_id":"layer_tree_list","arguments":{}},{"id":"answer","description":"Report actual names","kind":"answer"}]}"#
        let fixture = try await AgentRunnerTests.harness([
            GoalScript.inspect("layer_tree_list"),
            FakeTurn(steps: [.observeRequest { try GoalScript.requireCallable("layer_tree_list", in: $0) },
                .toolCall(name: "layer_tree_list", argumentsJSON: "{}")]),
            GoalScript.plan(plan, reason: "Report the actual layer list"),
            GoalScript.finish("The map has no layers.", witnesses: [("read", 2)], answers: ["answer"]),
        ], outcomes: ["layer.tree.list": [.success(revision: 0, result: .array([]), summary: "Actual empty layer tree")]])
        let events = fixture.runner.subscribe()
        _ = try await fixture.runner.start(goal: "List actual layer names", profile: AgentRunnerTests.profile, limits: Self.limits)
        let (summary, _) = try await AgentRunnerTests.ended(events)
        #expect(summary.stage == .completed && summary.completion == .done)
        #expect(fixture.host.calls.filter { $0.operationID == "layer.tree.list" }.count == 1)
        #expect(summary.goalEvidence?.verifiedStepIDs == ["read"])
        #expect(summary.goalEvidence?.modelAuthoredAnswerStepIDs == ["answer"])
        #expect(summary.goalEvidence?.inspectionRevisions == ["read": 0])
        #expect(summary.finalRevision == 0 && summary.finishSummary == "The map has no layers.")
    }

    @Test func identicalReadResultsWithFreshCallIDsHaveOneRecoveryThenStop() async throws {
        let reads = (0..<13).map { _ in FakeTurn(steps: [.toolCall(name: "layer_tree_list", argumentsJSON: "{}")]) }
        let fixture = try await AgentRunnerTests.harness(reads)
        let events = fixture.runner.subscribe()
        _ = try await fixture.runner.start(goal: "List layers", profile: AgentRunnerTests.profile, limits: Self.limits)
        let (summary, _) = try await AgentRunnerTests.ended(events)
        #expect(summary.stage == .failed)
        #expect(summary.toolCalls == 4 && fixture.host.calls.count == 4)
        #expect(Set(summary.toolCompletions.map(\.key)).count == 4)
        #expect(summary.message.contains("Repeated identical inspections"))
        #expect(summary.toolCompletions.allSatisfy { $0.outcome.tag == "success" })
    }

    @Test func changingInspectionDataAtTheSameRevisionIsNotAnIdenticalReadLoop() async throws {
        let reads = (0..<4).map { _ in FakeTurn(steps: [.toolCall(name: "layer_tree_list", argumentsJSON: "{}")]) }
        let outcomes = (0..<4).map { n in Outcome.success(revision: 0, result: .integer(Int64(n)), summary: "Changed native facts") }
        let fixture = try await AgentRunnerTests.harness(reads + [FakeTurn(steps: [.toolCall(name: "finish", argumentsJSON: #"{"summary":"Stopped after changed facts","outcome":"blocked"}"#)])], outcomes: ["layer.tree.list": outcomes])
        let events = fixture.runner.subscribe()
        _ = try await fixture.runner.start(goal: "List layers", profile: AgentRunnerTests.profile, limits: Self.limits)
        let (summary, _) = try await AgentRunnerTests.ended(events)
        #expect(summary.message == "Stopped after changed facts")
        #expect(fixture.host.calls.count == 4 && summary.toolCalls == 5)
        #expect(summary.toolCompletions.map(\.outcome) == outcomes)
    }
    @Test func differentDiscoveryQueriesDoNotCountAsIdenticalModelVisibleReads() async throws {
        let queries = ["rename", "opacity", "stroke", "extent"]
        let script = queries.map { query in
            FakeTurn(steps: [.toolCall(name: "discover_capabilities", argumentsJSON: JSONValue.object(["query": .string(query)]).jsonText)])
        } + [FakeTurn(steps: [.toolCall(name: "finish", argumentsJSON: #"{"summary":"Stopped after distinct discovery requests","outcome":"blocked"}"#)])]
        let fixture = try await AgentRunnerTests.harness(script)
        let events = fixture.runner.subscribe()
        let run = try await fixture.runner.start(goal: "Discover relevant tools", profile: AgentRunnerTests.profile, limits: Self.limits)
        let (summary, _) = try await AgentRunnerTests.ended(events)
        #expect(summary.message == "Stopped after distinct discovery requests")
        #expect(summary.toolCalls == 5)
        #expect(fixture.host.calls.filter { $0.operationID == "capability.registry.list" }.count == 4)
        let transcript = try #require(fixture.store.run(run)?.transcript)
        let outputs = transcript.compactMap { entry -> String? in
            guard case .toolOutput(let output) = entry, output.toolName == "discover_capabilities" else { return nil }
            return output.segments.compactMap { segment -> String? in
                if case .text(let text) = segment { return text.content }; return nil
            }.joined(separator: "\n")
        }
        let visibleFacts = outputs.map { $0.split(separator: "\n").filter { !$0.hasPrefix("operation_key: ") }.joined(separator: "\n") }
        #expect(outputs.count == 4 && Set(visibleFacts).count == 4, "Different keys alone do not establish different discovery answers")
    }

}
