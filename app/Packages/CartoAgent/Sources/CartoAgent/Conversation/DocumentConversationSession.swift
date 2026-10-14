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
/// Viewing never creates a store: without `create`, a document without history gets
/// nil. Thread-safe (opening happens under the lock, so two callers never both
/// reconcile); the store itself is `Sendable`.
public final class DocumentConversationSession: Sendable {
    public let service: ConversationService
    private let jobs: any JobOutcomeSource
    private let state = Mutex<State>(State())

    private struct State: Sendable {
        var documentID: String?
        var store: ConversationStore?
        var report: ReconciliationReport?
    }

    public init(service: ConversationService, jobs: any JobOutcomeSource) {
        self.service = service
        self.jobs = jobs
    }

    /// The reconciliation report of the held store's one open, if any.
    public var report: ReconciliationReport? { state.withLock { $0.report } }

    /// The document's store, opened and reconciled on the first call for this
    /// document id; nil when the document has no history and `create` is false.
    public func store(documentID: String, parentDocumentID: String?, currentRevision: UInt64,
                      packagePath: String?, create: Bool = false) throws(ConversationStoreError) -> ConversationStore? {
        let id = try ConversationService.normalized(documentID)
        let service = service
        let jobs = jobs
        return try state.withLock { (state: inout State) throws(ConversationStoreError) -> ConversationStore? in
            let exists = service.hasStore(documentID: id)
            if state.documentID == id, let store = state.store, exists { return store }
            state = State()
            guard create || exists else { return nil }
            let (store, report) = try service.store(for: id, parentDocumentID: parentDocumentID,
                                                    currentRevision: currentRevision, jobs: jobs,
                                                    packagePath: packagePath)
            state = State(documentID: id, store: store, report: report)
            return store
        }
    }

    /// Drops the held store (after its history was deleted); the next `store` call
    /// opens the file afresh.
    public func forget() {
        state.withLock { $0 = State() }
    }
}
