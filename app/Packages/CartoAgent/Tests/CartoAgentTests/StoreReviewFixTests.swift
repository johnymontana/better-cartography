// Better Cartography — proprietary, see app/LICENSE.
import Foundation
import FoundationModels
import Testing
@testable import CartoAgent

/// What is written to the SQLite file itself (not only what is exported), the
/// once-per-session open, import provenance and the read-only open paths (#324
/// review round 1).
@Suite(ConversationFixtureLifetime())
struct StoreReviewFixTests {
    static let bearer = "Bearer abcdefghijklmnop1234"
    static let bearerSecret = "abcdefghijklmnop1234"
    static let urlSecret = "pw98765"

    /// The raw columns of the file: runs.transcript_json, runs.goal,
    /// conversations.goal and conversations.title.
    static func rawColumns(_ store: ConversationStore) throws -> String {
        try store.withConnection { (db) throws(ConversationStoreError) -> String in
            let runs = try db.query("SELECT transcript_json, goal FROM runs").map {
                "\($0.string("transcript_json") ?? "") \($0.string("goal") ?? "")"
            }
            let conversations = try db.query("SELECT title, goal FROM conversations").map {
                "\($0.string("title") ?? "") \($0.string("goal") ?? "")"
            }
            return (runs + conversations).joined(separator: "\n")
        }
    }

    @Test func transcriptsGoalsAndTitlesAreRedactedOnDisk() throws {
        let directory = try TemporaryDirectory()
        let (store, _) = try ConversationFixtures.open(ConversationFixtures.service(directory),
                                                       ConversationFixtures.documentID())
        let conversation = try store.createConversation(title: "Tiles via https://u:\(Self.urlSecret)@h.example/t")
        let run = try store.beginRun(conversationID: conversation, model: ConversationFixtures.model,
                                     goal: "Load tiles with \(Self.bearer)", baseRevision: 1)
        let call = Transcript.ToolCall(id: "c1", toolName: "addTiles",
                                       arguments: try GeneratedContent(json: #"{"url":"https://u:\#(Self.urlSecret)@h.example/{z}"}"#))
        let transcript = Transcript(entries: [
            .prompt(Transcript.Prompt(id: "p1", segments: [Fixtures.text("p1-s", "use \(Self.bearer) for the tiles")])),
            .toolCalls(Transcript.ToolCalls(id: "tc1", [call])),
            .toolOutput(Transcript.ToolOutput(id: "c1", toolName: "addTiles",
                                              segments: [Fixtures.text("o1-s", "fetched https://u:\(Self.urlSecret)@h.example/0")])),
            .response(Transcript.Response(id: "a1", segments: [Fixtures.text("a1-s", "Added the tiles.")])),
        ])
        try store.endRun(run, state: .completed, finalRevision: 2, transcript: transcript)

        let raw = try Self.rawColumns(store)
        #expect(!raw.isEmpty)
        #expect(!raw.contains(Self.bearerSecret), "\(raw)")
        #expect(!raw.contains(Self.urlSecret), "\(raw)")
        #expect(raw.contains("<redacted"))
        // The text around a credential is kept, and the transcript still decodes.
        let stored = try #require(store.run(run)?.transcript)
        #expect(stored.map(\.id) == ["p1", "tc1", "c1", "a1"])
        guard case .prompt(let prompt) = stored.first, case .text(let segment) = prompt.segments.first else {
            Issue.record("prompt p1 missing")
            return
        }
        #expect(segment.content == "use Bearer <redacted> for the tiles")
        #expect(store.run(run)?.goal == "Load tiles with Bearer <redacted>")
        #expect(store.conversations().first?.currentGoal == "Load tiles with Bearer <redacted>")
    }

    @Test func aPayloadWithoutCredentialsIsStoredAsGiven() throws {
        let directory = try TemporaryDirectory()
        let (store, _) = try ConversationFixtures.open(ConversationFixtures.service(directory),
                                                       ConversationFixtures.documentID())
        let seeded = try ConversationFixtures.seed(store)
        let json = #"{"path":"a\/b","url":"https:\/\/example.org\/x"}"#
        try store.record(ConversationEvent(conversationID: seeded.conversation, runID: seeded.run, kind: .toolResult,
                                           payload: .bounded(json, limit: BoundedJSON.resultLimit)))
        #expect(store.events(conversationID: seeded.conversation).last?.payload?.json == json)
    }

    /// The sheet (and later #329's runner) asks for the store whenever it is shown;
    /// only the first ask in a document session reconciles.
    @Test func aSecondAskInTheSameSessionReconcilesNothing() throws {
        let directory = try TemporaryDirectory()
        let service = ConversationFixtures.service(directory)
        let id = ConversationFixtures.documentID()
        let session = DocumentConversationSession(service: service, jobs: FakeJobOutcomeSource())
        #expect(try session.store(documentID: id, parentDocumentID: nil, currentRevision: 0, packagePath: nil) == nil)
        #expect(!service.hasStore(documentID: id), "viewing created a store")
        let store = try #require(try session.store(documentID: id, parentDocumentID: nil, currentRevision: 0,
                                                   packagePath: nil, create: true))
        ConversationFixtureScope.current?.track(store)
        // A live run waiting on an approval.
        let seeded = try ConversationFixtures.seed(store)
        let approval = ApprovalRecord(runID: seeded.run, key: OperationKey(runID: seeded.run, index: 1),
                                      capabilityID: "layer.tree.remove", effect: "staged_destructive_edit",
                                      bindingSHA256: "abc")
        try store.requestApproval(approval)

        for _ in 0..<3 {
            let again = try #require(try session.store(documentID: id, parentDocumentID: nil, currentRevision: 3,
                                                       packagePath: "/Volumes/W/Map.bcarto"))
            ConversationFixtureScope.current?.track(again)
            #expect(again === store)
        }
        #expect(store.pendingApprovals().map(\.id) == [approval.id])
        #expect(store.run(seeded.run)?.state == .running)
        #expect(store.sessions().count == 1)

        // A Save As adopts a new id: that store is opened (and reconciled) once.
        let copy = ConversationFixtures.documentID()
        #expect(try session.store(documentID: copy, parentDocumentID: id, currentRevision: 3, packagePath: nil) == nil)

        // The next process reconciles what this one left.
        let next = DocumentConversationSession(service: ConversationFixtures.service(directory),
                                               jobs: FakeJobOutcomeSource())
        let reopened = try #require(try next.store(documentID: id, parentDocumentID: nil, currentRevision: 3,
                                                   packagePath: nil))
        ConversationFixtureScope.current?.track(reopened)
        #expect(next.report?.interruptedRuns == [seeded.run])
        #expect(next.report?.expiredApprovals == [approval.id])
        #expect(reopened.pendingApprovals().isEmpty)
        #expect(reopened.sessions().count == 2)
    }

    @Test func afterDeletionTheSessionOpensAFreshStore() throws {
        let directory = try TemporaryDirectory()
        let service = ConversationFixtures.service(directory)
        let id = ConversationFixtures.documentID()
        let session = DocumentConversationSession(service: service, jobs: FakeJobOutcomeSource())
        let first = try #require(try session.store(documentID: id, parentDocumentID: nil, currentRevision: 0,
                                                   packagePath: nil, create: true))
        ConversationFixtureScope.current?.track(first)
        let completed = try ConversationFixtures.seed(first)
        try first.endRun(completed.run, state: .completed, finalRevision: 3, transcript: nil)
        try service.remove(documentID: id)
        #expect(try session.store(documentID: id, parentDocumentID: nil, currentRevision: 0, packagePath: nil) == nil)
        let second = try #require(try session.store(documentID: id, parentDocumentID: nil, currentRevision: 0,
                                                    packagePath: nil, create: true))
        ConversationFixtureScope.current?.track(second)
        #expect(second !== first)
        #expect(second.conversations().isEmpty)
    }

    /// In the app the copy has no store until the import creates it.
    @Test func importingIntoANewStoreRecordsTheParent() throws {
        let directory = try TemporaryDirectory()
        let service = ConversationFixtures.service(directory)
        let parentID = ConversationFixtures.documentID()
        let childID = ConversationFixtures.documentID()
        let (parent, _) = try ConversationFixtures.open(service, parentID)
        _ = try ConversationFixtures.seed(parent)
        #expect(!service.hasStore(documentID: childID))
        #expect(try service.importHistory(from: parentID, into: childID) == 1)

        let meta = try service.open(childID, create: false)
        ConversationFixtureScope.current?.track(meta)
        #expect(meta.parentDocumentID == parentID)
        let recorded = try meta.withConnection { (db) throws(ConversationStoreError) in
            ConversationSchema.meta("parent_document_id", on: db)
        }
        #expect(recorded == parentID)
        let (child, _) = try ConversationFixtures.open(service, childID)
        #expect(child.parentDocumentID == parentID)
        let url = directory.url.appending(path: "child.json")
        try service.exportHistory(documentID: childID, conversationID: nil, to: url)
        let export = try #require(try JSONSerialization.jsonObject(with: Data(contentsOf: url)) as? [String: Any])
        #expect((export["document"] as? [String: Any])?["parent_document_id"] as? String == parentID)
    }

    @Test func theFullTextExportIsReadableByTheUserOnly() throws {
        let directory = try TemporaryDirectory()
        let service = ConversationFixtures.service(directory)
        let id = ConversationFixtures.documentID()
        let (store, _) = try ConversationFixtures.open(service, id)
        _ = try ConversationFixtures.seed(store, title: "Key ?api_key=abc123secret here")
        let url = directory.url.appending(path: "history.json")
        try service.exportHistory(documentID: id, conversationID: nil, to: url)
        #expect(ConversationFixtures.posixMode(url) == 0o600)
        #expect(!(try String(contentsOf: url, encoding: .utf8)).contains("abc123secret"))
    }

    /// Read-only callers (export, import source, diagnostics, retention) never turn
    /// an empty file into a store.
    @Test func anEmptyFileIsNotGivenASchemaWithoutCreate() throws {
        let directory = try TemporaryDirectory()
        let service = ConversationFixtures.service(directory)
        let id = ConversationFixtures.documentID()
        try FileManager.default.createDirectory(at: service.rootDirectory, withIntermediateDirectories: true)
        let file = service.fileURL(for: id)
        #expect(FileManager.default.createFile(atPath: file.path, contents: Data()))
        #expect(throws: ConversationStoreError.notFound(file.lastPathComponent)) {
            _ = try service.open(id, create: false)
        }
        #expect(throws: ConversationStoreError.self) {
            try service.exportHistory(documentID: id, conversationID: nil, to: directory.url.appending(path: "x.json"))
        }
        _ = try service.prune()
        let size = (try FileManager.default.attributesOfItem(atPath: file.path)[.size] as? Int) ?? -1
        #expect(size == 0)
        // Opening for the document itself still creates the schema.
        let (store, _) = try ConversationFixtures.open(service, id)
        #expect(store.conversations().isEmpty)
    }
}
