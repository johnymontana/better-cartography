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

    static func observationFinish(_ answer: String) -> FakeTurn {
        FakeTurn(steps: [.toolCall(name: "finish", argumentsJSON: JSONValue.object([
            "summary": .string(answer), "outcome": .string("done")]).jsonText)])
    }

    @Test func schemaInspectionClearlyRequiresTheActualReadAndOnlyInvokesRegistryDescribe() throws {
        let invoker = ScriptedInvoker()
        let bridge = try ToolBridge(invoker: invoker, runID: UUID())
        let request = RoutingRequest(text: "Read the actual layer names")
        let tools = bridge.generationTools(phase: .styleLabels, request: request)
        let inspect = try #require(tools.compactMap { $0 as? InspectTool }.first)
        let answer = inspect.inspect(toolName: "layer_tree_list")
        #expect(answer.hasPrefix("SCHEMA ONLY: described tool NOT invoked; no map facts read."))
        #expect(answer.contains("tool: layer_tree_list\n") && answer.contains("operation: layer.tree.list\n"))
        #expect(answer.contains("kind: inspect\n") && answer.contains("effect: inspect\n"))
        #expect(answer.contains("availability: implemented\n") && answer.contains("arguments: {}\n"))
        #expect(answer.contains("prerequisites: open_document\n") && answer.contains("undoable: false\n"))
        #expect(!answer.contains("summary:"), "The full capability summary remains in the actual tool definition; repeating it here obscures the schema-only distinction")
        #expect(invoker.calls.map(\.operationID) == ["capability.registry.describe"])
        let promised = try #require(bridge.controls.pendingPhaseSwitch)
        #expect(promised.toolNames.contains("layer_tree_list"))
        #expect(bridge.nextTurnTools(phase: .styleLabels, request: request).map(\.name) == promised.toolNames)
    }

    @Test func registrySelfInspectionAcknowledgesItsActualMetadataRead() throws {
        let invoker = ScriptedInvoker()
        let bridge = try ToolBridge(invoker: invoker, runID: UUID())
        let tools = bridge.generationTools(phase: .control, request: RoutingRequest(text: "Describe registry schemas"))
        let inspect = try #require(tools.compactMap { $0 as? InspectTool }.first)
        let answer = inspect.inspect(toolName: "capability_registry_describe")
        #expect(answer.hasPrefix("SCHEMA ONLY: registry metadata read; no map facts read."))
        #expect(!answer.contains("NOT invoked"))
        #expect(invoker.calls.map(\.operationID) == ["capability.registry.describe"])
        #expect(invoker.currentRevision() == 0)
    }

    @Test func preReadProseAndActualReadWithoutATerminalAnswerRemainIncomplete() async throws {
        let fixture = try await AgentRunnerTests.harness([
            FakeTurn(steps: [.text("I will inspect the actual layer list."),
                .toolCall(name: "layer_tree_list", argumentsJSON: "{}")]),
            FakeTurn(steps: []), FakeTurn(steps: []),
        ], capabilityScope: .interactivePreview)
        let events = fixture.runner.subscribe()
        _ = try await fixture.runner.start(goal: "Read layer_tree_list and report names", profile: AgentRunnerTests.profile, limits: Self.limits)
        let (summary, _) = try await AgentRunnerTests.ended(events)
        #expect(summary.stage == .failed && summary.completion == nil && summary.goalEvidence == nil && summary.finishSummary == nil)
        #expect(summary.toolCompletions.map(\.operationID) == ["layer.tree.list"])
        #expect(summary.toolCompletions.first?.outcome.tag == "success" && summary.finalRevision == 0)
    }

    @Test func terminalProseAfterSchemaOnlyDoesNotInventACurrentRead() async throws {
        let fixture = try await AgentRunnerTests.harness([
            GoalScript.inspect("layer_tree_list"),
            FakeTurn(steps: [.text("The tool schema lists layer names.")]),
            FakeTurn(steps: [.text("I still have not read this map.")]),
        ], capabilityScope: .interactivePreview)
        let events = fixture.runner.subscribe()
        _ = try await fixture.runner.start(goal: "Report layer names", profile: AgentRunnerTests.profile, limits: Self.limits)
        let (summary, _) = try await AgentRunnerTests.ended(events)
        #expect(summary.stage == .failed && summary.completion == nil && summary.goalEvidence == nil)
        #expect(summary.toolCompletions.map(\.operationID) == ["capability.registry.describe"])
        #expect(summary.finalRevision == 0)
    }

    @Test func naturalAnswerAfterRecoveryCannotPromoteAnEarlierRejectedFinish() async throws {
        let unsupported = "Earlier unsupported claim: I read all layers."
        let actualAnswer = "The actual layer list is empty."
        let fixture = try await AgentRunnerTests.harness([
            GoalScript.inspect("layer_tree_list"),
            Self.observationFinish(unsupported), // Schema only: this is rejected.
            FakeTurn(steps: [.observeRequest { try GoalScript.requireCallable("layer_tree_list", in: $0) },
                .toolCall(name: "layer_tree_list", argumentsJSON: "{}")]),
            FakeTurn(steps: [.text(actualAnswer)]),
        ], capabilityScope: .interactivePreview)
        let events = fixture.runner.subscribe()
        let run = try await fixture.runner.start(goal: "Read layer_tree_list and report names", profile: AgentRunnerTests.profile, limits: Self.limits)
        let (summary, _) = try await AgentRunnerTests.ended(events)
        #expect(summary.stage == .completed, Comment(rawValue: summary.message))
        #expect(summary.completion == nil && summary.finishSummary == nil && summary.goalEvidence == nil)
        #expect(!summary.message.contains(unsupported))
        #expect(summary.toolCompletions.map(\.operationID) == ["capability.registry.describe", "layer.tree.list"])
        let conversation = try #require(fixture.store.run(run)?.conversationID)
        #expect(fixture.store.events(conversationID: conversation).filter { $0.kind == .agentResponse }.map(\.text) == [actualAnswer])
        #expect(summary.finalRevision == 0 && fixture.host.engine.revision() == 0)
    }

    @Test func partialProseThenActualSDKFailureCannotCompleteAfterARead() async throws {
        let fixture = try await AgentRunnerTests.harness([
            FakeTurn(steps: [.toolCall(name: "layer_tree_list", argumentsJSON: "{}")]),
            FakeTurn(steps: [.text("The layer list is empty."), .observeRequest { _ in
                throw ProviderError.generationFailed("actual scripted SDK failure after partial text")
            }]),
        ], capabilityScope: .interactivePreview)
        let events = fixture.runner.subscribe()
        _ = try await fixture.runner.start(goal: "Read layer_tree_list and report names", profile: AgentRunnerTests.profile, limits: Self.limits)
        let (summary, _) = try await AgentRunnerTests.ended(events)
        #expect(summary.stage == .failed && summary.completion == nil && summary.goalEvidence == nil && summary.finishSummary == nil)
        #expect(summary.message.contains("actual scripted SDK failure"))
        #expect(summary.toolCompletions.map(\.operationID) == ["layer.tree.list"])
        #expect(summary.finalRevision == 0)
    }

    @Test func actualReadAndAnswerNeedNoPlanOrSamePhaseTransitions() async throws {
        let answer = "The map has no layers."
        let fixture = try await AgentRunnerTests.harness([
            GoalScript.inspect("layer_tree_list"),
            FakeTurn(steps: [.observeRequest { try GoalScript.requireCallable("layer_tree_list", in: $0) },
                .toolCall(name: "switch_phase", argumentsJSON: #"{"phase":"document_data","reason":"Ready to retrieve layer information via layer_tree_list."}"#)]),
            FakeTurn(steps: [.observeRequest { try GoalScript.requireCallable("layer_tree_list", in: $0) },
                .toolCall(name: "layer_tree_list", argumentsJSON: "{}")]),
            FakeTurn(steps: [.toolCall(name: "switch_phase", argumentsJSON: #"{"phase":"document_data","reason":"Retrieved layer names. Final verification completed."}"#)]),
            Self.observationFinish(answer),
        ], capabilityScope: .interactivePreview)
        let events = fixture.runner.subscribe()
        let run = try await fixture.runner.start(goal: "List layer names without changing the map", profile: AgentRunnerTests.profile, limits: Self.limits)
        let (summary, delivered) = try await AgentRunnerTests.ended(events)
        #expect(summary.stage == .completed && summary.completion == .done, Comment(rawValue: summary.message))
        #expect(summary.goalEvidence == nil, "An observation does not invent a model plan or goal-evidence report")
        #expect(summary.finishSummary == answer && summary.toolCalls == 5)
        #expect(summary.toolCompletions.map(\.operationID) == ["capability.registry.describe", "layer.tree.list"])
        #expect(summary.toolCompletions.allSatisfy { $0.outcome.tag == "success" })
        #expect(summary.finalRevision == 0 && fixture.host.engine.revision() == 0 && !summary.hasInFlightEffect)
        let transcript = try #require(fixture.store.run(run)?.transcript)
        let outputs = GoalScript.outputs(transcript)
        let initialInspection = try #require(outputs.first { $0.name == "inspect" })
        let expectedGenerations = initialInspection.text.contains("callable_in_current_turn: false") ? 2 : 1
        #expect(delivered.filter { if case .generationStarted = $0.value { true } else { false } }.count == expectedGenerations,
                "Only actual missing-tool acquisition may add an outer generation; redundant same-phase calls cannot")
        let switches = outputs.filter { $0.name == "switch_phase" }
        #expect(switches.count == 2 && switches.allSatisfy { $0.text.contains("no transition was made") })
        #expect(fixture.store.effects(runID: run).isEmpty)
    }

    @Test(arguments: [false, true])
    func schemaOnlyOrAnUnansweredActualReadCannotComplete(read: Bool) async throws {
        var script = [GoalScript.inspect("layer_tree_list")]
        if read {
            script.append(FakeTurn(steps: [.observeRequest { try GoalScript.requireCallable("layer_tree_list", in: $0) },
                .toolCall(name: "layer_tree_list", argumentsJSON: "{}")]))
        }
        let answer = read ? " \n\t " : "I described the layer-list tool, but did not read the map."
        script += [Self.observationFinish(answer), Self.observationFinish(answer)]
        let fixture = try await AgentRunnerTests.harness(script, capabilityScope: .interactivePreview)
        let events = fixture.runner.subscribe()
        let run = try await fixture.runner.start(goal: "Report the layer names", profile: AgentRunnerTests.profile, limits: Self.limits)
        let (summary, _) = try await AgentRunnerTests.ended(events)
        #expect(summary.stage == .failed && summary.finishSummary == nil && summary.goalEvidence == nil)
        #expect(summary.toolCompletions.filter { $0.operationID == "layer.tree.list" }.count == (read ? 1 : 0))
        #expect(summary.finalRevision == 0 && fixture.host.engine.revision() == 0)
        let conversation = try #require(fixture.store.run(run)?.conversationID)
        #expect(fixture.store.events(conversationID: conversation).filter { $0.kind == .agentResponse }.isEmpty,
                "Rejected/empty finish text must not be promoted to an accepted answer")
    }

    @Test func preReadProseCannotSupplyAnEmptyObservationFinish() async throws {
        let fixture = try await AgentRunnerTests.harness([
            FakeTurn(steps: [.text("I will inspect the layer list."), .toolCall(name: "inspect", argumentsJSON: #"{"tool_name":"layer_tree_list"}"#)]),
            FakeTurn(steps: [.observeRequest { try GoalScript.requireCallable("layer_tree_list", in: $0) },
                .toolCall(name: "layer_tree_list", argumentsJSON: "{}")]),
            Self.observationFinish(""), Self.observationFinish(""),
        ], capabilityScope: .interactivePreview)
        let events = fixture.runner.subscribe()
        _ = try await fixture.runner.start(goal: "Report the layer names", profile: AgentRunnerTests.profile, limits: Self.limits)
        let (summary, _) = try await AgentRunnerTests.ended(events)
        #expect(summary.stage == .failed && summary.finishSummary == nil && summary.goalEvidence == nil)
        #expect(summary.toolCompletions.filter { $0.operationID == "layer.tree.list" }.count == 1)
        #expect(summary.finalRevision == 0)
    }

    @Test func stopAfterAnActualReadAndVisibleAnswerRejectsTheLaterFinish() async throws {
        let fixture = try await AgentRunnerTests.harness([
            FakeTurn(steps: [.observeRequest { try GoalScript.requireCallable("layer_tree_list", in: $0) },
                .toolCall(name: "layer_tree_list", argumentsJSON: "{}")]),
            FakeTurn(steps: [.text("The layer list is empty."), .delay(.seconds(30)),
                .toolCall(name: "finish", argumentsJSON: #"{"summary":"The layer list is empty.","outcome":"done"}"#)]),
        ], capabilityScope: .interactivePreview)
        let events = fixture.runner.subscribe()
        _ = try await fixture.runner.start(goal: "Read layer_tree_list and report layer names", profile: AgentRunnerTests.profile, limits: Self.limits)
        var terminal: AgentRunSummary?
        for await event in events {
            if case .modelText = event.value { fixture.runner.stop() }
            if case .ended(let summary) = event.value { terminal = summary; break }
        }
        let summary = try #require(terminal)
        #expect(summary.stage == .cancelled && summary.finishSummary == nil && summary.goalEvidence == nil)
        #expect(summary.toolCompletions.map(\.operationID) == ["layer.tree.list"])
        #expect(summary.finalRevision == 0 && fixture.host.engine.revision() == 0 && !summary.hasInFlightEffect)
    }

    @Test func withheldInnerEffectCannotBecomeAnUnplannedObservationAnswer() async throws {
        let fixture = try await AgentRunnerTests.harness([
            FakeTurn(steps: [.observeRequest { try GoalScript.requireCallable("layer_tree_list", in: $0) },
                .toolCall(name: "layer_tree_list", argumentsJSON: "{}")]),
            GoalScript.inspect("capability_registry_run"),
            FakeTurn(steps: [.observeRequest { request in
                #expect(!request.enabledToolDefinitions.contains { $0.name == "capability_registry_run" })
            },
                .toolCall(name: "capability_registry_run", argumentsJSON: #"{"id":"layer.opacity.set","arguments":{"layer_id":"guessed","opacity":0.6}}"#)]),
            Self.observationFinish("The layer list is empty."),
            Self.observationFinish("The layer list is empty."),
        ])
        let events = fixture.runner.subscribe()
        _ = try await fixture.runner.start(goal: "Read layer_tree_list and report layer names", profile: AgentRunnerTests.profile, limits: Self.limits)
        let (summary, _) = try await AgentRunnerTests.ended(events)
        #expect(summary.stage == .failed && summary.finishSummary == nil && summary.goalEvidence == nil)
        #expect(!summary.toolCompletions.contains { $0.operationID == "capability.registry.run" },
                "A withheld wrapper cannot reach model tool dispatch; the monitor gate is tested separately")
        #expect(!fixture.host.calls.contains { $0.operationID == "capability.registry.run" || $0.operationID == "layer.opacity.set" })
        #expect(summary.finalRevision == 0 && fixture.host.engine.revision() == 0)
    }

    @Test func samePhaseNoOpPreservesExplicitMissingToolAndPlanTransitions() throws {
        let bridge = try ToolBridge(invoker: Engine(), runID: UUID())
        let request = RoutingRequest(text: "layer_tree_list")
        let tools = bridge.generationTools(phase: .documentData, request: request)
        let control = try #require(tools.compactMap { $0 as? SwitchPhaseTool }.first)
        #expect(tools.map(\.name).contains("layer_tree_list"))
        #expect(!tools.map(\.name).contains("layer_name_set"))
        #expect(control.switchPhase(to: "document_data", reason: "Use layer_tree_list").contains("no transition was made"))
        #expect(bridge.controls.pendingPhaseSwitch == nil)
        let hidden = control.switchPhase(to: "document_data", reason: "Need layer_name_set")
        #expect(hidden.contains("no transition was made") && hidden.contains("complete goal_plan"))
        #expect(bridge.controls.pendingPhaseSwitch == nil)
        let missing = try #require(bridge.router.ranking.candidates(for: .documentData).first {
            $0.kind == "inspect" && $0.id != "capability.registry.run" && !tools.map(\.name).contains($0.toolName)
        })
        _ = control.switchPhase(to: "document_data", reason: "Need " + missing.toolName)
        let promised = try #require(bridge.controls.pendingPhaseSwitch)
        #expect(promised.toolNames.contains(missing.toolName))
        #expect(bridge.nextTurnTools(phase: .documentData, request: request).map(\.name) == promised.toolNames)
        _ = control.switchPhase(to: "style_labels", reason: "style_simple_get")
        #expect(bridge.controls.takePhaseSwitch()?.phase == .styleLabels)
        let plan = GoalScript.answerPlan()
        _ = control.switchPhase(to: "document_data", reason: "Admit the explicit plan", goalPlanJSON: plan)
        #expect(bridge.controls.pendingPhaseSwitch != nil && bridge.controls.takeProposedPlan() == plan)
    }

    @Test func userStopOverridesInternalClosureWithoutErasingActualReadOrEffectFacts() throws {
        let (engine, layer, directory) = try BridgeFixtures.engineWithSquare()
        let (store, _) = try ConversationFixtures.open(ConversationFixtures.service(directory), engine.documentId())
        let conversation = try store.createConversation(title: "Stop during terminal closure")
        let run = try store.beginRun(conversationID: conversation, model: Fixtures.textIdentity, goal: nil, baseRevision: engine.revision())
        let binding = try engine.beginRun(documentID: engine.documentId(), capabilityScope: .interactivePreview)
        let monitor = AgentRunMonitor(host: binding, scope: .interactivePreview, documentID: engine.documentId(), runID: run,
            limits: Self.limits, store: store, conversationID: conversation, initialRevision: engine.revision()) { _, _ in }
        try monitor.prepareMetadata()
        // This test records real engine receipts directly to isolate halt
        // precedence. It does not qualify model dispatch or bypass its plan gate.
        let read = Outcome.decode(try engine.invoke(operationId: "layer.tree.list", argumentsJson: "{}", expectedRevision: nil, idempotencyKey: nil))
        monitor.resolved(operationID: "layer.tree.list", argumentsJSON: "{}", expectedRevision: nil,
            key: OperationKey(runID: run, index: 1).description, outcome: read)
        let args = JSONValue.object(["layer_id": .string(layer.id), "opacity": .number(0.6)]).jsonText
        let effect = Outcome.decode(try engine.invoke(operationId: "layer.opacity.set", argumentsJson: args, expectedRevision: 1, idempotencyKey: nil))
        monitor.resolved(operationID: "layer.opacity.set", argumentsJSON: args, expectedRevision: 1,
            key: OperationKey(runID: run, index: 2).description, outcome: effect)
        let actual = monitor.snapshot.completions
        #expect(actual.map(\.outcome.tag) == ["success", "success"])
        monitor.stop(reason: "Admission closed for terminal persistence", kind: .closed)
        monitor.stop(reason: "Stopped by the user.")
        monitor.stop(reason: "A later internal close", kind: .closed)
        #expect(monitor.snapshot.haltKind == .user && monitor.snapshot.reason == "Stopped by the user.")
        #expect(monitor.snapshot.completions == actual && monitor.snapshot.inFlight.isEmpty)
        #expect(store.effects(runID: run).map(\.status) == [.committed])
        #expect(engine.revision() == 2 && engine.listLayers().first?.opacity == 0.6)
        _ = try store.endRun(run, state: .cancelled, finalRevision: engine.revision(), transcript: nil)
    }

    @Test func postPlanInspectionPresentsAnImplementedToolOutsideTheCurrentWindow() throws {
        let bridge = try ToolBridge(invoker: Engine(), runID: UUID())
        let request = RoutingRequest(text: "Set river stroke color, width and opacity")
        let first = bridge.generationTools(phase: .documentData, request: request, presentation: .frozen(epoch: 0))
        #expect(!first.map(\.name).contains("style_simple_set"))
        let inspect = try #require(first.compactMap { $0 as? InspectTool }.first)
        let answer = inspect.inspect(toolName: "style_simple_set")
        let next = try #require(bridge.controls.pendingPhaseSwitch)
        #expect(answer.contains("callable_in_current_turn: false"))
        #expect(next.phase == .styleLabels)
        #expect(next.request.text == request.text)
        #expect(next.request.requestedOperationIDs == ["style.simple.set"])
        #expect(next.toolNames.contains("style_simple_set"))
        let tools = bridge.nextTurnTools(phase: .documentData, request: request, presentation: .frozen(epoch: 0))
        #expect(tools.map(\.name) == next.toolNames)
        #expect((6...10).contains(tools.count))
        #expect(Array(tools.prefix(5).map(\.name)) == ControlToolName.all)
        #expect(bridge.controls.pendingPhaseSwitch == nil)
    }

    @Test func postPlanInspectionAlsoReranksAnImplementedToolCrowdedOutOfItsOwnPhase() throws {
        let bridge = try ToolBridge(invoker: Engine(), runID: UUID())
        let request = RoutingRequest(text: "list layers, opacity, reproject, visibility and import")
        let tools = bridge.generationTools(phase: .documentData, request: request, presentation: .frozen(epoch: 0))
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

    @Test func withheldMutationNeverReachesInvocationThroughTheActualSDK() async throws {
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
        #expect(summary.stage == .failed && summary.finishSummary == nil)
        #expect(!summary.toolCompletions.contains { $0.operationID == "layer.opacity.set" })
        #expect(!summary.hasInFlightEffect)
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
