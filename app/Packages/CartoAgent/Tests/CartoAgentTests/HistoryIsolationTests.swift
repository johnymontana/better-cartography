// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import Testing
@testable import CartoAgent

@Suite(ConversationFixtureLifetime())
struct HistoryIsolationTests {
    @Test func twoDocumentsKeepSeparateFilesAndNothingLeaks() throws {
        let directory = try TemporaryDirectory()
        let service = ConversationFixtures.service(directory)
        let first = ConversationFixtures.documentID()
        let second = ConversationFixtures.documentID()
        let (a, _) = try ConversationFixtures.open(service, first)
        let (b, _) = try ConversationFixtures.open(service, second)
        let finished = try ConversationFixtures.seed(a, title: "First", prompt: "secret plan for map one")
        try a.endRun(finished.run, state: .completed, finalRevision: 3, transcript: nil)
        _ = try ConversationFixtures.seed(b, title: "Second", prompt: "other words for map two")
        #expect(a.fileURL != b.fileURL)
        #expect(a.conversations().map(\.title) == ["First"])
        #expect(b.conversations().map(\.title) == ["Second"])
        #expect(!b.allEvents().contains { $0.text?.contains("secret plan") == true })
        #expect(Set(service.documents()) == [first, second])
        // Removing one leaves the other.
        try service.remove(documentID: first)
        #expect(service.documents() == [second])
        let (reopened, _) = try ConversationFixtures.open(service, second)
        #expect(reopened.conversations().map(\.title) == ["Second"])
    }

    @Test func aForkedCopyStartsEmptyAndRecordsItsParent() throws {
        let directory = try TemporaryDirectory()
        let service = ConversationFixtures.service(directory)
        // The engine's own Duplicate path (#496): a new id, the old one its parent.
        let engine = Engine()
        let original = engine.documentId()
        let (parent, _) = try ConversationFixtures.open(service, original)
        _ = try ConversationFixtures.seed(parent)
        let copy = engine.forkDocumentIdentity()
        #expect(copy != original)
        #expect(engine.parentDocumentId() == original)

        let (child, _) = try ConversationFixtures.open(service, engine.documentId(),
                                                       parent: engine.parentDocumentId(), revision: engine.revision())
        #expect(child.conversations().isEmpty)
        #expect(child.parentDocumentID == original)
        #expect(service.hasStore(documentID: original))
        let recorded = try child.withConnection { (db) throws(ConversationStoreError) in
            ConversationSchema.meta("parent_document_id", on: db)
        }
        #expect(recorded == original)
        // The parent's history is unchanged.
        #expect(parent.conversations().count == 1)
    }

    @Test func importingFromTheParentCopiesHistoryOnceAndOnlyOnRequest() throws {
        let directory = try TemporaryDirectory()
        let service = ConversationFixtures.service(directory)
        let parentID = ConversationFixtures.documentID()
        let childID = ConversationFixtures.documentID()
        let (parent, _) = try ConversationFixtures.open(service, parentID)
        let seeded = try ConversationFixtures.seed(parent)
        _ = try parent.setConstraint(conversationID: seeded.conversation, text: "Keep the labels",
                                     sourceEventID: seeded.prompt)
        let event = try parent.record(ConversationEvent(conversationID: seeded.conversation, runID: seeded.run,
                                                        kind: .toolResult))
        _ = try parent.addAttachment(eventID: event, kind: "thumbnail", mime: "image/png", data: Data(repeating: 7, count: 64),
                                     revision: 3)
        try parent.requestApproval(ApprovalRecord(runID: seeded.run, key: OperationKey(runID: seeded.run, index: 1),
                                                  capabilityID: "layer.tree.remove", effect: "staged_destructive_edit",
                                                  bindingSHA256: "abc"))

        let (child, _) = try ConversationFixtures.open(service, childID, parent: parentID)
        #expect(child.conversations().isEmpty)
        #expect(try service.importHistory(from: parentID, into: childID) == 1)
        #expect(child.conversations().map(\.title) == ["Oceans"])
        let childEvents = child.events(conversationID: seeded.conversation)
        let parentEvents = parent.events(conversationID: seeded.conversation)
        // The copy's run (still running in the parent) came over interrupted.
        #expect(childEvents.map(\.kind) == parentEvents.map(\.kind) + [.runInterrupted])
        #expect(childEvents.map(\.text) == parentEvents.map(\.text) + [nil])
        // Provenance is remapped to the copy's own event ids.
        let constraint = try #require(child.activeConstraints(conversationID: seeded.conversation).first)
        let source = try #require(childEvents.first { $0.id == constraint.sourceEventID })
        #expect(source.text == "Make the oceans darker")
        let attachment = try #require(child.attachments(conversationID: seeded.conversation).first)
        #expect(child.attachmentData(attachment.id) == Data(repeating: 7, count: 64))
        // An approval pending in the parent is never current in the copy.
        #expect(child.pendingApprovals().isEmpty)
        #expect(child.approvals(runID: seeded.run).first?.state == .expired)
        #expect(child.allEvents().contains { $0.kind == .historyImported && $0.conversationID == ConversationEvent.storeScope })
        // A second import adds nothing.
        #expect(try service.importHistory(from: parentID, into: childID) == 0)
        #expect(child.conversations().count == 1)
        // The parent is unchanged.
        #expect(parent.pendingApprovals().count == 1)
        #expect(parent.conversations().count == 1)
    }

    @Test func importingFromADocumentWithoutHistoryFails() throws {
        let directory = try TemporaryDirectory()
        let service = ConversationFixtures.service(directory)
        let childID = ConversationFixtures.documentID()
        _ = try ConversationFixtures.open(service, childID)
        #expect(throws: ConversationStoreError.self) {
            _ = try service.importHistory(from: ConversationFixtures.documentID(), into: childID)
        }
    }

    /// A Finder copy keeps the id, so both packages share one store; each session's
    /// package path is recorded (hashed) so the history shows it.
    @Test func aFinderCopySharesTheStoreAndItsSessionsShowBothPaths() throws {
        let directory = try TemporaryDirectory()
        let service = ConversationFixtures.service(directory)
        let id = ConversationFixtures.documentID()
        _ = try ConversationFixtures.open(service, id, packagePath: "/Volumes/Work/Client A.bcarto")
        let (store, _) = try ConversationFixtures.open(service, id, packagePath: "/Volumes/Work/Client A copy.bcarto")
        let paths = store.sessions().compactMap(\.packagePath)
        #expect(paths.count == 2)
        #expect(Set(paths).count == 2)
        #expect(paths.allSatisfy { $0.hasPrefix("<path:") && !$0.contains("Client") })
    }
}
