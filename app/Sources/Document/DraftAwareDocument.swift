// Better Cartography — proprietary, see app/LICENSE.
import AppKit

/// The actual NSDocument entry points shared by MapDocument and hostless writer
/// probes. Only the main-thread preflight touches drafts; background package
/// writers continue to consume immutable engine snapshots.
class DraftAwareDocument: NSDocument {
    @MainActor lazy var pendingEdits = PendingDocumentEdits()
    @MainActor lazy var terrainEdits = PendingTerrainEdits()
    private var flushingPendingEdits = false

    // NSDocument invokes init on its concurrent opening queue. Keep the same
    // audited SDK annotation boundary as MapDocument, without touching lazy UI.
    nonisolated override init() { super.init() }

    // NSDocumentController consults edited state before starting Quit's close
    // review. Include unaccepted drafts without inventing an engine history or
    // change-count entry; Escape immediately restores the underlying state.
    override var isDocumentEdited: Bool { terrainEdits.hasPendingEdits || super.isDocumentEdited }
    override var hasUnautosavedChanges: Bool { terrainEdits.hasPendingEdits || super.hasUnautosavedChanges }

    func flushPendingDocumentEdits() throws {
        guard !flushingPendingEdits else { throw PendingTerrainEditError.reentrantFlush }
        flushingPendingEdits = true
        defer { flushingPendingEdits = false }
        try terrainEdits.flush { pendingEdits.flush() }
        try finishPendingDocumentEditPreflight()
    }

    /// MapDocument exits transient comparison only after Current is accepted.
    func finishPendingDocumentEditPreflight() throws {}

    func discardPendingDocumentEdits() {
        terrainEdits.cancelAll()
        pendingEdits.cancelAll()
    }

    override func canClose(withDelegate delegate: Any, shouldClose shouldCloseSelector: Selector?,
                           contextInfo: UnsafeMutableRawPointer?) {
        do {
            // Commit before AppKit checks dirty state, even on an otherwise
            // clean document. An invalid draft must never disappear on close.
            try flushPendingDocumentEdits()
            super.canClose(withDelegate: delegate, shouldClose: shouldCloseSelector, contextInfo: contextInfo)
        } catch {
            presentError(error)
            BCNotifyDocumentCloseDelegate(self, delegate, shouldCloseSelector, contextInfo, false)
        }
    }

    override func close() {
        discardPendingDocumentEdits()
        super.close()
    }

    override func save(_ sender: Any?) {
        do {
            try flushPendingDocumentEdits()
            super.save(sender)
        } catch { presentError(error) }
    }

    override func saveAs(_ sender: Any?) {
        do {
            try flushPendingDocumentEdits()
            super.saveAs(sender)
        } catch { presentError(error) }
    }

    override func autosave(withImplicitCancellability cancellable: Bool,
                           completionHandler: @escaping (Error?) -> Void) {
        do {
            try flushPendingDocumentEdits()
            super.autosave(withImplicitCancellability: cancellable, completionHandler: completionHandler)
        } catch { completionHandler(error) }
    }

    override func duplicate() throws -> NSDocument {
        try flushPendingDocumentEdits()
        return try super.duplicate()
    }

    override func save(to url: URL, ofType typeName: String,
                       for saveOperation: NSDocument.SaveOperationType,
                       completionHandler: @escaping (Error?) -> Void) {
        do {
            try flushPendingDocumentEdits()
            super.save(to: url, ofType: typeName, for: saveOperation, completionHandler: completionHandler)
        } catch { completionHandler(error) }
    }

    override func revert(toContentsOf url: URL, ofType typeName: String) throws {
        discardPendingDocumentEdits()
        try super.revert(toContentsOf: url, ofType: typeName)
    }
}
