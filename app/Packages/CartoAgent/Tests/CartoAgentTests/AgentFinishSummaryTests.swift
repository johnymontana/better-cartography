// Better Cartography — proprietary, see app/LICENSE.
import Foundation
import FoundationModels
import Testing
@testable import CartoAgent

/// Real SDK/runner/store paths with scripted model turns. These establish the
/// presentation contract, not local-model quality or hardware qualification.
@Suite(ConversationFixtureLifetime(), .timeLimit(.minutes(1)), .serialized)
struct AgentFinishSummaryTests {
    static let answer = "The selected layer is MLX Rivers. Its current stroke color is #1D4ED8, stroke width is 2 points, and opacity is 60 percent."

    static func finish(_ text: String, outcome: CompletionKind = .done) -> FakeTurn {
        FakeTurn(steps: [.toolCall(name: "finish", argumentsJSON: JSONValue.object([
            "summary": .string(text), "outcome": .string(outcome.rawValue)
        ]).jsonText)])
    }

    @Test func substantiveFinishOnlyAnswerIsGeneratedTextAndSurvivesStoreReopenOnce() async throws {
        let fixture = try await AgentRunnerTests.harness([
            FakeTurn(steps: [.toolCall(name: "layer_tree_list", argumentsJSON: "{}")]),
            Self.finish(Self.answer),
        ], capabilityScope: .interactivePreview)
        let events = fixture.runner.subscribe()
        let run = try await fixture.runner.start(goal: "Inspect the selected layer without changing anything", profile: AgentRunnerTests.profile)
        let (summary, delivered) = try await AgentRunnerTests.ended(events)
        #expect(summary.stage == .completed && summary.completion == .done)
        #expect(summary.finishSummary == Self.answer)
        #expect(summary.toolCompletions.map(\.operationID) == ["layer.tree.list"])
        #expect(summary.toolCompletions.map(\.outcome.tag) == ["success"])
        #expect(summary.finalRevision == 0 && fixture.host.engine.revision() == 0)
        #expect(!summary.message.contains(Self.answer), "The model answer must not become the verified run status")
        #expect(!delivered.contains { if case .modelText = $0.value { true } else { false } }, "This exercises the missing finish-only response")
        let conversation = try #require(fixture.store.run(run)?.conversationID)
        let responses = fixture.store.events(conversationID: conversation).filter { $0.kind == .agentResponse }
        #expect(responses.map(\.text) == [Self.answer])
        #expect(responses.first?.payload?.json.contains("finish.summary") == true)
        fixture.store.close()
        let (reopened, _) = try ConversationFixtures.open(ConversationFixtures.service(fixture.directory), fixture.host.documentID())
        #expect(reopened.run(run)?.state == .completed)
        #expect(reopened.events(conversationID: conversation).filter { $0.kind == .agentResponse }.map(\.text) == [Self.answer])
        #expect(reopened.effects(runID: run).isEmpty, "A generated answer cannot create an engine effect")
    }

    /// #731: prose after a verified edit, with no finish call, gets one nudge; the
    /// model then calls finish (or the status says its text is unverified).
    @Test func proseAfterSuccessfulEditIsNudgedOnceThenFinishes() async throws {
        let renamed: [String: [Outcome]] = ["layer.name.set": [.success(revision: 1, result: .bool(true), summary: "Layer renamed")]]
        let fixture = try await AgentRunnerTests.harness([
            FakeTurn(steps: [.toolCall(name: "layer_name_set", argumentsJSON: #"{"layer_id":"layer","name":"Streams"}"#)]),
            FakeTurn(steps: [.text("Renamed. The native preview is awaiting Apply or Discard.")]),
            Self.finish("Renamed Rivers to Streams at revision 1."),
        ], outcomes: renamed)
        let events = fixture.runner.subscribe()
        let run = try await fixture.runner.start(goal: "Rename the Rivers layer to Streams.", profile: AgentRunnerTests.profile)
        let (summary, _) = try await AgentRunnerTests.ended(events)
        #expect(summary.stage == .completed && summary.completion == .done)
        #expect(fixture.provider.model.turnsPlayed == 3)
        let transcript = try #require(fixture.store.run(run)?.transcript)
        #expect(transcript.contains { entry in
            guard case .prompt(let prompt) = entry else { return false }
            return prompt.segments.contains { if case .text(let t) = $0 { t.content.contains("ended without calling finish") } else { false } }
        })

        let unfinished = try await AgentRunnerTests.harness([
            FakeTurn(steps: [.toolCall(name: "layer_name_set", argumentsJSON: #"{"layer_id":"layer","name":"Streams"}"#)]),
            FakeTurn(steps: [.text("Renamed. The native preview is awaiting Apply or Discard.")]),
            FakeTurn(steps: [.text("Done, renamed.")]),
        ], outcomes: renamed)
        let stream = unfinished.runner.subscribe()
        _ = try await unfinished.runner.start(goal: "Rename the Rivers layer to Streams.", profile: AgentRunnerTests.profile)
        let (ended, _) = try await AgentRunnerTests.ended(stream)
        #expect(ended.stage == .completed && ended.completion == nil && ended.finishSummary == nil)
        #expect(ended.message.contains("ended without calling finish"))
        #expect(ended.message.contains("layer.name.set: Layer renamed"))
        #expect(unfinished.provider.model.turnsPlayed == 3, "one nudge, never a second")
    }

    @Test(arguments: ["", " \n\t "], [CompletionKind.done, .blocked, .refused])
    func emptyFinishDoesNotCreateAnEmptyResponse(text: String, outcome: CompletionKind) async throws {
        let fixture = try await AgentRunnerTests.harness([Self.finish(text, outcome: outcome)])
        let events = fixture.runner.subscribe()
        let run = try await fixture.runner.start(goal: "Inspect", profile: AgentRunnerTests.profile)
        let (summary, _) = try await AgentRunnerTests.ended(events)
        let conversation = try #require(fixture.store.run(run)?.conversationID)
        #expect(summary.stage == .failed && summary.finishSummary == nil)
        #expect(summary.message.contains("no answer") && summary.message.contains("incomplete"))
        #expect(fixture.store.events(conversationID: conversation).filter { $0.kind == .agentResponse }.isEmpty)
    }

    @Test func failedToolAndFalseDoneSummaryRetainActualFailureAndPartialEvidence() async throws {
        let fixture = try await AgentRunnerTests.harness([
            FakeTurn(steps: [.toolCall(name: "layer_opacity_set", argumentsJSON: #"{"layer_id":"layer","opacity":0.6}"#)]),
            FakeTurn(steps: [.toolCall(name: "layer_opacity_set", argumentsJSON: #"{"layer_id":"layer","opacity":0.8}"#)]),
            Self.finish("All requested edits succeeded."),
        ], outcomes: [
            "layer.opacity.set": [.success(revision: 1, result: .bool(true), summary: "Opacity changed"),
                                  .failed(message: "Actual second edit failed")],
        ])
        let events = fixture.runner.subscribe()
        let run = try await fixture.runner.start(goal: "Set layer opacity", profile: AgentRunnerTests.profile)
        let (summary, _) = try await AgentRunnerTests.ended(events)
        #expect(summary.stage == .failed && summary.finishSummary == nil)
        #expect(summary.completion == .done)
        #expect(summary.toolCompletions.map(\.outcome.tag) == ["success", "failed"])
        #expect(summary.message.contains("partial") && !summary.message.contains("All requested edits succeeded"))
        #expect(fixture.store.effects(runID: run).first?.status == .committed)
        let conversation = try #require(fixture.store.run(run)?.conversationID)
        #expect(fixture.store.events(conversationID: conversation).filter { $0.kind == .agentResponse }.isEmpty)
    }

    @Test func stoppingAfterVisibleProseKeepsThePartialResponseAndRejectsTheLaterFinish() async throws {
        let partial = "I inspected the layer list; I have not changed the map."
        let directory = try TemporaryDirectory()
        let host = RunnerHost()
        let (store, _) = try ConversationFixtures.open(ConversationFixtures.service(directory), host.documentID())
        let conversation = try store.createConversation(title: "Stop with late output")
        let provider = LateSummaryProvider(partial: partial)
        defer { provider.release.open() }
        let coordinator = ResourceCoordinator(profile: .higher, pressure: FakeMemoryPressureSource(), thermal: FakeThermalStateSource())
        await coordinator.register(provider, role: .text)
        let runner = AgentRunner(documentID: host.documentID(), host: host, coordinator: coordinator, store: store, conversationID: conversation)
        ConversationFixtureScope.current?.track(runner, coordinator: coordinator)
        let events = runner.subscribe()
        let run = try await runner.start(goal: "Inspect the map", profile: AgentRunnerTests.profile)
        var terminal: AgentRunSummary?
        var visible: [String] = []
        for await event in events {
            if case .modelText(let text) = event.value {
                visible.append(text)
                runner.stop()
                await provider.cancelled.wait() // Explicit cancellation acknowledgement.
                provider.release.open() // Now deliver a deliberately late provider result.
            }
            if case .ended(let summary) = event.value { terminal = summary; break }
        }
        let summary = try #require(terminal)
        #expect(summary.stage == .cancelled && summary.finishSummary == nil)
        #expect(summary.toolCompletions.isEmpty)
        #expect(visible == [partial], "A provider's post-Stop text is not accepted")
        #expect(store.events(conversationID: conversation).filter { $0.kind == .agentResponse }.map(\.text) == [partial])
        #expect(store.run(run)?.state == .cancelled)
    }

    @Test(arguments: [false, true])
    func finishBoundaryRetainsStreamedProseAndDeduplicatesOnlyEquivalentSummary(duplicate: Bool) async throws {
        let prose = "The layer list is empty."
        let detail = duplicate ? " \nThe layer\tlist is empty. " : "There are no layers to edit; import a layer before changing its style."
        let fixture = try await AgentRunnerTests.harness([
            FakeTurn(steps: [.text(prose), .toolCall(name: "layer_tree_list", argumentsJSON: "{}")]),
            Self.finish(detail),
        ])
        let events = fixture.runner.subscribe()
        let run = try await fixture.runner.start(goal: "List the layers", profile: AgentRunnerTests.profile)
        let (summary, _) = try await AgentRunnerTests.ended(events)
        #expect(summary.stage == .completed && summary.finishSummary == (duplicate ? nil : detail))
        let conversation = try #require(fixture.store.run(run)?.conversationID)
        #expect(fixture.store.events(conversationID: conversation).filter { $0.kind == .agentResponse }.map(\.text) == (duplicate ? [prose] : [prose, detail]))
    }

    @Test(arguments: [CompletionKind.blocked, .refused])
    func blockedAndRefusedExplanationsRemainTheUnsuccessfulStatus(disposition: CompletionKind) async throws {
        let reason = "The requested terrain operation is unavailable in this preview."
        let fixture = try await AgentRunnerTests.harness([Self.finish(reason, outcome: disposition)])
        let events = fixture.runner.subscribe()
        _ = try await fixture.runner.start(goal: "Inspect terrain availability", profile: AgentRunnerTests.profile)
        let (summary, _) = try await AgentRunnerTests.ended(events)
        #expect(summary.stage == .failed && summary.message.hasPrefix(reason))
        #expect(summary.completion == disposition && summary.finishSummary == nil)
    }
}

/// A deliberately uncooperative provider for the runner's Stop boundary. The test
/// explicitly releases it after cancellation acknowledgement; no timing race or
/// assumption about the SDK's text-coalescing schedule controls the result.
private struct LateSummaryProvider: AgentModelProvider {
    let partial: String
    let release = Latch()
    let cancelled = Latch()
    var identity: ModelIdentity { Fixtures.textIdentity }
    var role: ModelRole { .text }
    func availability() async -> ProviderAvailability { .available }
    func capabilityReport() async -> CapabilityReport { await Fixtures.textProvider([]).capabilityReport() }
    func load(progress: @Sendable @escaping (LoadProgress) -> Void) async throws { progress(.init(stage: .ready, fraction: 1)) }
    func warmUp() async throws {}
    func unload() async {}
    var lifecycleEvents: AsyncStream<ProviderLifecycleEvent> { AsyncStream { $0.finish() } }
    func generate(_ request: GenerationRequest) -> GenerationHandle {
        GenerationHandle.start { handle in
            handle.emit(.partialText(partial))
            await withTaskCancellationHandler { await release.wait() } onCancel: { cancelled.open() }
            handle.emit(.partialText("Everything is done successfully."))
            return GenerationResult(transcript: Transcript(entries: []), text: "Everything is done successfully.", total: .zero)
        }
    }
}
