// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import FoundationModels
import Testing
@testable import CartoAgent

/// Actual SDK/runner/engine paths with scripted output. Routing reachability and
/// new-read admission are mechanisms; these do not qualify actual-model answers.
@Suite(ConversationFixtureLifetime(), .timeLimit(.minutes(1)), .serialized)
struct ContinuedReadRoutingTests {
    // Roomy scripted mechanism fixture only; production remains 4096/512.
    static let limits = AgentRunLimits(contextTokens: 65_536, reservedOutputTokens: 512)
    static let fresh = "List the layers and report their names without changing the map."
    static let continued = "List their names again using the current map."
    static let answer = "The layers are Tetons Lakes and Waterways."

    struct Harness {
        let directory: TemporaryDirectory
        let engine: Engine
        let store: ConversationStore
        let conversation: UUID
        let coordinator: ResourceCoordinator
        let runner: AgentRunner
    }

    static func harness(_ script: [FakeTurn]) async throws -> Harness {
        let directory = try TemporaryDirectory()
        let source = directory.url.appending(path: "continued-read.geojson")
        try BridgeFixtures.squareGeoJSON.write(to: source, atomically: true, encoding: .utf8)
        let engine = Engine()
        _ = try engine.importVector(path: source.path, name: "Tetons Lakes")
        _ = try engine.importVector(path: source.path, name: "Waterways")
        let (store, _) = try ConversationFixtures.open(ConversationFixtures.service(directory), engine.documentId())
        let conversation = try store.createConversation(title: "Actual current read routing")
        let coordinator = ResourceCoordinator(profile: .higher, pressure: FakeMemoryPressureSource(), thermal: FakeThermalStateSource())
        await coordinator.register(Fixtures.textProvider(script), role: .text)
        let runner = AgentRunner(documentID: engine.documentId(), host: engine, coordinator: coordinator,
                                 store: store, conversationID: conversation)
        ConversationFixtureScope.current?.track(runner, coordinator: coordinator)
        return Harness(directory: directory, engine: engine, store: store, conversation: conversation,
                       coordinator: coordinator, runner: runner)
    }

    static func read(_ capture: @escaping @Sendable (LanguageModelExecutorGenerationRequest) throws -> Void = { _ in }) -> FakeTurn {
        FakeTurn(steps: [.observeRequest { request in
            try capture(request)
            try GoalScript.requireCallable("layer_tree_list", in: request)
        }, .toolCall(name: "layer_tree_list", argumentsJSON: "{}")])
    }

    static func begin(_ runner: AgentRunner, goal: String, history: Transcript? = nil,
                      phase: ToolPhase? = nil) async throws -> (UUID, AgentRunSummary) {
        let events = runner.subscribe()
        let run = try await runner.start(goal: goal, profile: AgentRunnerTests.profile, phase: phase,
                                         limits: limits, history: history)
        let (summary, _) = try await AgentRunnerTests.ended(events)
        return (run, summary)
    }

    @Test func continuedRequestPresentsAndExecutesTheEarlierReadAgainWithoutCopyingEvidence() async throws {
        let seen = Locked<[LanguageModelExecutorGenerationRequest]>([])
        let fixture = try await Self.harness([
            Self.read(), FakeTurn(steps: [.text(Self.answer)]),
            Self.read { request in seen.withLock { $0.append(request) } }, FakeTurn(steps: [.text(Self.answer)]),
        ])
        let baseline = fixture.engine.revision()
        let (firstID, first) = try await Self.begin(fixture.runner, goal: Self.fresh)
        let history = try #require(try await fixture.runner.continuationTranscript())
        let (secondID, second) = try await Self.begin(fixture.runner, goal: Self.continued, history: history)
        let request = try #require(seen.withLock { $0.first })
        #expect(first.stage == .completed && second.stage == .completed, Comment(rawValue: second.message))
        #expect(request.enabledToolDefinitions.dropFirst(5).first?.name == "layer_tree_list")
        #expect(first.toolCompletions.map(\.operationID) == ["layer.tree.list"])
        #expect(second.toolCompletions.map(\.operationID) == ["layer.tree.list"])
        #expect(first.toolCompletions.first?.key.runID == firstID && second.toolCompletions.first?.key.runID == secondID)
        #expect(firstID != secondID && first.toolCompletions.first?.key != second.toolCompletions.first?.key)
        #expect(second.goalEvidence == nil && second.finishSummary == nil)
        #expect(fixture.store.effects(runID: firstID).isEmpty && fixture.store.effects(runID: secondID).isEmpty)
        #expect(fixture.engine.revision() == baseline && fixture.engine.listLayers().map(\.name) == ["Tetons Lakes", "Waterways"])
    }

    @Test func historicalReadAndAnswerCannotCompleteTheNewRunWithoutAnotherActualRead() async throws {
        let fixture = try await Self.harness([
            Self.read(), FakeTurn(steps: [.text(Self.answer)]),
            FakeTurn(steps: [.text(Self.answer)]), FakeTurn(steps: [.text(Self.answer)]),
        ])
        let (_, first) = try await Self.begin(fixture.runner, goal: Self.fresh)
        let history = try #require(try await fixture.runner.continuationTranscript())
        let (run, second) = try await Self.begin(fixture.runner, goal: Self.continued, history: history)
        #expect(first.stage == .completed && second.stage == .failed)
        #expect(second.toolCompletions.isEmpty && second.finishSummary == nil && second.goalEvidence == nil)
        #expect(second.message.contains("No substantive current-revision read"))
        #expect(fixture.store.effects(runID: run).isEmpty)
    }

    @Test func contextHintsSurviveAnOuterCompletionRecoveryButDoNotReplaceItsRead() async throws {
        let seen = Locked<[[String]]>([])
        let capture: @Sendable (LanguageModelExecutorGenerationRequest) -> Void = { request in
            seen.withLock { $0.append(request.enabledToolDefinitions.map(\.name)) }
        }
        let fixture = try await Self.harness([
            Self.read(), FakeTurn(steps: [.text(Self.answer)]),
            FakeTurn(steps: [.observeRequest(capture), .text("I still need a current read.")]),
            Self.read { request in capture(request) }, FakeTurn(steps: [.text(Self.answer)]),
        ])
        _ = try await Self.begin(fixture.runner, goal: Self.fresh)
        let history = try #require(try await fixture.runner.continuationTranscript())
        let (_, summary) = try await Self.begin(fixture.runner, goal: Self.continued, history: history)
        let windows = seen.withLock { $0 }
        #expect(windows.count == 2 && windows.allSatisfy { $0.dropFirst(5).first == "layer_tree_list" })
        #expect(summary.stage == .completed && summary.toolCompletions.map(\.operationID) == ["layer.tree.list"])
    }

    @Test(arguments: [0, 1, 2, 3])
    func historyAbsenceAndReplacementRunnersCannotBorrowAnotherRunnersRoutingState(replacement: Int) async throws {
        let seen = Locked<[[String]]>([])
        let fixture = try await Self.harness([
            Self.read(), FakeTurn(steps: [.text(Self.answer)]),
            FakeTurn(steps: [.observeRequest { request in seen.withLock { $0.append(request.enabledToolDefinitions.map(\.name)) } },
                .text("No new read was performed.")]),
            FakeTurn(steps: [.text("No new read was performed.")]),
        ])
        _ = try await Self.begin(fixture.runner, goal: Self.fresh)
        let history = try #require(try await fixture.runner.continuationTranscript())
        let runner: AgentRunner
        if replacement == 0 { runner = fixture.runner } // Same runner, deliberately no history.
        else {
            let engine = replacement == 3 ? Engine() : fixture.engine
            let store: ConversationStore
            let conversation: UUID
            if replacement == 3 {
                let opened = try ConversationFixtures.open(ConversationFixtures.service(fixture.directory), engine.documentId())
                store = opened.0
                conversation = try store.createConversation(title: "Different document")
            } else {
                store = fixture.store
                if replacement == 2 { conversation = try store.createConversation(title: "Different chat") }
                else { conversation = fixture.conversation }
            }
            runner = AgentRunner(documentID: engine.documentId(), host: engine, coordinator: fixture.coordinator,
                                 store: store, conversationID: conversation)
            ConversationFixtureScope.current?.track(runner, coordinator: fixture.coordinator)
        }
        let (_, summary) = try await Self.begin(runner, goal: Self.continued, history: replacement == 0 ? nil : history)
        let window = try #require(seen.withLock { $0.first })
        #expect(!window.contains("layer_tree_list"))
        #expect(Array(window.dropFirst(5)) == ["layer_blend_list", "view_extent_get"])
        #expect(summary.stage == .failed && summary.toolCompletions.isEmpty)
    }

    @Test func actualClarificationCannotReuseReadEvidenceFromTheEarlierGoalEpoch() async throws {
        let fixture = try await Self.harness([
            Self.read(), FakeTurn(steps: [.text(Self.answer)]),
            Self.read(),
            FakeTurn(steps: [.toolCall(name: "ask_user", argumentsJSON: #"{"question":"Which current facts should I report?"}"#)]),
            FakeTurn(steps: [.text(Self.answer)]), FakeTurn(steps: [.text(Self.answer)]),
        ])
        _ = try await Self.begin(fixture.runner, goal: Self.fresh)
        let history = try #require(try await fixture.runner.continuationTranscript())
        let waiting = fixture.runner.subscribe()
        let run = try await fixture.runner.start(goal: Self.continued, profile: AgentRunnerTests.profile,
                                                 limits: Self.limits, history: history)
        _ = try await AgentRunnerTests.wait(waiting) { if case .question = $0.value { true } else { false } }
        let terminal = fixture.runner.subscribe()
        try await fixture.runner.answer("Report their current names.")
        let (summary, _) = try await AgentRunnerTests.ended(terminal)
        #expect(summary.stage == .failed && summary.finishSummary == nil)
        #expect(summary.toolCompletions.map(\.operationID) == ["layer.tree.list"])
        #expect(summary.toolCompletions.first?.key.runID == run)
        #expect(summary.message.contains("No substantive current-revision read"))
        #expect(fixture.store.effects(runID: run).isEmpty)
    }

    @Test(arguments: ["Read view_extent_get.", "Read the current extent.", "Read style_simple_get."])
    func aCurrentExplicitRequestTakesPrecedenceOverTheEarlierLayerRead(goal: String) async throws {
        let freshWindows = Locked<[[Transcript.ToolDefinition]]>([])
        let control = try await Self.harness([
            FakeTurn(steps: [.observeRequest { request in freshWindows.withLock { $0.append(request.enabledToolDefinitions) } },
                .text("Only inspecting routing; no read was performed.")]),
            FakeTurn(steps: [.text("No read was performed.")]),
        ])
        let (_, freshSummary) = try await Self.begin(control.runner, goal: goal)
        let seen = Locked<[[Transcript.ToolDefinition]]>([])
        let fixture = try await Self.harness([
            Self.read(), FakeTurn(steps: [.text(Self.answer)]),
            FakeTurn(steps: [.observeRequest { request in seen.withLock { $0.append(request.enabledToolDefinitions) } },
                .text("Only inspecting routing; no new read was performed.")]),
            FakeTurn(steps: [.text("No new read was performed.")]),
        ])
        _ = try await Self.begin(fixture.runner, goal: Self.fresh)
        let history = try #require(try await fixture.runner.continuationTranscript())
        let (_, summary) = try await Self.begin(fixture.runner, goal: goal, history: history)
        let freshWindow = try #require(freshWindows.withLock { $0.first })
        let continuedWindow = try #require(seen.withLock { $0.first })
        #expect(continuedWindow == freshWindow,
                "Prior-read fallback cannot alter the actual SDK window of the same explicit current request")
        let first = try #require(continuedWindow.dropFirst(5).first?.name)
        if goal.contains("style") {
            // Existing style hint reaches document_data first in phase enum
            // order. This fixture preserves that known gap, not style-read success.
            #expect(first == "layer_style_set")
        } else { #expect(first == "view_extent_get") }
        #expect(freshSummary.stage == .failed && freshSummary.toolCompletions.isEmpty)
        #expect(summary.stage == .failed && summary.toolCompletions.isEmpty)
    }

    @Test func explicitCallerPhaseAndPendingPhaseControlsRemainStrongerThanHistory() async throws {
        let seen = Locked<[[String]]>([])
        let fixture = try await Self.harness([
            Self.read(), FakeTurn(steps: [.text(Self.answer)]),
            FakeTurn(steps: [.observeRequest { request in seen.withLock { $0.append(request.enabledToolDefinitions.map(\.name)) } },
                .toolCall(name: "switch_phase", argumentsJSON: #"{"phase":"document_data","reason":"Read view_extent_get"}"#)]),
            FakeTurn(steps: [.observeRequest { request in seen.withLock { $0.append(request.enabledToolDefinitions.map(\.name)) } },
                .toolCall(name: "finish", argumentsJSON: #"{"summary":"Only routing was tested; no new read was performed.","outcome":"blocked"}"#)]),
        ])
        _ = try await Self.begin(fixture.runner, goal: Self.fresh)
        let history = try #require(try await fixture.runner.continuationTranscript())
        let (_, summary) = try await Self.begin(fixture.runner, goal: Self.continued, history: history, phase: .styleLabels)
        let windows = seen.withLock { $0 }
        #expect(windows.count == 2 && !windows[0].contains("layer_tree_list"))
        #expect(windows[1].dropFirst(5).first == "view_extent_get")
        #expect(summary.stage == .failed && summary.toolCompletions.isEmpty)
    }

    let priorRun = UUID()
    func call(_ index: Int, _ operation: String, outcome: Outcome = .success(revision: 1, result: .null, summary: "Actual fixture result"),
              arguments: JSONValue = .object([:])) -> AgentToolCompletion {
        AgentToolCompletion(key: OperationKey(runID: priorRun, index: index), operationID: operation,
                            arguments: arguments, expectedRevision: nil, outcome: outcome)
    }
    func summary(_ calls: [AgentToolCompletion], stage: AgentRunStage = .completed, inFlight: Bool = false) -> AgentRunSummary {
        AgentRunSummary(goal: "Earlier request", stage: stage, toolCompletions: calls,
                        message: "Mechanism fixture", finalRevision: 1, hasInFlightEffect: inFlight)
    }

    @Test func onlyTheTwoMostRecentDistinctEligibleSuccessfulReadsBecomeOperationNames() throws {
        let manifest = try CapabilityManifest.load(from: Engine())
        let calls = [call(1, "layer.tree.list"), call(2, "view.extent.get"), call(3, "style.simple.get"),
                     call(4, "layer.tree.list"), call(5, "layer.tree.list")]
        #expect(InspectionRoutingFallback.operationIDs(from: summary(calls), manifest: manifest) == ["layer.tree.list", "style.simple.get"])
        let laterFailure = call(5, "layer.tree.list", outcome: .failed(message: "Later actual failure"))
        #expect(InspectionRoutingFallback.operationIDs(from: summary([calls[0], calls[4], laterFailure]), manifest: manifest) == ["layer.tree.list"],
                "An older successful distinct key is still a read, while a failed replay cannot revive its own earlier success")
        #expect(InspectionRoutingFallback.operationIDs(from: summary([calls[4], laterFailure]), manifest: manifest).isEmpty)
        for stage in [AgentRunStage.failed, .cancelled, .interrupted, .waitingForInput] {
            #expect(InspectionRoutingFallback.operationIDs(from: summary(calls, stage: stage), manifest: manifest).isEmpty)
        }
        #expect(InspectionRoutingFallback.operationIDs(from: summary(calls, inFlight: true), manifest: manifest).isEmpty)
    }

    @Test func failedSchemaControlActionUnknownAndWrappedOutcomesCannotSeedTheFallback() throws {
        let manifest = try CapabilityManifest.load(from: Engine())
        let excluded = [
            call(1, "layer.tree.list", outcome: .failed(message: "Actual failure")),
            call(2, "layer.tree.list", outcome: .denied(reasonCode: "policy", scope: "layer.tree.list")),
            call(3, "layer.tree.list", outcome: .cancelled(jobID: nil)),
            call(4, "layer.tree.list", outcome: .unchanged(revision: 1)),
            call(12, "layer.tree.list", outcome: .validationError([])),
            call(13, "layer.tree.list", outcome: .staleRevision(expected: 1, actual: 2)),
            call(14, "layer.tree.list", outcome: .needsInput(field: "layer", question: "Which layer?")),
            call(15, "layer.tree.list", outcome: .unavailable(state: "unavailable", owner: nil, milestone: nil)),
            call(5, "capability.registry.list"), call(6, "capability.registry.describe"),
            call(7, "host.selection.get"), call(8, "model.profile.get"),
            call(9, "layer.name.set"), call(10, "unknown.operation"),
            call(11, "capability.registry.run", arguments: .object(["id": .string("layer.tree.list"), "arguments": .object([:])])),
        ]
        #expect(InspectionRoutingFallback.operationIDs(from: summary(excluded), manifest: manifest).isEmpty)
        #expect(InspectionRoutingFallback.operationIDs(from: nil, manifest: manifest).isEmpty)
        // Read completion still interprets an actual successful wrapped read;
        // routing's stricter no-control rule does not weaken/change that guard.
        let wrapped = try #require(excluded.last)
        #expect(ReadAnswerCompletion.successfulSubstantiveInspection(wrapped, manifest: manifest)?.id == "layer.tree.list")
    }

    @Test func currentScopeAndExplicitRoutingAreRecheckedBeforeAnyFallbackPresentation() throws {
        let engine = Engine()
        let full = try CapabilityManifest.load(from: engine)
        let preview = try CapabilityManifest(json: AgentCapabilityScope.interactivePreview.filteredManifestJSON(engine.capabilitiesJson()))
        let terrain = summary([call(1, "terrain.pipeline.get")])
        #expect(InspectionRoutingFallback.operationIDs(from: terrain, manifest: full) == ["terrain.pipeline.get"])
        #expect(InspectionRoutingFallback.operationIDs(from: terrain, manifest: preview).isEmpty)
        let bridge = try ToolBridge(invoker: engine, runID: UUID())
        #expect(bridge.router.explicitPhases(for: Self.continued).isEmpty)
        #expect(bridge.router.initialPhase(for: RoutingRequest(text: Self.continued, previousPhase: .styleLabels)) == .styleLabels)
        #expect(bridge.router.initialPhase(for: RoutingRequest(text: "Read view_extent_get", previousPhase: .styleLabels)) == .documentData)
        let priority = bridge.router.ranking.domainTools(for: .documentData,
            request: RoutingRequest(text: "Read view_extent_get", requestedOperationIDs: ["projection.crs.get"],
                                    fallbackInspectionIDs: ["layer.tree.list"]), limit: 2).map(\.name)
        #expect(priority == ["projection_crs_get", "view_extent_get"])
        let hinted = bridge.router.ranking.domainTools(for: .documentData,
            request: RoutingRequest(text: "Set opacity", fallbackInspectionIDs: ["layer.tree.list"]), limit: 2).map(\.name)
        #expect(hinted == ["layer_opacity_set", "layer_tree_list"])
        let bare = bridge.router.ranking.domainTools(for: .documentData, request: RoutingRequest(text: Self.continued), limit: 2).map(\.name)
        let action = bridge.router.ranking.domainTools(for: .documentData,
            request: RoutingRequest(text: Self.continued, fallbackInspectionIDs: ["data.file.import"]), limit: 2).map(\.name)
        #expect(bare == ["layer_blend_list", "view_extent_get"] && action == bare)
        #expect(engine.revision() == 0 && !engine.canUndo())
    }
}
