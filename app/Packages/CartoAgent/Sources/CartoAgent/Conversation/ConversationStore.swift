// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import FoundationModels
import Synchronization

/// One document's local conversation history (#324): a SQLite file in Application
/// Support named by the document's id, never inside the `.bcarto` package. It records
/// what the agent showed and did (prompts, user-visible rationale, bounded tool
/// arguments and results, model identity, committed effects, approvals, constraints,
/// the goal and open questions); it never stores hidden reasoning, and nothing in it
/// is ever re-executed.
///
/// Open it through `ConversationService.store(for:…)`, which also reconciles what an
/// earlier session left unfinished. The API is synchronous and thread-safe (one lock
/// per store); call it off the main thread for large reads.
public final class ConversationStore: Sendable {
    public let documentID: String
    /// The document this one was copied from, as recorded when the file was created.
    public let parentDocumentID: String?
    public let fileURL: URL
    /// Thumbnail and result bytes kept per document before the oldest are evicted.
    let maxAttachmentBytes: Int
    let clock: @Sendable () -> Date

    private let connection: Mutex<SQLiteConnection>
    private let fileGate: HistoryStoreGate
    private let fileGeneration: UInt64
    /// The `sessions` row this handle recorded (`recordSession`), if any: effects
    /// committed through it and saves recorded through it belong to that session.
    private let session = Mutex<UUID?>(nil)

    /// The document session this handle recorded, if it recorded one.
    public var sessionID: UUID? { session.withLock { $0 } }
    var isCurrent: Bool { fileGate.generation == fileGeneration }
    func hasActivityOwner(conversationID: UUID) -> Bool { fileGate.hasOwners(conversation: conversationID) }
    func retainActivity(conversationID: UUID) throws(ConversationStoreError) -> HistoryActivityLease {
        try fileGate.retain(conversation: conversationID, generation: fileGeneration)
    }

    /// Each attachment is at most this large (512 KiB).
    public static let maxAttachmentSize = 512 * 1024
    /// A stored transcript is at most this large (4 MiB); a larger one is not stored
    /// and the run's `run.ended` event says so.
    public static let maxTranscriptSize = 4 * 1024 * 1024

    /// Opens the store at `fileURL`, creating it when `create` is set. Checks the
    /// schema before anything is written: a newer schema or a damaged file throws and
    /// leaves the file as it was. Without `create`, a missing or empty file is
    /// `.notFound` and nothing is written to it. `verify` runs SQLite's `quick_check`
    /// over the whole file; transient opens (retention, eviction) skip it.
    init(fileURL: URL, documentID: String, parentDocumentID: String?, create: Bool, verify: Bool = true,
         appBuild: String, maxAttachmentBytes: Int, clock: @escaping @Sendable () -> Date) throws(ConversationStoreError) {
        let gate = HistoryStoreGate.file(fileURL)
        let (connection, parent, generation) = try gate.access { () throws(ConversationStoreError) -> (SQLiteConnection, String?, UInt64) in
            let existed = FileManager.default.fileExists(atPath: fileURL.path)
                && ((try? FileManager.default.attributesOfItem(atPath: fileURL.path)[.size] as? Int) ?? 0) > 0
            guard existed || create else { throw .notFound(fileURL.lastPathComponent) }
            let connection = try SQLiteConnection(url: fileURL, create: create, verify: verify)
            if existed {
                try ConversationSchema.check(on: connection, documentID: documentID)
                try ConversationSchema.addMissingColumns(on: connection)
            } else {
                try ConversationSchema.create(on: connection, documentID: documentID, parentDocumentID: parentDocumentID,
                                              appBuild: appBuild, now: clock())
            }
            try connection.enableWriteAheadLog()
            let parent = existed ? ConversationSchema.meta("parent_document_id", on: connection) : parentDocumentID
            return (connection, parent, gate.generation)
        }
        self.connection = Mutex(connection)
        self.fileGate = gate
        self.fileGeneration = generation
        self.fileURL = fileURL
        self.documentID = documentID
        self.parentDocumentID = parent
        self.maxAttachmentBytes = maxAttachmentBytes
        self.clock = clock
        try gate.register(self, generation: generation)
    }

    /// Closes the file; every later call fails (`ConversationService.remove` does
    /// this before deleting it).
    func close() {
        try? fileGate.access { () throws(ConversationStoreError) in connection.withLock { $0.close() } }
    }

    var hasOpenConnection: Bool {
        connection.withLock { $0.isOpen }
    }

    /// The deletion owner restored its private snapshot after an I/O refusal.
    /// Keep this same handle/session identity usable; no history is reconciled.
    func reopenAfterFailedRemoval() throws(ConversationStoreError) {
        try fileGate.access(generation: fileGeneration) { () throws(ConversationStoreError) in
            let reopened = try SQLiteConnection(url: fileURL, create: false, verify: true)
            try ConversationSchema.check(on: reopened, documentID: documentID)
            try reopened.enableWriteAheadLog()
            connection.withLock { $0 = reopened }
        }
    }

    /// Runs `body` with the connection, under the store's lock.
    func withConnection<T>(_ body: (SQLiteConnection) throws(ConversationStoreError) -> T) throws(ConversationStoreError) -> T {
        try fileGate.access(generation: fileGeneration) { () throws(ConversationStoreError) -> T in
            try connection.withLock { value throws(ConversationStoreError) -> T in try body(value) }
        }
    }

    /// `withConnection` in one transaction.
    func transaction<T>(_ body: (SQLiteConnection) throws(ConversationStoreError) -> T) throws(ConversationStoreError) -> T {
        try withConnection { (db) throws(ConversationStoreError) -> T in
            try db.transaction { () throws(ConversationStoreError) -> T in try body(db) }
        }
    }

    // MARK: - Conversations

    public func conversations() -> [ConversationSummary] {
        (try? withConnection { (db) throws(ConversationStoreError) -> [ConversationSummary] in
            try db.query("""
                SELECT c.id, c.title, c.created_at, c.updated_at, c.goal,
                  (SELECT COUNT(*) FROM runs r WHERE r.conversation_id = c.id) AS run_count,
                  (SELECT COUNT(*) FROM events e WHERE e.conversation_id = c.id) AS event_count,
                  (SELECT COALESCE(SUM(LENGTH(COALESCE(e.text, '')) + LENGTH(COALESCE(e.payload_json, ''))
                     + LENGTH(COALESCE(e.model_json, ''))), 0) FROM events e WHERE e.conversation_id = c.id)
                  + (SELECT COALESCE(SUM(LENGTH(COALESCE(r.transcript_json, ''))), 0) FROM runs r
                     WHERE r.conversation_id = c.id)
                  + (SELECT COALESCE(SUM(a.bytes), 0) FROM attachments a JOIN events e ON a.event_seq = e.seq
                     WHERE e.conversation_id = c.id AND a.evicted = 0) AS bytes,
                  (SELECT COUNT(*) FROM questions q WHERE q.conversation_id = c.id AND q.state = 'open') AS open_q,
                  (SELECT COUNT(*) FROM constraints k WHERE k.conversation_id = c.id AND k.active = 1) AS active_k
                FROM conversations c ORDER BY c.updated_at DESC, c.created_at DESC
                """).compactMap { row in
                guard let id = row.uuid("id"), let created = row.date("created_at"),
                      let updated = row.date("updated_at") else { return nil }
                return ConversationSummary(id: id, title: row.string("title") ?? "", createdAt: created,
                                           updatedAt: updated, runCount: Int(row.int("run_count") ?? 0),
                                           eventCount: Int(row.int("event_count") ?? 0), bytes: row.int("bytes") ?? 0,
                                           currentGoal: row.string("goal"), openQuestions: Int(row.int("open_q") ?? 0),
                                           activeConstraints: Int(row.int("active_k") ?? 0))
            }
        }) ?? []
    }

    public func createConversation(title: String) throws(ConversationStoreError) -> UUID {
        let id = UUID()
        let now = clock()
        try withConnection { (db) throws(ConversationStoreError) in
            try db.run("INSERT INTO conversations (id, title, created_at, updated_at) VALUES (?, ?, ?, ?)",
                       [.text(id.key), .text(DiagnosticsRedactor.redactCredentials(title)), .date(now), .date(now)])
        }
        return id
    }

    /// Deletes a conversation with its runs, events, effects, approvals, constraints,
    /// questions and attachments, then checkpoints the WAL so none of it lingers.
    public func removeConversation(_ id: UUID, admitPublication: @Sendable () -> Bool = { true }) throws(ConversationStoreError) {
        try transaction { (db) throws(ConversationStoreError) in
            guard try !db.query("SELECT id FROM conversations WHERE id = ?", [.text(id.key)]).isEmpty else {
                throw .notFound("conversation \(id.key)")
            }
            guard try !isProtected(id, on: db) else { throw .protectedHistory }
            guard admitPublication() else { throw .publicationRefused }
            try Self.deleteConversation(id, on: db)
        }
        try withConnection { (db) throws(ConversationStoreError) in db.checkpoint() }
    }

    static func deleteConversation(_ id: UUID, on db: SQLiteConnection) throws(ConversationStoreError) {
        guard try !isProtected(id, on: db) else { throw .protectedHistory }
        let key = SQLValue.text(id.key)
        let runs = "(SELECT id FROM runs WHERE conversation_id = ?)"
        try db.run("DELETE FROM attachments WHERE event_seq IN (SELECT seq FROM events WHERE conversation_id = ?)", [key])
        try db.run("DELETE FROM effects WHERE run_id IN \(runs)", [key])
        try db.run("DELETE FROM approvals WHERE run_id IN \(runs)", [key])
        try db.run("DELETE FROM events WHERE conversation_id = ?", [key])
        try db.run("DELETE FROM constraints WHERE conversation_id = ?", [key])
        try db.run("DELETE FROM engine_constraint_facts WHERE conversation_id = ?", [key])
        try db.run("DELETE FROM questions WHERE conversation_id = ?", [key])
        try db.run("DELETE FROM runs WHERE conversation_id = ?", [key])
        try db.run("DELETE FROM conversations WHERE id = ?", [key])
    }

    /// A terminal run can still own a physical callback after Close. Its prepared
    /// or unknown effect remains protected until actual settlement is recorded.
    static func isProtected(_ id: UUID, on db: SQLiteConnection) throws(ConversationStoreError) -> Bool {
        try !db.query("""
            SELECT 1 AS present FROM runs r WHERE r.conversation_id = ? AND
              (r.state = 'running'
               OR EXISTS (SELECT 1 FROM approvals a WHERE a.run_id = r.id AND a.state = 'pending')
               OR EXISTS (SELECT 1 FROM effects f WHERE f.run_id = r.id AND f.status IN ('prepared', 'unknown')))
            LIMIT 1
            """, [.text(id.key)]).isEmpty
    }

    func hasProtectedHistory() throws(ConversationStoreError) -> Bool {
        if fileGate.hasOwners() { return true }
        return try withConnection { (db) throws(ConversationStoreError) -> Bool in
            if try hasDurableConstraint(on: db) { return true }
            if try !db.query("SELECT 1 FROM constraints WHERE active = 1 LIMIT 1").isEmpty { return true }
            for row in try db.query("SELECT id FROM conversations") {
                if let id = row.uuid("id"), try Self.isProtected(id, on: db) { return true }
            }
            return false
        }
    }

    func isProtected(_ id: UUID, on db: SQLiteConnection) throws(ConversationStoreError) -> Bool {
        if fileGate.hasOwners(conversation: id) { return true }
        if try hasDurableConstraint(id, on: db) { return true }
        if try !db.query("SELECT 1 FROM constraints WHERE conversation_id = ? AND active = 1 LIMIT 1", [.text(id.key)]).isEmpty { return true }
        return try Self.isProtected(id, on: db)
    }

    /// Acquire physical ownership before creating the persisted run. This closes
    /// the preparation/deletion gap without inventing a restored live activity.
    func beginOwnedRun(conversationID: UUID, model: ModelIdentity, goal: String?, baseRevision: UInt64)
        throws(ConversationStoreError) -> (UUID, HistoryActivityLease) {
        let lease = try fileGate.retain(conversation: conversationID, generation: fileGeneration)
        return (try beginRun(conversationID: conversationID, model: model, goal: goal, baseRevision: baseRevision), lease)
    }

    // MARK: - Runs

    /// Replace the provisional requested-model identity after the coordinator actually
    /// acquires a local provider. The run-start event remains the truthful request at
    /// that time; the run record names what ran, including fake providers in tests.
    public func resolveRunModel(_ runID: UUID, model: ModelIdentity) throws(ConversationStoreError) {
        try transaction { (db) throws(ConversationStoreError) in
            _ = try Self.conversation(ofRun: runID, on: db)
            try db.run("UPDATE runs SET model_json = ? WHERE id = ?",
                       [.optional(ConversationCoding.string(model)), .text(runID.key)])
        }
    }

    public func beginRun(conversationID: UUID, model: ModelIdentity, goal: String?,
                         baseRevision: UInt64) throws(ConversationStoreError) -> UUID {
        let id = UUID()
        let goal = goal.map(DiagnosticsRedactor.redactCredentials)
        try transaction { (db) throws(ConversationStoreError) in
            try Self.requireConversation(conversationID, on: db)
            try db.run("""
                INSERT INTO runs (id, conversation_id, state, started_at, model_json, goal, base_revision)
                VALUES (?, ?, ?, ?, ?, ?, ?)
                """, [.text(id.key), .text(conversationID.key), .text(RunState.running.rawValue), .date(clock()),
                      .optional(ConversationCoding.string(model)), .optional(goal), .optional(baseRevision)])
            _ = try insert(ConversationEvent(conversationID: conversationID, runID: id, kind: .runStarted,
                                             revision: baseRevision, model: model), on: db)
            if let goal {
                try db.run("UPDATE conversations SET goal = ? WHERE id = ?", [.text(goal), .text(conversationID.key)])
                _ = try insert(ConversationEvent(conversationID: conversationID, runID: id, kind: .goalSet, text: goal),
                               on: db)
            }
        }
        return id
    }

    /// Ends a run. The transcript is stored without reasoning entries and with image
    /// attachments replaced by a placeholder; one over `maxTranscriptSize` is not
    /// stored, which the `run.ended` event records. A successful model summary is
    /// recorded atomically with the terminal state, separately from engine results.
    /// Optional host status stays on run.ended, distinct from generated prose.
    /// Returns only newly recorded summary text (with the usual credential redaction).
    /// Whitespace-equivalent existing responses are duplicates; case, punctuation
    /// and paraphrases are preserved because they can change the meaning.
    @discardableResult
    public func endRun(_ runID: UUID, state: RunState, finalRevision: UInt64?,
                       transcript: Transcript?, finishSummary: String? = nil,
                       terminalStatus: String? = nil) throws(ConversationStoreError) -> String? {
        let json = transcript.flatMap(Self.storedTranscriptJSON)
        let kept = json.map { $0.utf8.count <= Self.maxTranscriptSize } ?? false
        return try transaction { (db) throws(ConversationStoreError) -> String? in
            let conversation = try Self.conversation(ofRun: runID, on: db)
            var recordedSummary: String?
            if state == .completed, let finishSummary {
                let text = Self.redactedText(finishSummary).trimmingCharacters(in: .whitespacesAndNewlines)
                let normalized = Self.responseComparisonText(text)
                let previous = try db.query("SELECT text FROM events WHERE run_id = ? AND kind = ?",
                                            [.text(runID.key), .text(EventKind.agentResponse.rawValue)])
                if !normalized.isEmpty, !previous.contains(where: { Self.responseComparisonText($0.string("text") ?? "") == normalized }) {
                    _ = try insert(ConversationEvent(conversationID: conversation, runID: runID, kind: .agentResponse,
                        text: text, payload: Self.payload(["source": "finish.summary"])), on: db)
                    recordedSummary = text
                }
            }
            try db.run("UPDATE runs SET state = ?, ended_at = ?, final_revision = ?, transcript_json = ? WHERE id = ?",
                       [.text(state.rawValue), .date(clock()), .optional(finalRevision), kept ? .optional(json) : .null,
                        .text(runID.key)])
            let detail: [String: String] = ["state": state.rawValue,
                                            "transcript_stored": String(kept),
                                            "transcript_offered": String(transcript != nil)]
            _ = try insert(ConversationEvent(conversationID: conversation, runID: runID, kind: .runEnded,
                                             revision: finalRevision, text: terminalStatus.map(Self.redactedText),
                                             payload: Self.payload(detail)), on: db)
            return recordedSummary
        }
    }

    private static func responseComparisonText(_ text: String) -> String {
        text.split(whereSeparator: \.isWhitespace).joined(separator: " ")
    }

    /// The transcript as stored: reasoning entries dropped (hidden chain of thought
    /// is never persisted), image attachments replaced by a text placeholder (images
    /// are bounded attachments instead), tool arguments and outputs bounded like the
    /// events' payloads (`BoundedJSON.argumentLimit`, `resultLimit`, with a marker),
    /// credentials redacted from every string in it (prompts, tool arguments and
    /// outputs), encoded with sorted keys.
    static func storedTranscriptJSON(_ transcript: Transcript) -> String? {
        let entries: [Transcript.Entry] = transcript.compactMap { entry in
            if case .reasoning = entry { return nil }
            return forStorage(entry)
        }
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.sortedKeys, .withoutEscapingSlashes]
        guard let data = try? encoder.encode(Transcript(entries: entries)) else { return nil }
        return redactedJSON(data)
    }

    /// `data` (JSON) with credentials redacted from every string value, the structure
    /// kept so a redacted transcript still decodes. A string holding JSON of its own
    /// (tool arguments) is redacted as text. JSON that does not parse is redacted as
    /// text.
    static func redactedJSON(_ data: Data) -> String {
        let text = String(decoding: data, as: UTF8.self)
        guard let value = try? JSONSerialization.jsonObject(with: data, options: [.fragmentsAllowed]) else {
            return redactedText(text)
        }
        var changed = false
        func walk(_ value: Any) -> Any {
            switch value {
            case let string as String:
                let redacted = redactedText(string)
                if redacted != string { changed = true }
                return redacted
            case let array as [Any]:
                return array.map(walk)
            case let object as [String: Any]:
                return object.mapValues(walk)
            default:
                return value
            }
        }
        let redacted = walk(value)
        // Untouched JSON is kept byte for byte (no re-encoding of numbers).
        guard changed else { return text }
        let options: JSONSerialization.WritingOptions = [.sortedKeys, .withoutEscapingSlashes, .fragmentsAllowed]
        guard let encoded = try? JSONSerialization.data(withJSONObject: redacted, options: options) else {
            return redactedText(text)
        }
        return String(decoding: encoded, as: UTF8.self)
    }

    /// `text` with credentials redacted, `\/` (JSON for `/`) read as `/` so URL
    /// credentials in embedded JSON are recognised; returned unchanged, escapes
    /// included, when nothing matched.
    static func redactedText(_ text: String) -> String {
        let unescaped = text.replacingOccurrences(of: "\\/", with: "/")
        let redacted = DiagnosticsRedactor.redactCredentials(unescaped)
        return redacted == unescaped ? text : redacted
    }

    static let imagePlaceholder = "[image kept in the conversation history as a thumbnail, if at all]"

    /// The marker that ends a tool argument or output cut to its bound.
    static func truncationMarker(bytes: Int, sha256: String) -> String {
        "[truncated: \(bytes) bytes, sha256 \(sha256)]"
    }

    /// `text` cut to `limit` UTF-8 bytes with the truncation marker; unchanged when it fits.
    static func boundedText(_ text: String, limit: Int) -> String {
        let bounded = BoundedJSON.bounded(text, limit: limit)
        guard bounded.truncated else { return text }
        return bounded.json + "\u{2026} " + truncationMarker(bytes: bounded.bytes, sha256: bounded.sha256)
    }

    /// Tool arguments over `BoundedJSON.argumentLimit`, as an object that says so:
    /// {"truncated": true, "bytes", "sha256", "prefix"}, so the transcript still decodes.
    static func boundedArguments(_ arguments: GeneratedContent) -> GeneratedContent {
        let json = arguments.jsonString
        let bounded = BoundedJSON.bounded(json, limit: BoundedJSON.argumentLimit)
        guard bounded.truncated else { return arguments }
        let marker: [String: Any] = ["truncated": true, "bytes": bounded.bytes, "sha256": bounded.sha256,
                                     "prefix": bounded.json]
        guard let data = try? JSONSerialization.data(withJSONObject: marker, options: [.sortedKeys]),
              let content = try? GeneratedContent(json: String(decoding: data, as: UTF8.self)) else {
            return GeneratedContent(truncationMarker(bytes: bounded.bytes, sha256: bounded.sha256))
        }
        return content
    }

    /// An entry as stored: images replaced by a placeholder, tool calls' arguments
    /// and tool outputs bounded (a tool output's segments share one
    /// `BoundedJSON.resultLimit` budget; a structured segment over it becomes text).
    private static func forStorage(_ entry: Transcript.Entry) -> Transcript.Entry {
        func strip(_ segments: [Transcript.Segment]) -> [Transcript.Segment] {
            segments.map { segment in
                guard case .attachment(let attachment) = segment else { return segment }
                return .text(Transcript.TextSegment(id: attachment.id, content: imagePlaceholder))
            }
        }
        func bound(_ segments: [Transcript.Segment]) -> [Transcript.Segment] {
            var remaining = BoundedJSON.resultLimit
            return segments.map { segment in
                switch segment {
                case .text(let text):
                    let kept = boundedText(text.content, limit: remaining)
                    remaining = max(0, remaining - text.content.utf8.count)
                    return kept == text.content ? segment : .text(Transcript.TextSegment(id: text.id, content: kept))
                case .structure(let structure):
                    let json = structure.content.jsonString
                    defer { remaining = max(0, remaining - json.utf8.count) }
                    guard json.utf8.count > remaining else { return segment }
                    return .text(Transcript.TextSegment(id: structure.id, content: boundedText(json, limit: remaining)))
                default:
                    return segment
                }
            }
        }
        switch entry {
        case .instructions(var value):
            value.segments = strip(value.segments)
            return .instructions(value)
        case .prompt(var value):
            value.segments = strip(value.segments)
            return .prompt(value)
        case .toolCalls(let value):
            guard value.contains(where: { $0.arguments.jsonString.utf8.count > BoundedJSON.argumentLimit }) else {
                return entry
            }
            let calls = value.map { call in
                Transcript.ToolCall(id: call.id, toolName: call.toolName, arguments: boundedArguments(call.arguments))
            }
            return .toolCalls(Transcript.ToolCalls(id: value.id, calls))
        case .toolOutput(var value):
            value.segments = bound(strip(value.segments))
            return .toolOutput(value)
        case .response(var value):
            value.segments = strip(value.segments)
            return .response(value)
        default:
            return entry
        }
    }

    public func run(_ id: UUID) -> RunRecord? {
        (try? withConnection { (db) throws(ConversationStoreError) -> RunRecord? in
            try db.query("SELECT * FROM runs WHERE id = ?", [.text(id.key)]).first.flatMap(Self.runRecord)
        }) ?? nil
    }

    public func runs(conversationID: UUID) -> [RunRecord] {
        (try? withConnection { (db) throws(ConversationStoreError) -> [RunRecord] in
            try db.query("SELECT * FROM runs WHERE conversation_id = ? ORDER BY started_at, rowid",
                         [.text(conversationID.key)]).compactMap(Self.runRecord)
        }) ?? []
    }

    /// Read-only continuation facts. Failed/cancelled transcripts can contain
    /// verified partial effects; reading them never revives old authorization.
    func latestTerminalTranscript(conversationID: UUID) throws(ConversationStoreError) -> Transcript? {
        try latestTerminalRun(conversationID: conversationID)?.transcript
    }

    func latestTerminalRun(conversationID: UUID) throws(ConversationStoreError) -> RunRecord? {
        try withConnection { (db) throws(ConversationStoreError) -> RunRecord? in
            try db.query("SELECT * FROM runs WHERE conversation_id = ? AND state != 'running' ORDER BY started_at DESC, rowid DESC LIMIT 1",
                         [.text(conversationID.key)]).first.flatMap(Self.runRecord)
        }
    }

    static func runRecord(_ row: SQLRow) -> RunRecord? {
        guard let id = row.uuid("id"), let conversation = row.uuid("conversation_id"),
              let state = row.string("state").flatMap(RunState.init(rawValue:)), let started = row.date("started_at"),
              let model = ConversationCoding.decode(ModelIdentity.self, row.string("model_json")) else { return nil }
        let transcript = row.string("transcript_json").flatMap {
            try? JSONDecoder().decode(Transcript.self, from: Data($0.utf8))
        }
        return RunRecord(id: id, conversationID: conversation, state: state, startedAt: started,
                         endedAt: row.date("ended_at"), model: model, goal: row.string("goal"),
                         baseRevision: row.uint("base_revision") ?? 0, finalRevision: row.uint("final_revision"),
                         transcript: transcript)
    }

    // MARK: - Events

    /// One document store spans every conversation. Changing chats cannot hide
    /// unknown/prepared effects or inspection flags. Read only a bounded existence
    /// result, not caller-sized effect payloads; unreadable evidence throws closed.
    public func documentHasUnresolvedEffects() throws(ConversationStoreError) -> Bool {
        try withConnection { (db) throws(ConversationStoreError) -> Bool in
            try !db.query("""
                SELECT 1 FROM effects
                WHERE status IN ('unknown', 'prepared')
                   OR EXISTS (SELECT 1 FROM json_each(effects.flags_json) AS flag
                              WHERE flag.type = 'text' AND flag.value = ?)
                LIMIT 1
                """, [.text(EffectFlag.requiresInspection)]).isEmpty
        }
    }

    /// Appends an event; the store assigns `id` and `at`. Text and payloads have
    /// credentials redacted; a payload over 16 KiB is cut to its bound.
    @discardableResult
    public func record(_ event: ConversationEvent) throws(ConversationStoreError) -> Int64 {
        try transaction { (db) throws(ConversationStoreError) -> Int64 in
            if event.conversationID != ConversationEvent.storeScope {
                try Self.requireConversation(event.conversationID, on: db)
            }
            return try insert(event, on: db)
        }
    }

    /// Inserts an event inside the caller's transaction.
    func insert(_ event: ConversationEvent, on db: SQLiteConnection) throws(ConversationStoreError) -> Int64 {
        var payload = event.payload
        if let value = payload {
            // Rewritten only when a credential matched or the payload is over bound.
            let redacted = Self.redactedText(value.json)
            if redacted != value.json || redacted.utf8.count > BoundedJSON.resultLimit {
                let rebounded = BoundedJSON.bounded(redacted, limit: BoundedJSON.resultLimit)
                // The original's size and hash stay: they identify what was produced.
                payload = BoundedJSON(json: rebounded.json, truncated: value.truncated || rebounded.truncated,
                                      bytes: value.bytes, sha256: value.sha256)
            }
        }
        let now = clock()
        try db.run("""
            INSERT INTO events (conversation_id, run_id, at, kind, operation_key, capability_id, revision, text,
              payload_json, model_json, attachment_id) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
            """, [.text(event.conversationID.key), .optional(event.runID?.key), .date(now), .text(event.kind.rawValue),
                  .optional(event.operationKey?.description), .optional(event.capabilityID),
                  .optional(event.revision), .optional(event.text.map(DiagnosticsRedactor.redactCredentials)),
                  .optional(payload.flatMap(ConversationCoding.string)),
                  .optional(event.model.flatMap(ConversationCoding.string)), .optional(event.attachmentID?.key)])
        let seq = db.lastInsertRowID
        if event.conversationID != ConversationEvent.storeScope {
            try db.run("UPDATE conversations SET updated_at = ? WHERE id = ?",
                       [.date(now), .text(event.conversationID.key)])
        }
        return seq
    }

    /// Events of a conversation with `id > after`, oldest first.
    public func events(conversationID: UUID, after: Int64 = 0, limit: Int = 500) -> [ConversationEvent] {
        (try? withConnection { (db) throws(ConversationStoreError) -> [ConversationEvent] in
            try db.query("SELECT * FROM events WHERE conversation_id = ? AND seq > ? ORDER BY seq LIMIT ?",
                         [.text(conversationID.key), .integer(after), .integer(Int64(limit))]).compactMap(Self.event)
        }) ?? []
    }

    /// A bounded panel's newest recorded events, presented in chronological order.
    /// Reading history neither resumes runs nor recreates ephemeral permissions.
    public func recentEvents(conversationID: UUID, limit: Int = 200) -> [ConversationEvent] {
        (try? withConnection { (db) throws(ConversationStoreError) -> [ConversationEvent] in
            Array(try db.query("SELECT * FROM events WHERE conversation_id = ? ORDER BY seq DESC LIMIT ?",
                         [.text(conversationID.key), .integer(Int64(max(0, min(limit, 500))))])
                .compactMap(Self.event).reversed())
        }) ?? []
    }

    /// Every event of the store, store-scope ones included, oldest first.
    func allEvents() -> [ConversationEvent] {
        (try? withConnection { (db) throws(ConversationStoreError) -> [ConversationEvent] in
            try db.query("SELECT * FROM events ORDER BY seq").compactMap(Self.event)
        }) ?? []
    }

    static func event(_ row: SQLRow) -> ConversationEvent? {
        guard let seq = row.int("seq"), let conversation = row.uuid("conversation_id"), let at = row.date("at"),
              let kind = row.string("kind").flatMap(EventKind.init(rawValue:)) else { return nil }
        return ConversationEvent(id: seq, conversationID: conversation, runID: row.uuid("run_id"), at: at, kind: kind,
                                 operationKey: row.string("operation_key").flatMap(OperationKey.init(string:)),
                                 capabilityID: row.string("capability_id"), revision: row.uint("revision"),
                                 text: row.string("text"),
                                 payload: ConversationCoding.decode(BoundedJSON.self, row.string("payload_json")),
                                 model: ConversationCoding.decode(ModelIdentity.self, row.string("model_json")),
                                 attachmentID: row.uuid("attachment_id"))
    }

    // MARK: - Effects

    /// Records a committed engine change: an `effect.committed` event, and, with a
    /// key, the effect's status, revision and change label.
    public func record(change: ChangeEvent, runID: UUID, key: OperationKey?) throws(ConversationStoreError) {
        let summary: [String: Any] = [
            "origin": String(describing: change.origin), "kind": String(describing: change.kind),
            "label": change.label, "document": change.document.map { String(describing: $0) },
            "layers": change.layers.map { ["id": $0.id, "revision": $0.revision,
                                           "facets": $0.facets.map { String(describing: $0) }] as [String: Any] },
        ]
        let json = (try? JSONSerialization.data(withJSONObject: summary, options: [.sortedKeys, .withoutEscapingSlashes])) ?? Data("{}".utf8)
        try transaction { (db) throws(ConversationStoreError) in
            let conversation = try Self.conversation(ofRun: runID, on: db)
            var capability: String?
            if let key {
                var effect = Self.effect(key, on: db) ?? EffectRecord(
                    key: key, runID: key.runID, capabilityID: Self.capability(of: key, on: db) ?? "",
                    status: .committed, flags: [], updatedAt: clock())
                effect.status = .committed
                effect.revisionAfter = change.revision
                effect.changeLabel = change.label
                effect.sessionID = sessionID ?? effect.sessionID
                effect.updatedAt = clock()
                try Self.write(effect, on: db)
                capability = effect.capabilityID.isEmpty ? nil : effect.capabilityID
            }
            _ = try insert(ConversationEvent(conversationID: conversation, runID: runID, kind: .effectCommitted,
                                             operationKey: key, capabilityID: capability, revision: change.revision,
                                             payload: .bounded(json, limit: BoundedJSON.resultLimit)), on: db)
        }
    }

    /// Sets an effect's status. `nil` job id and revisions keep the stored values;
    /// `flags` replaces them. A new effect takes its capability from `capabilityID`,
    /// else from the latest event with its key.
    public func setEffect(_ key: OperationKey, status: EffectStatus, jobID: String?, revisionBefore: UInt64?,
                          revisionAfter: UInt64?, flags: Set<String>,
                          capabilityID: String? = nil) throws(ConversationStoreError) {
        try transaction { (db) throws(ConversationStoreError) in
            let conversation = try Self.conversation(ofRun: key.runID, on: db)
            var effect = Self.effect(key, on: db) ?? EffectRecord(
                key: key, runID: key.runID, capabilityID: capabilityID ?? Self.capability(of: key, on: db) ?? "",
                status: status, flags: [], updatedAt: clock())
            if let capabilityID { effect.capabilityID = capabilityID }
            effect.status = status
            effect.jobID = jobID ?? effect.jobID
            effect.revisionBefore = revisionBefore ?? effect.revisionBefore
            effect.revisionAfter = revisionAfter ?? effect.revisionAfter
            effect.flags = flags
            if status == .committed { effect.sessionID = sessionID ?? effect.sessionID }
            effect.updatedAt = clock()
            try Self.write(effect, on: db)
            var detail = ["status": status.rawValue, "flags": flags.sorted().joined(separator: ",")]
            if let job = effect.jobID { detail["job_id"] = job }
            _ = try insert(ConversationEvent(conversationID: conversation, runID: key.runID, kind: status.eventKind,
                                             operationKey: key,
                                             capabilityID: effect.capabilityID.isEmpty ? nil : effect.capabilityID,
                                             revision: effect.revisionAfter ?? effect.revisionBefore,
                                             payload: Self.payload(detail)), on: db)
        }
    }

    public func effects(runID: UUID) -> [EffectRecord] {
        (try? withConnection { (db) throws(ConversationStoreError) -> [EffectRecord] in
            try db.query("SELECT * FROM effects WHERE run_id = ? ORDER BY updated_at, rowid",
                         [.text(runID.key)]).compactMap(Self.effectRecord)
        }) ?? []
    }

    public func effect(_ key: OperationKey) -> EffectRecord? {
        (try? withConnection { (db) throws(ConversationStoreError) -> EffectRecord? in Self.effect(key, on: db) }) ?? nil
    }

    static func effect(_ key: OperationKey, on db: SQLiteConnection) -> EffectRecord? {
        (try? db.query("SELECT * FROM effects WHERE operation_key = ?", [.text(key.description)]))?.first
            .flatMap(effectRecord)
    }

    static func capability(of key: OperationKey, on db: SQLiteConnection) -> String? {
        (try? db.query("""
            SELECT capability_id FROM events WHERE operation_key = ? AND capability_id IS NOT NULL
            ORDER BY seq DESC LIMIT 1
            """, [.text(key.description)]))?.first?.string("capability_id")
    }

    static func write(_ effect: EffectRecord, on db: SQLiteConnection) throws(ConversationStoreError) {
        try db.run("""
            INSERT INTO effects (operation_key, run_id, capability_id, status, job_id, revision_before, revision_after,
              change_label, flags_json, updated_at, session_id) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
            ON CONFLICT(operation_key) DO UPDATE SET run_id = excluded.run_id, capability_id = excluded.capability_id,
              status = excluded.status, job_id = excluded.job_id, revision_before = excluded.revision_before,
              revision_after = excluded.revision_after, change_label = excluded.change_label,
              flags_json = excluded.flags_json, updated_at = excluded.updated_at, session_id = excluded.session_id
            """, [.text(effect.key.description), .text(effect.runID.key), .text(effect.capabilityID),
                  .text(effect.status.rawValue), .optional(effect.jobID), .optional(effect.revisionBefore),
                  .optional(effect.revisionAfter), .optional(effect.changeLabel),
                  .optional(ConversationCoding.string(effect.flags.sorted())), .date(effect.updatedAt),
                  .optional(effect.sessionID?.key)])
    }

    static func effectRecord(_ row: SQLRow) -> EffectRecord? {
        guard let key = row.string("operation_key").flatMap(OperationKey.init(string:)),
              let run = row.uuid("run_id"), let status = row.string("status").flatMap(EffectStatus.init(rawValue:)),
              let updated = row.date("updated_at") else { return nil }
        let flags = ConversationCoding.decode([String].self, row.string("flags_json")) ?? []
        return EffectRecord(key: key, runID: run, capabilityID: row.string("capability_id") ?? "", status: status,
                            jobID: row.string("job_id"), revisionBefore: row.uint("revision_before"),
                            revisionAfter: row.uint("revision_after"), changeLabel: row.string("change_label"),
                            flags: Set(flags), updatedAt: updated, sessionID: row.uuid("session_id"))
    }

    // MARK: - Approvals

    /// Records a pending approval (whatever `approval.state` says).
    public func requestApproval(_ approval: ApprovalRecord) throws(ConversationStoreError) {
        try transaction { (db) throws(ConversationStoreError) in
            let conversation = try Self.conversation(ofRun: approval.runID, on: db)
            try db.run("""
                INSERT INTO approvals (id, run_id, operation_key, capability_id, effect, binding_sha256, state,
                  created_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?)
                """, [.text(approval.id.key), .text(approval.runID.key), .text(approval.key.description),
                      .text(approval.capabilityID), .text(approval.effect), .text(approval.bindingSHA256),
                      .text(ApprovalState.pending.rawValue), .date(clock())])
            _ = try insert(ConversationEvent(conversationID: conversation, runID: approval.runID,
                                             kind: .approvalRequested, operationKey: approval.key,
                                             capabilityID: approval.capabilityID,
                                             payload: Self.payload(["approval_id": approval.id.key,
                                                                    "effect": approval.effect,
                                                                    "binding_sha256": approval.bindingSHA256])), on: db)
        }
    }

    /// Resolves a pending approval. An approval that is no longer pending (granted,
    /// denied, or expired when the document was reopened) cannot be resolved again:
    /// that throws `.notFound`, so a stale approval never becomes current.
    public func resolveApproval(_ id: UUID, state: ApprovalState, reason: String?) throws(ConversationStoreError) {
        guard state != .pending else { return }
        try transaction { (db) throws(ConversationStoreError) in
            try resolve(id, state: state, reason: reason, on: db)
        }
    }

    /// Resolves a pending approval inside the caller's transaction.
    func resolve(_ id: UUID, state: ApprovalState, reason: String?, on db: SQLiteConnection) throws(ConversationStoreError) {
        guard let row = try db.query("SELECT * FROM approvals WHERE id = ? AND state = 'pending'", [.text(id.key)]).first,
              let run = row.uuid("run_id") else { throw .notFound("pending approval \(id.key)") }
        try db.run("UPDATE approvals SET state = ?, resolved_at = ?, expiry_reason = ? WHERE id = ?",
                   [.text(state.rawValue), .date(clock()), .optional(reason), .text(id.key)])
        let conversation = try Self.conversation(ofRun: run, on: db)
        let kind: EventKind = switch state {
        case .granted: .approvalGranted
        case .denied: .approvalDenied
        case .expired, .pending: .approvalExpired
        }
        var detail = ["approval_id": id.key]
        if let reason { detail["reason"] = reason }
        _ = try insert(ConversationEvent(conversationID: conversation, runID: run, kind: kind,
                                         operationKey: row.string("operation_key").flatMap(OperationKey.init(string:)),
                                         capabilityID: row.string("capability_id"), payload: Self.payload(detail)),
                       on: db)
    }

    /// Always empty after `ConversationService.store(for:…)`: reconciliation
    /// expires every approval an earlier session left pending.
    public func pendingApprovals() -> [ApprovalRecord] { approvals(where: "state = 'pending'") }

    public func approvals(runID: UUID) -> [ApprovalRecord] {
        approvals(where: "run_id = ?", [.text(runID.key)])
    }

    func approvals(where clause: String, _ values: [SQLValue] = []) -> [ApprovalRecord] {
        (try? withConnection { (db) throws(ConversationStoreError) -> [ApprovalRecord] in
            try db.query("SELECT * FROM approvals WHERE \(clause) ORDER BY created_at, rowid", values)
                .compactMap(Self.approvalRecord)
        }) ?? []
    }

    static func approvalRecord(_ row: SQLRow) -> ApprovalRecord? {
        guard let id = row.uuid("id"), let run = row.uuid("run_id"),
              let key = row.string("operation_key").flatMap(OperationKey.init(string:)),
              let state = row.string("state").flatMap(ApprovalState.init(rawValue:)),
              let created = row.date("created_at") else { return nil }
        return ApprovalRecord(id: id, runID: run, key: key, capabilityID: row.string("capability_id") ?? "",
                              effect: row.string("effect") ?? "", bindingSHA256: row.string("binding_sha256") ?? "",
                              state: state, createdAt: created, resolvedAt: row.date("resolved_at"),
                              expiryReason: row.string("expiry_reason"))
    }

    // MARK: - Constraints, goal, questions

    /// Records a constraint the user stated or confirmed; `sourceEventID` is the
    /// event it came from (its provenance).
    public func setConstraint(conversationID: UUID, text: String,
                              sourceEventID: Int64) throws(ConversationStoreError) -> UUID {
        let id = UUID()
        try transaction { (db) throws(ConversationStoreError) in
            try Self.requireConversation(conversationID, on: db)
            try db.run("""
                INSERT INTO constraints (id, conversation_id, text, active, source_event_seq) VALUES (?, ?, ?, 1, ?)
                """, [.text(id.key), .text(conversationID.key), .text(DiagnosticsRedactor.redactCredentials(text)),
                      .integer(sourceEventID)])
            _ = try insert(ConversationEvent(conversationID: conversationID, kind: .constraintSet, text: text,
                                             payload: Self.payload(["constraint_id": id.key,
                                                                    "source_event": String(sourceEventID)])), on: db)
        }
        return id
    }

    public func retireConstraint(_ id: UUID, eventID: Int64) throws(ConversationStoreError) {
        try transaction { (db) throws(ConversationStoreError) in
            guard let conversation = try db.query("SELECT conversation_id FROM constraints WHERE id = ? AND active = 1",
                                                  [.text(id.key)]).first?.uuid("conversation_id") else {
                throw .notFound("active constraint \(id.key)")
            }
            try db.run("UPDATE constraints SET active = 0, retired_by_event_seq = ? WHERE id = ?",
                       [.integer(eventID), .text(id.key)])
            _ = try insert(ConversationEvent(conversationID: conversation, kind: .constraintRetired,
                                             payload: Self.payload(["constraint_id": id.key,
                                                                    "retired_by_event": String(eventID)])), on: db)
        }
    }

    public func activeConstraints(conversationID: UUID) -> [ConstraintRecord] {
        constraints(where: "conversation_id = ? AND active = 1", [.text(conversationID.key)])
    }

    /// One bounded existence result across this UUID-bound document store, so a
    /// new conversation cannot evade retained confirmed facts. A failed read is
    /// an error, never proof of absence. This restores no constraint or authority.
    public func documentHasActiveConstraints() throws(ConversationStoreError) -> Bool {
        try withConnection { (db) throws(ConversationStoreError) -> Bool in
            if try hasDurableConstraint(on: db) { return true }
            return try !db.query("SELECT 1 AS present FROM constraints WHERE active = 1 LIMIT 1").isEmpty
        }
    }

    func constraints(where clause: String, _ values: [SQLValue] = []) -> [ConstraintRecord] {
        (try? withConnection { (db) throws(ConversationStoreError) -> [ConstraintRecord] in
            try db.query("SELECT * FROM constraints WHERE \(clause) ORDER BY rowid", values).compactMap { row in
                guard let id = row.uuid("id"), let conversation = row.uuid("conversation_id") else { return nil }
                return ConstraintRecord(id: id, conversationID: conversation, text: row.string("text") ?? "",
                                        active: row.int("active") == 1, sourceEventID: row.int("source_event_seq") ?? 0,
                                        retiredByEventID: row.int("retired_by_event_seq"))
            }
        }) ?? []
    }

    /// The conversation's current goal; `nil` clears it.
    public func setGoal(conversationID: UUID, text: String?) throws(ConversationStoreError) {
        try transaction { (db) throws(ConversationStoreError) in
            try Self.requireConversation(conversationID, on: db)
            try db.run("UPDATE conversations SET goal = ? WHERE id = ?",
                       [.optional(text.map(DiagnosticsRedactor.redactCredentials)), .text(conversationID.key)])
            _ = try insert(ConversationEvent(conversationID: conversationID, kind: .goalSet, text: text), on: db)
        }
    }

    public func goal(conversationID: UUID) -> String? {
        (try? withConnection { (db) throws(ConversationStoreError) -> String? in
            try db.query("SELECT goal FROM conversations WHERE id = ?", [.text(conversationID.key)]).first?.string("goal")
        }) ?? nil
    }

    public func openQuestion(conversationID: UUID, text: String,
                             sourceEventID: Int64) throws(ConversationStoreError) -> UUID {
        let id = UUID()
        try transaction { (db) throws(ConversationStoreError) in
            try Self.requireConversation(conversationID, on: db)
            try db.run("""
                INSERT INTO questions (id, conversation_id, text, state, source_event_seq) VALUES (?, ?, ?, 'open', ?)
                """, [.text(id.key), .text(conversationID.key), .text(DiagnosticsRedactor.redactCredentials(text)),
                      .integer(sourceEventID)])
            _ = try insert(ConversationEvent(conversationID: conversationID, kind: .questionOpened, text: text,
                                             payload: Self.payload(["question_id": id.key,
                                                                    "source_event": String(sourceEventID)])), on: db)
        }
        return id
    }

    public func answerQuestion(_ id: UUID, eventID: Int64) throws(ConversationStoreError) {
        try closeQuestion(id, state: "answered", eventID: eventID, kind: .questionAnswered)
    }

    public func dismissQuestion(_ id: UUID) throws(ConversationStoreError) {
        try closeQuestion(id, state: "dismissed", eventID: nil, kind: .questionDismissed)
    }

    private func closeQuestion(_ id: UUID, state: String, eventID: Int64?,
                               kind: EventKind) throws(ConversationStoreError) {
        try transaction { (db) throws(ConversationStoreError) in
            guard let conversation = try db.query("SELECT conversation_id FROM questions WHERE id = ? AND state = 'open'",
                                                  [.text(id.key)]).first?.uuid("conversation_id") else {
                throw .notFound("open question \(id.key)")
            }
            try db.run("UPDATE questions SET state = ?, answer_event_seq = ? WHERE id = ?",
                       [.text(state), .optional(eventID), .text(id.key)])
            var detail = ["question_id": id.key]
            if let eventID { detail["answer_event"] = String(eventID) }
            _ = try insert(ConversationEvent(conversationID: conversation, kind: kind, payload: Self.payload(detail)),
                           on: db)
        }
    }

    public func openQuestions(conversationID: UUID) -> [QuestionRecord] {
        questions(where: "conversation_id = ? AND state = 'open'", [.text(conversationID.key)])
    }

    func questions(where clause: String, _ values: [SQLValue] = []) -> [QuestionRecord] {
        (try? withConnection { (db) throws(ConversationStoreError) -> [QuestionRecord] in
            try db.query("SELECT * FROM questions WHERE \(clause) ORDER BY rowid", values).compactMap { row in
                guard let id = row.uuid("id"), let conversation = row.uuid("conversation_id") else { return nil }
                return QuestionRecord(id: id, conversationID: conversation, text: row.string("text") ?? "",
                                      state: row.string("state") ?? "open", sourceEventID: row.int("source_event_seq") ?? 0,
                                      answerEventID: row.int("answer_event_seq"))
            }
        }) ?? []
    }

    // MARK: - Attachments

    /// Stores a thumbnail or result for an event. Each is at most 512 KiB
    /// (`.overBudget` otherwise); when the document's attachments exceed their
    /// budget the oldest are evicted (bytes dropped, the record and its event kept).
    public func addAttachment(eventID: Int64, kind: String, mime: String, data: Data,
                              revision: UInt64?) throws(ConversationStoreError) -> UUID {
        guard data.count <= Self.maxAttachmentSize else { throw .overBudget(limit: Self.maxAttachmentSize) }
        let id = UUID()
        try transaction { (db) throws(ConversationStoreError) in
            guard let row = try db.query("SELECT conversation_id, run_id FROM events WHERE seq = ?",
                                         [.integer(eventID)]).first,
                  let conversation = row.uuid("conversation_id") else { throw .notFound("event \(eventID)") }
            try db.run("""
                INSERT INTO attachments (id, event_seq, kind, mime, bytes, blob, evicted, revision)
                VALUES (?, ?, ?, ?, ?, ?, 0, ?)
                """, [.text(id.key), .integer(eventID), .text(kind), .text(mime), .integer(Int64(data.count)),
                      .blob(data), .optional(revision)])
            _ = try insert(ConversationEvent(conversationID: conversation, runID: row.uuid("run_id"),
                                             kind: .attachmentAdded, revision: revision,
                                             payload: Self.payload(["kind": kind, "mime": mime,
                                                                    "bytes": String(data.count)]),
                                             attachmentID: id), on: db)
            try evict(toFit: maxAttachmentBytes, on: db)
        }
        return id
    }

    /// Evicts the oldest live attachments until at most `budget` bytes remain.
    /// Returns how many were evicted.
    @discardableResult
    func evict(toFit budget: Int, on db: SQLiteConnection, protectActive: Bool = false) throws(ConversationStoreError) -> Int {
        // Oldest by when the attachment was added (rowid), not by its event: a
        // thumbnail added to an earlier event is still the newest attachment.
        let live = try db.query("SELECT id, bytes FROM attachments WHERE evicted = 0 ORDER BY rowid")
        var total = live.reduce(Int64(0)) { $0 + ($1.int("bytes") ?? 0) }
        var evicted = 0
        for row in live where total > Int64(budget) {
            guard let id = row.uuid("id") else { continue }
            guard try evictAttachment(id, on: db, protectActive: protectActive) else { continue }
            total -= row.int("bytes") ?? 0
            evicted += 1
        }
        return evicted
    }

    @discardableResult
    func evictAttachment(_ id: UUID, on db: SQLiteConnection, protectActive: Bool = false) throws(ConversationStoreError) -> Bool {
        guard let row = try db.query("""
            SELECT e.conversation_id, e.run_id, a.bytes FROM attachments a JOIN events e ON a.event_seq = e.seq
            WHERE a.id = ? AND a.evicted = 0
            """, [.text(id.key)]).first, let conversation = row.uuid("conversation_id") else { return false }
        if protectActive, try isProtected(conversation, on: db) { return false }
        try db.run("UPDATE attachments SET blob = NULL, evicted = 1 WHERE id = ?", [.text(id.key)])
        _ = try insert(ConversationEvent(conversationID: conversation, runID: row.uuid("run_id"), kind: .attachmentEvicted,
                                         payload: Self.payload(["bytes": String(row.int("bytes") ?? 0)]),
                                         attachmentID: id), on: db)
        return true
    }

    /// The attachment's bytes; `nil` once evicted.
    public func attachmentData(_ id: UUID) -> Data? {
        (try? withConnection { (db) throws(ConversationStoreError) -> Data? in
            try db.query("SELECT blob FROM attachments WHERE id = ? AND evicted = 0", [.text(id.key)]).first?["blob"].data
        }) ?? nil
    }

    public func attachments(conversationID: UUID? = nil) -> [AttachmentRecord] {
        (try? withConnection { (db) throws(ConversationStoreError) -> [AttachmentRecord] in
            let rows = if let conversationID {
                try db.query("""
                    SELECT a.* FROM attachments a JOIN events e ON a.event_seq = e.seq WHERE e.conversation_id = ?
                    ORDER BY a.event_seq, a.rowid
                    """, [.text(conversationID.key)])
            } else {
                try db.query("SELECT * FROM attachments ORDER BY event_seq, rowid")
            }
            return rows.compactMap(Self.attachmentRecord)
        }) ?? []
    }

    static func attachmentRecord(_ row: SQLRow) -> AttachmentRecord? {
        guard let id = row.uuid("id"), let event = row.int("event_seq") else { return nil }
        return AttachmentRecord(id: id, eventID: event, kind: row.string("kind") ?? "", mime: row.string("mime") ?? "",
                                bytes: Int(row.int("bytes") ?? 0), revision: row.uint("revision"),
                                evicted: row.int("evicted") == 1)
    }

    /// Live attachments with the time they were added (their `attachment.added`
    /// event; the time of the event they belong to when that is missing), for the
    /// service's cross-document budget.
    func liveAttachments() -> [(id: UUID, at: Date, bytes: Int)] {
        (try? withConnection { (db) throws(ConversationStoreError) -> [(id: UUID, at: Date, bytes: Int)] in
            try db.query("""
                SELECT a.id, a.bytes, COALESCE(
                  (SELECT MIN(ad.at) FROM events ad WHERE ad.attachment_id = a.id AND ad.kind = 'attachment.added'),
                  e.at) AS at
                FROM attachments a JOIN events e ON a.event_seq = e.seq
                WHERE a.evicted = 0 ORDER BY at, a.rowid
                """).compactMap { row in
                guard let id = row.uuid("id"), let at = row.date("at") else { return nil }
                return (id, at, Int(row.int("bytes") ?? 0))
            }
        }) ?? []
    }

    // MARK: - Sessions and size

    /// Records that a session opened this store: when, the package path (redacted),
    /// the app build and the document revision.
    /// This handle then belongs to that session: effects it commits are recorded as
    /// that session's, and `recordSave` records that session's saves.
    func recordSession(packagePath: String?, revision: UInt64, appBuild: String) throws(ConversationStoreError) {
        let redacted = packagePath.map(DiagnosticsRedactor.redact(path:))
        let id = UUID()
        try transaction { (db) throws(ConversationStoreError) in
            try db.run("""
                INSERT INTO sessions (id, opened_at, package_path_redacted, app_build, revision, opened_seq)
                VALUES (?, ?, ?, ?, ?, ?)
                """, [.text(id.key), .date(clock()), .optional(redacted), .text(appBuild), .optional(revision),
                      .integer(try Self.nextSessionSeq(on: db))])
            var detail = ["session_id": id.key, "app_build": appBuild]
            if let redacted { detail["package_path"] = redacted }
            _ = try insert(ConversationEvent(conversationID: ConversationEvent.storeScope, kind: .sessionOpened,
                                             revision: revision, payload: Self.payload(detail)), on: db)
        }
        session.withLock { $0 = id }
    }

    /// Starts a new document session on a handle that already recorded one (the
    /// document was read again while the store was held). The old session's saves
    /// stay as they were; later effects and saves belong to the new one. When the new
    /// row cannot be written the handle is left with no session, so it records no
    /// further saves.
    func beginSession(packagePath: String?, revision: UInt64, appBuild: String) {
        session.withLock { $0 = nil }
        try? recordSession(packagePath: packagePath, revision: revision, appBuild: appBuild)
    }

    /// Records that this handle's session saved the document at `revision` (the
    /// revision the written package holds). Reconciliation trusts a committed effect
    /// to be in a reopened document only through such records (`EffectReconciler`).
    /// A handle with no recorded session records nothing and returns false.
    /// The highest revision the session saved is kept. Revisions grow by one per
    /// change (undo and redo included) and a revert re-reads the file, which starts a
    /// new session row (`DocumentConversationSession.documentOpened`), so one row's
    /// saves normally only grow. Should a lower one arrive anyway, the kept value is
    /// higher than the file's; that can only fail a later proof (the chain must match
    /// the reopened revision exactly), never make one pass.
    @discardableResult
    public func recordSave(revision: UInt64) throws(ConversationStoreError) -> Bool {
        guard let id = sessionID else { return false }
        try transaction { (db) throws(ConversationStoreError) in
            try db.run("""
                UPDATE sessions SET saved_revision = MAX(COALESCE(saved_revision, 0), ?), saved_seq = ?, saved_at = ?
                WHERE id = ?
                """, [.optional(revision), .integer(try Self.nextSessionSeq(on: db)), .date(clock()),
                      .text(id.key)])
        }
        return true
    }

    /// One more than the highest `opened_seq` or `saved_seq`: the order sessions
    /// opened and saved in, independent of the clock.
    static func nextSessionSeq(on db: SQLiteConnection) throws(ConversationStoreError) -> Int64 {
        let row = try db.query("""
            SELECT MAX(COALESCE(MAX(opened_seq), 0), COALESCE(MAX(saved_seq), 0)) AS top FROM sessions
            """).first
        return (row?.int("top") ?? 0) + 1
    }

    /// The sessions that opened this store: (opened at, redacted package path).
    public func sessions() -> [(openedAt: Date, packagePath: String?)] {
        (try? withConnection { (db) throws(ConversationStoreError) -> [(openedAt: Date, packagePath: String?)] in
            try db.query("SELECT opened_at, package_path_redacted FROM sessions ORDER BY opened_at, rowid").compactMap { row in
                row.date("opened_at").map { ($0, row.string("package_path_redacted")) }
            }
        }) ?? []
    }

    /// The database file and its `-wal`/`-shm` companions.
    public func bytesOnDisk() -> Int64 {
        ConversationService.companionFiles(of: fileURL).reduce(Int64(0)) { total, url in
            total + Int64((try? FileManager.default.attributesOfItem(atPath: url.path)[.size] as? Int) ?? 0)
        }
    }

    // MARK: - Helpers

    static func requireConversation(_ id: UUID, on db: SQLiteConnection) throws(ConversationStoreError) {
        guard try !db.query("SELECT id FROM conversations WHERE id = ?", [.text(id.key)]).isEmpty else {
            throw .notFound("conversation \(id.key)")
        }
    }

    static func conversation(ofRun id: UUID, on db: SQLiteConnection) throws(ConversationStoreError) -> UUID {
        guard let conversation = try db.query("SELECT conversation_id FROM runs WHERE id = ?",
                                              [.text(id.key)]).first?.uuid("conversation_id") else {
            throw .notFound("run \(id.key)")
        }
        return conversation
    }

    /// A small metadata payload (sorted keys).
    static func payload(_ detail: [String: String]) -> BoundedJSON? {
        guard let data = try? JSONSerialization.data(withJSONObject: detail, options: [.sortedKeys, .withoutEscapingSlashes]) else { return nil }
        return .bounded(data, limit: BoundedJSON.resultLimit)
    }
}

extension EffectStatus {
    var eventKind: EventKind {
        switch self {
        case .prepared: .effectPrepared
        case .committed: .effectCommitted
        case .failed: .effectFailed
        case .unknown: .effectUnknown
        }
    }
}

extension UUID {
    /// The stored spelling: lowercase, like `Engine.documentId()`.
    var key: String { uuidString.lowercased() }
}
