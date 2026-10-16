// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import FoundationModels
import Testing
@testable import CartoAgent

/// Deterministic production protocol/engine checks, never System-model quality
/// or semantic proof that arbitrary natural-language goals were fulfilled.
@Suite(ConversationFixtureLifetime(), .timeLimit(.minutes(1)), .serialized)
struct BetaConversationTests {
    private static func discover(_ query: String) -> FakeTurn {
        FakeTurn(steps: [.toolCall(name: "discover_capabilities", argumentsJSON:
            JSONValue.object(["query": .string(query)]).jsonText)])
    }

    @Test(arguments: [false, true])
    func discoveryAndUnknownInspectionAttemptsStopBeforeFourthLookup(unknown: Bool) async throws {
        let script = (1...4).map { index in
            unknown ? FakeTurn(steps: [.toolCall(name: "inspect", argumentsJSON:
                JSONValue.object(["tool_name": .string("missing_\(index)")]).jsonText)]) : Self.discover("query \(index)")
        }
        let fixture = try await AgentRunnerTests.harness(script)
        let events = fixture.runner.subscribe()
        let run = try await fixture.runner.start(goal: "Find whether the requested operation can run", profile: AgentRunnerTests.profile)
        let (summary, _) = try await AgentRunnerTests.ended(events)
        #expect(summary.stage == .failed && summary.toolCalls == 3)
        #expect(summary.message.contains("discovery limit") && summary.message.contains("incomplete"))
        #expect(!summary.message.contains("unavailable"), "A budget is not an availability result")
        #expect(fixture.host.calls.count == (unknown ? 0 : 3))
        #expect(summary.toolCompletions.count == (unknown ? 0 : 3))
        #expect(fixture.host.engine.revision() == 0 && fixture.store.effects(runID: run).isEmpty)
    }

    @Test func directAndWrappedMetadataShareTheAllowanceAndInternalTurnsCannotRenewIt() async throws {
        let fixture = try await AgentRunnerTests.harness([])
        let conversation = try #require(fixture.store.conversations().first).id
        let run = try fixture.store.beginRun(conversationID: conversation, model: Fixtures.textIdentity,
                                             goal: nil, baseRevision: 0)
        let host = try fixture.host.beginRun(documentID: fixture.host.documentID(), capabilityScope: .full)
        let monitor = AgentRunMonitor(host: host, scope: .full, documentID: fixture.host.documentID(), runID: run,
                                      limits: AgentRunLimits(), store: fixture.store, conversationID: conversation,
                                      initialRevision: 0, emit: { _, _ in })
        try monitor.prepareMetadata()
        let proposals: [(String, String)] = [
            ("discover_capabilities", #"{"query":"terrain"}"#),
            ("capability.registry.describe", #"{"id":"layer.tree.list"}"#),
            ("capability_registry_run", #"{"id":"capability.registry.list","arguments":{}}"#),
        ]
        for (index, proposal) in proposals.enumerated() {
            monitor.beginTurn(revision: 0)
            try monitor.admit(Transcript.ToolCall(id: "metadata-\(index)", toolName: proposal.0,
                                                 arguments: GeneratedContent(json: proposal.1)))
        }
        monitor.beginTurn(revision: 0)
        #expect(throws: ProviderError.self) {
            try monitor.admit(Transcript.ToolCall(id: "fourth", toolName: "inspect",
                                                 arguments: GeneratedContent(json: #"{"tool_name":"unknown"}"#)))
        }
        #expect(monitor.snapshot.calls == 3 && monitor.snapshot.haltKind == .budget)
        #expect(fixture.host.calls.isEmpty, "Admission alone cannot invent a native lookup")
    }

    @Test func userStopStillWinsAfterThreeDiscoveryAttempts() async throws {
        let fixture = try await AgentRunnerTests.harness([])
        let conversation = try #require(fixture.store.conversations().first).id
        let run = try fixture.store.beginRun(conversationID: conversation, model: Fixtures.textIdentity,
                                             goal: nil, baseRevision: 0)
        let host = try fixture.host.beginRun(documentID: fixture.host.documentID(), capabilityScope: .full)
        let monitor = AgentRunMonitor(host: host, scope: .full, documentID: fixture.host.documentID(), runID: run,
                                      limits: AgentRunLimits(), store: fixture.store, conversationID: conversation,
                                      initialRevision: 0, emit: { _, _ in })
        for index in 0..<3 {
            try monitor.admit(Transcript.ToolCall(id: "inspect-\(index)", toolName: "inspect",
                                                 arguments: GeneratedContent(json: #"{"tool_name":"unknown"}"#)))
        }
        monitor.stop(reason: "Stopped by the user.")
        #expect(throws: ProviderError.self) {
            try monitor.admit(Transcript.ToolCall(id: "late", toolName: "discover_capabilities",
                                                 arguments: GeneratedContent(json: "{}")))
        }
        #expect(monitor.snapshot.haltKind == .user && monitor.snapshot.reason == "Stopped by the user.")
        #expect(monitor.snapshot.calls == 3 && fixture.host.calls.isEmpty)
    }

    @Test(arguments: [false, true])
    func emptySDKEndIsIncompleteEvenAfterASuccessfulRead(read: Bool) async throws {
        let script: [FakeTurn] = read
            ? [.init(steps: [.toolCall(name: "layer_tree_list", argumentsJSON: "{}")]), .init(steps: [])]
            : [.init(steps: [])]
        let fixture = try await AgentRunnerTests.harness(script)
        let events = fixture.runner.subscribe()
        let run = try await fixture.runner.start(goal: "Write a detailed explanation without changing the map", profile: AgentRunnerTests.profile)
        let (summary, _) = try await AgentRunnerTests.ended(events)
        #expect(summary.stage == .failed && summary.finishSummary == nil)
        #expect(summary.message.contains("no answer") && summary.message.contains("No map or file changes"), Comment(rawValue: summary.message))
        #expect(fixture.store.run(run)?.state == .failed)
        #expect(fixture.store.effects(runID: run).isEmpty)
        let conversation = try #require(fixture.store.run(run)?.conversationID)
        fixture.store.close()
        let (reopened, _) = try ConversationFixtures.open(ConversationFixtures.service(fixture.directory), fixture.host.documentID())
        #expect(reopened.events(conversationID: conversation).filter { $0.runID == run && $0.kind == .runEnded }.map(\.text) == [summary.message])
        #expect(reopened.events(conversationID: conversation).filter { $0.kind == .agentResponse }.isEmpty)
    }

    @Test func oneActualActionAndFalseDoneCannotVerifyOtherRequestedChanges() async throws {
        let claim = "The stroke is blue, width is 3 points and opacity is 70 percent."
        let fixture = try await AgentRunnerTests.harness([
            // The goal starts with styling. Move to the actual opacity phase
            // before the scripted one-part edit; the false all-parts claim must
            // still never enter the verified effect summary.
            .init(steps: [.toolCall(name: "switch_phase", argumentsJSON:
                #"{"phase":"document_data","reason":"Set layer opacity to 70 percent"}"#)]),
            .init(steps: [.toolCall(name: "layer_opacity_set", argumentsJSON: #"{"layer_id":"layer","opacity":0.7}"#)]),
            AgentFinishSummaryTests.finish(claim),
        ], outcomes: ["layer.opacity.set": [.success(revision: 1, result: .bool(true), summary: "Opacity changed to 0.7")]])
        let events = fixture.runner.subscribe()
        let run = try await fixture.runner.start(goal: "Set stroke color blue, width 3 and opacity 70 percent", profile: AgentRunnerTests.profile)
        let (summary, _) = try await AgentRunnerTests.ended(events)
        #expect(summary.finishSummary == claim, "Model prose remains generated text, not verified evidence")
        #expect(summary.message.contains("layer.opacity.set: Opacity changed to 0.7"))
        #expect(summary.message.contains("Other requested work is not verified"))
        #expect(!summary.message.contains("stroke") && !summary.message.contains("blue"))
        #expect(summary.toolCompletions.map(\.operationID) == ["layer.opacity.set"])
        #expect(fixture.store.effects(runID: run).filter { $0.status == .committed }.count == 1)
        let conversation = try #require(fixture.store.run(run)?.conversationID)
        fixture.store.close()
        let (reopened, _) = try ConversationFixtures.open(ConversationFixtures.service(fixture.directory), fixture.host.documentID())
        let stored = reopened.events(conversationID: conversation)
        #expect(stored.filter { $0.kind == .agentResponse }.map(\.text) == [claim])
        #expect(stored.filter { $0.kind == .runEnded }.map(\.text) == [summary.message])
    }

    @Test func successfulActionWithoutModelAnswerRemainsRecordedAndIsNotReplayed() async throws {
        let fixture = try await AgentRunnerTests.harness([
            .init(steps: [.toolCall(name: "layer_opacity_set", argumentsJSON: #"{"layer_id":"layer","opacity":0.7}"#)]),
            .init(steps: []),
        ], outcomes: ["layer.opacity.set": [.success(revision: 1, result: .bool(true), summary: "Opacity changed")]])
        let events = fixture.runner.subscribe()
        let run = try await fixture.runner.start(goal: "Set opacity 70 percent and explain the result", profile: AgentRunnerTests.profile)
        let (summary, _) = try await AgentRunnerTests.ended(events)
        #expect(summary.stage == .failed && summary.message.contains("no answer"), Comment(rawValue: summary.message))
        #expect(summary.message.contains("layer.opacity.set: Opacity changed"))
        #expect(fixture.host.calls.count == 1 && fixture.store.effects(runID: run).first?.status == .committed)
    }

    @Test func unavailableResultCannotBecomeAVerifiedChangeThroughFalseDone() async throws {
        let fixture = try await AgentRunnerTests.harness([
            .init(steps: [.toolCall(name: "layer_opacity_set", argumentsJSON: #"{"layer_id":"layer","opacity":0.7}"#)]),
            AgentFinishSummaryTests.finish("The opacity was changed."),
        ], outcomes: ["layer.opacity.set": [.unavailable(state: "pending-adapter", owner: "#682", milestone: "later")]])
        let events = fixture.runner.subscribe()
        let run = try await fixture.runner.start(goal: "Set opacity 70 percent", profile: AgentRunnerTests.profile)
        let (summary, _) = try await AgentRunnerTests.ended(events)
        #expect(summary.stage == .failed && summary.finishSummary == nil)
        #expect(summary.message.contains("No map or file changes were verified"))
        #expect(!summary.message.contains("The opacity was changed"))
        #expect(!fixture.store.effects(runID: run).contains { $0.status == .committed })
    }

    @Test func actualInspectRenameVerifyUsesOneRealEditAndNamesOnlyItsReceipt() async throws {
        let directory = try TemporaryDirectory()
        let source = directory.url.appendingPathComponent("places.geojson")
        try BridgeFixtures.squareGeoJSON.write(to: source, atomically: true, encoding: .utf8)
        let engine = Engine()
        let host = try NativeHostRouter(engine: engine)
        let layer = try engine.importVector(path: source.path, name: "Original")
        let revision = engine.revision()
        let (store, _) = try ConversationFixtures.open(ConversationFixtures.service(directory), host.documentID())
        let conversation = try store.createConversation(title: "Inspect, rename, verify")
        let script: [FakeTurn] = [
            .init(steps: [.toolCall(name: "layer_tree_list", argumentsJSON: "{}")]),
            .init(steps: [.toolCall(name: "layer_name_set", argumentsJSON:
                JSONValue.object(["layer_id": .string(layer.id), "name": .string("Changed")]).jsonText)]),
            .init(steps: [.toolCall(name: "layer_tree_list", argumentsJSON: "{}")]),
            AgentFinishSummaryTests.finish("Listed the layers, renamed Original to Changed and verified its current name."),
        ]
        let coordinator = ResourceCoordinator(profile: .higher, pressure: FakeMemoryPressureSource(), thermal: FakeThermalStateSource())
        await coordinator.register(Fixtures.textProvider(script), role: .text)
        let runner = AgentRunner(documentID: host.documentID(), host: host, coordinator: coordinator, store: store, conversationID: conversation)
        ConversationFixtureScope.current?.track(runner, coordinator: coordinator)
        let events = runner.subscribe()
        _ = try await runner.start(goal: "List the layers, then rename Original to Changed and verify the layers", profile: AgentRunnerTests.profile)
        let (summary, _) = try await AgentRunnerTests.ended(events)
        #expect(summary.stage == .completed && engine.revision() == revision + 1, Comment(rawValue: summary.message))
        #expect(engine.listLayers().map(\.name) == ["Changed"])
        #expect(summary.message.contains("layer.name.set:"))
        #expect(!summary.message.contains("layer.tree.list:"), "Reads are not reported as changes")
        #expect(summary.toolCompletions.map(\.operationID) == ["layer.tree.list", "layer.name.set", "layer.tree.list"])
    }
}
