// Better Cartography — proprietary, see app/LICENSE.
import Foundation
import Testing
@testable import CartoAgent

/// Every reopen proves committed effects again, a re-read while the history is held
/// starts a new session, and a file from an earlier development build is migrated
/// (#324 review round 4).
@Suite(ConversationFixtureLifetime())
struct StoreReviewRound4Tests {
    static func sessionRows(_ store: ConversationStore) throws -> [[UInt64?]] {
        try store.withConnection { (db) throws(ConversationStoreError) in
            try db.query("SELECT revision, saved_revision FROM sessions ORDER BY opened_seq").map {
                [$0.uint("revision"), $0.uint("saved_revision")]
            }
        }
    }

    // MARK: - Finding 1: a flag an earlier reopen set is not a proof

    /// A commits at 11 and saves at 11 (recorded). B opens at 11 and proves the
    /// effect. C reopens an older copy at 10: the file cannot hold the effect, so it
    /// loses `inDocument` and becomes unknown. Reopening at 10 again changes nothing.
    @Test func reopeningAnOlderCopyDropsTheProof() throws {
        let directory = try TemporaryDirectory()
        let id = ConversationFixtures.documentID()
        let key: OperationKey
        do {
            let (store, _) = try ConversationFixtures.open(ConversationFixtures.service(directory), id, revision: 10)
            let run = try ConversationFixtures.seed(store).run
            key = try StoreReviewRound3Tests.committed(store, run: run, index: 1, before: 10, after: 11)
            try #require(try store.recordSave(revision: 11))
        }
        do {
            let (store, report) = try ConversationFixtures.open(ConversationFixtures.service(directory), id,
                                                                revision: 11)
            #expect(report.inDocument == [key])
            #expect(store.effect(key)?.status == .committed)
            #expect(store.effect(key)?.flags == [EffectFlag.inDocument])
        }
        do {
            // Opened at 11 again: still proven, nothing written.
            let (_, report) = try ConversationFixtures.open(ConversationFixtures.service(directory), id, revision: 11)
            #expect(report.isEmpty)
        }
        do {
            let (store, report) = try ConversationFixtures.open(ConversationFixtures.service(directory), id,
                                                                revision: 10)
            #expect(report.inDocument.isEmpty)
            #expect(report.unknown == [key])
            #expect(report.notInDocument.isEmpty)
            #expect(store.effect(key)?.status == .unknown)
            #expect(store.effect(key)?.flags == [EffectFlag.requiresInspection])
            let event = store.allEvents().last { $0.operationKey == key && $0.kind == .effectUnknown }
            #expect(event?.payload?.json.contains("unverified_lineage") == true)
            #expect(event?.payload?.json.contains("was_in_document") == true)
        }
        let (store, report) = try ConversationFixtures.open(ConversationFixtures.service(directory), id, revision: 10)
        #expect(report.isEmpty)
        #expect(store.effect(key)?.status == .unknown)
        #expect(store.effect(key)?.flags == [EffectFlag.requiresInspection])
    }

    // MARK: - Finding 2: a re-read while the store is held is a new opening

    /// A commits at 11 and saves at 11. B opens at 11 with the history held, restores
    /// version 9, edits to 10 and saves 10. C opens at 10. Were B's opening still 11,
    /// the chain 10 ← 11 ← A's save would prove A's effect; the restore started a new
    /// session at 9, no recorded save is at 9, and the effect is unknown.
    @Test func aRevertWhileTheHistoryIsHeldStartsANewSession() throws {
        let directory = try TemporaryDirectory()
        let id = ConversationFixtures.documentID()
        let key: OperationKey
        do {
            let (store, _) = try ConversationFixtures.open(ConversationFixtures.service(directory), id, revision: 10)
            let run = try ConversationFixtures.seed(store).run
            key = try StoreReviewRound3Tests.committed(store, run: run, index: 1, before: 10, after: 11)
            try #require(try store.recordSave(revision: 11))
        }
        do {
            let b = DocumentConversationSession(service: ConversationFixtures.service(directory),
                                                jobs: FakeJobOutcomeSource())
            b.documentOpened(documentID: id, revision: 11)
            let held = try #require(try b.store(documentID: id, parentDocumentID: nil, currentRevision: 11,
                                                packagePath: nil))
            ConversationFixtureScope.current?.track(held)
            #expect(b.report?.inDocument == [key])
            let firstSession = held.sessionID
            b.documentOpened(documentID: id, revision: 9, packagePath: "/tmp/B.bcarto")
            #expect(held.sessionID != nil)
            #expect(held.sessionID != firstSession)
            // The same store is still held and nothing was reconciled again.
            let again = try b.store(documentID: id, parentDocumentID: nil, currentRevision: 9, packagePath: nil)
            #expect(again === held)
            #expect(b.report?.inDocument == [key])
            b.documentWritten(documentID: id, revision: 10)
            let written = try #require(b.takeWrittenSave())
            b.recordSave(documentID: written.documentID, revision: written.revision, packagePath: nil)
            #expect(try Self.sessionRows(held) == [[10, 11], [11, nil], [9, 10]])
        }
        let (store, report) = try ConversationFixtures.open(ConversationFixtures.service(directory), id, revision: 10)
        #expect(report.inDocument.isEmpty)
        #expect(report.unknown == [key])
        #expect(store.effect(key)?.status == .unknown)
        #expect(store.effect(key)?.flags == [EffectFlag.requiresInspection])
    }

    /// Before the store is held, a re-read only moves the opening revision.
    @Test func aReadBeforeTheStoreIsHeldOnlyMovesTheOpening() throws {
        let directory = try TemporaryDirectory()
        let service = ConversationFixtures.service(directory)
        let id = ConversationFixtures.documentID()
        _ = try ConversationFixtures.open(service, id, revision: 4)
        let session = DocumentConversationSession(service: service, jobs: FakeJobOutcomeSource())
        session.documentOpened(documentID: id, revision: 7)
        session.documentOpened(documentID: id, revision: 5)
        let store = try #require(try session.store(documentID: id, parentDocumentID: nil, currentRevision: 8,
                                                   packagePath: nil))
        ConversationFixtureScope.current?.track(store)
        #expect(try Self.sessionRows(store) == [[4, nil], [5, nil]])
    }

    // MARK: - Finding 5: the development-build migration

    /// A version-1 file from before round 3 has no `opened_seq`, `saved_revision`,
    /// `saved_seq`, `saved_at` or `effects.session_id`. Opening it adds them, keeps
    /// its data, and its committed effect (no session) reconciles to unknown.
    @Test func anEarlyVersion1FileIsMigrated() throws {
        let directory = try TemporaryDirectory()
        let id = ConversationFixtures.documentID()
        let key: OperationKey
        let conversation: UUID
        do {
            let store = try ConversationFixtures.service(directory).open(id, create: true)
            ConversationFixtureScope.current?.track(store)
            let seeded = try ConversationFixtures.seed(store)
            conversation = seeded.conversation
            key = try StoreReviewRound3Tests.committed(store, run: seeded.run, index: 1, before: 10, after: 11)
            try store.endRun(seeded.run, state: .completed, finalRevision: 11, transcript: nil)
            try store.withConnection { (db) throws(ConversationStoreError) in
                for (table, column, _) in ConversationSchema.addedColumns {
                    try db.exec("ALTER TABLE \(table) DROP COLUMN \(column)")
                }
                try db.run("""
                    INSERT INTO sessions (id, opened_at, package_path_redacted, app_build, revision)
                    VALUES (?, ?, NULL, 'dev', 10)
                    """, [.text(UUID().uuidString.lowercased()), .date(Date(timeIntervalSince1970: 1_800_000_000))])
            }
            #expect(try Self.columnsPresent(store) == Array(repeating: false,
                                                            count: ConversationSchema.addedColumns.count))
        }
        let (store, report) = try ConversationFixtures.open(ConversationFixtures.service(directory), id, revision: 11)
        #expect(try Self.columnsPresent(store) == Array(repeating: true, count: ConversationSchema.addedColumns.count))
        #expect(store.conversations().map(\.id) == [conversation])
        #expect(store.events(conversationID: conversation).contains { $0.text == "Make the oceans darker" })
        // The old session row survives (its opened_seq is NULL, so it sorts first).
        #expect(try Self.sessionRows(store) == [[10, nil], [11, nil]])
        #expect(report.unknown == [key])
        #expect(report.notInDocument == [key])
        #expect(report.inDocument.isEmpty)
        #expect(store.effect(key)?.status == .unknown)
        #expect(store.effect(key)?.sessionID == nil)
        #expect(store.effect(key)?.flags == [EffectFlag.notInDocument, EffectFlag.requiresInspection])
    }

    static func columnsPresent(_ store: ConversationStore) throws -> [Bool] {
        try store.withConnection { (db) throws(ConversationStoreError) in
            var present: [Bool] = []
            for (table, column, _) in ConversationSchema.addedColumns {
                present.append(try db.query("SELECT name FROM pragma_table_info(?)", [.text(table)])
                    .contains { $0.string("name") == column })
            }
            return present
        }
    }
}
