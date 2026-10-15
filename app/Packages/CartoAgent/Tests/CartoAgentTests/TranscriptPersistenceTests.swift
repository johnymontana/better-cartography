// Better Cartography — proprietary, see app/LICENSE.
import Foundation
import FoundationModels
import Testing
@testable import CartoAgent

@Suite(ConversationFixtureLifetime())
struct TranscriptPersistenceTests {
    @Test func aStoredTranscriptIsEquivalentWithoutItsReasoning() throws {
        let directory = try TemporaryDirectory()
        let id = ConversationFixtures.documentID()
        // Without the image (a decoded image is a re-encoded bitmap; see below).
        let transcript = Transcript(entries: try Fixtures.conversation().prefix(6))
        let run: UUID
        do {
            let (store, _) = try ConversationFixtures.open(ConversationFixtures.service(directory), id)
            run = try ConversationFixtures.seed(store).run
            try store.endRun(run, state: .completed, finalRevision: 4, transcript: transcript)
        }
        let (store, _) = try ConversationFixtures.open(ConversationFixtures.service(directory), id, revision: 4)
        let stored = try #require(store.run(run)?.transcript)
        let expected = Transcript(entries: transcript.filter { $0.id != "r1" })
        #expect(ConversationHandoff.equivalent(stored, expected))
        #expect(stored.map(\.id) == ["i", "p1", "tc1", "c1", "a1"])
        // Not one byte of the reasoning reached the file.
        let raw = try store.withConnection { (db) throws(ConversationStoreError) in
            try db.query("SELECT transcript_json FROM runs").compactMap { $0.string("transcript_json") }
        }.joined()
        #expect(!raw.isEmpty)
        #expect(!raw.contains("hidden thoughts"))
        #expect(!raw.contains("r1-s"))
    }

    @Test func imagesAreReplacedByAPlaceholder() throws {
        let directory = try TemporaryDirectory()
        let (store, _) = try ConversationFixtures.open(ConversationFixtures.service(directory),
                                                       ConversationFixtures.documentID())
        let run = try ConversationFixtures.seed(store).run
        try store.endRun(run, state: .completed, finalRevision: nil, transcript: try Fixtures.conversation())
        let stored = try #require(store.run(run)?.transcript)
        guard case .prompt(let prompt) = stored.first(where: { $0.id == "p2" }),
              case .text(let placeholder) = prompt.segments.last else {
            Issue.record("prompt p2 or its placeholder missing")
            return
        }
        #expect(placeholder.id == "img1")
        #expect(placeholder.content == ConversationStore.imagePlaceholder)
    }

    @Test func aRunWithoutATranscriptEndsCleanly() throws {
        let directory = try TemporaryDirectory()
        let (store, _) = try ConversationFixtures.open(ConversationFixtures.service(directory),
                                                       ConversationFixtures.documentID())
        let seeded = try ConversationFixtures.seed(store)
        try store.endRun(seeded.run, state: .cancelled, finalRevision: nil, transcript: nil)
        #expect(store.run(seeded.run)?.state == .cancelled)
        #expect(store.run(seeded.run)?.transcript == nil)
        let ended = try #require(store.events(conversationID: seeded.conversation).last)
        #expect(ended.kind == .runEnded)
        #expect(ended.payload?.json.contains(#""transcript_stored":"false""#) == true)
    }
}
