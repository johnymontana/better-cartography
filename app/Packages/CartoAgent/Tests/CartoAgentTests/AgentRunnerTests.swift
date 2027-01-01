// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import FoundationModels
import Synchronization
import Testing
@testable import CartoAgent

// Schema catalogs are synchronous/CPU intensive; one fixture at a time avoids
// starving the other suites' cooperative cancellation tests. The two-document test
// still runs both documents through their own runners.
@Suite(ConversationFixtureLifetime(), .timeLimit(.minutes(1)), .serialized)
struct AgentRunnerTests {
    static let profile = ModelProfile(id: "fake", name: "Protocol fake", text: Fixtures.textIdentity.reference, vision: nil)

    struct Harness {
        let directory: TemporaryDirectory
        let host: RunnerHost
        let store: ConversationStore
        let coordinator: ResourceCoordinator
        let runner: AgentRunner
        let provider: FakeModelProvider
    }

    static func harness(_ script: [FakeTurn], outcomes: [String: [Outcome]] = [:], manifestGate: RunnerManifestGate? = nil,
                        bindingGate: RunnerManifestGate? = nil,
                        capabilityScope: AgentCapabilityScope = .full,
                        boundInvocationHook: (@Sendable (Engine) throws -> Void)? = nil) async throws -> Harness {
        let directory = try TemporaryDirectory()
        let host = RunnerHost(outcomes: outcomes, manifestGate: manifestGate, bindingGate: bindingGate, boundInvocationHook: boundInvocationHook)
        let (store, _) = try ConversationFixtures.open(ConversationFixtures.service(directory), host.documentID())
        let conversation = try store.createConversation(title: "Protocol runner")
        let coordinator = ResourceCoordinator(profile: .higher, pressure: FakeMemoryPressureSource(), thermal: FakeThermalStateSource())
        let provider = Fixtures.textProvider(script)
        await coordinator.register(provider, role: .text)
        let runner = AgentRunner(documentID: host.documentID(), host: host, coordinator: coordinator,
                                 store: store, conversationID: conversation, capabilityScope: capabilityScope)
        ConversationFixtureScope.current?.track(runner, coordinator: coordinator)
        return Harness(directory: directory, host: host, store: store, coordinator: coordinator, runner: runner, provider: provider)
    }

    static func ended(_ stream: AsyncStream<AgentRunEvent>) async throws -> (AgentRunSummary, [AgentRunEvent]) {
        var events: [AgentRunEvent] = []
        for await event in stream {
            events.append(event)
            if case .ended(let summary) = event.value { return (summary, events) }
        }
        throw AgentRunnerError.noRun
    }

    @Test func aRealDynamicProfileRunsTheBridgeAndCorrelatesVerifiedCalls() async throws {
        let fixture = try await Self.harness([
            FakeTurn(steps: [.toolCall(name: "layer_tree_list", argumentsJSON: "{}")]),
            FakeTurn(steps: [.text("There are no layers.")]),
        ])
        let stream = fixture.runner.subscribe()
        let id = try await fixture.runner.start(goal: "List the layers", profile: Self.profile)
        let (summary, events) = try await Self.ended(stream)
        #expect(summary.stage == .completed)
        #expect(summary.toolCompletions.count == 1)
        #expect(summary.toolCompletions.first?.key == OperationKey(runID: id, index: 1))
        #expect(summary.toolCompletions.first?.outcome.tag == "success")
        #expect(events.allSatisfy { $0.runID == id && $0.documentID == fixture.host.documentID() })
        #expect(events.contains { if case .correlated(let call, let key) = $0.value {
            call == "fake-call-0-0" && key == OperationKey(runID: id, index: 1)
        } else { false } })
        #expect(fixture.store.run(id)?.model.runtime == "fake")
        #expect(fixture.store.run(id)?.state == .completed)
        #expect(fixture.host.manifestReads == 1)
        #expect((await fixture.coordinator.snapshot()).leases.isEmpty)
        #expect((await fixture.coordinator.snapshot()).reservations.filter { if case .kvCache = $0.request.kind { true } else { false } }.isEmpty)
    }

    @Test func broadHumanGoalKeepsProposalRouteAcrossActualSDKPhaseSwitch() async throws {
        let fixture = try await Self.harness([
            FakeTurn(steps: [.toolCall(name: "switch_phase", argumentsJSON: #"{"phase":"style_labels","reason":"Set the stroke width to 2"}"#)]),
            FakeTurn(steps: [.toolCall(name: "layer_tree_list", argumentsJSON: "{}")]),
            FakeTurn(steps: [.toolCall(name: "finish", argumentsJSON: #"{"summary":"Inspected only; a proposal has not been prepared.","outcome":"blocked"}"#)]),
        ])
        let stream = fixture.runner.subscribe()
        _ = try await fixture.runner.start(goal: "Make this map easier to read", profile: Self.profile)
        let (summary, _) = try await Self.ended(stream)
        #expect(summary.toolCompletions.map(\.operationID) == ["layer.tree.list"])
        #expect(summary.completion == .blocked)
        #expect(fixture.host.calls.allSatisfy { $0.operationID == "layer.tree.list" })
        #expect(fixture.host.currentRevision() == 0)
    }

    @Test func initialGoalRoutingPresentsSimpleStyleToolsInThePreview() async throws {
        // This checks actual SDK/tool routing, with an explicitly scripted outcome;
        // native style/Undo/save qualification is the separate #45/#504 test.
        let fixture = try await Self.harness([
            FakeTurn(steps: [.toolCall(name: "style_simple_set", argumentsJSON: #"{"layer_id":"layer","width":2}"#)]),
            FakeTurn(steps: [.text("Continue from the recorded scripted outcome.")]),
        ], outcomes: ["style.simple.set": [.success(revision: 1, result: .null, summary: "Scripted routing result")]],
           capabilityScope: .interactivePreview)
        let stream = fixture.runner.subscribe()
        _ = try await fixture.runner.start(goal: "Make the river stroke thinner", profile: Self.profile)
        let (summary, _) = try await Self.ended(stream)
        #expect(summary.toolCompletions.map(\.operationID) == ["style.simple.set"])
        #expect(summary.toolCompletions.first?.outcome.tag == "success")
        #expect(fixture.host.calls.map(\.operationID) == ["style.simple.set"])
    }

    @Test func revisedStyleGoalRoutesTheNextSDKTurnWithoutExpandingScope() async throws {
        let fixture = try await Self.harness([
            FakeTurn(steps: [.toolCall(name: "ask_user", argumentsJSON: #"{"question":"Which layer should I inspect?","options":[]}"#)]),
            FakeTurn(steps: [.toolCall(name: "style_simple_set", argumentsJSON: #"{"layer_id":"layer","width":2}"#)]),
            FakeTurn(steps: [.text("Continue from the recorded scripted style outcome.")]),
        ], outcomes: ["style.simple.set": [.success(revision: 1, result: .null, summary: "Scripted routing result")]],
           capabilityScope: .interactivePreview)
        let waiting = fixture.runner.subscribe()
        let first = try await fixture.runner.start(goal: "Inspect the document layers", profile: Self.profile)
        _ = try await Self.wait(waiting) { if case .question = $0.value { true } else { false } }
        let revised = fixture.runner.subscribe()
        try await fixture.runner.steer(goal: "Make the river stroke thinner")
        for await event in revised {
            guard event.runID != first, case .ended(let summary) = event.value else { continue }
            #expect(summary.toolCompletions.map(\.operationID) == ["style.simple.set"])
            #expect(fixture.host.calls.map(\.operationID) == ["style.simple.set"])
            #expect(fixture.host.createdBindings.count == 2)
            return
        }
        Issue.record("The revised SDK run must finish")
    }

    @Test func aNewChatCannotSkipAnotherConversationsUnresolvedEffect() async throws {
        let fixture = try await Self.harness([FakeTurn(steps:[.text("Must not infer past unknown effects.")])],
            capabilityScope:.interactivePreview)
        let older = try fixture.store.createConversation(title:"Earlier conversation")
        let run = try fixture.store.beginRun(conversationID:older,model:Fixtures.textIdentity,goal:"Earlier native effect",baseRevision:0)
        let key = OperationKey(runID:run,index:1)
        try fixture.store.setEffect(key,status:.unknown,jobID:nil,revisionBefore:0,revisionAfter:nil,
            flags:[EffectFlag.requiresInspection],capabilityID:"document.package.save")
        try fixture.store.endRun(run,state:.interrupted,finalRevision:0,transcript:nil)
        #expect(try fixture.store.documentHasUnresolvedEffects())
        do {
            _ = try await fixture.runner.start(goal:"Inspect from a fresh chat",profile:Self.profile)
            Issue.record("A new chat must not skip document-wide inspection")
        } catch {
            #expect(error as? AgentRunnerError == .recoveryRequiresInspection)
        }
        #expect(fixture.host.createdBindings.isEmpty)
        #expect(fixture.provider.model.turnsPlayed == 0)
        #expect(fixture.host.calls.isEmpty)
        #expect(fixture.store.effects(runID:run).first?.status == .unknown)
        #expect(await fixture.runner.stage == .failed)
        // Represent a separately verified/manual resolution, never automatic retry.
        try fixture.store.setEffect(key,status:.failed,jobID:nil,revisionBefore:0,revisionAfter:nil,
            flags:[],capabilityID:"document.package.save")
        #expect(try !fixture.store.documentHasUnresolvedEffects())
    }

    @Test func documentWideEffectExistenceCoversPreparedAndInspectionFlagsAndThrowsClosed() async throws {
        let fixture = try await Self.harness([])
        let conversation = try fixture.store.createConversation(title:"Other chat")
        let run = try fixture.store.beginRun(conversationID:conversation,model:Fixtures.textIdentity,goal:nil,baseRevision:0)
        let key = OperationKey(runID:run,index:1)
        try fixture.store.setEffect(key,status:.prepared,jobID:nil,revisionBefore:0,revisionAfter:nil,
            flags:[],capabilityID:"style.simple.set")
        #expect(try fixture.store.documentHasUnresolvedEffects())
        try fixture.store.setEffect(key,status:.committed,jobID:nil,revisionBefore:0,revisionAfter:1,
            flags:[EffectFlag.requiresInspection],capabilityID:"style.simple.set")
        #expect(try fixture.store.documentHasUnresolvedEffects())
        try fixture.store.setEffect(key,status:.committed,jobID:nil,revisionBefore:0,revisionAfter:1,
            flags:["requiresInspectionSuffix"],capabilityID:"style.simple.set")
        #expect(try !fixture.store.documentHasUnresolvedEffects(),"Match actual flags, not a substring")
        fixture.store.close()
        #expect(throws:ConversationStoreError.self) { try fixture.store.documentHasUnresolvedEffects() }
    }

    @Test func retainedFactsInAnotherChatMintAnActualInspectionOnlyControl() async throws {
        let fixture = try await Self.harness([
            FakeTurn(steps:[.toolCall(name:"ask_user",argumentsJSON:#"{"question":"What should I inspect?","options":[]}"#)]),
        ],capabilityScope:.interactivePreview)
        let other = try fixture.store.createConversation(title:"Earlier confirmed preferences")
        let userEvent = try fixture.store.record(ConversationEvent(conversationID:other,kind:.userPrompt,
            text:"Keep my existing palette."))
        _ = try fixture.store.setConstraint(conversationID:other,text:"Keep my existing palette.",sourceEventID:userEvent)
        #expect(try JSONValue.parse(fixture.host.engine.contextSnapshotJson())["constraints"] == .array([]),
            "Do not silently restore durable facts as engine authority")
        let stream = fixture.runner.subscribe()
        _ = try await fixture.runner.start(goal:"Inspect this map",profile:Self.profile)
        var selected = false
        for await event in stream {
            if case .capabilityScopeSelected(let name,let retained) = event.value {
                selected = retained && name == "Read-only Interactive Agent Preview"
            }
            if case .question = event.value { break }
        }
        #expect(selected)
        let invoker = try #require(fixture.host.createdBindings.last)
        let hidden = Outcome.decode(try invoker.invoke(operationID:"layer.opacity.set",
            argumentsJSON:JSONValue.object(["layer_id":.string(UUID().uuidString.lowercased()),"opacity":.number(0.4)]).jsonText,
            expectedRevision:0,idempotencyKey:"actual-narrowed-control"))
        #expect(hidden == .unavailable(state:"outside-interactive-preview",owner:nil,milestone:"M3.1 Full Agent"))
        #expect(fixture.host.engine.revision() == 0)
        #expect(try JSONValue.parse(fixture.host.engine.contextSnapshotJson())["constraints"] == .array([]))
        fixture.runner.stop()
    }

    @Test func replacementAtTheSameRevisionAfterPreflightCannotRetargetTheEngineCall() async throws {
        let fixture = try await Self.harness([
            FakeTurn(steps: [.toolCall(name: "projection_crs_set", argumentsJSON: #"{"crs":"EPSG:4326"}"#)]),
            FakeTurn(steps: [.text("Must not turn a refused call into a completed edit.")]),
        ], boundInvocationHook: { engine in try engine.newProject(name: "Same revision replacement") })
        let original = fixture.host.documentID()
        let stream = fixture.runner.subscribe()
        _ = try await fixture.runner.start(goal: "Set the map CRS", profile: Self.profile)
        let (summary, events) = try await Self.ended(stream)
        #expect(fixture.host.documentID() != original)
        #expect(fixture.host.engine.revision() == 0)
        #expect(fixture.host.engine.crs() != "EPSG:4326")
        #expect(!fixture.host.engine.canUndo())
        #expect(fixture.host.engine.pendingApprovalsJson() == "[]")
        #expect(summary.toolCompletions.first?.outcome == .denied(reasonCode: "host.document_closed_or_replaced", scope: "projection.crs.set"))
        #expect(events.allSatisfy { $0.documentID == original })
        #expect(summary.stage != .completed)
    }

    @Test func stopDuringTheFirstManifestReadRevokesPreparationBeforeInference() async throws {
        let gate = RunnerManifestGate()
        defer { gate.release() }
        let fixture = try await Self.harness([
            FakeTurn(steps: [.toolCall(name: "layer_tree_list", argumentsJSON: "{}")]),
            FakeTurn(steps: [.text("Must never run.")]),
        ], manifestGate: gate)
        let stream = fixture.runner.subscribe()
        let starting = Task { try await fixture.runner.start(goal: "List layers", profile: Self.profile) }
        ConversationFixtureScope.current?.settle(starting)
        await gate.entered.wait()
        // The first manifest read is still blocked. Stop must revoke admission now;
        // releasing that host read later cannot resurrect the prepared run.
        fixture.runner.stop()
        #expect(fixture.host.calls.isEmpty)
        #expect(fixture.provider.model.turnsPlayed == 0)
        try #require(await fixture.runner.stage == .cancelling)
        var iterator = stream.makeAsyncIterator()
        var preparationEvents: [AgentRunEvent] = []
        while let event = await iterator.next() {
            preparationEvents.append(event)
            if case .stage(.cancelling) = event.value { break }
        }
        #expect(preparationEvents.contains { if case .stage(.cancelling) = $0.value { true } else { false } })
        #expect(!preparationEvents.contains { if case .ended = $0.value { true } else { false } })
        gate.release()
        let id = try await starting.value
        let (summary, events) = try await Self.ended(stream)
        #expect(summary.stage == .cancelled)
        #expect(summary.toolCompletions.isEmpty && !summary.hasInFlightEffect)
        #expect(fixture.provider.model.turnsPlayed == 0)
        #expect(fixture.host.calls.isEmpty)
        #expect(fixture.host.manifestReads == 1)
        #expect(fixture.store.run(id)?.state == .cancelled)
        #expect((preparationEvents + events).filter { if case .stage(.cancelling) = $0.value { true } else { false } }.count == 1)
        #expect(events.filter { if case .ended = $0.value { true } else { false } }.count == 1)
        #expect(!events.contains { if case .model = $0.value { true } else { false } })
        #expect(await fixture.runner.stage == .cancelled)
        // Reopened history keeps the turn (#540): the prompt precedes a run.ended
        // that carries the Stopped status, and nothing was inferred.
        let record = try #require(fixture.store.run(id))
        let stored = fixture.store.recentEvents(conversationID: record.conversationID).filter { $0.runID == id }
        let prompt = try #require(stored.firstIndex { $0.kind == .userPrompt })
        let ended = try #require(stored.firstIndex { $0.kind == .runEnded })
        #expect(stored[prompt].text == "List layers")
        #expect(prompt < ended)
        #expect(stored[ended].text?.hasPrefix("Stopped") == true, "\(stored[ended].text ?? "nil")")
        #expect(stored[ended].text?.contains("before inference") == true)
    }

    @Test func stoppedPreparationPersistsThePromptBeforeAnyManifestRead() async throws {
        let gate = RunnerManifestGate()
        defer { gate.release() }
        let fixture = try await Self.harness([FakeTurn(steps: [.text("Must never run.")])], manifestGate: gate)
        let stream = fixture.runner.subscribe()
        let starting = Task { try await fixture.runner.start(goal: "List layers", profile: Self.profile) }
        ConversationFixtureScope.current?.settle(starting)
        await gate.entered.wait()
        // The first manifest read is still blocked, yet the prompt is already durable.
        let conversation = try #require(fixture.store.conversations().first?.id)
        let run = try #require(fixture.store.runs(conversationID: conversation).last)
        let early = fixture.store.recentEvents(conversationID: conversation).filter { $0.runID == run.id }
        #expect(early.contains { $0.kind == .userPrompt && $0.text == "List layers" })
        #expect(!early.contains { $0.kind == .runEnded })
        fixture.runner.stop()
        gate.release()
        let id = try await starting.value
        #expect(id == run.id)
        let (summary, _) = try await Self.ended(stream)
        #expect(summary.stage == .cancelled)
        #expect(summary.message.contains("before inference; no map or file changes were made."))
        #expect(fixture.store.recentEvents(conversationID: conversation).last(where: {
            $0.runID == id && $0.kind == .runEnded
        })?.text == summary.message)
        #expect(fixture.store.run(id)?.state == .cancelled)
        let prompts = fixture.store.recentEvents(conversationID: conversation).filter { $0.runID == id && $0.kind == .userPrompt }
        #expect(prompts.count == 1)
        #expect(fixture.provider.model.turnsPlayed == 0)
    }

    @Test func stopDuringTheActualRunBindingFactoryRevokesItsLateControlBeforeInference() async throws {
        let gate = RunnerManifestGate()
        defer { gate.release() }
        let fixture = try await Self.harness([FakeTurn(steps: [.toolCall(name: "projection_crs_set", argumentsJSON: #"{"crs":"EPSG:3857"}"#)])], bindingGate: gate)
        let starting = Task { [runner = fixture.runner] in try await runner.start(goal: "Set CRS", profile: Self.profile) }
        ConversationFixtureScope.current?.settle(starting)
        await gate.entered.wait()
        fixture.runner.stop()
        #expect(await fixture.runner.stage == .cancelling)
        #expect(fixture.host.manifestReads == 0)
        #expect(fixture.provider.model.turnsPlayed == 0)
        gate.release()
        await #expect(throws: CancellationError.self) { _ = try await starting.value }
        let binding = try #require(fixture.host.createdBindings.first)
        #expect(binding.isStopped)
        #expect(fixture.host.engine.revision() == 0 && !fixture.host.engine.canUndo())
        #expect(fixture.host.engine.pendingApprovalsJson() == "[]")
        #expect(fixture.host.calls.isEmpty && fixture.provider.model.turnsPlayed == 0)
        #expect(await fixture.runner.stage == .cancelled)
    }

    @Test func failureToPersistTheRunRevokesTheAlreadyMintedHostControl() async throws {
        let gate = RunnerManifestGate()
        defer { gate.release() }
        let fixture = try await Self.harness([FakeTurn(steps: [.text("Must not infer without a persisted run.")])], bindingGate: gate)
        let starting = Task { [runner = fixture.runner] in try await runner.start(goal: "Inspect the map", profile: Self.profile) }
        ConversationFixtureScope.current?.settle(starting)
        await gate.entered.wait()
        let binding = try #require(fixture.host.createdBindings.first)
        #expect(!binding.isStopped)
        // The document-wide checks already passed; the real control is minted,
        // but store.beginRun has not run. Fail exactly that persistence step.
        fixture.store.close()
        gate.release()
        await #expect(throws: ConversationStoreError.self) { _ = try await starting.value }
        #expect(binding.isStopped)
        #expect(fixture.host.calls.isEmpty && fixture.provider.model.turnsPlayed == 0)
        #expect(fixture.host.engine.revision() == 0 && !fixture.host.engine.canUndo())
        #expect(fixture.host.engine.pendingApprovalsJson() == "[]")
        #expect(await fixture.runner.stage == .failed)
    }

    @Test func trustedConstraintsRequireTheLatestActualPromptOfTheCurrentRun() async throws {
        let fixture = try await Self.harness([
            FakeTurn(steps: [.toolCall(name: "ask_user", argumentsJSON: #"{"question":"State a constraint.","options":[]}"#)]),
            FakeTurn(steps: [.toolCall(name: "ask_user", argumentsJSON: #"{"question":"State the next constraint.","options":[]}"#)]),
        ])
        let events = fixture.runner.subscribe()
        let id = try await fixture.runner.start(goal: "Keep my manual labels", profile: Self.profile)
        _ = try await Self.wait(events) { if case .question = $0.value { true } else { false } }
        let first = try #require(await fixture.runner.currentUserEventID)
        let record = try #require(fixture.store.run(id))
        let durable = try #require(fixture.store.events(conversationID: record.conversationID).first { $0.id == first })
        #expect(durable.kind == .userPrompt && durable.runID == id)
        func arguments(_ event: Int64) -> JSONValue {
            .object(["record": .object([
                "id": .string(""), "kind": .string("preserve_manual_labels"), "text": .string("Keep my manual labels"), "value": .null,
                "scope": .object(["document_id": .string(fixture.host.documentID()), "layer_ids": .array([]), "region": .null, "stale_layer_ids": .array([])]),
                "provenance": .object(["source": .string("user_explicit"), "event_id": .integer(event), "stated_at_revision": .integer(0)]),
                "lifetime": .object(["kind": .string("document"), "expires_at_revision": .null]), "active": .bool(true)
            ])])
        }
        let committed = try await fixture.runner.dispatchTrusted(operationID: "agent.constraint.add", arguments: arguments(first),
                                                                 authorization: .userConstraint(userEventID: first))
        #expect(committed.outcome.tag == "success")
        let nextQuestion = fixture.runner.subscribe()
        try await fixture.runner.answer("Keep them locked for this work too")
        _ = try await Self.wait(nextQuestion) { if case .question = $0.value { true } else { false } }
        let second = try #require(await fixture.runner.currentUserEventID)
        #expect(second > first)
        await #expect(throws: ProviderError.self) {
            _ = try await fixture.runner.dispatchTrusted(operationID: "agent.constraint.add", arguments: arguments(first),
                                                         authorization: .userConstraint(userEventID: first))
        }
        let constraints = try fixture.host.engine.invoke(operationId: "agent.constraint.list", argumentsJson: "{}",
                                                         expectedRevision: nil, idempotencyKey: nil)
        #expect(constraints.contains("Keep my manual labels"))
        let terminal = fixture.runner.subscribe()
        fixture.runner.stop()
        _ = try await Self.ended(terminal)
        #expect(await fixture.runner.currentUserEventID == nil)
    }

    @Test func aFailedToolCannotBecomeSuccessBecauseTheModelSaysDone() async throws {
        let fixture = try await Self.harness([
            FakeTurn(steps: [.toolCall(name: "layer_tree_list", argumentsJSON: "{}")]),
            FakeTurn(steps: [.text("Done successfully.")]),
        ], outcomes: ["layer.tree.list": [.failed(message: "inspection failed")]])
        let stream = fixture.runner.subscribe()
        let id = try await fixture.runner.start(goal: "List layers", profile: Self.profile)
        let (summary, _) = try await Self.ended(stream)
        #expect(summary.stage == .failed)
        #expect(summary.toolCompletions.map(\.outcome) == [.failed(message: "inspection failed")])
        #expect(!summary.message.contains("Done successfully"))
        // Reopened Chat labels this turn Failed from run.ended; its text must be recorded.
        let record = try #require(fixture.store.run(id))
        #expect(record.state == .failed)
        let ended = try #require(fixture.store.recentEvents(conversationID: record.conversationID)
            .last { $0.runID == id && $0.kind == .runEnded })
        #expect(ended.text?.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty == false)
    }

    @Test(arguments: [CompletionKind.done, .blocked, .refused])
    func typedSDKFinishDispositionDoesNotOverrideActualFailedEvidence(disposition: CompletionKind) async throws {
        let fixture = try await Self.harness([
            FakeTurn(steps: [.toolCall(name: "layer_tree_list", argumentsJSON: "{}")]),
            FakeTurn(steps: [.toolCall(name: "finish", argumentsJSON: JSONValue.object([
                "summary": .string("A model declaration."), "outcome": .string(disposition.rawValue)
            ]).jsonText)]),
        ], outcomes: ["layer.tree.list": [.failed(message: "Actual read failed")]])
        let stream = fixture.runner.subscribe()
        _ = try await fixture.runner.start(goal: "List layers", profile: Self.profile)
        let (summary, events) = try await Self.ended(stream)
        #expect(summary.stage == .failed)
        #expect(summary.completion == disposition)
        #expect(summary.finishSummary == nil, "A model finish must not override unsuccessful tool evidence")
        #expect(summary.toolCompletions.map(\.outcome.tag) == ["failed"])
        #expect(summary.toolCalls == 2)
        #expect(events.contains { if case .generationStarted = $0.value { true } else { false } })
    }

    @Test func theCallBudgetCountsActualSDKToolProposalsAndStopsBeforeTheNextInvoke() async throws {
        let fixture = try await Self.harness([
            FakeTurn(steps: [.toolCall(name: "layer_tree_list", argumentsJSON: "{}")]),
            FakeTurn(steps: [.toolCall(name: "layer_tree_list", argumentsJSON: "{}")]),
            FakeTurn(steps: [.text("unreachable")]),
        ])
        let stream = fixture.runner.subscribe()
        _ = try await fixture.runner.start(goal: "List layers", profile: Self.profile, limits: AgentRunLimits(toolCalls: 1))
        let (summary, _) = try await Self.ended(stream)
        #expect(summary.stage == .failed)
        #expect(fixture.host.calls.filter { $0.operationID == "layer.tree.list" }.count == 1)
        #expect(summary.message.contains("budget") || summary.message.contains("provider"))
    }

    @Test func aQuestionPausesWithoutExecutingTheModelsNextActionAndCanBeAnswered() async throws {
        let fixture = try await Self.harness([
            FakeTurn(steps: [.toolCall(name: "ask_user", argumentsJSON: #"{"question":"Which layer?","field":"layer_id","options":[]}"#)]),
            FakeTurn(steps: [.toolCall(name: "layer_tree_list", argumentsJSON: "{}")]),
            FakeTurn(steps: [.text("Thank you.")]),
        ])
        let stream = fixture.runner.subscribe()
        let id = try await fixture.runner.start(goal: "Choose a layer", profile: Self.profile)
        for await event in stream {
            if case .question = event.value { break }
        }
        #expect(await fixture.runner.stage == .waitingForInput)
        #expect(fixture.host.calls.isEmpty)
        #expect(fixture.store.openQuestions(conversationID: try #require(fixture.store.run(id)).conversationID).count == 1)
        let resumed = fixture.runner.subscribe()
        try await fixture.runner.answer("Use Countries.")
        let (summary, _) = try await Self.ended(resumed)
        #expect(summary.stage == .completed)
        #expect(fixture.host.calls.map(\.operationID) == ["layer.tree.list"])
        #expect(fixture.store.run(id)?.transcript?.contains { if case .toolOutput(let output) = $0 { output.toolName == "ask_user" } else { false } } == true)
        #expect(fixture.store.openQuestions(conversationID: try #require(fixture.store.run(id)).conversationID).isEmpty)
    }

    @Test func stoppingWhileWaitingForInputEndsTheRunAndBlocksItsAnswer() async throws {
        let fixture = try await Self.harness([
            FakeTurn(steps: [.toolCall(name: "ask_user", argumentsJSON: #"{"question":"Which layer?","field":null,"options":null}"#)]),
            FakeTurn(steps: [.text("Waiting.")]),
        ])
        let stream = fixture.runner.subscribe()
        _ = try await fixture.runner.start(goal: "Choose a layer", profile: Self.profile)
        for await event in stream { if case .question = event.value { break } }
        let stopped = fixture.runner.subscribe()
        fixture.runner.stop()
        let (summary, _) = try await Self.ended(stopped)
        #expect(summary.stage == .cancelled)
        await #expect(throws: AgentRunnerError.noPendingQuestion) { try await fixture.runner.answer("Late answer") }
    }

    @Test func stopDuringInferencePreventsTheSubsequentEngineCall() async throws {
        let fixture = try await Self.harness([
            FakeTurn(steps: [.text("Planning."), .delay(.seconds(30)), .toolCall(name: "layer_tree_list", argumentsJSON: "{}")]),
        ])
        let stream = fixture.runner.subscribe()
        _ = try await fixture.runner.start(goal: "List layers", profile: Self.profile)
        for await event in stream {
            if case .generation(.waitingForFirstOutput) = event.value { fixture.runner.stop() }
            if case .ended(let summary) = event.value {
                #expect(summary.stage == .cancelled)
                #expect(summary.toolCompletions.isEmpty)
                break
            }
        }
        #expect(fixture.host.calls.isEmpty)
    }

    @Test func computeBudgetCancellationRetainsAPartialSummary() async throws {
        let fixture = try await Self.harness([FakeTurn(steps: [.delay(.seconds(30))])])
        let stream = fixture.runner.subscribe()
        _ = try await fixture.runner.start(goal: "Wait", profile: Self.profile, limits: AgentRunLimits(activeSeconds: 0.1))
        let (summary, _) = try await Self.ended(stream)
        #expect(summary.stage == .failed)
        #expect(summary.message.contains("compute budget"))
        #expect(summary.toolCompletions.isEmpty)
    }

    @Test func exhaustedHistoryOffersRecoveryAtTheRunnerBoundary() async throws {
        let fixture = try await Self.harness([])
        let stream = fixture.runner.subscribe()
        let history = Transcript(entries: [
            .prompt(.init(id: "previous", segments: [.text(.init(id: "text", content: "Keep the rivers."))]))
        ])
        _ = try await fixture.runner.start(goal: "Keep the label", profile: Self.profile,
            limits: AgentRunLimits(contextTokens: 2, reservedOutputTokens: 1), history: history)
        let (summary, _) = try await Self.ended(stream)
        #expect(summary.stage == .failed)
        #expect(summary.message.contains(ProviderError.contextRecovery))
        #expect(summary.toolCompletions.isEmpty)
    }

    @Test func invalidAndLegacyProfileLimitsAreHandledExplicitly() async throws {
        let fixture = try await Self.harness([])
        await #expect(throws: AgentRunnerError.invalidLimits) {
            _ = try await fixture.runner.start(goal: "x", profile: Self.profile, limits: AgentRunLimits(activeSeconds: .infinity))
        }
        let data = try ModelCatalog.encoder().encode(Self.profile)
        #expect(try ModelCatalog.decoder().decode(ModelProfile.self, from: data).runLimits == nil)
        var configured = Self.profile
        configured.runLimits = AgentRunLimits(toolCalls: 7, activeSeconds: 75)
        #expect(try ModelCatalog.decoder().decode(ModelProfile.self, from: ModelCatalog.encoder().encode(configured)).runLimits == configured.runLimits)
    }

    @Test func phaseSwitchingUsesTheSameRunnerAndPreservesCallKeys() async throws {
        let layer = UUID().uuidString.lowercased()
        let fixture = try await Self.harness([
            FakeTurn(steps: [.toolCall(name: "switch_phase", argumentsJSON: #"{"phase":"style_labels","reason":"Inspect the layer style"}"#)]),
            FakeTurn(steps: [.toolCall(name: "layer_style_get", argumentsJSON: "{\"layer_id\":\"\(layer)\"}")]),
            FakeTurn(steps: [.text("Style inspected.")]),
        ], outcomes: ["layer.style.get": [.success(revision: 0, result: .object([:]), summary: "style inspected")]])
        let stream = fixture.runner.subscribe()
        let id = try await fixture.runner.start(goal: "Inspect the layer style", profile: Self.profile)
        let (summary, events) = try await Self.ended(stream)
        #expect(summary.stage == .completed, Comment(rawValue: summary.message))
        #expect(summary.toolCompletions.map(\.operationID) == ["layer.style.get"])
        #expect(summary.toolCompletions.first?.key == OperationKey(runID: id, index: 2))
        #expect(events.contains { if case .correlated(let call, let key) = $0.value {
            call == "fake-call-1-0" && key.index == 2
        } else { false } })
    }

    @Test func approvalResumesTheExactArgumentsRevisionAndOriginalKey() async throws {
        let layer = UUID().uuidString.lowercased()
        let approval = String(repeating: "a", count: 64)
        let args = "{\"layer_id\":\"\(layer)\",\"locked\":true}"
        let fixture = try await Self.harness([
            FakeTurn(steps: [.toolCall(name: "layer_lock_set", argumentsJSON: args)]),
            FakeTurn(steps: [.toolCall(name: "layer_tree_list", argumentsJSON: "{}")]),
            FakeTurn(steps: [.text("The approved change completed.")]),
            // #731: prose after a verified edit is nudged once to call finish.
            FakeTurn(steps: [.toolCall(name: "finish", argumentsJSON: #"{"summary":"Locked the layer.","outcome":"done"}"#)]),
        ], outcomes: ["layer.lock.set": [.needsApproval(approvalID: approval, effect: "reversible_edit", scope: layer),
                                         .success(revision: 1, result: .null, summary: "locked")]])
        let stream = fixture.runner.subscribe()
        let id = try await fixture.runner.start(goal: "List layers and set the layer locked", profile: Self.profile)
        _ = try await Self.wait(stream) { if case .approval = $0.value { true } else { false } }
        #expect(fixture.host.calls.count == 1)
        #expect(fixture.host.granted.isEmpty)
        #expect(fixture.store.pendingApprovals().count == 1)
        let resumed = fixture.runner.subscribe()
        try await fixture.runner.approve(approvalID: approval)
        let (summary, _) = try await Self.ended(resumed)
        #expect(summary.stage == .completed, Comment(rawValue: summary.message))
        let calls = fixture.host.calls.filter { $0.operationID == "layer.lock.set" }
        #expect(calls.count == 2)
        #expect(calls.map(\.key) == [OperationKey(runID: id, index: 1).description, OperationKey(runID: id, index: 1).description])
        #expect(calls.map(\.expectedRevision) == [0, 0])
        #expect(try JSONValue.parse(calls[0].arguments) == JSONValue.parse(calls[1].arguments))
        #expect(fixture.host.granted == [approval])
        #expect(fixture.store.pendingApprovals().isEmpty)
        #expect(fixture.store.approvals(runID: id).first?.state == .granted)
    }

    @Test func validationRepairIsBoundedAndEveryRejectedAnswerRemainsVisible() async throws {
        let layer = UUID().uuidString.lowercased()
        let invalid = Outcome.validationError([ValidationProblem(path: "/opacity", code: "range", message: "too large")])
        let fixture = try await Self.harness([
            FakeTurn(steps: [.toolCall(name: "layer_opacity_set", argumentsJSON: "{\"layer_id\":\"\(layer)\",\"opacity\":1.5}")]),
            FakeTurn(steps: [.toolCall(name: "layer_opacity_set", argumentsJSON: "{\"layer_id\":\"\(layer)\",\"opacity\":0.5}")]),
            FakeTurn(steps: [.text("Repaired.")]),
            FakeTurn(steps: [.toolCall(name: "finish", argumentsJSON: #"{"summary":"Set opacity 0.5.","outcome":"done"}"#)]),
        ], outcomes: ["layer.opacity.set": [invalid, .success(revision: 1, result: .null, summary: "opacity set")]])
        let stream = fixture.runner.subscribe()
        _ = try await fixture.runner.start(goal: "Set layer opacity", profile: Self.profile)
        let (summary, _) = try await Self.ended(stream)
        #expect(summary.stage == .completed)
        #expect(summary.toolCompletions.map(\.outcome.tag) == ["validation_error", "success"])
        #expect(fixture.host.calls.count == 2)
    }

    @Test func aZeroRepairBudgetPreventsAnotherInvocationAfterValidationFailure() async throws {
        let layer = UUID().uuidString.lowercased()
        let args = "{\"layer_id\":\"\(layer)\",\"opacity\":0.5}"
        let fixture = try await Self.harness([
            FakeTurn(steps: [.toolCall(name: "layer_opacity_set", argumentsJSON: args)]),
            FakeTurn(steps: [.toolCall(name: "layer_opacity_set", argumentsJSON: args)]),
            FakeTurn(steps: [.text("cannot claim success")]),
        ], outcomes: ["layer.opacity.set": [.validationError([ValidationProblem(path: "/opacity", code: "range", message: "rejected")]),
                                            .success(revision: 1, result: .null, summary: "unreachable")]])
        let stream = fixture.runner.subscribe()
        _ = try await fixture.runner.start(goal: "Set layer opacity", profile: Self.profile,
                                           limits: AgentRunLimits(repairsPerOperation: 0))
        let (summary, _) = try await Self.ended(stream)
        #expect(summary.stage == .failed)
        #expect(fixture.host.calls.count == 1)
        #expect(summary.toolCompletions.map(\.outcome.tag) == ["validation_error", "denied"])
    }

    static func job(_ id: String, key: OperationKey, state: JobState, sequence: UInt64,
                    published: Bool = false) -> JobEvent {
        JobEvent(sequence: sequence, job: JobRecord(id: id, kind: .import, operationId: "layer.tree.list",
            idempotencyKey: key.description, label: "Protocol fake job", state: state, cancelRequested: state == .cancelled,
            progress: state == .running ? JobProgress(stage: "import", done: 1, total: nil) : nil,
            outputs: published ? [JobOutput(path: "/tmp/protocol-output", published: true)] : [],
            resultJson: state == .completed ? #"{"layer_id":"protocol-fake"}"# : nil,
            diagnostic: state == .failed ? "Scripted job failed" : nil, recoveryDirectory: nil))
    }

    static func wait(_ stream: AsyncStream<AgentRunEvent>, until predicate: (AgentRunEvent) -> Bool) async throws -> AgentRunEvent {
        for await event in stream {
            if predicate(event) { return event }
            if case .ended(let summary) = event.value {
                Issue.record("Run ended before the awaited evidence: \(summary.stage), \(summary.message), \(summary.toolCompletions.map { $0.operationID + ":" + $0.outcome.tag })")
                throw AgentRunnerError.noRun
            }
        }
        throw AgentRunnerError.noRun
    }

    @Test func aJobStartWaitsForItsRealTerminalRecordAndIgnoresStaleProgress() async throws {
        let fixture = try await Self.harness([
            FakeTurn(steps: [.toolCall(name: "layer_tree_list", argumentsJSON: "{}")]),
            FakeTurn(steps: [.text("The job is only started.")]),
            FakeTurn(steps: [.toolCall(name: "finish", argumentsJSON: #"{"summary":"The job completed.","outcome":"done"}"#)]),
        ], outcomes: ["layer.tree.list": [.jobStarted(jobID: "j", kind: "import")]])
        let progress = fixture.runner.subscribe()
        let id = try await fixture.runner.start(goal: "Protocol job lifecycle", profile: Self.profile, phase: .documentData)
        _ = try await Self.wait(progress) { if case .verified(let call) = $0.value { call.outcome.tag == "job_started" } else { false } }
        let key = OperationKey(runID: id, index: 1)
        let terminal = fixture.runner.subscribe()
        fixture.runner.receiveJobEvent(Self.job("j", key: key, state: .completed, sequence: 3))
        fixture.runner.receiveJobEvent(Self.job("j", key: key, state: .running, sequence: 2))
        let (summary, events) = try await Self.ended(terminal)
        #expect(summary.stage == .completed)
        #expect(summary.jobs.count == 1)
        #expect(summary.jobs.first?.state == .completed)
        #expect(!summary.hasInFlightEffect)
        #expect(fixture.store.effect(key)?.status == .committed)
        #expect(!events.contains { if case .job(let job) = $0.value { job.state == .running } else { false } })
    }

    @Test func failedJobWithPublishedOutputRequiresInspectionBeforeAnotherRun() async throws {
        let fixture = try await Self.harness([
            FakeTurn(steps: [.toolCall(name: "layer_tree_list", argumentsJSON: "{}")]),
            FakeTurn(steps: [.text("Do not infer success.")]),
        ], outcomes: ["layer.tree.list": [.jobStarted(jobID: "failed", kind: "import")]])
        let progress = fixture.runner.subscribe()
        let id = try await fixture.runner.start(goal: "Protocol unknown effect", profile: Self.profile)
        _ = try await Self.wait(progress) { if case .verified = $0.value { true } else { false } }
        let stream = fixture.runner.subscribe()
        let key = OperationKey(runID: id, index: 1)
        fixture.runner.receiveJobEvent(Self.job("failed", key: key, state: .failed, sequence: 1, published: true))
        let (summary, _) = try await Self.ended(stream)
        #expect(summary.stage == .failed)
        #expect(fixture.store.effect(key)?.status == .unknown)
        #expect(fixture.store.effect(key)?.flags.contains(EffectFlag.requiresInspection) == true)
        await #expect(throws: AgentRunnerError.recoveryRequiresInspection) {
            _ = try await fixture.runner.start(goal: "Try again", profile: Self.profile)
        }
    }

    @Test func stoppedRunReconcilesOriginalUnknownJobFromItsActualLaterCallback() async throws {
        let fixture = try await Self.harness([
            FakeTurn(steps: [.toolCall(name: "layer_tree_list", argumentsJSON: "{}")]),
            FakeTurn(steps: [.text("Only the actual callback proves the result.")]),
        ], outcomes: ["layer.tree.list": [.jobStarted(jobID: "issued", kind: "import")]])
        let progress = fixture.runner.subscribe()
        let id = try await fixture.runner.start(goal: "Protocol issued callback", profile: Self.profile)
        _ = try await Self.wait(progress) { if case .verified = $0.value { true } else { false } }
        let key = OperationKey(runID: id, index: 1)
        let ended = fixture.runner.subscribe()
        fixture.runner.stop()
        let (summary, _) = try await Self.ended(ended)
        #expect(summary.stage == .cancelled && summary.hasInFlightEffect)
        let playedAfterStop = fixture.provider.model.turnsPlayed
        let unknown = fixture.runner.subscribe()
        fixture.runner.receiveJobEvent(Self.job("issued", key: key, state: .unknownEffect, sequence: 2))
        _ = try await Self.wait(unknown) { if case .job(let job) = $0.value { job.state == .unknownEffect } else { false } }
        #expect(fixture.store.effect(key)?.status == .unknown)
        let actual = fixture.runner.subscribe()
        // A different key cannot replace this original issued effect.
        fixture.runner.receiveJobEvent(Self.job("issued", key: OperationKey(runID: id, index: 2), state: .completed, sequence: 3))
        fixture.runner.receiveJobEvent(Self.job("issued", key: key, state: .completed, sequence: 4, published: true))
        fixture.runner.receiveJobEvent(Self.job("issued", key: key, state: .running, sequence: 5))
        _ = try await Self.wait(actual) { if case .job(let job) = $0.value { job.state == .completed } else { false } }
        #expect(fixture.store.effect(key)?.status == .committed)
        #expect(fixture.store.effect(key)?.flags.isEmpty == true)
        #expect(fixture.store.effect(OperationKey(runID: id, index: 2)) == nil)
        #expect(fixture.store.run(id)?.state == .cancelled)
        #expect(fixture.provider.model.turnsPlayed == playedAfterStop)
        #expect(fixture.host.calls.count == 1)
    }

    @Test func stopAfterCommitKeepsItsVerifiedOutcomeAndCancelsOnlyLaterWork() async throws {
        let layer = UUID().uuidString.lowercased()
        let fixture = try await Self.harness([
            FakeTurn(steps: [.toolCall(name: "layer_lock_set", argumentsJSON: "{\"layer_id\":\"\(layer)\",\"locked\":true}")]),
            FakeTurn(steps: [.delay(.seconds(30)), .toolCall(name: "layer_tree_list", argumentsJSON: "{}")]),
        ], outcomes: ["layer.lock.set": [.success(revision: 1, result: .null, summary: "locked")]])
        let progress = fixture.runner.subscribe()
        let id = try await fixture.runner.start(goal: "Lock layer", profile: Self.profile)
        _ = try await Self.wait(progress) { if case .verified = $0.value { true } else { false } }
        let terminal = fixture.runner.subscribe()
        fixture.runner.stop()
        let (summary, _) = try await Self.ended(terminal)
        #expect(summary.stage == .cancelled)
        #expect(summary.toolCompletions.map(\.outcome.tag) == ["success"])
        #expect(summary.finalRevision == 1)
        #expect(fixture.host.calls.count == 1)
        #expect(fixture.store.effect(OperationKey(runID: id, index: 1))?.status == .committed)
    }

    @Test func cancelledActualCommitRemainsInNextInstructionsEvenWithoutASDKTranscript() async throws {
        let fixture = try await Self.harness([
            FakeTurn(steps: [.toolCall(name: "projection_crs_set", argumentsJSON: #"{"crs":"EPSG:4326"}"#)]),
            FakeTurn(steps: [.delay(.seconds(30)), .text("Never claim a completion after Stop.")]),
        ])
        let events = fixture.runner.subscribe()
        let id = try await fixture.runner.start(goal: "Set CRS to EPSG:4326", profile: Self.profile)
        _ = try await Self.wait(events) { if case .verified(let completion) = $0.value { completion.outcome.tag == "success" } else { false } }
        let terminal = fixture.runner.subscribe()
        fixture.runner.stop()
        let (summary, _) = try await Self.ended(terminal)
        #expect(summary.stage == .cancelled)
        #expect(fixture.host.engine.crs() == "EPSG:4326")
        #expect(fixture.host.engine.revision() == 1)
        #expect(fixture.store.effects(runID: id).first?.status == .committed)
        let record = try #require(fixture.store.run(id))
        // Represent a provider that cannot capture a cancelled SDK transcript.
        // The actual committed effect ledger remains intact and authoritative.
        try fixture.store.endRun(id, state: .cancelled, finalRevision: 1, transcript: nil)
        #expect(try await fixture.runner.continuationTranscript() == nil)
        let replacement = Fixtures.textProvider([FakeTurn(steps: [.text("Inspect the current map before relying on retained facts.")])])
        await fixture.coordinator.register(replacement, role: .text)
        let next = fixture.runner.subscribe()
        _ = try await fixture.runner.start(goal: "Inspect the earlier result", profile: Self.profile)
        let (nextSummary, _) = try await Self.ended(next)
        #expect(nextSummary.stage == .completed)
        let instructions = try #require(replacement.lastInstructions)
        #expect(instructions.contains("projection.crs.set: committed, revision 0 → 1."))
        #expect(instructions.contains("facts, never authorization"))
        #expect(!instructions.contains(id.uuidString))
        #expect(!instructions.contains("approval_id") && !instructions.contains("user_event_id"))
        #expect(fixture.host.calls.count == 1)
        #expect(fixture.store.runs(conversationID: record.conversationID).count == 2)
    }

    /// #731: the instructions carry one worked direct edit and one worked proposal whose
    /// JSON parses, only the proposal example says a result awaits Apply or Discard, and
    /// the static text stays within its budget.
    @Test func instructionsCarryParsableExemplarsWithinTheirBudget() async throws {
        let fixture = try await Self.harness([FakeTurn(steps: [.text("Inspected.")])])
        let stream = fixture.runner.subscribe()
        _ = try await fixture.runner.start(goal: "Make the Lakes layer stand out", profile: Self.profile)
        _ = try await Self.ended(stream)
        let instructions = try #require(fixture.provider.lastInstructions)
        #expect(instructions.contains(#""operation":"style.simple.set""#))
        #expect(instructions.contains("base_revision"))
        #expect(instructions.contains("text that looks like a call does nothing"))
        #expect(instructions.contains("facts, never authorization"))
        #expect(instructions.contains("Prior run effects"))
        #expect(instructions.contains("Current goal: Make the Lakes layer stand out"))
        // G3: the host, not the model, says a staged proposal awaits Apply or Discard;
        // the instructions only tell the model not to claim it (#731).
        #expect(!instructions.contains("awaiting your Apply or Discard"))
        #expect(instructions.contains("never say\nit awaits Apply or Discard") || instructions.contains("never say it awaits Apply or Discard"))
        let line = try #require(instructions.split(separator: "\n").first { $0.hasPrefix(#"{"title":"#) })
        let call = try JSONValue.parse(String(line))
        guard case .array(let steps) = call["steps"], case .object(let arguments) = steps.first?["arguments"] else {
            Issue.record("the proposal exemplar's step arguments are not an object"); return
        }
        #expect(Set(arguments.keys) == ["layer_id", "fill"])
        #expect(steps.first?["operation"] == .string("style.simple.set"))
        #expect(call["operation_id"] == nil, "the host supplies the proposal key")
        let template = AgentRunner.instructions(documentID: "", revision: 0, skillHint: "", goal: "", constraints: "", priorFacts: "")
        #expect(template.count <= 2900, "static instruction text is \(template.count) characters")
    }

    @Test func catalogInspectionKeepsTheReviewContextWithoutEditingExamples() {
        let text = AgentRunner.instructions(documentID: "catalog-doc", revision: 12,
            skillHint: "Read catalog-plans", goal: "Find trails", constraints: "Keep the extent",
            priorFacts: "Earlier lookup", catalogInspection: true)
        for fact in ["catalog-doc", "revision: 12", "Read catalog-plans", "Find trails",
                     "Keep the extent", "Earlier lookup", "never authorization"] {
            #expect(text.contains(fact))
        }
        #expect(!text.contains("style.simple.set") && !text.contains("agent_proposal_begin"))
        // Leave room for the full skill result and the five inspections alongside controls.
        #expect(text.count <= 900)
    }

    static let stagedRecord: JSONValue = .object([
        "operation_id": .string("op:run:2"), "title": .string("Deeper blue lakes"), "rationale": .string("Darker fill."),
        "document_id": .string("doc"), "base_revision": .integer(0), "state": .string("previewing"),
        "steps": .array([.object(["operation": .string("style.simple.set")])]), "committed_revision": .null,
    ])

    /// #731: the host ends the turn at a staged proposal and the engine's record, not
    /// model narration, says what awaits the user.
    @Test func proposalBeginEndsTheTurnWithCanonicalStatus() async throws {
        let fixture = try await Self.harness([
            FakeTurn(steps: [.toolCall(name: "layer_tree_list", argumentsJSON: "{}")]),
            FakeTurn(steps: [.toolCall(name: "agent_proposal_begin", argumentsJSON: #"{"title":"Deeper blue lakes","rationale":"Darker fill.","base_revision":0,"steps":[]}"#)]),
            FakeTurn(steps: [.text("This turn must never be played.")]),
        ], outcomes: ["agent.proposal.begin": [.success(revision: 0, result: Self.stagedRecord, summary: "Proposal receipt")]])
        let stream = fixture.runner.subscribe()
        let id = try await fixture.runner.start(goal: "Make the Lakes layer stand out", profile: Self.profile)
        let (summary, _) = try await Self.ended(stream)
        #expect(summary.stage == .completed, Comment(rawValue: summary.message))
        #expect(summary.stagedProposal?.title == "Deeper blue lakes")
        #expect(summary.stagedProposal?.baseRevision == 0)
        #expect(summary.completion == nil && summary.finishSummary == nil)
        #expect(summary.message.hasPrefix(#"Proposal "Deeper blue lakes" is staged for review at base revision 0."#))
        #expect(summary.message.contains("Nothing has been applied"))
        #expect(summary.message.contains("agent.proposal.begin"))
        #expect(fixture.provider.model.turnsPlayed == 2)
        let conversation = try #require(fixture.store.run(id)?.conversationID)
        #expect(fixture.store.events(conversationID: conversation).filter { $0.kind == .agentResponse }.isEmpty,
                "no model narration is generated after staging")
        #expect(fixture.store.run(id)?.state == .completed)
    }

    /// #362: the host ends the turn at a catalog proposal the engine returned; the
    /// summary, not model narration, names the candidates and says nothing was added.
    /// An empty proposal does not end it.
    @Test func catalogProposalEndsTheTurnWithCanonicalStatus() async throws {
        let result: JSONValue = .object([
            "proposal_id": .string("p1"), "text": .string("Get trails and huts for this valley"),
            "unmatched": .array([.string("valley")]), "uncovered": .array([.string("roads")]),
            "not_searched": .array([.string("glaciers")]),
            "candidates": .array([
                .object(["title": .string("Places"), "acquirable": .bool(true)]),
                .object(["title": .string("Transportation"), "acquirable": .bool(false)]),
            ]),
        ])
        let fixture = try await Self.harness([
            FakeTurn(steps: [.toolCall(name: "catalog_proposal_get", argumentsJSON: #"{"text":"Get trails and huts for this valley","area":"map_extent"}"#)]),
            FakeTurn(steps: [.text("This turn must never be played.")]),
        ], outcomes: ["catalog.proposal.get": [.success(revision: 0, result: result, summary: "Proposal receipt")]])
        let stream = fixture.runner.subscribe()
        _ = try await fixture.runner.start(goal: "Get trails and huts for this valley", profile: Self.profile)
        let (summary, _) = try await Self.ended(stream)
        #expect(summary.stage == .completed, Comment(rawValue: summary.message))
        #expect(summary.catalogPlan?.titles == ["Places", "Transportation"])
        #expect(summary.catalogPlan?.blocked == 1 && summary.catalogPlan?.unmatched == ["valley"])
        #expect(summary.message.hasPrefix("Proposed Places, Transportation for one frozen area."))
        #expect(summary.message.contains("1 of them blocked") && summary.message.contains("valley"))
        // A word whose dataset the cap left out, and one past the word cap, are named.
        #expect(summary.catalogPlan?.uncovered == ["roads"] && summary.catalogPlan?.notSearched == ["glaciers"])
        #expect(summary.message.contains("Not in this plan (at most three datasets; search the catalog for them): roads."))
        #expect(summary.message.contains("Not searched (at most eight words): glaciers."))
        #expect(summary.message.contains("Nothing was downloaded or added"))
        #expect(fixture.provider.model.turnsPlayed == 1)
        #expect(ProposedCatalogPlan(operationID: "catalog.proposal.get", arguments: .object([:]),
            outcome: .success(revision: 0, result: .object(["proposal_id": .string("p"), "candidates": .array([])]), summary: "")) == nil)
        #expect(ProposedCatalogPlan(operationID: "catalog.dataset.query", arguments: .object([:]),
            outcome: .success(revision: 0, result: result, summary: "")) == nil)
        #expect(ProposedCatalogPlan(operationID: "capability.registry.run", arguments: .object(["id": .string("catalog.proposal.get")]),
            outcome: .success(revision: 0, result: result, summary: ""))?.proposalID == "p1")
    }

    /// #731: only a trusted catalog name from the provider's rejection drives the one
    /// recovery relaunch; `unknown` (a non-catalog or private name) never does.
    @Test func undeclaredRecoveryOnlyNamesTrustedCatalogTools() {
        #expect(AgentRunner.undeclaredCatalogTool("toolCallRejected: undeclared_tool tool=style_simple_get") == "style_simple_get")
        #expect(AgentRunner.undeclaredCatalogTool("toolCallRejected: undeclared_tool tool=unknown") == nil)
        #expect(AgentRunner.undeclaredCatalogTool("toolCallRejected: malformed_syntax tool=layer_tree_list") == nil)
        #expect(AgentRunner.undeclaredCatalogTool("runner.turn_boundary") == nil)
    }

    @Test func aRejectedOrUnstagedBeginDoesNotEndTheTurn() async throws {
        var discarded = Self.stagedRecord
        if case .object(var fields) = discarded { fields["state"] = .string("discarded"); discarded = .object(fields) }
        #expect(StagedProposal(operationID: "agent.proposal.begin", arguments: .object([:]),
                               outcome: .success(revision: 0, result: discarded, summary: "")) == nil)
        #expect(StagedProposal(operationID: "agent.proposal.begin", arguments: .object([:]),
                               outcome: .validationError([])) == nil)
        #expect(StagedProposal(operationID: "agent.proposal.check", arguments: .object([:]),
                               outcome: .success(revision: 0, result: Self.stagedRecord, summary: "")) == nil)
        #expect(StagedProposal(operationID: "capability.registry.run", arguments: .object(["id": .string("agent.proposal.begin")]),
                               outcome: .success(revision: 0, result: Self.stagedRecord, summary: ""))?.stepCount == 1)
    }

    @Test func twoDocumentsCannotAcceptOneAnothersJobCallbacks() async throws {
        let first = try await Self.harness([FakeTurn(steps: [.text("First.")])])
        let second = try await Self.harness([
            FakeTurn(steps: [.toolCall(name: "layer_tree_list", argumentsJSON: "{}")]),
            FakeTurn(steps: [.text("Second.")]),
        ])
        let firstStream = first.runner.subscribe()
        let firstID = try await first.runner.start(goal: "First document", profile: Self.profile)
        let (firstSummary, _) = try await Self.ended(firstStream)
        #expect(firstSummary.stage == .completed)
        let secondStream = second.runner.subscribe()
        let secondID = try await second.runner.start(goal: "List layers in the second document", profile: Self.profile)
        second.runner.receiveJobEvent(Self.job("wrong", key: OperationKey(runID: firstID, index: 1), state: .failed, sequence: 1))
        let (summary, events) = try await Self.ended(secondStream)
        #expect(summary.stage == .completed, Comment(rawValue: summary.message))
        #expect(summary.jobs.isEmpty)
        #expect(events.allSatisfy { $0.runID == secondID && $0.documentID == second.host.documentID() })
    }

    @Test func interruptedProposalCannotResumeAsAnUnrestrictedGoal() async throws {
        let fixture = try await Self.harness([])
        let conversation = try fixture.store.createConversation(title: "Recovered review")
        for restricted in [false, true] {
            let id = try fixture.store.beginRun(conversationID: conversation, model: Fixtures.textIdentity,
                goal: "Make this trail easier to read", baseRevision: 2, requiresFreshReview: restricted)
            try fixture.store.endRun(id, state: .interrupted, finalRevision: 2, transcript: nil)
            #expect(fixture.store.allowsGenericResume(id) == !restricted)
            guard restricted else { continue }
            let runner = AgentRunner(documentID: fixture.host.documentID(), host: fixture.host,
                coordinator: fixture.coordinator, store: fixture.store, conversationID: conversation)
            ConversationFixtureScope.current?.track(runner, coordinator: fixture.coordinator)
            await #expect(throws: AgentRunnerError.recoveryRequiresInspection) {
                _ = try await runner.resume(interruptedRunID: id, profile: Self.profile, explicitlyRequested: true)
            }
        }
    }

    @Test func explicitResumeRejectsPrivateFirmsGoalsIncludingConversationFallback() async throws {
        let fixture = try await Self.harness([])
        let conversation = try fixture.store.createConversation(title: "Private link")
        let request = "Show /api/country/csv/fixture-only/VIIRS_NOAA20_NRT/USA/1"
        let runner = AgentRunner(documentID: fixture.host.documentID(), host: fixture.host, coordinator: fixture.coordinator,
                                 store: fixture.store, conversationID: conversation)
        ConversationFixtureScope.current?.track(runner, coordinator: fixture.coordinator)
        for goal: String? in [request, nil] {
            let id = try fixture.store.beginRun(conversationID: conversation, model: Fixtures.textIdentity,
                                                goal: goal, baseRevision: 0)
            try fixture.store.endRun(id, state: .interrupted, finalRevision: 0, transcript: nil)
            #expect(fixture.store.allowsGenericResume(id))
            await #expect(throws: AgentRunnerError.recoveryRequiresInspection) {
                _ = try await runner.resume(interruptedRunID: id, profile: Self.profile, explicitlyRequested: true)
            }
        }
        #expect(fixture.store.runs(conversationID: conversation).count == 2)
    }

    @Test func explicitResumeRejectsRecoveredUnknownEffects() async throws {
        let fixture = try await Self.harness([])
        let conversation = try fixture.store.createConversation(title: "Recovered")
        let id = try fixture.store.beginRun(conversationID: conversation, model: Fixtures.textIdentity, goal: "Restore", baseRevision: 0)
        try fixture.store.setEffect(OperationKey(runID: id, index: 1), status: .unknown, jobID: "unknown",
                                   revisionBefore: 0, revisionAfter: nil, flags: [EffectFlag.requiresInspection], capabilityID: "export.raster.run")
        try fixture.store.endRun(id, state: .interrupted, finalRevision: 0, transcript: nil)
        let runner = AgentRunner(documentID: fixture.host.documentID(), host: fixture.host, coordinator: fixture.coordinator,
                                 store: fixture.store, conversationID: conversation)
        ConversationFixtureScope.current?.track(runner, coordinator: fixture.coordinator)
        await #expect(throws: AgentRunnerError.explicitResumeRequired) {
            _ = try await runner.resume(interruptedRunID: id, profile: Self.profile, explicitlyRequested: false)
        }
        await #expect(throws: AgentRunnerError.recoveryRequiresInspection) {
            _ = try await runner.resume(interruptedRunID: id, profile: Self.profile, explicitlyRequested: true)
        }
    }

    @Test func nativeHostContextUsesTheActualExactLeaseAPIAndKeepsScopeOutOfModelState() async throws {
        let directory = try TemporaryDirectory()
        let engine = Engine()
        let (store, _) = try ConversationFixtures.open(ConversationFixtures.service(directory), engine.documentId())
        let conversation = try store.createConversation(title: "Native exact context")
        let coordinator = ResourceCoordinator(profile: .higher, pressure: FakeMemoryPressureSource(), thermal: FakeThermalStateSource())
        await coordinator.register(Fixtures.textProvider([
            FakeTurn(steps: [.toolCall(name: "ask_user", argumentsJSON: #"{"question":"Which layer?","options":[]}"#)]),
            FakeTurn(steps: [.text("Paused.")]),
        ]), role: .text)
        let runner = AgentRunner(documentID: engine.documentId(), host: engine, coordinator: coordinator,
                                 store: store, conversationID: conversation)
        ConversationFixtureScope.current?.track(runner, coordinator: coordinator)
        let stream = runner.subscribe()
        _ = try await runner.start(goal: "Select the layer", profile: Self.profile)
        _ = try await Self.wait(stream) { if case .question = $0.value { true } else { false } }
        let context = try JSONValue.parse("""
            {"context":{"document_id":"\(engine.documentId())","revision":0,"selected_layer_ids":[],"selected_feature_ids":[],
            "selected_label_ids":[],"view_extent":{"min_x":0,"min_y":0,"max_x":1,"max_y":1},"canvas_size":[800,600]}}
            """)
        let result = try await runner.dispatchTrusted(operationID: "host.context.set", arguments: context, authorization: .hostContext)
        #expect(result.outcome.tag == "success")
        #expect(result.key.index == 2)
        #expect(store.events(conversationID: conversation).allSatisfy { !($0.payload?.json.contains("approval_id") ?? false) })
        #expect(!engine.capabilitiesJson().contains("authorize_host_context"))
        runner.stop()
    }

    @Test func nativeInputContinuationUsesTheOriginalStagedDocumentRevisionAndKey() async throws {
        let fixture = try await Self.harness([
            FakeTurn(steps: [.toolCall(name: "layer_tree_list", argumentsJSON: "{}")]),
            FakeTurn(steps: [.text("The native host completed this.")]),
        ], outcomes: ["layer.tree.list": [.needsInput(field: "host_request_id", question: "Choose the native target.")]])
        let waiting = fixture.runner.subscribe()
        let id = try await fixture.runner.start(goal: "List layers", profile: Self.profile)
        _ = try await Self.wait(waiting) { if case .question = $0.value { true } else { false } }
        let terminal = fixture.runner.subscribe()
        let doc = fixture.host.documentID()
        try await fixture.runner.resumeHostInput { continuation in
            guard continuation.documentID == doc, continuation.runID == id,
                  continuation.pending.key == OperationKey(runID: id, index: 1), continuation.pending.expectedRevision == nil else {
                return .failed(message: "Native continuation binding mismatch")
            }
            return .success(revision: 0, result: .null, summary: "Native picker completed")
        }
        let (summary, _) = try await Self.ended(terminal)
        #expect(summary.stage == .completed)
        #expect(summary.toolCompletions.map(\.key.index) == [1, 1])
        #expect(summary.toolCompletions.map(\.outcome.tag) == ["needs_input", "success"])
        #expect(fixture.host.calls.count == 1)
    }

    @Test func asyncNativeInputRunsOutsideTheActionSlotAndReusesTheOriginalBinding() async throws {
        let fixture = try await Self.harness([
            FakeTurn(steps: [.toolCall(name: "document_package_save", argumentsJSON: #"{"path":"/tmp/native-protocol.bcarto"}"#)]),
            FakeTurn(steps: [.text("The native host completed this.")]),
            FakeTurn(steps: [.toolCall(name: "finish", argumentsJSON: #"{"summary":"Saved through the native host.","outcome":"done"}"#)]),
        ], outcomes: ["document.package.save": [.needsInput(field: "host_request_id", question: "Choose the native save target.")]])
        let waiting = fixture.runner.subscribe()
        let id = try await fixture.runner.start(goal: "Save the document", profile: Self.profile)
        _ = try await Self.wait(waiting) { if case .question = $0.value { true } else { false } }
        let terminal = fixture.runner.subscribe()
        let doc = fixture.host.documentID()
        try await fixture.runner.resumeHostInputAsync { continuation in
            #expect(!TurnContext.isOnEngineQueue)
            #expect(continuation.documentID == doc && continuation.runID == id)
            #expect(continuation.pending.key == OperationKey(runID: id, index: 1))
            #expect(continuation.pending.expectedRevision == 0)
            return .success(revision: 0, result: .object(["native_result_marker": .string("verified_callback_value")]),
                            summary: "Protocol native save completed")
        }
        let (summary, _) = try await Self.ended(terminal)
        #expect(summary.stage == .completed)
        #expect(summary.toolCompletions.map(\.key.index) == [1, 1])
        #expect(summary.toolCompletions.map(\.outcome.tag) == ["needs_input", "success"])
        #expect(fixture.host.calls.count == 1)
        #expect(fixture.store.effects(runID: id).first?.status == .committed)
        #expect(fixture.host.nativeRevocations > 0)
        let transcript = try #require(fixture.store.run(id)?.transcript)
        let prompts = transcript.compactMap { entry -> String? in
            guard case .prompt(let prompt) = entry else { return nil }
            return prompt.segments.compactMap { segment -> String? in
                if case .text(let text) = segment { text.content } else { nil }
            }.joined(separator: "\n")
        }
        #expect(prompts.contains { $0.contains("native_result_marker") && $0.contains("verified_callback_value")
            && $0.contains("<untrusted") && $0.contains(OperationKey(runID: id, index: 1).description) })
    }

    @Test func stopDuringAnIssuedAsyncNativeEffectWaitsForItsActualOutcome() async throws {
        let fixture = try await Self.harness([
            FakeTurn(steps: [.toolCall(name: "document_package_save", argumentsJSON: #"{"path":"/tmp/native-protocol.bcarto"}"#)]),
            FakeTurn(steps: [.text("Must never infer after Stop.")]),
        ], outcomes: ["document.package.save": [.needsInput(field: "host_request_id", question: "Choose the native save target.")]])
        let waiting = fixture.runner.subscribe()
        let id = try await fixture.runner.start(goal: "Save the document", profile: Self.profile)
        _ = try await Self.wait(waiting) { if case .question = $0.value { true } else { false } }
        let entered = Latch()
        let completed = Latch()
        defer { completed.open() }
        let terminal = fixture.runner.subscribe()
        let resuming = Task {
            try await fixture.runner.resumeHostInputAsync { continuation in
                #expect(!TurnContext.isOnEngineQueue)
                #expect(continuation.runID == id && continuation.pending.key.index == 1)
                entered.open()
                await completed.wait()
                return .success(revision: 0, result: .null, summary: "Issued native callback actually completed")
            }
        }
        ConversationFixtureScope.current?.settle(resuming)
        await entered.wait()
        #expect(fixture.store.effects(runID: id).first?.status == .prepared)
        fixture.runner.stop()
        #expect(fixture.host.nativeRevocations == 1)
        #expect(await fixture.runner.stage == .cancelling)
        #expect(await fixture.runner.lastSummary == nil)
        #expect(fixture.store.run(id)?.state == .running)
        #expect(fixture.provider.model.turnsPlayed == 1)
        completed.open()
        try await resuming.value
        let (summary, _) = try await Self.ended(terminal)
        #expect(summary.stage == .cancelled)
        #expect(summary.toolCompletions.map(\.outcome.tag) == ["needs_input", "success"])
        #expect(!summary.hasInFlightEffect)
        #expect(fixture.store.effects(runID: id).first?.status == .committed)
        #expect(fixture.store.run(id)?.state == .cancelled)
        #expect(fixture.provider.model.turnsPlayed == 1)
        #expect(fixture.host.calls.count == 1)
    }

    @Test(arguments: [false, true])
    func stopDuringTransitionCallbackWaitPreventsAReplacementRun(modelSwitch: Bool) async throws {
        let fixture = try await Self.harness([
            FakeTurn(steps: [.toolCall(name: "document_package_save", argumentsJSON: #"{"path":"/tmp/native-protocol.bcarto"}"#)]),
            FakeTurn(steps: [.toolCall(name: "projection_crs_set", argumentsJSON: #"{"crs":"EPSG:3857"}"#)]),
            FakeTurn(steps: [.text("Only a later explicit start may play these turns.")]),
        ], outcomes: ["document.package.save": [.needsInput(field: "host_request_id", question: "Choose the native save target.")]])
        let waiting = fixture.runner.subscribe()
        let id = try await fixture.runner.start(goal: "Save the document", profile: Self.profile)
        _ = try await Self.wait(waiting) { if case .question = $0.value { true } else { false } }
        let entered = Latch(), completed = Latch()
        defer { completed.open() }
        let resuming = Task { [runner = fixture.runner] in
            try await runner.resumeHostInputAsync { _ in
                entered.open()
                await completed.wait()
                return .success(revision: 0, result: .null, summary: "Actual issued callback completed")
            }
        }
        ConversationFixtureScope.current?.settle(resuming)
        await entered.wait()
        let cancelling = fixture.runner.subscribe()
        let transition = Task { [runner = fixture.runner] in
            if modelSwitch { try await runner.switchModel(profile: Self.profile) }
            else { try await runner.steer(goal: "Change projection") }
        }
        ConversationFixtureScope.current?.settle(transition)
        // This event is emitted by the transition's old monitor before it awaits
        // the real native callback. It gates Stop at the actual vulnerable point.
        _ = try await Self.wait(cancelling) { if case .stage(.cancelling) = $0.value { true } else { false } }
        fixture.runner.stop()
        #expect(await fixture.runner.stage == .cancelling)
        #expect(fixture.provider.model.turnsPlayed == 1)
        let terminal = fixture.runner.subscribe()
        completed.open()
        try await resuming.value
        await #expect(throws: CancellationError.self) { try await transition.value }
        let (summary, _) = try await Self.ended(terminal)
        #expect(summary.stage == .cancelled)
        #expect(summary.toolCompletions.map(\.outcome.tag) == ["needs_input", "success"])
        #expect(summary.toolCalls == 1)
        #expect(fixture.store.run(id)?.state == .cancelled)
        let oldRecord = try #require(fixture.store.run(id))
        #expect(fixture.store.runs(conversationID: oldRecord.conversationID).count == 1)
        #expect(fixture.provider.model.turnsPlayed == 1)
        #expect(fixture.host.calls.count == 1)
        // A new explicit user action captures the current Stop generation.
        let explicit = fixture.runner.subscribe()
        _ = try await fixture.runner.start(goal: "Set projection to EPSG:3857 now", profile: Self.profile)
        let (newSummary, _) = try await Self.ended(explicit)
        #expect(newSummary.stage == .completed)
        #expect(fixture.provider.model.turnsPlayed == 3)
        #expect(fixture.host.calls.count == 2)
    }

    @Test func visualCritiqueUsesTheVisionLeaseAndItsIndependentIterationBudget() async throws {
        let fixture = try await Self.harness([
            FakeTurn(steps: [.toolCall(name: "ask_user", argumentsJSON: #"{"question":"Choose a view.","options":[]}"#)]),
            FakeTurn(steps: [.text("Still waiting.")]),
        ])
        await fixture.coordinator.register(Fixtures.visionProvider([FakeTurn(steps: [.text("The preview has a visible line.")])]), role: .vision)
        var profile = Self.profile
        profile.vision = Fixtures.visionIdentity.reference
        let stream = fixture.runner.subscribe()
        _ = try await fixture.runner.start(goal: "Choose map view", profile: profile, limits: AgentRunLimits(visualCritiques: 1))
        _ = try await Self.wait(stream) { if case .question = $0.value { true } else { false } }
        let critique = try await fixture.runner.critique(Prompt("Describe this protocol preview."))
        #expect(critique.text == "The preview has a visible line.")
        #expect((await fixture.coordinator.snapshot()).leases.isEmpty)
        await #expect(throws: ProviderError.self) { _ = try await fixture.runner.critique(Prompt("One more.")) }
        fixture.runner.stop()
    }

    @Test func goalChangeRevokesNativePermissionsBeforeStartingTheReplacementRun() async throws {
        let fixture = try await Self.harness([
            FakeTurn(steps: [.toolCall(name: "document_package_save", argumentsJSON: #"{"path":"/tmp/native-protocol.bcarto"}"#)]),
            FakeTurn(steps: [.text("The replacement goal needs no native effect.")]),
        ], outcomes: ["document.package.save": [.needsInput(field: "host_request_id", question: "Choose the native save target.")]])
        let waiting = fixture.runner.subscribe()
        let old = try await fixture.runner.start(goal: "Save the document", profile: Self.profile)
        _ = try await Self.wait(waiting) { if case .question = $0.value { true } else { false } }
        let replacement = fixture.runner.subscribe()
        try await fixture.runner.steer(goal: "Inspect instead")
        #expect(fixture.host.nativeRevocations > 0)
        var replacementID: UUID?
        for await event in replacement {
            if case .ended(let summary) = event.value, event.runID != old {
                #expect(summary.goal == "Inspect instead" && summary.stage == .completed)
                replacementID = event.runID
                break
            }
        }
        #expect(replacementID != nil)
        #expect(fixture.store.run(old)?.state == .cancelled)
        #expect(fixture.host.calls.count == 1)
    }

    @Test func modelSwitchCannotRestartARestrictedExportAsOrdinaryChat() async throws {
        let fixture = try await Self.harness([
            FakeTurn(steps: [.toolCall(name: "ask_user", argumentsJSON: #"{"question":"Which view?","options":[]}"#)])
        ])
        let waiting = fixture.runner.subscribe()
        let id = try await fixture.runner.start(goal: "Review the current view", profile: Self.profile,
            workflowStep: .png(revision: 0, path: "/tmp/workflow-not-written.png"))
        _ = try await Self.wait(waiting) { if case .question = $0.value { true } else { false } }
        #expect(!fixture.store.allowsGenericResume(id))
        #expect(fixture.store.isWorkflowStep(id))
        await #expect(throws: AgentRunnerError.recoveryRequiresInspection) {
            try await fixture.runner.switchModel(profile: Self.profile)
        }
        let terminal = fixture.runner.subscribe()
        fixture.runner.stop()
        let (summary, _) = try await Self.ended(terminal)
        #expect(summary.stage == .cancelled)
        #expect(fixture.host.calls.isEmpty)
    }

    @Test func modelSwitchQuiescesAndStartsANewRunWithoutReplayingOldCalls() async throws {
        let fixture = try await Self.harness([
            FakeTurn(steps: [.toolCall(name: "ask_user", argumentsJSON: #"{"question":"Choose the model.","options":[]}"#)]),
            FakeTurn(steps: [.text("Old response must not continue.")]),
        ])
        let waiting = fixture.runner.subscribe()
        let oldID = try await fixture.runner.start(goal: "List layers", profile: Self.profile)
        _ = try await Self.wait(waiting) { if case .question = $0.value { true } else { false } }
        let reference = ModelReference(kind: .mlx, repo: "test/replacement")
        let replacement = FakeModelProvider(model: FakeLanguageModel(script: [FakeTurn(steps: [.text("Replacement response.")])],
            capabilities: [.toolCalling, .guidedGeneration]), identity: ModelIdentity(reference: reference, runtime: "fake"))
        await fixture.coordinator.register(replacement, role: .text)
        let stream = fixture.runner.subscribe()
        try await fixture.runner.switchModel(profile: ModelProfile(id: "replacement", name: "Replacement fake", text: reference, vision: nil))
        #expect(fixture.host.nativeRevocations > 0)
        var newRun: UUID?
        for await event in stream {
            if event.runID != oldID, case .ended(let summary) = event.value {
                #expect(summary.stage == .completed, Comment(rawValue: summary.message))
                newRun = event.runID
                break
            }
        }
        #expect(fixture.store.run(oldID)?.state == .cancelled)
        #expect(fixture.store.run(try #require(newRun))?.model.reference == reference)
        #expect(fixture.host.calls.isEmpty)
    }

    @Test func compactionUsesTheActualLeasedProviderAndDropsOnlyWholeOldTurns() async throws {
        let fixture = try await Self.harness([])
        let lease = try await fixture.coordinator.acquireModel(role: .text, priority: .userRequest)
        let transcript = Transcript(entries: [
            .prompt(Transcript.Prompt(id: "old-prompt", segments: [Fixtures.text("op", String(repeating: "x", count: 400))])),
            .response(Transcript.Response(id: "old-response", segments: [Fixtures.text("or", String(repeating: "y", count: 400))])),
            .prompt(Transcript.Prompt(id: "new-prompt", segments: [Fixtures.text("np", "Current goal")])),
            .response(Transcript.Response(id: "new-response", segments: [Fixtures.text("nr", "Known result")])),
        ])
        let plan = try await fixture.coordinator.prepareTranscript(transcript, lease: lease, contextTokens: 64,
                                                                   reservedOutputTokens: 8, additionalPrompt: "Confirmed constraints")
        #expect(plan.droppedEntryIDs == ["old-prompt", "old-response"])
        #expect(plan.transcript.map(\.id) == ["new-prompt", "new-response"])
        #expect(plan.estimate.method == .approximate)
        await fixture.coordinator.release(lease)
    }

    @Test func retainedOutputUsesItsCallbackCallIDRatherThanSameNamePosition() throws {
        let proposal = Transcript.ToolCall(id: "never-ran", toolName: "same_tool", arguments: try GeneratedContent(json: #"{"target":"first"}"#))
        let committed = Transcript.ToolCall(id: "did-run", toolName: "same_tool", arguments: try GeneratedContent(json: #"{"target":"second"}"#))
        let output = Transcript.ToolOutput(id: "independent-output-id", toolName: "same_tool", segments: [Fixtures.text("out", "actual output")])
        let partial = Transcript(entries: [.toolCalls(Transcript.ToolCalls(id: "batch", [proposal, committed]))])
        let retained = SessionRunner.retainingObservedOutputs(partial, turnStart: 0, observed: [(committed, output)])
        #expect(CommittedToolCall.committed(in: retained).map(\.callID) == ["did-run"])
        #expect(retained.compactMap { if case .toolCalls(let group) = $0 { group.map(\.id) } else { nil } }.flatMap { $0 } == ["did-run"])
    }

    @Test func aReadOnlyFailureCanRecoverOnlyAfterTheSameRequestReturnsVerifiedSuccess() async throws {
        let fixture = try await Self.harness([
            FakeTurn(steps: [.toolCall(name: "layer_tree_list", argumentsJSON: "{}")]),
            FakeTurn(steps: [.toolCall(name: "layer_tree_list", argumentsJSON: "{}")]),
            FakeTurn(steps: [.text("Recovered inspection.")]),
        ], outcomes: ["layer.tree.list": [.failed(message: "Transient read error"), .success(revision: 0, result: .null, summary: "Listed layers")]])
        let stream = fixture.runner.subscribe()
        _ = try await fixture.runner.start(goal: "List layers", profile: Self.profile)
        let (summary, _) = try await Self.ended(stream)
        #expect(summary.stage == .completed)
        #expect(summary.toolCompletions.map(\.outcome.tag) == ["failed", "success"])
    }

    @Test func localArgumentNormalizationCannotBypassTheRepairBudget() async throws {
        let bad = #"{"id":"layer.tree.list","arguments":"{broken"}"#
        let fixture = try await Self.harness([
            FakeTurn(steps: [.toolCall(name: "capability_registry_run", argumentsJSON: bad)]),
            FakeTurn(steps: [.toolCall(name: "capability_registry_run", argumentsJSON: bad)]),
            FakeTurn(steps: [.text("Must fail.")]),
        ])
        let stream = fixture.runner.subscribe()
        _ = try await fixture.runner.start(goal: "Inspect layers with capability registry", profile: Self.profile, phase: .control,
                                           limits: AgentRunLimits(repairsPerOperation: 0))
        let (summary, _) = try await Self.ended(stream)
        #expect(summary.stage == .failed)
        #expect(fixture.host.calls.isEmpty)
        #expect(summary.toolCompletions.map(\.outcome.tag) == ["validation_error", "denied"], Comment(rawValue: summary.message))
    }

    @Test func wireEvidencePreservesUInt64WithoutFloatingPointRounding() {
        let outcome = Outcome.success(revision: UInt64.max, result: .null, summary: "exact")
        #expect(Outcome.decode(outcome.jsonText) == outcome)
        let progress = Outcome.jobProgress(jobID: "j", stage: "compute", done: UInt64.max - 1, total: UInt64.max)
        #expect(Outcome.decode(progress.jsonText) == progress)
    }
}

/// Protocol fake: metadata/schema conversion and DynamicProfile execution are real;
/// scripted answers are state-machine evidence only, never model or map qualification.
final class RunnerHost: AgentRunHost, Sendable {
    struct Call: Sendable {
        let operationID: String
        let arguments: String
        let expectedRevision: UInt64?
        let key: String?
    }
    private struct State {
        var outcomes: [String: [Outcome]]
        var manifestReads = 0
        var calls: [Call] = []
        var revision: UInt64 = 0
        var granted: [String] = []
        var revoked: [String] = []
        var nativeRevocations = 0
    }
    let engine = Engine()
    private let state: Mutex<State>
    private let manifestGate: RunnerManifestGate?
    private let boundInvocationHook: (@Sendable (Engine) throws -> Void)?
    private let bindingGate: RunnerManifestGate?
    private let bindings = Mutex<[any NativeHostRunInvoker]>([])
    init(outcomes: [String: [Outcome]] = [:], manifestGate: RunnerManifestGate? = nil,
         bindingGate: RunnerManifestGate? = nil,
         boundInvocationHook: (@Sendable (Engine) throws -> Void)? = nil) {
        state = Mutex(State(outcomes: outcomes))
        self.manifestGate = manifestGate
        self.boundInvocationHook = boundInvocationHook
        self.bindingGate = bindingGate
    }
    var createdBindings: [any NativeHostRunInvoker] { bindings.withLock { $0 } }
    func beginRun(documentID: String, capabilityScope: AgentCapabilityScope) throws -> any AgentRunBinding {
        let invoker = try engine.beginNativeAgentRun(documentID: documentID,
            allowedOperationIDs: capabilityScope.allowedOperationIDs.map { $0.sorted() },
            refuseConstrainedMutations: capabilityScope.refuseConstrainedMutations)
        bindings.withLock { $0.append(invoker) }
        bindingGate?.hold()
        return RunnerBinding(host: self, invoker: invoker)
    }
    var manifestReads: Int { state.withLock { $0.manifestReads } }
    var calls: [Call] { state.withLock { $0.calls } }
    var granted: [String] { state.withLock { $0.granted } }
    var revoked: [String] { state.withLock { $0.revoked } }
    var nativeRevocations: Int { state.withLock { $0.nativeRevocations } }
    func revokeNativePermissions() { state.withLock { $0.nativeRevocations += 1 } }
    func documentID() -> String { engine.documentId() }
    func capabilitiesJSON() -> String {
        let index = state.withLock { value in value.manifestReads += 1; return value.manifestReads }
        if index == 1 { manifestGate?.hold() }
        return engine.capabilitiesJson()
    }
    func describeCapability(id: String) throws -> String { try engine.describeCapability(id: id) }
    func currentRevision() -> UInt64 { state.withLock { $0.revision } }
    func invoke(operationID: String, argumentsJSON: String, expectedRevision: UInt64?, idempotencyKey: String?) throws -> String {
        if let scripted = scripted(operationID: operationID, argumentsJSON: argumentsJSON,
                                   expectedRevision: expectedRevision, idempotencyKey: idempotencyKey) { return scripted.jsonText }
        return recordActual(try engine.invoke(operationId: operationID, argumentsJson: argumentsJSON, expectedRevision: expectedRevision, idempotencyKey: idempotencyKey))
    }
    private func recordActual(_ raw: String) -> String {
        if let revision = Outcome.decode(raw).revision { state.withLock { $0.revision = revision } }
        return raw
    }
    private func scripted(operationID: String, argumentsJSON: String, expectedRevision: UInt64?, idempotencyKey: String?) -> Outcome? {
        let scripted = state.withLock { value -> Outcome? in
            value.calls.append(Call(operationID: operationID, arguments: argumentsJSON, expectedRevision: expectedRevision, key: idempotencyKey))
            guard var queue = value.outcomes[operationID], !queue.isEmpty else { return nil }
            let outcome = queue.removeFirst()
            value.outcomes[operationID] = queue
            if let revision = outcome.revision { value.revision = revision }
            return outcome
        }
        return scripted
    }
    func invokeBound(invoker: any NativeHostRunInvoker, operationID: String, argumentsJSON: String,
                     expectedRevision: UInt64?, idempotencyKey: String?) throws -> String {
        try boundInvocationHook?(engine)
        if invoker.isStopped || engine.documentId() != invoker.documentID {
            return try invoker.invoke(operationID: operationID, argumentsJSON: argumentsJSON,
                                      expectedRevision: expectedRevision, idempotencyKey: idempotencyKey)
        }
        if let scripted = scripted(operationID: operationID, argumentsJSON: argumentsJSON,
                                   expectedRevision: expectedRevision, idempotencyKey: idempotencyKey) { return scripted.jsonText }
        return recordActual(try invoker.invoke(operationID: operationID, argumentsJSON: argumentsJSON,
                                  expectedRevision: expectedRevision, idempotencyKey: idempotencyKey))
    }
    func invokeAuthorizedBound(invoker: any NativeHostRunInvoker, requestJSON: String) throws -> String {
        try boundInvocationHook?(engine)
        if invoker.isStopped || engine.documentId() != invoker.documentID { return try invoker.invokeAuthorized(requestJSON: requestJSON) }
        let request = try JSONValue.parse(requestJSON)
        let operationID = request["operation_id"]?.stringValue ?? ""
        if let scripted = scripted(operationID: operationID, argumentsJSON: request["arguments"]?.jsonText ?? "{}",
                                   expectedRevision: request["expected_revision"]?.doubleValue.map { UInt64($0) },
                                   idempotencyKey: request["idempotency_key"]?.stringValue) { return scripted.jsonText }
        return recordActual(try invoker.invokeAuthorized(requestJSON: requestJSON))
    }
    func approve(approvalID: String) throws { state.withLock { $0.granted.append(approvalID) } }
    func revoke(approvalID: String) { state.withLock { $0.revoked.append(approvalID) } }
    func invokeAuthorized(requestJSON: String) throws -> String {
        let request = try JSONValue.parse(requestJSON)
        let id = request["operation_id"]?.stringValue ?? ""
        let revision = request["expected_revision"]?.doubleValue.map { UInt64($0) }
        return try invoke(operationID: id, argumentsJSON: request["arguments"]?.jsonText ?? "{}",
                          expectedRevision: revision, idempotencyKey: request["idempotency_key"]?.stringValue)
    }
    func cancel(jobID: String) throws -> Bool { true }
    func invokeForDocument(documentID: String, operationID: String, argumentsJSON: String,
                           expectedRevision: UInt64?, idempotencyKey: String?) throws -> String {
        try boundInvocationHook?(engine)
        guard documentID == engine.documentId() else {
            return try engine.invokeAgentForDocument(documentId: documentID, operationId: operationID,
                                                     argumentsJson: argumentsJSON, expectedRevision: expectedRevision,
                                                     idempotencyKey: idempotencyKey)
        }
        return try invoke(operationID: operationID, argumentsJSON: argumentsJSON,
                          expectedRevision: expectedRevision, idempotencyKey: idempotencyKey)
    }
    func invokeAuthorizedForDocument(documentID: String, requestJSON: String) throws -> String {
        try boundInvocationHook?(engine)
        guard documentID == engine.documentId() else {
            return try engine.invokeAgentRequestForDocument(documentId: documentID, requestJson: requestJSON)
        }
        return try invokeAuthorized(requestJSON: requestJSON)
    }
}

/// Holds synchronous host metadata on its GCD worker while the test issues Stop.
private final class RunnerBinding: AgentRunBinding, Sendable {
    let host: RunnerHost
    let invoker: any NativeHostRunInvoker
    private let stopped = Mutex(false)
    init(host: RunnerHost, invoker: any NativeHostRunInvoker) { self.host = host; self.invoker = invoker }
    func capabilitiesJSON() -> String { host.capabilitiesJSON() }
    func describeCapability(id: String) throws -> String { try host.describeCapability(id: id) }
    func currentRevision() -> UInt64 { host.currentRevision() }
    func documentID() -> String { invoker.isStopped ? "" : host.documentID() }
    func stopCommitAdmission() {
        invoker.stop()
        let first = stopped.withLock { value in let first = !value; value = true; return first }
        if first { host.revokeNativePermissions() }
    }
    func revokeNativePermissions() { stopCommitAdmission() }
    func approve(approvalID: String) throws {
        guard !invoker.isStopped else { throw CancellationError() }
        try host.approve(approvalID: approvalID)
    }
    func revoke(approvalID: String) { host.revoke(approvalID: approvalID); invoker.revoke(approvalID: approvalID) }
    func cancel(jobID: String) throws -> Bool { try invoker.cancel(jobID: jobID) }
    func invoke(operationID: String, argumentsJSON: String, expectedRevision: UInt64?, idempotencyKey: String?) throws -> String {
        try host.invokeBound(invoker: invoker, operationID: operationID, argumentsJSON: argumentsJSON,
                             expectedRevision: expectedRevision, idempotencyKey: idempotencyKey)
    }
    func invokeAuthorized(requestJSON: String) throws -> String { try host.invokeAuthorizedBound(invoker: invoker, requestJSON: requestJSON) }
    func invokeForDocument(documentID: String, operationID: String, argumentsJSON: String, expectedRevision: UInt64?, idempotencyKey: String?) throws -> String {
        guard documentID == invoker.documentID else { throw AgentRunnerError.wrongDocument }
        return try invoke(operationID: operationID, argumentsJSON: argumentsJSON, expectedRevision: expectedRevision, idempotencyKey: idempotencyKey)
    }
    func invokeAuthorizedForDocument(documentID: String, requestJSON: String) throws -> String {
        guard documentID == invoker.documentID else { throw AgentRunnerError.wrongDocument }
        return try invokeAuthorized(requestJSON: requestJSON)
    }
    func authorizeUserConstraintRequest(requestJSON: String, userEventID: Int64) throws -> String {
        try invoker.authorizeUserConstraintRequest(requestJSON: requestJSON, userEventID: userEventID)
    }
    func authorizeHostContextRequest(requestJSON: String) throws -> String {
        try invoker.authorizeHostContextRequest(requestJSON: requestJSON)
    }
}

/// Holds synchronous host metadata/factory work while the test issues Stop.
final class RunnerManifestGate: Sendable {
    let entered = Latch()
    private let gate = DispatchSemaphore(value: 0)
    func hold() { entered.open(); gate.wait() }
    func release() { gate.signal() }
}

extension AgentRunnerTests {
    @Test func selectedSeamlessEvidenceReachesTheModelOffline() async throws {
        let layer = UUID().uuidString.lowercased()
        let arguments = JSONValue.object(["layer_id": .string(layer), "selected_s1m_only": .bool(true)])
        let report: JSONValue = .object([
            "layer_id": .string(layer), "dataset_id": .string("usgs.3dep-s1m"),
            "release_id": .string("saved-fixture"),
            "seamless_evidence": .array([.string("44 blend cells"), .string("110 unknown cells")]),
        ])
        try await inspectSavedSource(layer: layer, arguments: arguments, report: report,
            goal: "Where is this grid backed by surveyed one-metre detail?",
            answer: "The saved footprints include 44 blend cells. Source quality is unknown in 110 cells.")
    }

    @Test func selectedLookoutRightsReachTheModelWithoutAnAcquisitionProposal() async throws {
        let layer = UUID().uuidString.lowercased()
        let arguments = JSONValue.object(["layer_id": .string(layer), "selected_rights_only": .bool(true)])
        let report: JSONValue = .object([
            "layer_id": .string(layer), "dataset_id": .string("gnis.montana-lookout-sites"),
            "release_id": .string("fixture"), "attribution_text": .null,
            "rights": .object(["printing": .string("unknown"), "notice": .string("Review this edition in Catalog.")]),
        ])
        try await inspectSavedSource(layer: layer, arguments: arguments, report: report,
            goal: "Can I print the selected Montana lookouts layer?",
            answer: "Printing rights for this edition are unknown. Review the edition in Catalog.")
    }

    private func inspectSavedSource(layer: String, arguments: JSONValue, report: JSONValue,
                                    goal: String, answer: String) async throws {
        let selection: JSONValue = .object(["selected_layer_ids": .array([.string(layer)]), "stale": .array([])])
        let fixture = try await Self.harness([
            FakeTurn(steps: [.toolCall(name: "host_selection_get", argumentsJSON: "{}")]),
            FakeTurn(steps: [.toolCall(name: "catalog_source_describe", argumentsJSON: arguments.jsonText)]),
            FakeTurn(steps: [.text(answer)]),
        ], outcomes: [
            "host.selection.get": [.success(revision: 0, result: selection, summary: "One layer selected")],
            "catalog.source.describe": [.success(revision: 0, result: report, summary: "Saved edition")],
        ])
        let stream = fixture.runner.subscribe()
        _ = try await fixture.runner.start(goal: goal, profile: Self.profile)
        let (summary, _) = try await Self.ended(stream)
        #expect(summary.stage == .completed, Comment(rawValue: summary.message))
        #expect(summary.catalogPlan == nil && summary.stagedProposal == nil)
        #expect(fixture.host.calls.map(\.operationID) == ["host.selection.get", "catalog.source.describe"])
        let source = try #require(summary.toolCompletions.last)
        #expect(source.arguments == arguments)
        #expect(summary.presentationObservedKeys.contains(source.key))
        #expect(summary.resultDeliveries[source.key]?.presentedJSON == report.jsonText)
    }
}
