// Better Cartography — proprietary, see app/LICENSE.
import Foundation
import FoundationModels
import Testing
@testable import CartoAgent

/// What is stored is the user's text (only credential syntax is redacted), and a
/// committed effect counts as in the document only when the store can prove it
/// (#324 review round 3).
@Suite(ConversationFixtureLifetime())
struct StoreReviewRound3Tests {
    // MARK: - Finding 1: redaction never damages prose

    /// Prose that uses the words a header pattern looks for, and ordinary config.
    static let prose = [
        "Authorization: pending approval from the county surveyor",
        "The authorization for this survey came from the county.",
        "Use basic information about the rivers and keep the token budget low.",
        "Bearer of bad news: the coastline layer is missing.",
        "Token limits apply; the basic style is fine. Authorization basic workflow notes.",
        "Password policy: use a passphrase. Secret garden parks layer.",
        "set the max_token=200 option and the authorization=granted flag",
        #"{"authorization": "required", "note": "basic", "token_count": 12}"#,
        "Explain token 12345678 in the legend",
        // Round 4: credential names and the Authorization header with values that
        // are not credential-shaped.
        "set secret=true and token=1 in the sample config",
        #"{"secret": "garden", "password": "x"}"#,
        "Authorization: 2024-10-13 meeting with the county",
    ]

    @Test func proseAboutAuthorizationIsKeptExactly() {
        for text in Self.prose {
            #expect(DiagnosticsRedactor.redactCredentials(text) == text)
            #expect(ConversationStore.redactedText(text) == text)
        }
    }

    /// Real credential syntax, and the secret that must not survive.
    static let secrets: [(String, String)] = [
        ("Authorization: Bearer eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxIn0.c2lnbmF0dXJl", "eyJhbGciOiJIUzI1NiJ9"),
        ("authorization: Basic dXNlcjpwYXNzd29yZA==", "dXNlcjpwYXNzd29yZA=="),
        ("curl -H 'Authorization: token 0a1b2c3d4e5f6a7b8c9d' https://api.example.com", "0a1b2c3d4e5f6a7b8c9d"),
        (#"{"Authorization": "Bearer abc123def456ghi789"}"#, "abc123def456ghi789"),
        ("Proxy-Authorization: Digest 0123456789abcdef", "0123456789abcdef"),
        ("Authorization: 9f8e7d6c5b4a3f2e1d0c", "9f8e7d6c5b4a3f2e1d0c"),
        ("the tiles need token=9f8e7d6c5b4a", "9f8e7d6c5b4a"),
        ("my key is hf_AbCdEfGhIjKlMnOpQr", "hf_AbCdEfGhIjKlMnOpQr"),
        ("https://tiles.example.com/{z}.png?key=Zx81abcq", "Zx81abcq"),
        ("password=correct-horse-9", "correct-horse-9"),
        ("X-Api-Key: 5f4dcc3b5aa765d61d8327deb882cf99", "5f4dcc3b5aa765d61d8327deb882cf99"),
        ("send Bearer abcdefghijklmnop1234 along", "abcdefghijklmnop1234"),
        (#"{"client_secret": "s3cr3t-value"}"#, "s3cr3t-value"),
        ("a jwt eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxIn0.c2ln", "eyJzdWIiOiIxIn0"),
        // Round 4: after a scheme, any token value is the credential.
        ("Authorization: Basic dXNlcjpwYXNz", "dXNlcjpwYXNz"),
        ("password=hunter2", "hunter2"),
        (#"{"password": "correct horse battery staple"}"#, "correct horse battery staple"),
    ]

    @Test func credentialSyntaxIsRedacted() {
        for (text, secret) in Self.secrets {
            let output = DiagnosticsRedactor.redactCredentials(text)
            #expect(!output.contains(secret), "\(output)")
            #expect(output.contains("<redacted"), "\(output)")
        }
        // Around a credential, the text is kept.
        #expect(DiagnosticsRedactor.redactCredentials("Authorization: Bearer abc123def456ghi789 for the tiles")
            == "Authorization: Bearer <redacted> for the tiles")
        #expect(DiagnosticsRedactor.redactCredentials("use token=9f8e7d6c5b4a&style=dark")
            == "use token=<redacted>&style=dark")
    }

    /// The loose heuristic is for diagnostics export output only.
    @Test func theLooseHeuristicIsForDiagnosticsOnly() {
        let text = "Use basic information about rivers"
        #expect(DiagnosticsRedactor.redactCredentials(text) == text)
        #expect(DiagnosticsRedactor.redact(text: text) == "Use basic <redacted> about rivers")
    }

    /// The store keeps the user's prose byte for byte in every column it writes,
    /// and still redacts a real secret next to it.
    @Test func theStoreKeepsProseExactly() throws {
        let directory = try TemporaryDirectory()
        let (store, _) = try ConversationFixtures.open(ConversationFixtures.service(directory),
                                                       ConversationFixtures.documentID())
        let title = Self.prose[0]
        let goal = Self.prose[2]
        let conversation = try store.createConversation(title: title)
        let run = try store.beginRun(conversationID: conversation, model: ConversationFixtures.model, goal: goal,
                                     baseRevision: 1)
        try store.record(ConversationEvent(conversationID: conversation, runID: run, kind: .userPrompt,
                                           text: Self.prose[1]))
        try store.record(ConversationEvent(conversationID: conversation, runID: run, kind: .agentResponse,
                                           text: Self.prose[3] + " Authorization: Bearer abc123def456ghi789"))
        try store.record(ConversationEvent(conversationID: conversation, runID: run, kind: .toolResult,
                                           payload: .bounded(Self.prose[7], limit: BoundedJSON.resultLimit)))
        let transcript = Transcript(entries: [
            .prompt(Transcript.Prompt(id: "p1", segments: [Fixtures.text("p1-s", Self.prose[4])])),
            .response(Transcript.Response(id: "a1", segments: [Fixtures.text("a1-s", Self.prose[5])])),
        ])
        try store.endRun(run, state: .completed, finalRevision: 1, transcript: transcript)

        #expect(store.conversations().first?.title == title)
        #expect(store.conversations().first?.currentGoal == goal)
        #expect(store.run(run)?.goal == goal)
        let events = store.events(conversationID: conversation)
        #expect(events.contains { $0.text == Self.prose[1] })
        #expect(events.contains { $0.text == Self.prose[3] + " Authorization: Bearer <redacted>" })
        #expect(events.contains { $0.payload?.json == Self.prose[7] })
        let stored = try #require(store.run(run)?.transcript)
        let texts = stored.flatMap { entry -> [String] in
            switch entry {
            case .prompt(let prompt): Self.texts(prompt.segments)
            case .response(let response): Self.texts(response.segments)
            default: []
            }
        }
        #expect(texts == [Self.prose[4], Self.prose[5]])
    }

    static func texts(_ segments: [Transcript.Segment]) -> [String] {
        segments.compactMap { segment in
            guard case .text(let text) = segment else { return nil }
            return text.content
        }
    }

    // MARK: - Finding 2: an effect is in the document only when the store proves it

    static func committed(_ store: ConversationStore, run: UUID, index: Int, before: UInt64,
                          after: UInt64) throws -> OperationKey {
        let key = OperationKey(runID: run, index: index)
        try store.setEffect(key, status: .committed, jobID: nil, revisionBefore: before, revisionAfter: after,
                            flags: [])
        return key
    }

    /// Session A commits an effect at 11 and quits without saving. Session B reopens
    /// the map at 10, never opens its history, edits it to 12 and saves. Session C
    /// opens the map at 12: 11 <= 12, but the effect is not in the file, and the
    /// store has no save of A's to prove it is. It is unknown.
    @Test func aLaterSessionThatNeverOpenedTheStoreLeavesTheEffectUnknown() throws {
        let directory = try TemporaryDirectory()
        let id = ConversationFixtures.documentID()
        let key: OperationKey
        do {
            let (store, _) = try ConversationFixtures.open(ConversationFixtures.service(directory), id, revision: 10)
            let run = try ConversationFixtures.seed(store).run
            key = try Self.committed(store, run: run, index: 1, before: 10, after: 11)
            try store.endRun(run, state: .completed, finalRevision: 11, transcript: nil)
        }
        // Session B: opened at 10, saved at 12; nothing touched the history.

        let session = DocumentConversationSession(service: ConversationFixtures.service(directory),
                                                  jobs: FakeJobOutcomeSource())
        session.documentOpened(documentID: id, revision: 12)
        let store = try #require(try session.store(documentID: id, parentDocumentID: nil, currentRevision: 12,
                                                   packagePath: nil))
        let report = try #require(session.report)
        #expect(report.inDocument.isEmpty)
        #expect(report.unknown == [key])
        #expect(report.notInDocument == [key])
        #expect(store.effect(key)?.status == .unknown)
        #expect(store.effect(key)?.flags == [EffectFlag.notInDocument, EffectFlag.requiresInspection])
    }

    /// Session A commits at 11 and saves at 11. Session B, which never opened the
    /// history, edits an older copy (at 10) to 13 and saves. Opened at 13, the map
    /// may or may not hold A's effect: no recorded save leads from A's save to 13.
    @Test func anUnrecordedSaveBreaksTheProof() throws {
        let directory = try TemporaryDirectory()
        let id = ConversationFixtures.documentID()
        let key: OperationKey
        do {
            let (store, _) = try ConversationFixtures.open(ConversationFixtures.service(directory), id, revision: 10)
            let run = try ConversationFixtures.seed(store).run
            key = try Self.committed(store, run: run, index: 1, before: 10, after: 11)
            try #require(try store.recordSave(revision: 11))
        }
        let (store, report) = try ConversationFixtures.open(ConversationFixtures.service(directory), id, revision: 13)
        #expect(report.inDocument.isEmpty)
        #expect(report.notInDocument.isEmpty)
        #expect(report.unknown == [key])
        #expect(store.effect(key)?.status == .unknown)
        #expect(store.effect(key)?.flags == [EffectFlag.requiresInspection])
        let event = store.allEvents().last { $0.operationKey == key && $0.kind == .effectUnknown }
        #expect(event?.payload?.json.contains("unverified_lineage") == true)
    }

    /// Session A commits at 11 and saves at 11. Session B opens the map at 11 and
    /// saves it at 14 without using the agent: its save opens the history once
    /// (reconciling there) and is recorded. Session C opens at 14: the chain of
    /// recorded saves 14 ← 11 proves the effect, which stays committed.
    @Test func aRecordedChainOfSavesProvesTheEffect() throws {
        let directory = try TemporaryDirectory()
        let id = ConversationFixtures.documentID()
        let key: OperationKey
        do {
            let (store, _) = try ConversationFixtures.open(ConversationFixtures.service(directory), id, revision: 10)
            let run = try ConversationFixtures.seed(store).run
            key = try Self.committed(store, run: run, index: 1, before: 10, after: 11)
            try #require(try store.recordSave(revision: 11))
        }
        do {
            let b = DocumentConversationSession(service: ConversationFixtures.service(directory),
                                                jobs: FakeJobOutcomeSource())
            b.documentOpened(documentID: id, revision: 11)
            b.documentWritten(documentID: id, revision: 14)
            let written = try #require(b.takeWrittenSave())
            #expect(b.takeWrittenSave() == nil)
            b.recordSave(documentID: written.documentID, revision: written.revision, packagePath: nil)
            #expect(b.report?.inDocument == [key])
        }
        let c = DocumentConversationSession(service: ConversationFixtures.service(directory),
                                            jobs: FakeJobOutcomeSource())
        c.documentOpened(documentID: id, revision: 14)
        let store = try #require(try c.store(documentID: id, parentDocumentID: nil, currentRevision: 14,
                                             packagePath: nil))
        // Already proven at B's open: nothing to do now.
        #expect(c.report?.isEmpty == true)
        #expect(store.effect(key)?.status == .committed)
        #expect(store.effect(key)?.flags == [EffectFlag.inDocument])
        let saves = try store.withConnection { (db) throws(ConversationStoreError) in
            try db.query("SELECT revision, saved_revision FROM sessions ORDER BY opened_seq").map {
                [$0.uint("revision"), $0.uint("saved_revision")]
            }
        }
        #expect(saves == [[10, 11], [11, 14], [14, nil]])
    }

    /// A save of a map with no history creates none, and a handle that recorded no
    /// session records no save.
    @Test func savingAMapWithoutHistoryCreatesNone() throws {
        let directory = try TemporaryDirectory()
        let service = ConversationFixtures.service(directory)
        let id = ConversationFixtures.documentID()
        let session = DocumentConversationSession(service: service, jobs: FakeJobOutcomeSource())
        session.recordSave(documentID: id, revision: 3, packagePath: nil)
        #expect(!service.hasStore(documentID: id))
        let bare = try service.open(id, create: true)
        #expect(try bare.recordSave(revision: 3) == false)
    }
}
