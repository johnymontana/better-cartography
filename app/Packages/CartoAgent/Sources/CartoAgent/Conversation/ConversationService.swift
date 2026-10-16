// Better Cartography — proprietary, see app/LICENSE.
import Foundation

/// How long conversation history is kept, and how much thumbnail/result data.
public struct RetentionPolicy: Codable, Sendable, Equatable {
    /// Conversations not updated for this many days are deleted; `nil` keeps them.
    public var days: Int?
    /// Attachment bytes kept per document before the oldest are evicted (32 MiB).
    public var maxThumbnailBytesPerDocument: Int = 33_554_432
    /// Attachment bytes kept across every document (256 MiB).
    public var maxThumbnailBytesTotal: Int = 268_435_456

    public init(days: Int? = nil, maxThumbnailBytesPerDocument: Int = 33_554_432,
                maxThumbnailBytesTotal: Int = 268_435_456) {
        self.days = days
        self.maxThumbnailBytesPerDocument = maxThumbnailBytesPerDocument
        self.maxThumbnailBytesTotal = maxThumbnailBytesTotal
    }

    public static let `default` = RetentionPolicy()
}

public struct RetentionChangeReport: Codable, Sendable, Equatable {
    public var policy: RetentionPolicy
    /// nil means pruning failed after the setting was saved; do not infer that
    /// no history changed or that every eligible conversation was removed.
    public var conversationsRemoved: Int?
    public var pruningDiagnostic: String?
}

/// The owner of the conversation-history directory (#324):
/// `~/Library/Application Support/Better Cartography/Conversations/` (mode 0700),
/// holding one `<document_id>.sqlite` per document (0600, with `-wal`/`-shm`) and
/// `retention.json`. History is keyed by the document id, so a copy made in the app
/// (Save As, Save To, Duplicate fork the id, #496) starts with an empty history; it
/// is shared only through `importHistory`, an explicit user choice.
///
/// Protection is the operating system's: the per-user home directory, these POSIX
/// modes and FileVault. Nothing here encrypts, uploads or sends anything.
public final class ConversationService: Sendable {
    public let rootDirectory: URL
    let clock: @Sendable () -> Date
    let appBuild: String
    private let policy: Locked<RetentionPolicy>
    private let openStores = Locked<[String: [WeakStore]]>([:])
    private let removeFile: @Sendable (URL) throws -> Void

    public static var defaultRoot: URL {
        URL.applicationSupportDirectory
            .appending(path: "Better Cartography", directoryHint: .isDirectory)
            .appending(path: "Conversations", directoryHint: .isDirectory)
    }

    public init(rootDirectory: URL = ConversationService.defaultRoot,
                clock: @escaping @Sendable () -> Date = { Date() },
                removeFile: @escaping @Sendable (URL) throws -> Void = { try FileManager.default.removeItem(at: $0) }) {
        self.rootDirectory = HistoryStoreGate.canonicalURL(rootDirectory)
        self.clock = clock
        self.removeFile = removeFile
        let info = Bundle.main.infoDictionary
        appBuild = "\(info?["CFBundleShortVersionString"] as? String ?? "0") (\(info?["CFBundleVersion"] as? String ?? "0"))"
        let stored = (try? Data(contentsOf: rootDirectory.appending(path: "retention.json")))
            .flatMap { try? ConversationCoding.decoder().decode(RetentionPolicy.self, from: $0) }
        policy = Locked(stored ?? .default)
    }

    // MARK: - Opening

    /// Creates or opens the document's store, checks its schema, applies retention and
    /// reconciles what an earlier session left unfinished (`EffectReconciler`), then
    /// records this session (with the package path redacted). Nothing is resumed.
    ///
    /// A newer schema or a damaged file throws and is left untouched; the caller shows
    /// "history unavailable" and the document stays fully usable.
    public func store(for documentID: String, parentDocumentID: String?, currentRevision: UInt64,
                      jobs: any JobOutcomeSource, packagePath: String?)
        throws(ConversationStoreError) -> (ConversationStore, ReconciliationReport) {
        let store = try open(documentID, parentDocumentID: parentDocumentID, create: true)
        _ = try? prune(store, policy: retention, now: clock())
        try? evictAcrossDocuments(budget: retention.maxThumbnailBytesTotal)
        let report = try EffectReconciler.reconcile(store: store, jobs: jobs, currentRevision: currentRevision,
                                                    now: clock())
        try store.recordSession(packagePath: packagePath, revision: currentRevision, appBuild: appBuild)
        return (store, report)
    }

    /// Opens a store without reconciling or recording a session (export, import,
    /// retention, diagnostics). `verify` runs a full `quick_check` of the file.
    func open(_ documentID: String, parentDocumentID: String? = nil,
              create: Bool, verify: Bool = true) throws(ConversationStoreError) -> ConversationStore {
        let id = try Self.normalized(documentID)
        if create { try ensureRoot() }
        else if try !knownStoreExists(documentID: id) { throw .notFound("history") }
        let store = try ConversationStore(fileURL: fileURL(for: id), documentID: id,
                                          parentDocumentID: parentDocumentID.flatMap { try? Self.normalized($0) },
                                          create: create, verify: verify, appBuild: appBuild,
                                          maxAttachmentBytes: retention.maxThumbnailBytesPerDocument, clock: clock)
        openStores.withLock { stores in
            stores[id, default: []].removeAll { $0.store == nil }
            stores[id, default: []].append(WeakStore(store))
        }
        return store
    }

    /// A store for a short read or eviction: one this service already has open, or
    /// the file opened without its full `quick_check` (the schema is still checked).
    /// nil when the file is missing, empty, newer or damaged.
    func transientStore(_ documentID: String) -> ConversationStore? {
        guard let id = try? Self.normalized(documentID) else { return nil }
        // Never acquire a file gate while holding the service's handle mutex:
        // removal already holds that gate before removing its cached handles.
        let candidates = openStores.withLock { stores in stores[id]?.compactMap(\.store) ?? [] }
        if let live = candidates.first(where: \.isCurrent) { return live }
        return try? open(id, create: false, verify: false)
    }

    public func hasStore(documentID: String) -> Bool {
        (try? knownStoreExists(documentID: documentID)) == true
    }

    /// Unlike FileManager.fileExists, inaccessible state is never absence.
    /// Use this throwing path before decisions that publish a read or removal.
    func knownStoreExists(documentID: String) throws(ConversationStoreError) -> Bool {
        try Self.knownFileExists(fileURL(for: Self.normalized(documentID)))
    }

    private static func knownFileExists(_ url: URL) throws(ConversationStoreError) -> Bool {
        do {
            _ = try FileManager.default.attributesOfItem(atPath: url.path)
            return true
        } catch {
            let error = error as NSError
            guard error.domain == NSCocoaErrorDomain,
                  [NSFileNoSuchFileError, NSFileReadNoSuchFileError].contains(error.code) else {
                throw .protectedStateUnknown
            }
            return false
        }
    }

    private func knownDirectoryNames() throws(ConversationStoreError) -> [String] {
        guard try Self.knownFileExists(rootDirectory) else { return [] }
        do { return try FileManager.default.contentsOfDirectory(atPath: rootDirectory.path) }
        catch { throw .protectedStateUnknown }
    }

    /// The document ids with a store, sorted.
    public func documents() -> [String] {
        (try? knownDocuments()) ?? []
    }

    func knownDocuments() throws(ConversationStoreError) -> [String] {
        let names = try knownDirectoryNames()
        return names.compactMap { name -> String? in
            guard name.hasSuffix(".sqlite") else { return nil }
            return try? Self.normalized(String(name.dropLast(".sqlite".count)))
        }.sorted()
    }

    func fileURL(for id: String) -> URL { rootDirectory.appending(path: "\(id).sqlite") }

    static func companionFiles(of url: URL) -> [URL] {
        [url, URL(fileURLWithPath: url.path + "-wal"), URL(fileURLWithPath: url.path + "-shm")]
    }

    /// Document ids are UUIDs; anything else (a path, say) is refused.
    static func normalized(_ id: String) throws(ConversationStoreError) -> String {
        guard let uuid = UUID(uuidString: id) else { throw .notFound("document \(id)") }
        return uuid.key
    }

    private func ensureRoot() throws(ConversationStoreError) {
        do {
            try FileManager.default.createDirectory(at: rootDirectory, withIntermediateDirectories: true,
                                                    attributes: [.posixPermissions: 0o700])
            try FileManager.default.setAttributes([.posixPermissions: 0o700], ofItemAtPath: rootDirectory.path)
        } catch {
            throw .io(code: Int32((error as NSError).code), operation: "create the history directory")
        }
    }

    // MARK: - Removal

    /// Deletes the document's history: its `.sqlite`, `-wal` and `-shm` files. Open
    /// stores of that document are closed first (their later calls fail). The map, its
    /// package and its undo history are not touched.
    public func remove(documentID: String, admitPublication: @Sendable () -> Bool = { true }) throws(ConversationStoreError) {
        let id = try Self.normalized(documentID)
        let gate = HistoryStoreGate.file(fileURL(for: id))
        try gate.access { () throws(ConversationStoreError) in
            guard !gate.hasOwners() else { throw .protectedHistory }
            if try knownStoreExists(documentID: id) {
                do throws(ConversationStoreError) {
                    let store = try open(id, create: false)
                    guard try !store.hasProtectedHistory() else { throw .protectedHistory }
                } catch .protectedHistory {
                    throw .protectedHistory
                } catch {
                    // Unreadable bytes cannot establish that no until-revoked
                    // fact remains active. Preserve recovery/export evidence.
                    throw .protectedStateUnknown
                }
            }
            let files = try Self.companionFiles(of: fileURL(for: id)).filter { url throws(ConversationStoreError) in
                try Self.knownFileExists(url)
            }
            guard !files.isEmpty else {
                guard admitPublication() else { throw .publicationRefused }
                return
            }
            guard files.allSatisfy({ FileManager.default.isDeletableFile(atPath: $0.path) }) else {
                throw .io(code: Int32(CocoaError.fileWriteNoPermission.rawValue), operation: "history deletion permission")
            }
            // Preserve a consistent private snapshot before closing any handle.
            // Ordinary I/O refusal rolls back without changing handle/session
            // identity. The final admission is after this preparatory work.
            let backup = rootDirectory.appendingPathComponent(".history-removal-\(UUID())", isDirectory: true)
            var keepBackup = false
            defer { if !keepBackup { try? FileManager.default.removeItem(at: backup) } }
            do {
                try FileManager.default.createDirectory(at: backup, withIntermediateDirectories: false,
                                                        attributes: [.posixPermissions: 0o700])
                for file in files {
                    try FileManager.default.copyItem(at: file, to: backup.appendingPathComponent(file.lastPathComponent))
                }
            } catch {
                throw .io(code: Int32((error as NSError).code), operation: "prepare reversible history removal")
            }
            guard admitPublication() else { throw .publicationRefused }
            let handles = gate.openHandles()
            for handle in handles { handle.close() }
            do {
                for file in files where try Self.knownFileExists(file) { try removeFile(file) }
            } catch {
                let originalError = error
                do {
                    // The main file is first. If unlink itself refused, SQLite's
                    // normal close/checkpoint left the original data in place.
                    if try !Self.knownFileExists(fileURL(for: id)) {
                        for file in Self.companionFiles(of: fileURL(for: id)) where try Self.knownFileExists(file) {
                            try FileManager.default.removeItem(at: file)
                        }
                        for file in files {
                            try FileManager.default.copyItem(at: backup.appendingPathComponent(file.lastPathComponent), to: file)
                        }
                    }
                    for handle in handles { try handle.reopenAfterFailedRemoval() }
                } catch {
                    keepBackup = true
                    gate.invalidate()
                    throw .io(code: Int32((error as NSError).code), operation: "history removal rollback failed; private backup retained at \(backup.path)")
                }
                throw .io(code: Int32((originalError as NSError).code), operation: "delete history; original records and handles restored")
            }
            gate.invalidate()
            _ = openStores.withLock { $0.removeValue(forKey: id) }
        }
    }

    /// Deletes every document's history (the retention setting stays).
    public func removeAll() throws(ConversationStoreError) {
        for id in try knownDocuments() { try remove(documentID: id) }
        // Stray companions of a store whose main file is already gone.
        let names = try knownDirectoryNames()
        for name in names where name.hasSuffix(".sqlite-wal") || name.hasSuffix(".sqlite-shm") {
            let raw = String(name.dropLast(".sqlite-wal".count))
            guard let id = try? Self.normalized(raw) else { continue }
            // A companion can still belong to a real callback through another
            // service; it uses the same protected canonical removal path.
            try remove(documentID: id)
        }
    }

    /// Bytes of every file in the history directory.
    public func totalBytes() -> Int64 {
        let names = (try? FileManager.default.contentsOfDirectory(atPath: rootDirectory.path)) ?? []
        return names.reduce(Int64(0)) { total, name in
            let path = rootDirectory.appending(path: name).path
            return total + Int64((try? FileManager.default.attributesOfItem(atPath: path)[.size] as? Int) ?? 0)
        }
    }

    // MARK: - Retention

    public var retention: RetentionPolicy {
        let url = rootDirectory.appending(path: "retention.json")
        // Writers use atomic replacement. Reading a whole old/new file needs no
        // policy gate, avoiding doc-file → policy-file lock inversion while a
        // global setting holds policy-file → doc-file during pruning.
        let saved = (try? Data(contentsOf: url)).flatMap { try? ConversationCoding.decoder().decode(RetentionPolicy.self, from: $0) }
        if let saved { policy.withLock { $0 = saved } }
        return policy.withLock { $0 }
    }

    /// Saves the policy to `retention.json` (0600) and applies it at once.
    @discardableResult
    public func setRetention(_ newPolicy: RetentionPolicy, admitPublication: @Sendable () -> Bool = { true }) throws(ConversationStoreError) -> RetentionChangeReport {
        try ensureRoot()
        let url = rootDirectory.appending(path: "retention.json")
        return try HistoryStoreGate.file(url).access { () throws(ConversationStoreError) -> RetentionChangeReport in
            let data: Data
            do { data = try ConversationCoding.encoder(pretty: true).encode(newPolicy) }
            catch { throw .io(code: Int32((error as NSError).code), operation: "encode retention.json") }
            _ = try PrivateHistoryArtifact.write(data, to: url, admitPublication: admitPublication)
            policy.withLock { $0 = newPolicy }
            do {
                return RetentionChangeReport(policy: newPolicy, conversationsRemoved: try prune(now: clock()), pruningDiagnostic: nil)
            } catch {
                return RetentionChangeReport(policy: newPolicy, conversationsRemoved: nil, pruningDiagnostic: error.localizedDescription)
            }
        }
    }

    /// Applies retention to every store: deletes conversations older than the policy's
    /// days, then evicts the oldest attachments over the per-document and total
    /// budgets. Stores that cannot be opened (newer schema, damaged) are skipped and
    /// left untouched. Returns the number of conversations deleted.
    @discardableResult
    public func prune(now: Date = Date()) throws(ConversationStoreError) -> Int {
        var removed = 0
        for id in try knownDocuments() {
            guard let store = transientStore(id) else { continue }
            removed += try prune(store, policy: retention, now: now)
        }
        try evictAcrossDocuments(budget: retention.maxThumbnailBytesTotal)
        return removed
    }

    /// Applies retention to every map's history now and then once every `interval`
    /// (a day by default) until the returned task is cancelled, off the main actor.
    /// The app starts it at launch: a store is otherwise opened only when its map's
    /// history is, so a map never reopened would keep its conversations forever.
    /// Failures are skipped; the next pass tries again.
    @discardableResult
    public func scheduleRetention(every interval: Duration = .seconds(86_400)) -> Task<Void, Never> {
        Task.detached(priority: .utility) { [self] in
            while !Task.isCancelled {
                _ = try? prune(now: clock())
                do { try await Task.sleep(for: interval) } catch { return }
            }
        }
    }

    func prune(_ store: ConversationStore, policy: RetentionPolicy, now: Date) throws(ConversationStoreError) -> Int {
        let (removed, evicted) = try store.transaction { (db) throws(ConversationStoreError) -> (Int, Int) in
            var removed = 0
            if let days = policy.days, days > 0 {
                let cutoff = now.addingTimeInterval(-Double(days) * 86_400)
                for row in try db.query("SELECT id FROM conversations WHERE updated_at < ?", [.date(cutoff)]) {
                    guard let id = row.uuid("id") else { continue }
                    guard try !store.isProtected(id, on: db) else { continue }
                    try ConversationStore.deleteConversation(id, on: db)
                    removed += 1
                }
            }
            let evicted = try store.evict(toFit: policy.maxThumbnailBytesPerDocument, on: db, protectActive: true)
            if removed > 0 || evicted > 0 {
                _ = try store.insert(ConversationEvent(
                    conversationID: ConversationEvent.storeScope, kind: .retentionPruned,
                    payload: ConversationStore.payload(["conversations_removed": String(removed),
                                                        "attachments_evicted": String(evicted),
                                                        "days": policy.days.map(String.init) ?? "forever"])), on: db)
            }
            return (removed, evicted)
        }
        if removed > 0 || evicted > 0 { try store.withConnection { (db) throws(ConversationStoreError) in db.checkpoint() } }
        return removed
    }

    /// Evicts the oldest attachments across every document until the total fits.
    /// The history files' total size bounds the attachment bytes they hold, so no
    /// store is opened while that total is within the budget.
    func evictAcrossDocuments(budget: Int) throws(ConversationStoreError) {
        guard totalBytes() > Int64(budget) else { return }
        var stores: [String: ConversationStore] = [:]
        var live: [(store: String, id: UUID, at: Date, bytes: Int)] = []
        for id in try knownDocuments() {
            guard let store = transientStore(id) else { continue }
            stores[id] = store
            live += store.liveAttachments().map { (id, $0.id, $0.at, $0.bytes) }
        }
        var total = live.reduce(0) { $0 + $1.bytes }
        guard total > budget else { return }
        for item in live.sorted(by: { $0.at < $1.at }) where total > budget {
            guard let store = stores[item.store] else { continue }
            let evicted = try store.transaction { (db) throws(ConversationStoreError) in
                try store.evictAttachment(item.id, on: db, protectActive: true)
            }
            if evicted { total -= item.bytes }
        }
    }

    // MARK: - Import and export

    /// Copies the parent document's conversations into this document's store: the
    /// explicit "Import history from original…" choice; history is never shared
    /// otherwise. Conversations already present are skipped, so importing twice adds
    /// nothing. Nothing comes over live: a pending approval comes over expired, a
    /// running run interrupted, and every effect flagged `imported` (an unfinished
    /// one abandoned, or unknown and requiring inspection when it had a job). Records `history.imported` and
    /// returns the number of conversations copied.
    public func importHistory(from parentDocumentID: String,
                              into documentID: String) throws(ConversationStoreError) -> Int {
        let source = try open(parentDocumentID, create: false)
        guard source.documentID != (try Self.normalized(documentID)) else { return 0 }
        // The import is often what creates the copy's store: it records its parent.
        let target = try open(documentID, parentDocumentID: source.documentID, create: true)
        try target.withConnection { (db) throws(ConversationStoreError) in
            try db.run("UPDATE meta SET value = ? WHERE key = 'parent_document_id' AND value IS NULL",
                       [.text(source.documentID)])
        }
        let dump = try source.withConnection { (db) throws(ConversationStoreError) -> [String: [SQLRow]] in
            var tables: [String: [SQLRow]] = [:]
            for table in ["conversations", "runs", "effects", "approvals", "constraints", "engine_constraint_facts", "questions"] {
                tables[table] = try db.query("SELECT * FROM \(table) ORDER BY rowid")
            }
            tables["events"] = try db.query("SELECT * FROM events WHERE conversation_id != ? ORDER BY seq",
                                            [.text(ConversationEvent.storeScope.key)])
            tables["attachments"] = try db.query("SELECT * FROM attachments ORDER BY rowid")
            return tables
        }
        return try target.transaction { (db) throws(ConversationStoreError) -> Int in
            let present = Set(try db.query("SELECT id FROM conversations").compactMap { $0.string("id") })
            let conversations = (dump["conversations"] ?? []).filter { !present.contains($0.string("id") ?? "") }
            let ids = Set(conversations.compactMap { $0.string("id") })
            guard !ids.isEmpty else { return 0 }
            for row in conversations { try Self.insert(row, into: "conversations", on: db) }
            let now = clock()
            let runs = (dump["runs"] ?? []).filter { ids.contains($0.string("conversation_id") ?? "") }
            let runIDs = Set(runs.compactMap { $0.string("id") })
            // A run still running in the original (open in another window, say) is
            // not running here: it comes over interrupted, like a reopened one.
            var interrupted: [(run: UUID, conversation: UUID)] = []
            for row in runs {
                var copy = row
                if row.string("state") == RunState.running.rawValue {
                    copy.columns["state"] = .text(RunState.interrupted.rawValue)
                    copy.columns["ended_at"] = .date(now)
                    if let run = row.uuid("id"), let conversation = row.uuid("conversation_id") {
                        interrupted.append((run, conversation))
                    }
                }
                try Self.insert(copy, into: "runs", on: db)
            }
            var seqs: [Int64: Int64] = [:]
            for row in (dump["events"] ?? []) where ids.contains(row.string("conversation_id") ?? "") {
                var copy = row
                copy.columns.removeValue(forKey: "seq")
                try Self.insert(copy, into: "events", on: db)
                if let old = row.int("seq") { seqs[old] = db.lastInsertRowID }
            }
            func remap(_ row: SQLRow, _ columns: [String]) -> SQLRow {
                var copy = row
                for column in columns { copy.columns[column] = row.int(column).flatMap { seqs[$0] }.map(SQLValue.integer) ?? .null }
                return copy
            }
            for run in interrupted {
                _ = try target.insert(ConversationEvent(conversationID: run.conversation, runID: run.run,
                                                        kind: .runInterrupted,
                                                        payload: ConversationStore.payload(["reason": Self.importedReason])),
                                      on: db)
            }
            // Effects describe the original's timeline: its revisions and its jobs. They
            // come over flagged `imported`, which reconciliation of this store leaves
            // alone; one the original had not finished is settled as reopening would
            // settle it without a job record (never resumed here).
            for row in (dump["effects"] ?? []) where runIDs.contains(row.string("run_id") ?? "") {
                guard var effect = ConversationStore.effectRecord(row) else {
                    try Self.insert(row, into: "effects", on: db)
                    continue
                }
                effect.flags.insert(EffectFlag.imported)
                // The original's session, not one of this store's.
                effect.sessionID = nil
                switch effect.status {
                case .prepared where effect.jobID == nil:
                    effect.flags.insert(EffectFlag.abandoned)
                case .prepared, .unknown:
                    effect.status = .unknown
                    effect.flags.insert(EffectFlag.requiresInspection)
                case .committed, .failed:
                    break
                }
                effect.updatedAt = now
                try ConversationStore.write(effect, on: db)
            }
            for row in (dump["approvals"] ?? []) where runIDs.contains(row.string("run_id") ?? "") {
                var copy = row
                if row.string("state") == ApprovalState.pending.rawValue {
                    copy.columns["state"] = .text(ApprovalState.expired.rawValue)
                    copy.columns["expiry_reason"] = .text(Self.importedReason)
                    copy.columns["resolved_at"] = .date(now)
                }
                try Self.insert(copy, into: "approvals", on: db)
            }
            for row in (dump["constraints"] ?? []) where ids.contains(row.string("conversation_id") ?? "") {
                try Self.insert(remap(row, ["source_event_seq", "retired_by_event_seq"]), into: "constraints", on: db)
            }
            for row in (dump["engine_constraint_facts"] ?? []) where ids.contains(row.string("conversation_id") ?? "") {
                guard let sourceDocument = row.string("document_id"), sourceDocument != target.documentID,
                      let constraintID = row.string("constraint_id") else { continue }
                let existing = try db.query("SELECT recorded_at FROM engine_constraint_facts WHERE document_id = ? AND constraint_id = ?",
                                            [.text(sourceDocument), .text(constraintID)]).first
                if let at = existing?.date("recorded_at"), let incoming = row.date("recorded_at"), at >= incoming { continue }
                try db.run("DELETE FROM engine_constraint_facts WHERE document_id = ? AND constraint_id = ?",
                           [.text(sourceDocument), .text(constraintID)])
                var copy = remap(row, ["event_seq"])
                // Imported history retains the original scope/provenance, but
                // cannot make another document's constraint active here.
                copy.columns["active"] = .integer(0)
                copy.columns["removed"] = .integer(1)
                try Self.insert(copy, into: "engine_constraint_facts", on: db)
            }
            for row in (dump["questions"] ?? []) where ids.contains(row.string("conversation_id") ?? "") {
                try Self.insert(remap(row, ["source_event_seq", "answer_event_seq"]), into: "questions", on: db)
            }
            for row in (dump["attachments"] ?? []) {
                guard let old = row.int("event_seq"), seqs[old] != nil else { continue }
                try Self.insert(remap(row, ["event_seq"]), into: "attachments", on: db)
            }
            _ = try target.insert(ConversationEvent(
                conversationID: ConversationEvent.storeScope, kind: .historyImported,
                payload: ConversationStore.payload(["from_document_id": source.documentID,
                                                    "conversations": String(ids.count)])), on: db)
            try target.evict(toFit: retention.maxThumbnailBytesPerDocument, on: db)
            return ids.count
        }
    }

    /// The reason recorded on what an import settles (runs, approvals).
    public static let importedReason = "imported"

    private static func insert(_ row: SQLRow, into table: String, on db: SQLiteConnection) throws(ConversationStoreError) {
        let columns = row.columns.keys.sorted()
        let placeholders = Array(repeating: "?", count: columns.count).joined(separator: ", ")
        try db.run("INSERT INTO \(table) (\(columns.joined(separator: ", "))) VALUES (\(placeholders))",
                   columns.map { row.columns[$0] ?? .null })
    }

    /// Writes the document's full history (or one conversation's) as JSON the user
    /// owns: {schema_version, exported_at, document, conversations[], runs[], events[],
    /// effects[], approvals[], constraints[], questions[], attachments[], sessions[]}.
    /// Text is kept; credentials are redacted; attachment bytes and hidden reasoning
    /// are never included.
    @discardableResult
    public func exportHistory(documentID: String, conversationID: UUID?, to url: URL,
                              admitPublication: @Sendable () -> Bool = { true }) throws(ConversationStoreError) -> Int64 {
        try validateExportDestination(url)
        let id = try Self.normalized(documentID)
        return try HistoryStoreGate.file(fileURL(for: id)).access { () throws(ConversationStoreError) -> Int64 in
            try exportHistoryLocked(documentID: id, conversationID: conversationID, to: url, admitPublication: admitPublication)
        }
    }

    func validateExportDestination(_ url: URL) throws(ConversationStoreError) {
        let target = HistoryStoreGate.canonicalURL(url).path
        let root = HistoryStoreGate.canonicalURL(rootDirectory).path
        guard url.isFileURL, target != root, !target.hasPrefix(root + "/") else { throw .protectedExportDestination }
    }

    private func exportHistoryLocked(documentID: String, conversationID: UUID?, to url: URL,
                                     admitPublication: @Sendable () -> Bool) throws(ConversationStoreError) -> Int64 {
        let store = try open(documentID, create: false)
        let document = try store.withConnection { (db) throws(ConversationStoreError) -> HistoryExport.Document in
            HistoryExport.Document(documentID: store.documentID,
                                   parentDocumentID: ConversationSchema.meta("parent_document_id", on: db),
                                   createdAt: ConversationSchema.meta("created_at", on: db),
                                   appBuild: ConversationSchema.meta("app_build", on: db))
        }
        var conversations = store.conversations()
        if let conversationID {
            conversations = conversations.filter { $0.id == conversationID }
            guard !conversations.isEmpty else { throw .notFound("conversation \(conversationID.key)") }
        }
        let ids = Set(conversations.map(\.id))
        let runs = ids.flatMap { store.runs(conversationID: $0) }.sorted { $0.startedAt < $1.startedAt }
        let redact = DiagnosticsRedactor.redactCredentials
        let events = store.allEvents().filter { ids.contains($0.conversationID) }.map { event in
            var event = event
            event.text = event.text.map(redact)
            event.payload = event.payload.map { var payload = $0; payload.json = redact(payload.json); return payload }
            return event
        }
        let export = HistoryExport(
            schemaVersion: ConversationSchema.version, exportedAt: clock(), document: document,
            conversations: conversations.map { summary in
                var summary = summary
                summary.title = redact(summary.title)
                summary.currentGoal = summary.currentGoal.map(redact)
                return summary
            },
            runs: runs.map { run in
                HistoryExport.Run(id: run.id, conversationID: run.conversationID, state: run.state,
                                  startedAt: run.startedAt, endedAt: run.endedAt, model: run.model,
                                  goal: run.goal.map(redact), baseRevision: run.baseRevision,
                                  finalRevision: run.finalRevision,
                                  transcriptJSON: run.transcript.flatMap(ConversationStore.storedTranscriptJSON))
            },
            events: events,
            effects: runs.flatMap { store.effects(runID: $0.id) },
            approvals: runs.flatMap { store.approvals(runID: $0.id) },
            constraints: store.constraints(where: "1 = 1").filter { ids.contains($0.conversationID) },
            engineConstraintFacts: try store.engineConstraintFacts().filter { ids.contains($0.conversationID) }.map { fact throws(ConversationStoreError) -> EngineConstraintFact in
                var redacted = fact
                redacted.constraintID = redact(fact.constraintID)
                do { redacted.record = try JSONValue.parse(ConversationStore.redactedJSON(Data(fact.record.jsonText.utf8))) }
                catch { throw ConversationStoreError.corrupt(path: store.fileURL.path) }
                return redacted
            },
            questions: store.questions(where: "1 = 1").filter { ids.contains($0.conversationID) },
            attachments: ids.flatMap { store.attachments(conversationID: $0) },
            sessions: store.sessions().map { HistoryExport.Session(openedAt: $0.openedAt, packagePath: $0.packagePath) })
        do {
            let data = try ConversationCoding.encoder(pretty: true).encode(export)
            return try PrivateHistoryArtifact.write(data, to: url, admitPublication: admitPublication)
        } catch let error as ConversationStoreError {
            throw error
        } catch {
            throw .io(code: Int32((error as NSError).code), operation: "write the history export")
        }
    }
}

/// The JSON document `exportHistory` writes.
struct HistoryExport: Encodable {
    struct Document: Encodable {
        var documentID: String
        var parentDocumentID: String?
        var createdAt: String?
        var appBuild: String?
    }

    struct Run: Encodable {
        var id: UUID
        var conversationID: UUID
        var state: RunState
        var startedAt: Date
        var endedAt: Date?
        var model: ModelIdentity
        var goal: String?
        var baseRevision: UInt64
        var finalRevision: UInt64?
        /// FoundationModels' own transcript JSON (its keys as Apple spells them),
        /// reasoning removed.
        var transcriptJSON: String?
    }

    struct Session: Encodable {
        var openedAt: Date
        var packagePath: String?
    }

    var schemaVersion: Int
    var exportedAt: Date
    var document: Document
    var conversations: [ConversationSummary]
    var runs: [Run]
    var events: [ConversationEvent]
    var effects: [EffectRecord]
    var approvals: [ApprovalRecord]
    var constraints: [ConstraintRecord]
    var engineConstraintFacts: [EngineConstraintFact]
    var questions: [QuestionRecord]
    var attachments: [AttachmentRecord]
    var sessions: [Session]
}

/// A store the service opened, held weakly so removal can close it.
final class WeakStore: @unchecked Sendable {
    weak var store: ConversationStore?

    init(_ store: ConversationStore) { self.store = store }
}
