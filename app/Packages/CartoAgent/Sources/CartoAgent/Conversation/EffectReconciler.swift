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
/// - a `committed` effect whose revision is above the reopened document's revision is
///   flagged `notInDocument` (its session's edits were not saved, or were reverted).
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
                try db.run("UPDATE runs SET state = ?, ended_at = ? WHERE id = ?",
                           [.text(RunState.interrupted.rawValue), .date(now), .text(run.key)])
                _ = try store.insert(ConversationEvent(conversationID: conversation, runID: run, kind: .runInterrupted,
                                                       payload: ConversationStore.payload(["reason": reopenedReason])),
                                     on: db)
                report.interruptedRuns.append(run)
            }
            for row in try db.query("SELECT id FROM approvals WHERE state = 'pending' ORDER BY rowid") {
                guard let id = row.uuid("id") else { continue }
                try store.resolve(id, state: .expired, reason: reopenedReason, on: db)
                report.expiredApprovals.append(id)
            }
            let effects = try db.query("SELECT * FROM effects ORDER BY updated_at, rowid")
                .compactMap(ConversationStore.effectRecord)
            for var effect in effects where !effect.flags.contains(EffectFlag.imported) {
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
                    if let after = effect.revisionAfter, after > currentRevision,
                       !effect.flags.contains(EffectFlag.notInDocument) {
                        effect.flags.insert(EffectFlag.notInDocument)
                        try update(effect, now: now, store: store, db: db,
                                   detail: ["document_revision": String(currentRevision)])
                        report.notInDocument.append(effect.key)
                    }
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
