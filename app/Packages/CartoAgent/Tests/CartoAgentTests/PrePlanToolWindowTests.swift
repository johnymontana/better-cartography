// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import FoundationModels
import Testing
@testable import CartoAgent

/// Callable-window and controlled-dispatch mechanisms, not actual-model quality
/// or proof that a model's plan/answer covers the user's complete request.
@Suite(ConversationFixtureLifetime(), .timeLimit(.minutes(1)), .serialized)
struct PrePlanToolWindowTests {
    @Test func eligibilityPrecedesTheLimitAndEveryPrePlanWindowContainsOnlyLiteralReads() throws {
        let engine = Engine()
        for window in DomainToolWindow.allCases {
            let bridge = try ToolBridge(invoker: engine, runID: UUID(), domainWindow: window)
            let request = RoutingRequest(text: "layer_name_set layer_opacity_set layer_tree_list",
                requestedOperationIDs: ["layer.name.set", "layer.opacity.set"])
            let raw = bridge.router.ranking.domainTools(for: .documentData, request: request, limit: window.rawValue)
            #expect(raw.first?.row.kind != "inspect", "The fixture actually ranks an effect first")
            let initial = bridge.generationTools(phase: .documentData, request: request)
            let reads = initial.compactMap { $0 as? ManifestTool }
            #expect(reads.count == window.rawValue && reads.first?.name == "layer_tree_list")
            #expect(reads.allSatisfy { $0.row.kind == "inspect" && $0.row.id != "capability.registry.run" })
            for phase in ToolPhase.allCases {
                let tools = bridge.generationTools(phase: phase, request: request)
                #expect(Array(tools.prefix(5).map(\.name)) == ControlToolName.all)
                #expect(tools.count <= ControlToolName.all.count + window.rawValue)
                #expect(tools.compactMap { $0 as? ManifestTool }.allSatisfy {
                    $0.row.kind == "inspect" && $0.row.id != "capability.registry.run"
                })
            }
        }
        #expect(engine.revision() == 0 && !engine.canUndo())
    }

    @Test func repeatedEffectAndWrapperInspectionDescribesThePrerequisiteWithoutChangingWindows() throws {
        let invoker = ScriptedInvoker()
        let bridge = try ToolBridge(invoker: invoker, runID: UUID())
        let request = RoutingRequest(text: "Rename the layer")
        let tools = bridge.generationTools(phase: .documentData, request: request)
        let inspect = try #require(tools.compactMap { $0 as? InspectTool }.first)
        for name in ["layer_name_set", "layer_name_set", "capability_registry_run"] {
            let text = inspect.inspect(toolName: name)
            #expect(text.contains("SCHEMA ONLY: described tool NOT invoked; no map facts read."))
            #expect(text.contains("callable_in_current_turn: false"))
            #expect(text.contains("complete goal_plan") && text.contains("does not admit a plan"))
            #expect(!text.contains("Next turn presents"))
            #expect(bridge.controls.pendingPhaseSwitch == nil && bridge.controls.takeProposedPlan() == nil)
            #expect(bridge.nextTurnTools(phase: .documentData, request: request).map(\.name) == tools.map(\.name))
        }
        #expect(invoker.calls.map(\.operationID) == Array(repeating: "capability.registry.describe", count: 3))
        #expect(invoker.currentRevision() == 0)
    }

    @Test func phaseOnlyPromisesAndSamePhaseNoOpsUseTheSamePrePlanEligibility() throws {
        let bridge = try ToolBridge(invoker: Engine(), runID: UUID())
        let request = RoutingRequest(text: "layer_tree_list")
        let initial = bridge.generationTools(phase: .documentData, request: request)
        let control = try #require(initial.compactMap { $0 as? SwitchPhaseTool }.first)
        for _ in 0..<3 {
            let text = control.switchPhase(to: "document_data", reason: "Need layer_name_set")
            #expect(text.contains("no transition was made") && text.contains("complete goal_plan"))
            #expect(bridge.controls.pendingPhaseSwitch == nil)
        }
        let text = control.switchPhase(to: "style_labels", reason: "style_simple_set style_simple_get")
        let switched = try #require(bridge.controls.pendingPhaseSwitch)
        #expect(!switched.toolNames.contains("style_simple_set") && switched.toolNames.contains("style_simple_get"))
        #expect(text.contains("complete goal_plan") && text.hasSuffix(switched.toolNames.joined(separator: ", ")))
        let next = bridge.nextTurnTools(phase: .documentData, request: request)
        #expect(next.map(\.name) == switched.toolNames)
    }

    @Test func submittedPlanPromisesEffectsConditionallyAndDoesNotAlterTheCapturedPrePlanWindow() throws {
        let engine = Engine()
        let bridge = try ToolBridge(invoker: engine, runID: UUID())
        let request = RoutingRequest(text: "layer_name_set layer_tree_list")
        let initial = bridge.generationTools(phase: .documentData, request: request)
        let control = try #require(initial.compactMap { $0 as? SwitchPhaseTool }.first)
        let plan = GoalScript.answerPlan()
        let text = control.switchPhase(to: "document_data", reason: request.text, goalPlanJSON: plan)
        let switched = try #require(bridge.controls.pendingPhaseSwitch)
        #expect(text.contains("not yet admitted or permission. If admitted"))
        #expect(switched.toolNames.contains("layer_name_set"))
        #expect(!initial.contains { $0.name == "layer_name_set" })
        #expect(bridge.generationTools(phase: .documentData, request: request).map(\.name) == initial.map(\.name),
                "A proposed plan cannot change the runner-selected pre-plan presentation")
        #expect(bridge.controls.takeProposedPlan() == plan)
        // Isolate the presentation transition. Production admission is exercised
        // by CompoundGoalEngineTests' compact read/edit/verify/finish case.
        let after = bridge.nextTurnTools(phase: .documentData, request: request, presentation: .frozen(epoch: 0))
        #expect(after.map(\.name) == switched.toolNames)
        #expect(engine.revision() == 0 && !engine.canUndo())
    }

    @Test func neitherPresentationCanRestoreAnOperationOutsideTheBoundScope() throws {
        let manifest = try AgentCapabilityScope.interactivePreview.filteredManifestJSON(Engine().capabilitiesJson())
        for presentation in [GoalPlanPresentation.needsPlan, .frozen(epoch: 0)] {
            let invoker = ScriptedInvoker(manifestJSON: manifest)
            let bridge = try ToolBridge(invoker: invoker, runID: UUID())
            let tools = bridge.generationTools(phase: .output, request: RoutingRequest(text: "export_raster_run"), presentation: presentation)
            #expect(!tools.contains { $0.name == "export_raster_run" })
            let inspect = try #require(tools.compactMap { $0 as? InspectTool }.first)
            #expect(inspect.inspect(toolName: "export_raster_run").contains("No tool is named"))
            #expect(bridge.controls.pendingPhaseSwitch == nil && invoker.calls.isEmpty)
        }
    }

    @Test func directAndWrappedEffectsStillRequireAPlanAtControlledDispatchWithOneBoundedRecovery() throws {
        let engine = Engine()
        let directory = try TemporaryDirectory()
        let (store, _) = try ConversationFixtures.open(ConversationFixtures.service(directory), engine.documentId())
        let conversation = try store.createConversation(title: "Pre-plan dispatch remains guarded")
        let run = try store.beginRun(conversationID: conversation, model: Fixtures.textIdentity, goal: nil, baseRevision: 0)
        let binding = try engine.beginRun(documentID: engine.documentId(), capabilityScope: .interactivePreview)
        let monitor = AgentRunMonitor(host: binding, scope: .interactivePreview, documentID: engine.documentId(), runID: run,
            limits: CompoundGoalRecoveryTests.limits, store: store, conversationID: conversation, initialRevision: 0) { _, _ in }
        try monitor.prepareMetadata()
        let literal = JSONValue.object(["layer_id": .string(UUID().uuidString), "opacity": .number(0.6)])
        let direct = monitor.beforeInvocation(operationID: "layer.opacity.set", argumentsJSON: literal.jsonText,
            expectedRevision: 0, key: OperationKey(runID: run, index: 1).description)
        #expect(direct == .denied(reasonCode: "runner.goal_plan_required", scope: "layer.opacity.set"))
        #expect(monitor.takePlanRecovery() != nil)
        let wrapped = monitor.beforeInvocation(operationID: "capability.registry.run", argumentsJSON: JSONValue.object([
            "id": .string("layer.opacity.set"), "arguments": literal]).jsonText,
            expectedRevision: 0, key: OperationKey(runID: run, index: 2).description)
        #expect(wrapped == .denied(reasonCode: "runner.goal_plan_required", scope: "capability.registry.run"))
        #expect(monitor.snapshot.reason?.contains("after the bounded recovery") == true)
        #expect(monitor.snapshot.inFlight.isEmpty && store.effects(runID: run).isEmpty)
        #expect(engine.revision() == 0 && !engine.canUndo())
        _ = try store.endRun(run, state: .failed, finalRevision: 0, transcript: nil)
    }
}
