// Better Cartography — proprietary, see app/LICENSE.
import Foundation
import Synchronization

/// One open document's handle on its conversation history (#324): the single place
/// the app (the history sheet now, #329's runner later) gets the document's store.
///
/// `ConversationService.store(for:…)` reconciles as if the previous process had
/// ended: it marks every `running` run interrupted and expires every pending
/// approval. That is right once per document session and wrong afterwards, so this
/// type calls it at most once per document id: later calls return the same store
/// with nothing reconciled and no further `sessions` row. A Save As that adopts a new
/// id opens (and reconciles) the new id's store once. After the history is deleted
/// (`forget`, or its file is gone), the next store is opened afresh.
///
/// Reconciliation checks committed effects against the revision the document had
/// when it was *opened*, not when the store is first asked for (edits made in
/// between are this session's), and against the saves earlier sessions recorded:
/// an effect counts as in the document only when a recorded chain of saves leads
/// from its session's save to the opened revision (`EffectReconciler`). The
/// document reports the opening revision with `documentOpened` (MapDocument does it
/// in `read(from:)`) and each save with `documentWritten`, `takeWrittenSave` and
/// `recordSave` (MapDocument's `write` and `save` completion); without
/// `documentOpened`, the revision passed to the first `store` call is used (right
/// for a new, untitled document, which has no earlier history).
///
/// Contract for callers (#329's runner): reconciliation happens on the first
/// `store` call of the document session, not at document open. Call `store`
/// before reading `pendingApprovals()`, run states or effects: until then the
/// file still holds what the previous process left (live-looking runs and pending
/// approvals that are not current).
///
/// Viewing never creates a store: without `create`, a document without history gets
/// nil. Thread-safe (opening happens under the lock, so two callers never both
/// reconcile); the store itself is `Sendable`.
public final class DocumentConversationSession: Sendable {
    public let service: ConversationService
    private let jobs: any JobOutcomeSource
    private let state = Mutex<State>(State())
    /// A write awaiting its save's outcome: the document id and revision written.
    private let pendingSave = Mutex<(documentID: String, revision: UInt64)?>(nil)

    private struct State: Sendable {
        var documentID: String?
        var store: ConversationStore?
        var report: ReconciliationReport?
        /// The document id and revision the document was opened (read) at.
        var opened: (documentID: String, revision: UInt64)?
    }

    public init(service: ConversationService, jobs: any JobOutcomeSource) {
        self.service = service
        self.jobs = jobs
    }

    /// Records the revision the document was read at, for the reconciliation of
    /// that document id's store whenever it is first opened in this session.
    ///
    /// A read while this id's store is held (File › Revert To, a version restored
    /// through Browse All Versions) is a new opening of the document: the edits and
    /// saves that follow descend from the revision read now, not from the one the
    /// held session recorded. The held store then records a new `sessions` row at
    /// this revision, so a later reopen's chain of saves cannot run through the old
    /// opening (`EffectReconciler`). Nothing is reconciled: the runs and approvals
    /// are this process's own. If that row cannot be written, the handle records no
    /// session, so its later saves are not recorded and break the chain (the
    /// conservative outcome).
    public func documentOpened(documentID: String, revision: UInt64, packagePath: String? = nil) {
        guard let id = try? ConversationService.normalized(documentID) else { return }
        let service = service
        state.withLock { state in
            state.opened = (id, revision)
            guard state.documentID == id, let store = state.store else { return }
            store.beginSession(packagePath: packagePath, revision: revision, appBuild: service.appBuild)
        }
    }

    /// The reconciliation report of the held store's one open, if any.
    public var report: ReconciliationReport? { state.withLock { $0.report } }

    /// The document's store, opened and reconciled on the first call for this
    /// document id; nil when the document has no history and `create` is false.
    /// `currentRevision` is used for that reconciliation (and the `sessions` row)
    /// only when `documentOpened` did not record the opening revision of this id.
    public func store(documentID: String, parentDocumentID: String?, currentRevision: UInt64,
                      packagePath: String?, create: Bool = false) throws(ConversationStoreError) -> ConversationStore? {
        let id = try ConversationService.normalized(documentID)
        let service = service
        let jobs = jobs
        return try state.withLock { (state: inout State) throws(ConversationStoreError) -> ConversationStore? in
            let exists = try service.knownStoreExists(documentID: id)
            if state.documentID == id, let store = state.store, exists, store.isCurrent { return store }
            let opened = state.opened
            state = State(opened: opened)
            guard create || exists else { return nil }
            let baseline = opened.flatMap { $0.documentID == id ? $0.revision : nil } ?? currentRevision
            let (store, report) = try service.store(for: id, parentDocumentID: parentDocumentID,
                                                    currentRevision: baseline, jobs: jobs,
                                                    packagePath: packagePath)
            state = State(documentID: id, store: store, report: report, opened: opened)
            return store
        }
    }

    /// Records that the document was written at `revision` (the revision the
    /// written contents hold, not the live engine's). Nothing reaches the store
    /// until the save's completion takes it (`takeWrittenSave`) and, the save having
    /// succeeded, passes it to `recordSave`: a write that NSDocument then fails to
    /// put in place is not a save.
    public func documentWritten(documentID: String, revision: UInt64) {
        guard let id = try? ConversationService.normalized(documentID) else { return }
        pendingSave.withLock { $0 = (id, revision) }
    }

    /// The write `documentWritten` recorded, cleared. Take it in the save's
    /// completion handler itself (saves of one document are serial), then record it
    /// off the main thread.
    public func takeWrittenSave() -> (documentID: String, revision: UInt64)? {
        pendingSave.withLock { value in
            defer { value = nil }
            return value
        }
    }

    /// Records a save of the document at `revision` in its history, so a later
    /// session's reconciliation can prove which effects reached the saved file
    /// (`EffectReconciler`). A document without history records nothing (its
    /// history is not created by saving). A document session that saves without
    /// ever asking for its store still opens it here, once, so that every save of a
    /// document with history is recorded: an unrecorded save would leave the
    /// effects before it `unknown`.
    public func recordSave(documentID: String, revision: UInt64, packagePath: String?) {
        guard let id = try? ConversationService.normalized(documentID), service.hasStore(documentID: id),
              let store = try? store(documentID: id, parentDocumentID: nil, currentRevision: revision,
                                     packagePath: packagePath)
        else { return }
        _ = try? store.recordSave(revision: revision)
    }

    /// Drops the held store (after its history was deleted); the next `store` call
    /// opens the file afresh.
    public func forget() {
        state.withLock { $0 = State(opened: $0.opened) }
    }
}
