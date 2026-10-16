// Better Cartography — proprietary, see app/LICENSE.
import Foundation
import FoundationModels
import Testing
@testable import CartoAgent

@Suite(ConversationFixtureLifetime())
struct RetentionTests {
    static let kib = 1024

    @Test func anAttachmentOverItsBoundIsRefused() throws {
        let directory = try TemporaryDirectory()
        let (store, _) = try ConversationFixtures.open(ConversationFixtures.service(directory),
                                                       ConversationFixtures.documentID())
        let seeded = try ConversationFixtures.seed(store)
        #expect(throws: ConversationStoreError.overBudget(limit: 512 * Self.kib)) {
            _ = try store.addAttachment(eventID: seeded.prompt, kind: "thumbnail", mime: "image/png",
                                        data: Data(count: 512 * Self.kib + 1), revision: nil)
        }
        #expect(store.attachments().isEmpty)
    }

    @Test func thumbnailsOverTheDocumentBudgetAreEvictedOldestFirst() throws {
        let directory = try TemporaryDirectory()
        let service = ConversationFixtures.service(directory)
        try service.setRetention(RetentionPolicy(days: nil, maxThumbnailBytesPerDocument: 250 * Self.kib))
        let (store, _) = try ConversationFixtures.open(service, ConversationFixtures.documentID())
        let seeded = try ConversationFixtures.seed(store)
        var ids: [UUID] = []
        for index in 0..<3 {
            ids.append(try store.addAttachment(eventID: seeded.prompt, kind: "thumbnail", mime: "image/png",
                                               data: Data(repeating: UInt8(index), count: 100 * Self.kib), revision: 3))
        }
        let records = store.attachments()
        #expect(records.map(\.evicted) == [true, false, false])
        #expect(store.attachmentData(ids[0]) == nil)
        #expect(store.attachmentData(ids[2]) == Data(repeating: 2, count: 100 * Self.kib))
        // The record and its event stay.
        let evicted = store.events(conversationID: seeded.conversation).filter { $0.kind == .attachmentEvicted }
        #expect(evicted.map(\.attachmentID) == [ids[0]])
    }

    @Test func theTotalBudgetEvictsAcrossDocuments() throws {
        let directory = try TemporaryDirectory()
        let clock = TestClock()
        let service = ConversationFixtures.service(directory, clock: clock)
        let (old, _) = try ConversationFixtures.open(service, ConversationFixtures.documentID())
        let oldRun = try ConversationFixtures.seed(old)
        let oldAttachment = try old.addAttachment(eventID: oldRun.prompt, kind: "thumbnail", mime: "image/png",
                                                  data: Data(count: 200 * Self.kib), revision: nil)
        try old.endRun(oldRun.run, state: .completed, finalRevision: 3, transcript: nil)
        clock.advance(seconds: 60)
        let (new, _) = try ConversationFixtures.open(service, ConversationFixtures.documentID())
        let newRun = try ConversationFixtures.seed(new)
        let newAttachment = try new.addAttachment(eventID: newRun.prompt, kind: "thumbnail", mime: "image/png",
                                                  data: Data(count: 200 * Self.kib), revision: nil)
        try new.endRun(newRun.run, state: .completed, finalRevision: 3, transcript: nil)
        try service.setRetention(RetentionPolicy(days: nil, maxThumbnailBytesTotal: 300 * Self.kib))
        #expect(old.attachmentData(oldAttachment) == nil)
        #expect(new.attachmentData(newAttachment) != nil)
    }

    @Test func conversationsOlderThanTheRetentionDaysAreDeleted() throws {
        let directory = try TemporaryDirectory()
        let clock = TestClock()
        let service = ConversationFixtures.service(directory, clock: clock)
        let id = ConversationFixtures.documentID()
        let (store, _) = try ConversationFixtures.open(service, id)
        let stale = try ConversationFixtures.seed(store, title: "Old")
        try store.endRun(stale.run, state: .completed, finalRevision: 3, transcript: nil)
        clock.advance(days: 40)
        let fresh = try ConversationFixtures.seed(store, title: "Recent")
        try store.endRun(fresh.run, state: .completed, finalRevision: 3, transcript: nil)
        try service.setRetention(RetentionPolicy(days: 30))
        #expect(store.conversations().map(\.id) == [fresh.conversation])
        #expect(store.events(conversationID: stale.conversation).isEmpty)
        #expect(store.run(stale.run) == nil)
        let pruned = store.allEvents().filter { $0.kind == .retentionPruned }
        #expect(pruned.count == 1)
        #expect(pruned.first?.payload?.json.contains(#""conversations_removed":"1""#) == true)
        // Persisted: a new service reads it, and prunes at open.
        let reread = ConversationFixtures.service(directory, clock: clock)
        #expect(reread.retention.days == 30)
        clock.advance(days: 31)
        let (reopened, _) = try ConversationFixtures.open(reread, id)
        #expect(reopened.conversations().isEmpty)
        // Keep forever keeps everything.
        try reread.setRetention(RetentionPolicy(days: nil))
        _ = try ConversationFixtures.seed(reopened, title: "Kept")
        clock.advance(days: 1000)
        #expect(try reread.prune(now: clock.now) == 0)
        #expect(reopened.conversations().count == 1)
    }

    @Test func removingDeletesTheDatabaseAndItsCompanions() throws {
        let directory = try TemporaryDirectory()
        let service = ConversationFixtures.service(directory)
        let first = ConversationFixtures.documentID()
        let second = ConversationFixtures.documentID()
        let (store, _) = try ConversationFixtures.open(service, first)
        let completed = try ConversationFixtures.seed(store)
        try store.endRun(completed.run, state: .completed, finalRevision: 3, transcript: nil)
        _ = try ConversationFixtures.open(service, second)
        let files = ConversationService.companionFiles(of: store.fileURL)
        #expect(FileManager.default.fileExists(atPath: files[0].path))
        #expect(FileManager.default.fileExists(atPath: files[1].path)) // -wal, while open
        try service.remove(documentID: first)
        #expect(files.allSatisfy { !FileManager.default.fileExists(atPath: $0.path) })
        #expect(service.documents() == [second])
        try service.removeAll()
        #expect(service.documents().isEmpty)
        let left = try FileManager.default.contentsOfDirectory(atPath: service.rootDirectory.path)
        #expect(left.allSatisfy { !$0.contains(".sqlite") })
        // A new open starts empty.
        let (fresh, _) = try ConversationFixtures.open(service, first)
        #expect(fresh.conversations().isEmpty)
    }

    @Test func removingOneConversationLeavesTheOthers() throws {
        let directory = try TemporaryDirectory()
        let (store, _) = try ConversationFixtures.open(ConversationFixtures.service(directory),
                                                       ConversationFixtures.documentID())
        let a = try ConversationFixtures.seed(store, title: "A")
        let b = try ConversationFixtures.seed(store, title: "B")
        try store.setEffect(OperationKey(runID: a.run, index: 1), status: .committed, jobID: nil, revisionBefore: 1,
                            revisionAfter: 2, flags: [])
        try store.endRun(a.run, state: .completed, finalRevision: 2, transcript: nil)
        try store.removeConversation(a.conversation)
        #expect(store.conversations().map(\.id) == [b.conversation])
        #expect(store.effects(runID: a.run).isEmpty)
        #expect(store.events(conversationID: a.conversation).isEmpty)
        #expect(throws: ConversationStoreError.notFound("conversation \(a.conversation.key)")) {
            try store.removeConversation(a.conversation)
        }
    }

    @Test func theHistoryExportHoldsTextAndProvenanceWithoutCredentialsOrBlobs() throws {
        let directory = try TemporaryDirectory()
        let service = ConversationFixtures.service(directory)
        let id = ConversationFixtures.documentID()
        let (store, _) = try ConversationFixtures.open(service, id, packagePath: "/Volumes/Work/Client.bcarto")
        let seeded = try ConversationFixtures.seed(store, prompt: "Add tiles from https://user:hunter2@tiles.example/{z}")
        _ = try store.addAttachment(eventID: seeded.prompt, kind: "thumbnail", mime: "image/png",
                                    data: Data("PNGBYTES-MARKER".utf8), revision: 3)
        let key = OperationKey(runID: seeded.run, index: 1)
        try store.setEffect(key, status: .committed, jobID: nil, revisionBefore: 3, revisionAfter: 4, flags: [])
        try store.endRun(seeded.run, state: .completed, finalRevision: 4,
                         transcript: Transcript(entries: try Fixtures.conversation().prefix(6)))
        let url = directory.url.appending(path: "history.json")
        try service.exportHistory(documentID: id, conversationID: nil, to: url)
        let text = try String(contentsOf: url, encoding: .utf8)
        #expect(!text.contains("hunter2"))
        #expect(text.contains("tiles.example"))
        #expect(!text.contains("PNGBYTES-MARKER"))
        #expect(!text.contains("hidden thoughts"))
        #expect(!text.contains("Client.bcarto"))
        let object = try #require(try JSONSerialization.jsonObject(with: Data(contentsOf: url)) as? [String: Any])
        #expect(object["schema_version"] as? Int == 1)
        for key in ["document", "conversations", "runs", "events", "effects", "approvals", "constraints", "questions",
                    "attachments", "sessions"] {
            #expect(object[key] != nil, "missing \(key)")
        }
        #expect((object["document"] as? [String: Any])?["document_id"] as? String == id)
        let events = try #require(object["events"] as? [[String: Any]])
        #expect(events.contains { $0["kind"] as? String == "user.prompt" && ($0["text"] as? String)?.contains("Add tiles") == true })
        let effects = try #require(object["effects"] as? [[String: Any]])
        #expect(effects.first?["revision_after"] as? Int == 4)
        let runs = try #require(object["runs"] as? [[String: Any]])
        #expect((runs.first?["transcript_json"] as? String)?.contains("There are three layers.") == true)
        // One conversation only.
        let other = try ConversationFixtures.seed(store, title: "Other")
        try service.exportHistory(documentID: id, conversationID: other.conversation, to: url)
        let single = try #require(try JSONSerialization.jsonObject(with: Data(contentsOf: url)) as? [String: Any])
        #expect((single["conversations"] as? [[String: Any]])?.count == 1)
        #expect((single["runs"] as? [[String: Any]])?.count == 1)
    }
}
