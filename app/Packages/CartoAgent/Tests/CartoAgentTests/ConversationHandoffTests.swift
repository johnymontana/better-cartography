// Better Cartography — proprietary, see app/LICENSE.
import Foundation
import FoundationModels
import Testing
@testable import CartoAgent

struct ConversationHandoffTests {
    static let roomy = ContextBudget(contextTokens: 100_000, reservedOutputTokens: 1_000)

    @Test func reasoningIsDroppedAndEverythingElseKeptVerbatim() throws {
        let transcript = try Fixtures.conversation()
        let plan = try ConversationHandoff.prepare(transcript: transcript, from: Fixtures.visionProvider([]),
                                                   to: Fixtures.visionProvider([]), budget: Self.roomy, inFlight: nil)
        #expect(plan.droppedEntryIDs == ["r1"])
        #expect(plan.replacedAttachmentIDs.isEmpty)
        #expect(plan.transcript.map(\.id) == ["i", "p1", "tc1", "c1", "a1", "p2", "a2"])
        #expect(Array(plan.transcript) == transcript.filter { $0.id != "r1" })
        #expect(plan.estimate.method == .approximate)
    }

    @Test func attachmentsBecomePlaceholdersForATargetWithoutVision() throws {
        let plan = try ConversationHandoff.prepare(transcript: try Fixtures.conversation(), from: Fixtures.visionProvider([]),
                                                   to: Fixtures.textProvider([]), budget: Self.roomy, inFlight: nil)
        #expect(plan.replacedAttachmentIDs == ["img1"])
        guard case .prompt(let prompt) = plan.transcript.first(where: { $0.id == "p2" }) else {
            Issue.record("prompt p2 missing")
            return
        }
        #expect(prompt.segments.count == 2)
        guard case .text(let placeholder) = prompt.segments[1] else {
            Issue.record("attachment not replaced")
            return
        }
        #expect(placeholder.id == "img1")
        #expect(placeholder.content == "[image omitted: not supported by test/text]")
    }

    @Test func compactionDropsTheOldestWholeTurnAndNeverSplitsAToolCall() throws {
        let transcript = try Fixtures.conversation()
        let full = try ConversationHandoff.prepare(transcript: transcript, targetName: "t", targetHasVision: true,
                                                   budget: Self.roomy, counter: nil)
        let latest = try ConversationHandoff.prepare(
            transcript: Transcript(entries: transcript.filter { ["i", "p2", "a2"].contains($0.id) }),
            targetName: "t", targetHasVision: true, budget: Self.roomy, counter: nil)
        // Room for the instructions and the latest turn, not for the first turn too.
        let budget = ContextBudget(contextTokens: latest.estimate.tokens + 10, reservedOutputTokens: 10)
        #expect(full.estimate.tokens > budget.promptTokens)
        let plan = try ConversationHandoff.prepare(transcript: transcript, targetName: "t", targetHasVision: true,
                                                   budget: budget, counter: nil)
        #expect(plan.transcript.map(\.id) == ["i", "p2", "a2"])
        #expect(plan.droppedEntryIDs == ["p1", "r1", "tc1", "c1", "a1"])
        #expect(plan.estimate.tokens <= budget.promptTokens)
    }

    @Test func aPinnedTurnSurvivesCompactionAndTheNextOldestGoes() throws {
        // i · turn p1 (a confirmed constraint) · turn p2 · turn p3 (latest).
        let base = try Fixtures.conversation()
        let entries = Array(base.prefix(6)) + [
            .prompt(Transcript.Prompt(id: "p2", segments: [Fixtures.text("p2-s", "Make the oceans a much darker blue than now.")])),
            .response(Transcript.Response(id: "a2", segments: [Fixtures.text("a2-s", "Done: the ocean fill is now navy.")])),
            .prompt(Transcript.Prompt(id: "p3", segments: [Fixtures.text("p3-s", "Export it.")])),
            .response(Transcript.Response(id: "a3", segments: [Fixtures.text("a3-s", "Exported.")])),
        ]
        let transcript = Transcript(entries: entries)
        let kept = Transcript(entries: entries.filter { ["i", "p1", "tc1", "c1", "a1", "p3", "a3"].contains($0.id) })
        let keptTokens = try ConversationHandoff.prepare(transcript: kept, targetName: "t", targetHasVision: true,
                                                         budget: Self.roomy, counter: nil).estimate.tokens
        let budget = ContextBudget(contextTokens: keptTokens + 12, reservedOutputTokens: 10)

        let unpinned = try ConversationHandoff.prepare(transcript: transcript, targetName: "t", targetHasVision: true,
                                                       budget: budget, counter: nil)
        #expect(!unpinned.transcript.contains { $0.id == "p1" })

        let plan = try ConversationHandoff.prepare(transcript: transcript, targetName: "t", targetHasVision: true,
                                                   budget: budget, counter: nil, pinnedEntryIDs: ["p1"])
        #expect(plan.transcript.map(\.id) == ["i", "p1", "tc1", "c1", "a1", "p3", "a3"])
        #expect(plan.droppedEntryIDs == ["r1", "p2", "a2"])
        #expect(plan.estimate.tokens <= budget.promptTokens)
    }

    @Test func aCodableRoundTripIsEquivalentButRenumbersToolArguments() throws {
        // Without the image: a decoded image attachment is a re-encoded bitmap, not
        // the original value, which is #324's concern for stored transcripts.
        let transcript = Transcript(entries: try Fixtures.conversation().prefix(6))
        let decoded = try JSONDecoder().decode(Transcript.self, from: JSONEncoder().encode(transcript))
        #expect(ConversationHandoff.equivalent(decoded, transcript))
        #expect(decoded.map(\.id) == transcript.map(\.id))
        // A changed argument or call id is not equivalent.
        var edited = transcript
        let call = Transcript.ToolCall(id: "c1", toolName: "countLayers", arguments: try GeneratedContent(json: #"{"x":1}"#))
        edited[3] = .toolCalls(Transcript.ToolCalls(id: "tc1", [call]))
        #expect(!ConversationHandoff.equivalent(edited, transcript))
        let renamed = Transcript.ToolCall(id: "c2", toolName: "countLayers", arguments: try GeneratedContent(json: "{}"))
        edited[3] = .toolCalls(Transcript.ToolCalls(id: "tc1", [renamed]))
        #expect(!ConversationHandoff.equivalent(edited, transcript))
    }

    @Test func aTokenizerIsUsedWhenTheTargetHasOne() throws {
        let plan = try ConversationHandoff.prepare(transcript: try Fixtures.conversation(), targetName: "t", targetHasVision: true,
                                                   budget: Self.roomy, counter: { $0.split(separator: " ").count })
        #expect(plan.estimate.method == .tokenizer)
        #expect(plan.estimate.tokens > 0)
    }

    @Test func aBudgetTooSmallForTheLatestTurnIsContextExceeded() throws {
        #expect(throws: ProviderError.contextExceeded) {
            try ConversationHandoff.prepare(transcript: try Fixtures.conversation(), targetName: "t", targetHasVision: true,
                                            budget: ContextBudget(contextTokens: 5, reservedOutputTokens: 1), counter: nil)
        }
    }

    @Test func handoffIsRefusedWhileAGenerationIsInFlight() async throws {
        let source = Fixtures.textProvider([FakeTurn(steps: [.delay(.seconds(10)), .text("late")])])
        let handle = source.generate(GenerationRequest(prompt: Prompt("Slow")))
        #expect(throws: ProviderError.generationInFlight) {
            try ConversationHandoff.prepare(transcript: try Fixtures.conversation(), from: source, to: Fixtures.visionProvider([]),
                                            budget: Self.roomy, inFlight: handle)
        }
        handle.cancel()
        _ = await Fixtures.events(handle)
        #expect(handle.isFinished)
        let plan = try ConversationHandoff.prepare(transcript: try Fixtures.conversation(), from: source,
                                                   to: Fixtures.visionProvider([]), budget: Self.roomy, inFlight: handle)
        #expect(plan.transcript.count == 7)
    }

    @Test func aHandedOffTranscriptContinuesInANewSessionWithoutReplayingTools() async throws {
        // A real turn with a tool call on the source…
        let tool = CountingTool()
        let source = Fixtures.textProvider([
            FakeTurn(steps: [.toolCall(name: "countLayers", argumentsJSON: "{}")]),
            FakeTurn(steps: [.text("There are three layers.")]),
        ])
        let first = try await source.generate(GenerationRequest(instructions: "Help.", prompt: Prompt("How many layers?"),
                                                                tools: [tool])).result()
        #expect(tool.counter.count == 1)

        // …handed to another provider, whose follow-up answers from the transcript.
        let target = Fixtures.visionProvider([FakeTurn(steps: [.text("None are hidden.")])])
        let plan = try ConversationHandoff.prepare(transcript: first.transcript, from: source, to: target,
                                                   budget: Self.roomy, inFlight: nil)
        let decoded = try JSONDecoder().decode(Transcript.self, from: JSONEncoder().encode(plan.transcript))
        #expect(ConversationHandoff.equivalent(decoded, plan.transcript))
        let second = try await target.generate(GenerationRequest(transcript: plan.transcript, prompt: Prompt("Which are hidden?"),
                                                                 tools: [tool])).result()
        #expect(tool.counter.count == 1)
        #expect(second.toolCallNames.isEmpty)
        #expect(Array(second.transcript.prefix(plan.transcript.count)) == Array(plan.transcript))
        #expect(second.transcript.map(\.kindName) == ["instructions", "prompt", "toolCalls", "toolOutput", "response", "prompt", "response"])
        #expect(second.text == "None are hidden.")
    }
}
