// Better Cartography — proprietary, see app/LICENSE.
import Foundation

/// A job's recorded outcome, as the conversation store consumes it. #497's job
/// registry implements `JobOutcomeSource` (one method, so it adopts it with an
/// extension); `state` uses ADR 0012's job states.
public struct JobOutcome: Codable, Sendable, Equatable {
    public var jobID: String
    public var kind: String
    /// `operation_id` in #497's job event: the manifest row that started the job.
    public var capabilityID: String
    /// queued | running | cancelling | completed | failed | cancelled | unknown_effect
    public var state: String
    public var outputs: [String]
    public var recordedAt: Date?

    public init(jobID: String, kind: String, capabilityID: String, state: String, outputs: [String] = [],
                recordedAt: Date? = nil) {
        self.jobID = jobID
        self.kind = kind
        self.capabilityID = capabilityID
        self.state = state
        self.outputs = outputs
        self.recordedAt = recordedAt
    }
}

/// Where reconciliation looks up what became of a job an earlier session started.
public protocol JobOutcomeSource: Sendable {
    func outcome(forJob id: String) -> JobOutcome?
}

/// A fixed table of outcomes, for tests and for opening a store when no job registry
/// is available (#497 not merged yet: every job is then unknown).
public struct FakeJobOutcomeSource: JobOutcomeSource {
    public var outcomes: [String: JobOutcome]

    public init(_ outcomes: [String: JobOutcome] = [:]) { self.outcomes = outcomes }

    public func outcome(forJob id: String) -> JobOutcome? { outcomes[id] }
}

/// No job records at all: what the app passes until #497's registry exists. Every
/// prepared effect with a job then reconciles to `unknown` (requires inspection).
public struct NoJobOutcomes: JobOutcomeSource {
    public init() {}

    public func outcome(forJob id: String) -> JobOutcome? { nil }
}

/// What reopening a store does with work an earlier session left unfinished (#324).
/// It only records; it never re-executes, resumes or retries anything:
///
/// - a `running` run becomes `interrupted` (`run.interrupted`);
/// - a `pending` approval expires with reason "reopened" (`approval.expired`), so an
///   old approval is never treated as current;
/// - a `prepared` effect without a job is flagged `abandoned` and stays `prepared`;
/// - a `prepared` effect with a job takes the job's outcome: completed → `committed`,
///   failed or cancelled → `failed`, anything else (unknown_effect, still live, or no
///   record) → `unknown`, flagged `requiresInspection`: someone must look before
///   anything is redone;
/// - an already `committed` export stays committed: its external write does not
///   depend on saving the map. This records historical completion, not a claim
///   that its output still exists, and never resolves a prepared/unknown effect;
/// - a `committed` effect that changed the document (it has a `revisionAfter`)
///   stays `committed`, flagged `inDocument`, only when the store can prove it is in
///   the document that was reopened; otherwise it becomes `unknown`, flagged
///   `requiresInspection` (and `notInDocument` when its session recorded no save
///   that includes it). The proof is derived again on every reopen, including for
///   an effect an earlier reopen flagged `inDocument`: reopening an older copy or a
///   restored version at a revision the chain does not reach drops the flag and
///   makes the effect `unknown`.
///
/// Proof uses the document's own identity and revision, never a revision
/// comparison alone: revision numbers repeat across sessions (a session that
/// reopened an older save numbers its edits from there), so "11 <= 12" says nothing
/// about whether an effect at 11 is in a file saved at 12. The store is keyed by the
/// document id, and each document session records the revision it opened at and the
/// revision of its last save (`ConversationStore.recordSave`). An effect is proven
/// in the document when
///
/// 1. the most recent recorded save is at exactly the revision the document was
///    reopened at, and, walking back, the most recent save before each session in
///    the chain opened is at exactly that session's opening revision; and
/// 2. the session that committed the effect is in that chain and its last save is
///    at or above the effect's `revisionAfter`.
///
/// A session that saved without the store recording it (the history was
/// unreachable, the app stopped between the write and the record, or the map was
/// edited on another Mac or from an older copy) breaks the chain, and everything
/// before the break is `unknown`: the store cannot prove it reached the document.
/// An undo of an agent effect within its own session is not visible here; the
/// runner (#329) records it on the effect.
///
/// Effects flagged `imported` (copied from the original map) are left alone: their
/// revisions and jobs belong to the original's timeline, and the import settled them.
///
/// Running it twice changes nothing the second time.
public enum EffectReconciler {
    public static let reopenedReason = "reopened"

    public static func reconcile(store: ConversationStore, jobs: any JobOutcomeSource, currentRevision: UInt64,
                                 now: Date = Date()) throws(ConversationStoreError) -> ReconciliationReport {
        var report = ReconciliationReport()
        try store.transaction { (db) throws(ConversationStoreError) in
            for row in try db.query("SELECT id, conversation_id FROM runs WHERE state = 'running' ORDER BY rowid") {
                guard let run = row.uuid("id"), let conversation = row.uuid("conversation_id") else { continue }
                guard !store.hasActivityOwner(conversationID: conversation) else { continue }
                try db.run("UPDATE runs SET state = ?, ended_at = ? WHERE id = ?",
                           [.text(RunState.interrupted.rawValue), .date(now), .text(run.key)])
                _ = try store.insert(ConversationEvent(conversationID: conversation, runID: run, kind: .runInterrupted,
                                                       payload: ConversationStore.payload(["reason": reopenedReason])),
                                     on: db)
                report.interruptedRuns.append(run)
            }
            for row in try db.query("SELECT a.id, r.conversation_id FROM approvals a JOIN runs r ON r.id = a.run_id WHERE a.state = 'pending' ORDER BY a.rowid") {
                guard let id = row.uuid("id") else { continue }
                if let conversation = row.uuid("conversation_id"), store.hasActivityOwner(conversationID: conversation) { continue }
                try store.resolve(id, state: .expired, reason: reopenedReason, on: db)
                report.expiredApprovals.append(id)
            }
            let lineage = try Lineage(documentRevision: currentRevision, on: db)
            let effects = try db.query("SELECT * FROM effects ORDER BY updated_at, rowid")
                .compactMap(ConversationStore.effectRecord)
            for var effect in effects where !effect.flags.contains(EffectFlag.imported) {
                if let conversation = try Self.liveConversation(of: effect.runID, on: db),
                   store.hasActivityOwner(conversationID: conversation) { continue }
                switch effect.status {
                case .prepared:
                    guard let job = effect.jobID else {
                        guard !effect.flags.contains(EffectFlag.abandoned) else { continue }
                        effect.flags.insert(EffectFlag.abandoned)
                        try update(effect, now: now, store: store, db: db)
                        report.abandoned.append(effect.key)
                        continue
                    }
                    let outcome = jobs.outcome(forJob: job)
                    switch outcome?.state {
                    case "completed":
                        effect.status = .committed
                        report.committed.append(effect.key)
                    case "failed", "cancelled":
                        effect.status = .failed
                        report.failed.append(effect.key)
                    default:
                        effect.status = .unknown
                        effect.flags.insert(EffectFlag.requiresInspection)
                        report.unknown.append(effect.key)
                    }
                    var detail = ["job_id": job, "job_state": outcome?.state ?? "no_record", "reason": reopenedReason]
                    if let outputs = outcome?.outputs, !outputs.isEmpty {
                        detail["outputs"] = outputs.map(DiagnosticsRedactor.redact(path:)).joined(separator: ",")
                    }
                    try update(effect, now: now, store: store, db: db, detail: detail)
                case .committed:
                    // Export success carries the observed document revision,
                    // but writes an external file rather than that document.
                    // Only an already recorded completion bypasses save lineage;
                    // unfinished/unknown exports retain their existing guards.
                    switch effect.capabilityID {
                    case "export.raster.run", "export.svg.run",
                         "export.raster_remote.run", "export.svg_remote.run":
                        continue
                    default: break
                    }
                    guard let after = effect.revisionAfter else { continue }
                    let proven = effect.sessionID.flatMap { lineage.proven[$0] }.flatMap { after <= $0 ? $0 : nil }
                    // Every reopen derives the proof again: a flag an earlier reopen
                    // set says nothing about this file (an older copy, or a version
                    // restored from Browse All Versions, can be reopened later).
                    if proven != nil, effect.flags.contains(EffectFlag.inDocument) { continue }
                    var detail = ["document_revision": String(currentRevision), "reason": reopenedReason]
                    if let saved = proven {
                        effect.flags.insert(EffectFlag.inDocument)
                        detail["saved_revision"] = String(saved)
                        try update(effect, now: now, store: store, db: db, detail: detail)
                        report.inDocument.append(effect.key)
                        continue
                    }
                    if effect.flags.remove(EffectFlag.inDocument) != nil { detail["was_in_document"] = "true" }
                    effect.status = .unknown
                    effect.flags.insert(EffectFlag.requiresInspection)
                    let saved = effect.sessionID.flatMap { lineage.lastSave[$0] }
                    if let saved, saved >= after {
                        // Its session saved it, but no recorded chain of saves leads
                        // from that save to the document that was reopened.
                        detail["proof"] = "unverified_lineage"
                        detail["saved_revision"] = String(saved)
                    } else {
                        detail["proof"] = "not_saved"
                        effect.flags.insert(EffectFlag.notInDocument)
                        report.notInDocument.append(effect.key)
                    }
                    try update(effect, now: now, store: store, db: db, detail: detail)
                    report.unknown.append(effect.key)
                case .failed, .unknown:
                    if effect.status == .unknown, !effect.flags.contains(EffectFlag.requiresInspection) {
                        effect.flags.insert(EffectFlag.requiresInspection)
                        try update(effect, now: now, store: store, db: db)
                        report.unknown.append(effect.key)
                    }
                }
            }
        }
        return report
    }

    private static func liveConversation(of run: UUID, on db: SQLiteConnection)
        throws(ConversationStoreError) -> UUID? {
        try db.query("SELECT conversation_id FROM runs WHERE id = ?", [.text(run.key)]).first?.uuid("conversation_id")
    }

    /// Which sessions' saves lead to the reopened document (see the type's comment).
    struct Lineage {
        /// Session id → the revision of its last save, for the sessions whose last
        /// save is an ancestor of (or is) the reopened document.
        var proven: [UUID: UInt64] = [:]
        /// Session id → the revision of its last recorded save, for every session.
        var lastSave: [UUID: UInt64] = [:]

        init(documentRevision: UInt64, on db: SQLiteConnection) throws(ConversationStoreError) {
            struct Save {
                var session: UUID
                var openingRevision: UInt64?
                var openedSeq: Int64?
                var revision: UInt64
                var seq: Int64
            }
            let saves = try db.query("SELECT id, revision, opened_seq, saved_revision, saved_seq FROM sessions")
                .compactMap { row -> Save? in
                    guard let id = row.uuid("id"), let revision = row.uint("saved_revision"),
                          let seq = row.int("saved_seq") else { return nil }
                    return Save(session: id, openingRevision: row.uint("revision"), openedSeq: row.int("opened_seq"),
                                revision: revision, seq: seq)
                }
            for save in saves { lastSave[save.session] = save.revision }
            var target = documentRevision
            var before = Int64.max
            while let latest = saves.filter({ $0.seq < before }).max(by: { $0.seq < $1.seq }),
                  latest.revision == target {
                proven[latest.session] = latest.revision
                guard let opening = latest.openingRevision, let openedSeq = latest.openedSeq else { break }
                target = opening
                before = openedSeq
            }
        }
    }

    /// Writes the effect and an event for its (possibly unchanged) status.
    private static func update(_ effect: EffectRecord, now: Date, store: ConversationStore, db: SQLiteConnection,
                               detail: [String: String] = [:]) throws(ConversationStoreError) {
        var effect = effect
        effect.updatedAt = now
        try ConversationStore.write(effect, on: db)
        guard let conversation = try? ConversationStore.conversation(ofRun: effect.runID, on: db) else { return }
        var payload = detail
        payload["status"] = effect.status.rawValue
        payload["flags"] = effect.flags.sorted().joined(separator: ",")
        _ = try store.insert(ConversationEvent(conversationID: conversation, runID: effect.runID,
                                               kind: effect.status.eventKind, operationKey: effect.key,
                                               capabilityID: effect.capabilityID.isEmpty ? nil : effect.capabilityID,
                                               revision: effect.revisionAfter ?? effect.revisionBefore,
                                               payload: ConversationStore.payload(payload)), on: db)
    }
}
