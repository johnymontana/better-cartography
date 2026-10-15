// Better Cartography — proprietary, see app/LICENSE.
import Foundation
import FoundationModels
import Testing
@testable import CartoAgent

@Suite(ConversationFixtureLifetime(), .serialized, .timeLimit(.minutes(1)))
struct AgentContinuationTests {
    @Test func capturedCompletedTranscriptDoesNotResumeAndExplicitNextPromptPreservesPriorResponse() async throws {
        let fixture = try await AgentRunnerTests.harness([
            FakeTurn(steps: [.text("First verified conversation response.")]),
            FakeTurn(steps: [.text("Second explicit response.")])
        ])
        let firstEvents = fixture.runner.subscribe()
        let firstID = try await fixture.runner.start(goal: "First prompt", profile: AgentRunnerTests.profile)
        let (first, _) = try await AgentRunnerTests.ended(firstEvents)
        #expect(first.stage == .completed && fixture.provider.model.turnsPlayed == 1)
        let captured = try #require(try await fixture.runner.continuationTranscript())
        #expect(String(decoding: try JSONEncoder().encode(captured), as: UTF8.self).contains("First verified conversation response"))
        #expect(fixture.provider.model.turnsPlayed == 1)
        #expect(await fixture.runner.stage == .completed)
        #expect(fixture.store.run(firstID)?.state == .completed)
        let nextEvents = fixture.runner.subscribe()
        let nextID = try await fixture.runner.start(goal: "Second explicit prompt", profile: AgentRunnerTests.profile, history: captured)
        let (next, _) = try await AgentRunnerTests.ended(nextEvents)
        #expect(next.stage == .completed && fixture.provider.model.turnsPlayed == 2)
        let stored = try #require(fixture.store.run(nextID)?.transcript)
        let text = String(decoding: try JSONEncoder().encode(stored), as: UTF8.self)
        #expect(text.contains("First verified conversation response") && text.contains("Second explicit response"))
    }

    @Test func failedTerminalTranscriptRetainsVerifiedFactsForAnExplicitNextGoal() async throws {
        let fixture = try await AgentRunnerTests.harness([
            FakeTurn(steps: [.toolCall(name: "layer_tree_list", argumentsJSON: "{}")]),
            FakeTurn(steps: [.toolCall(name: "layer_tree_list", argumentsJSON: "{}")]),
            FakeTurn(steps: [.text("Actual earlier read facts remain recorded.")])
        ], outcomes: ["layer.tree.list": [
            .success(revision: 0, result: .null, summary: "Actual first read"),
            .denied(reasonCode: "policy.refused", scope: "layer.tree.list")
        ]])
        let events = fixture.runner.subscribe()
        let id = try await fixture.runner.start(goal: "List layers", profile: AgentRunnerTests.profile)
        let (summary, _) = try await AgentRunnerTests.ended(events)
        #expect(summary.stage == .failed && summary.toolCompletions.count == 2)
        #expect(fixture.store.run(id)?.state == .failed)
        let transcript = try #require(try await fixture.runner.continuationTranscript())
        let text = String(decoding: try JSONEncoder().encode(transcript), as: UTF8.self)
        #expect(text.contains("Actual first read") && text.contains("policy.refused"))
        #expect(await fixture.runner.stage == .failed)
    }

    @Test func continuationWhileActiveRefusesAndNeverMintsAnotherRun() async throws {
        let fixture = try await AgentRunnerTests.harness([FakeTurn(steps: [.delay(.seconds(30)), .text("Cancelled text")])])
        let events = fixture.runner.subscribe()
        let id = try await fixture.runner.start(goal: "Keep running", profile: AgentRunnerTests.profile)
        await #expect(throws: AgentRunnerError.busy) { try await fixture.runner.continuationTranscript() }
        fixture.runner.stop()
        let (summary, _) = try await AgentRunnerTests.ended(events)
        #expect(summary.stage == .cancelled)
        #expect(fixture.store.run(id)?.state == .cancelled)
    }
}
