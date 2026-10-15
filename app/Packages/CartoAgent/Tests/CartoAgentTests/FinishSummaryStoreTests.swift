// Better Cartography — proprietary, see app/LICENSE.
import Foundation
import Testing
@testable import CartoAgent

@Suite(ConversationFixtureLifetime())
struct FinishSummaryStoreTests {
    @Test func terminalSummaryIsRecordedOnceWithConservativeDedupAndRunIsolation() throws {
        let directory = try TemporaryDirectory()
        let (store, _) = try ConversationFixtures.open(ConversationFixtures.service(directory), ConversationFixtures.documentID())
        let conversation = try store.createConversation(title: "Summary provenance")
        let run = try store.beginRun(conversationID: conversation, model: ConversationFixtures.model, goal: nil, baseRevision: 0)
        let prose = "Rivers are blue."
        try store.record(.init(conversationID: conversation, runID: run, kind: .agentResponse, text: prose))
        #expect(try store.endRun(run, state: .completed, finalRevision: 0, transcript: nil, finishSummary: "\n Rivers\t are  blue. ") == nil)
        let paraphrase = "The river stroke uses blue."
        #expect(try store.endRun(run, state: .completed, finalRevision: 0, transcript: nil, finishSummary: paraphrase) == paraphrase)
        #expect(try store.endRun(run, state: .completed, finalRevision: 0, transcript: nil, finishSummary: paraphrase) == nil)
        let question = "Rivers are blue?"
        #expect(try store.endRun(run, state: .completed, finalRevision: 0, transcript: nil, finishSummary: question) == question,
                "Punctuation changes meaning; it is not a duplicate")
        let otherRun = try store.beginRun(conversationID: conversation, model: ConversationFixtures.model, goal: nil, baseRevision: 0)
        #expect(try store.endRun(otherRun, state: .completed, finalRevision: 0, transcript: nil, finishSummary: prose) == prose)
        let responses = store.events(conversationID: conversation).filter { $0.kind == .agentResponse }
        #expect(responses.map(\.text) == [prose, paraphrase, question, prose])
        #expect(responses.filter { $0.runID == run }.count == 3)
    }

    @Test(arguments: [RunState.failed, .cancelled, .interrupted])
    func unsuccessfulRunCannotPersistASuccessfulFinishAnswer(state: RunState) throws {
        let directory = try TemporaryDirectory()
        let (store, _) = try ConversationFixtures.open(ConversationFixtures.service(directory), ConversationFixtures.documentID())
        let conversation = try store.createConversation(title: "Stopped")
        let run = try store.beginRun(conversationID: conversation, model: ConversationFixtures.model, goal: nil, baseRevision: 0)
        #expect(try store.endRun(run, state: state, finalRevision: 0, transcript: nil, finishSummary: "Done successfully.") == nil)
        #expect(store.events(conversationID: conversation).filter { $0.kind == .agentResponse }.isEmpty)
        #expect(store.run(run)?.state == state)
    }

    @Test func failedTerminalTransactionDoesNotLeaveAnOrphanedAnswer() throws {
        let directory = try TemporaryDirectory()
        let (store, _) = try ConversationFixtures.open(ConversationFixtures.service(directory), ConversationFixtures.documentID())
        let conversation = try store.createConversation(title: "Atomic answer")
        let run = try store.beginRun(conversationID: conversation, model: ConversationFixtures.model, goal: nil, baseRevision: 0)
        try store.withConnection { (db) throws(ConversationStoreError) in
            try db.run("CREATE TRIGGER refuse_terminal BEFORE UPDATE OF state ON runs BEGIN SELECT RAISE(FAIL, 'forced terminal failure'); END")
        }
        #expect(throws: ConversationStoreError.self) {
            try store.endRun(run, state: .completed, finalRevision: 0, transcript: nil, finishSummary: "The selected layer is Rivers.")
        }
        #expect(store.run(run)?.state == .running)
        #expect(store.events(conversationID: conversation).filter { $0.kind == .agentResponse || $0.kind == .runEnded }.isEmpty)
    }
}
