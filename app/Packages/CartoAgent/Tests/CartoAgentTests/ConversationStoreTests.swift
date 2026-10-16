// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import Testing
@testable import CartoAgent

@Suite(ConversationFixtureLifetime())
struct ConversationStoreTests {
    @Test func aNewStoreHasTheSchemaAndPrivateModes() throws {
        let directory = try TemporaryDirectory()
        let service = ConversationFixtures.service(directory)
        let id = ConversationFixtures.documentID()
        let (store, report) = try ConversationFixtures.open(service, id)
        #expect(report.isEmpty)
        #expect(store.fileURL == service.rootDirectory.appending(path: "\(id).sqlite"))
        #expect(ConversationFixtures.posixMode(service.rootDirectory) == 0o700)
        #expect(ConversationFixtures.posixMode(store.fileURL) == 0o600)
        let version = try store.withConnection { (db) throws(ConversationStoreError) in try db.userVersion }
        #expect(version == ConversationSchema.version)
        let tables = try store.withConnection { (db) throws(ConversationStoreError) in
            try db.query("SELECT name FROM sqlite_master WHERE type = 'table'").compactMap { $0.string("name") }
        }
        #expect(ConversationSchema.tables.isSubset(of: Set(tables)))
        #expect(service.hasStore(documentID: id))
        #expect(service.documents() == [id])
        // The WAL companion takes the database's private mode.
        _ = try ConversationFixtures.seed(store)
        let wal = URL(fileURLWithPath: store.fileURL.path + "-wal")
        if FileManager.default.fileExists(atPath: wal.path) {
            #expect(ConversationFixtures.posixMode(wal) == 0o600)
        }
    }

    @Test func reopeningKeepsEveryRecord() throws {
        let directory = try TemporaryDirectory()
        let id = ConversationFixtures.documentID()
        let seeded: (conversation: UUID, run: UUID, prompt: Int64)
        do {
            let (store, _) = try ConversationFixtures.open(ConversationFixtures.service(directory), id)
            seeded = try ConversationFixtures.seed(store)
            try store.endRun(seeded.run, state: .completed, finalRevision: 4, transcript: nil)
        }
        let (store, report) = try ConversationFixtures.open(ConversationFixtures.service(directory), id, revision: 4)
        #expect(report.isEmpty)
        let summaries = store.conversations()
        #expect(summaries.map(\.id) == [seeded.conversation])
        #expect(summaries.first?.title == "Oceans")
        #expect(summaries.first?.runCount == 1)
        let events = store.events(conversationID: seeded.conversation)
        #expect(events.map(\.kind) == [.runStarted, .userPrompt, .toolCall, .runEnded])
        #expect(events[1].text == "Make the oceans darker")
        #expect(events[2].operationKey == OperationKey(runID: seeded.run, index: 1))
        #expect(events[2].capabilityID == "layer.opacity.set")
        #expect(events[0].model == ConversationFixtures.model)
        #expect(store.run(seeded.run)?.state == .completed)
        #expect(store.run(seeded.run)?.finalRevision == 4)
        #expect(store.sessions().count == 2)
    }

    @Test func aNewerSchemaIsRefusedAndLeftUntouchedWhileTheDocumentStaysUsable() throws {
        let directory = try TemporaryDirectory()
        let service = ConversationFixtures.service(directory)
        let engine = Engine()
        let id = engine.documentId()
        do {
            let (store, _) = try ConversationFixtures.open(service, id)
            _ = try ConversationFixtures.seed(store)
            try store.withConnection { (db) throws(ConversationStoreError) in
                db.checkpoint()
                try db.setUserVersion(99)
            }
            store.close()
        }
        let url = service.rootDirectory.appending(path: "\(id).sqlite")
        let before = try Data(contentsOf: url)
        #expect(throws: ConversationStoreError.incompatibleSchema(found: 99, expected: 1)) {
            _ = try ConversationFixtures.open(service, id, revision: engine.revision())
        }
        #expect(try Data(contentsOf: url) == before)
        // The map is untouched and still editable.
        let revision = engine.revision()
        #expect(engine.documentId() == id)
        #expect(try engine.setCrs(crs: "EPSG:32633"))
        #expect(engine.revision() == revision + 1)
        // Retention, diagnostics and export skip or report it; none rewrites it.
        #expect(try service.prune() == 0)
        let lines = DiagnosticsExport.lines(service: service, documentID: id, host: [:])
        #expect(String(decoding: lines, as: UTF8.self).contains("\"outcome_kind\":\"incompatible_schema\""))
        #expect(try Data(contentsOf: url) == before)
    }

    @Test func aFileOfRandomBytesIsCorruptAndLeftAsItWas() throws {
        let directory = try TemporaryDirectory()
        let service = ConversationFixtures.service(directory)
        let id = ConversationFixtures.documentID()
        try FileManager.default.createDirectory(at: service.rootDirectory, withIntermediateDirectories: true)
        let url = service.rootDirectory.appending(path: "\(id).sqlite")
        let junk = Data((0..<8192).map { UInt8(truncatingIfNeeded: $0 &* 37 &+ 11) })
        try junk.write(to: url)
        #expect(throws: ConversationStoreError.corrupt(path: url.path)) {
            _ = try ConversationFixtures.open(service, id)
        }
        #expect(try Data(contentsOf: url) == junk)
    }

    @Test func anotherDocumentsFileIsNotOpenedAsThisOne() throws {
        let directory = try TemporaryDirectory()
        let service = ConversationFixtures.service(directory)
        let first = ConversationFixtures.documentID()
        let second = ConversationFixtures.documentID()
        do {
            let (store, _) = try ConversationFixtures.open(service, first)
            _ = try ConversationFixtures.seed(store)
            try store.withConnection { (db) throws(ConversationStoreError) in db.checkpoint() }
            store.close()
        }
        try FileManager.default.copyItem(at: service.rootDirectory.appending(path: "\(first).sqlite"),
                                         to: service.rootDirectory.appending(path: "\(second).sqlite"))
        #expect(throws: ConversationStoreError.self) { _ = try ConversationFixtures.open(service, second) }
    }

    @Test func aDocumentIDMustBeAUUID() throws {
        let directory = try TemporaryDirectory()
        let service = ConversationFixtures.service(directory)
        #expect(throws: ConversationStoreError.self) { _ = try ConversationFixtures.open(service, "../escape") }
        #expect(!FileManager.default.fileExists(atPath: directory.url.appending(path: "escape.sqlite").path))
    }

    @Test func constraintsGoalAndQuestionsKeepTheirProvenance() throws {
        let directory = try TemporaryDirectory()
        let (store, _) = try ConversationFixtures.open(ConversationFixtures.service(directory),
                                                       ConversationFixtures.documentID())
        let seeded = try ConversationFixtures.seed(store)
        let constraint = try store.setConstraint(conversationID: seeded.conversation, text: "Keep EPSG:8857",
                                                 sourceEventID: seeded.prompt)
        try store.setGoal(conversationID: seeded.conversation, text: "A darker ocean")
        let question = try store.openQuestion(conversationID: seeded.conversation, text: "Which blue?",
                                              sourceEventID: seeded.prompt)
        #expect(store.activeConstraints(conversationID: seeded.conversation).map(\.sourceEventID) == [seeded.prompt])
        #expect(store.goal(conversationID: seeded.conversation) == "A darker ocean")
        #expect(store.openQuestions(conversationID: seeded.conversation).map(\.id) == [question])
        let summary = try #require(store.conversations().first)
        #expect(summary.currentGoal == "A darker ocean")
        #expect(summary.openQuestions == 1)
        #expect(summary.activeConstraints == 1)

        let answer = try store.record(ConversationEvent(conversationID: seeded.conversation, kind: .userPrompt,
                                                        text: "Navy, and the CRS may change"))
        try store.answerQuestion(question, eventID: answer)
        try store.retireConstraint(constraint, eventID: answer)
        #expect(store.activeConstraints(conversationID: seeded.conversation).isEmpty)
        #expect(store.openQuestions(conversationID: seeded.conversation).isEmpty)
        let retired = try #require(store.constraints(where: "id = ?", [.text(constraint.key)]).first)
        #expect(retired.retiredByEventID == answer)
        #expect(throws: ConversationStoreError.notFound("open question \(question.key)")) {
            try store.answerQuestion(question, eventID: answer)
        }
        let kinds = store.events(conversationID: seeded.conversation).map(\.kind)
        #expect(kinds.contains(.constraintSet) && kinds.contains(.constraintRetired))
        #expect(kinds.contains(.questionOpened) && kinds.contains(.questionAnswered) && kinds.contains(.goalSet))
    }

    @Test func aCommittedChangeUpdatesItsEffect() throws {
        let directory = try TemporaryDirectory()
        let (store, _) = try ConversationFixtures.open(ConversationFixtures.service(directory),
                                                       ConversationFixtures.documentID())
        let seeded = try ConversationFixtures.seed(store)
        let key = OperationKey(runID: seeded.run, index: 1)
        try store.setEffect(key, status: .prepared, jobID: nil, revisionBefore: 3, revisionAfter: nil, flags: [])
        #expect(store.effect(key)?.capabilityID == "layer.opacity.set")
        let change = ChangeEvent(revision: 4, origin: .agent, kind: .apply, label: "Change Opacity", document: [],
                                 layers: [ChangedLayer(id: "l1", revision: 2, facets: [.style])])
        try store.record(change: change, runID: seeded.run, key: key)
        let effect = try #require(store.effect(key))
        #expect(effect.status == .committed)
        #expect(effect.revisionBefore == 3)
        #expect(effect.revisionAfter == 4)
        #expect(effect.changeLabel == "Change Opacity")
        #expect(store.effects(runID: seeded.run).count == 1)
        let committed = try #require(store.events(conversationID: seeded.conversation).last)
        #expect(committed.kind == .effectCommitted)
        #expect(committed.revision == 4)
        #expect(committed.payload?.json.contains(#""label":"Change Opacity""#) == true)
        #expect(committed.payload?.json.contains(#""facets":["style"]"#) == true)
    }

    @Test func aRemovedDocumentsOpenStoreIsClosed() throws {
        let directory = try TemporaryDirectory()
        let service = ConversationFixtures.service(directory)
        let id = ConversationFixtures.documentID()
        let (store, _) = try ConversationFixtures.open(service, id)
        let completed = try ConversationFixtures.seed(store)
        try store.endRun(completed.run, state: .completed, finalRevision: 3, transcript: nil)
        try service.remove(documentID: id)
        #expect(throws: ConversationStoreError.self) { _ = try store.createConversation(title: "after") }
        #expect(!service.hasStore(documentID: id))
    }
}
