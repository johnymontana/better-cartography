// Better Cartography — proprietary, see app/LICENSE.
import AppKit

/// The engine model owns dirty state. AppKit still owns Undo safety, save
/// serialization and background writing, but its delayed Undo notifications
/// must neither hide an accepted command nor dirty a successfully saved model.
class DraftAwareDocument: BCSnapshotAwareDocument {
    @MainActor lazy var pendingEdits = PendingDocumentEdits(pendingState: pendingState)
    /// Raw inspector fields validate together before legacy value/style owners flush.
    @MainActor lazy var inspectorEdits = PendingTerrainEdits(pendingState: pendingState)
    @MainActor lazy var terrainEdits = PendingTerrainEdits(pendingState: pendingState)
    private var flushingPendingEdits = false
    nonisolated private let modelChanges = DocumentModelCheckpoints()
    nonisolated private let pendingState = DocumentPendingState()

    /// All windows share the same pending text, inspector and terrain edits.
    nonisolated var hasRegisteredDrafts: Bool { pendingState.hasPendingEdits }

    // NSDocument invokes init on its concurrent opening queue. Keep the same
    // audited SDK annotation boundary as MapDocument, without touching lazy UI.
    nonisolated override init() { super.init() }

    // Native recovery's updateChangeCount queries these off-main. Consult only
    // locked value mirrors; do not touch or initialize MainActor draft stores.
    nonisolated override var isDocumentEdited: Bool {
        pendingState.hasPendingEdits || modelChanges.isEdited
    }
    nonisolated override var hasUnautosavedChanges: Bool {
        pendingState.hasPendingEdits || modelChanges.needsAutosave
    }

    /// Call once after an actual accepted engine command, before registering
    /// its Undo callback. Undo/Redo restore this transition rather than advance
    /// a monotonic edit counter, so Undo to the saved state is exactly clean.
    nonisolated func recordDocumentModelCommand() -> DocumentModelTransition { modelChanges.recordCommand() }
    nonisolated func captureDocumentModelIncarnation() -> UUID { modelChanges.current.incarnation }
    nonisolated func recordNativeModelCommand(incarnation: UUID) -> DocumentModelTransition? {
        modelChanges.recordCommand(ifIncarnation: incarnation)
    }
    nonisolated func recordNativeIntegrityChange(incarnation: UUID) { modelChanges.recordNonUndoableChange(ifIncarnation: incarnation) }

    /// Invoke only after the corresponding engine Undo/Redo succeeded.
    nonisolated func restoreDocumentModelState(_ transition: DocumentModelTransition, undo: Bool) {
        modelChanges.restore(transition, undo: undo)
    }

    /// Assets imported without an Undo command remain dirty even when an
    /// unrelated command is undone back to its saved model state.
    func markDocumentNonUndoableChange() {
        modelChanges.recordNonUndoableChange()
        super.updateChangeCount(.changeDone)
    }

    /// A read that migrated a package saved before schema 5 assigned the
    /// document an identity that is not on disk yet (#521): the model differs
    /// from its file until a save writes that identity. Lock-only, so the
    /// background opening queue may call it after `documentModelDidRead()`.
    nonisolated func recordDocumentModelMigration() { modelChanges.recordNonUndoableChange() }

    /// A successful background read establishes a fresh model incarnation.
    /// No MainActor hop or file I/O occurs here. Recovery reads are subsequently
    /// marked by AppKit's documented changeReadOtherContents notification.
    nonisolated func documentModelDidRead() { modelChanges.didRead() }

    // AppKit's inherited recovery initializer sends this Objective-C callback
    // on its concurrent opening queue (NSDocument.h, initForURL:...). As with
    // init(), the SDK's class-wide MainActor annotation is too broad here.
    // Touch only the locked ledger, then forward directly to the native base;
    // never hop synchronously to MainActor or initialize draft/UI registries.
    nonisolated override func updateChangeCount(_ change: NSDocument.ChangeType) {
        if change == .changeReadOtherContents { modelChanges.didReadOtherContents() }
        // Do not infer model mutations from framework Undo/safety notifications.
        // In particular, a delayed changeDone after a successful save is not a
        // new command, and changeCleared must not erase a newer accepted edit.
        super.updateChangeCount(change)
    }

    override func changeCountToken(for saveOperation: NSDocument.SaveOperationType) -> Any {
        DocumentModelSaveToken(native: super.changeCountToken(for: saveOperation),
                               stamp: modelChanges.current)
    }

    override func updateChangeCount(withToken changeCountToken: Any,
                                     for saveOperation: NSDocument.SaveOperationType) {
        guard let token = changeCountToken as? DocumentModelSaveToken else {
            super.updateChangeCount(withToken: changeCountToken, for: saveOperation)
            return
        }
        // Acknowledge the state captured before this write, never whatever is
        // current at completion. Publish it before AppKit refreshes the title.
        modelChanges.didSave(token.stamp, operation: saveOperation)
        super.updateChangeCount(withToken: token.native, for: saveOperation)
    }

    func flushPendingDocumentEdits() throws {
        guard !flushingPendingEdits else { throw PendingTerrainEditError.reentrantFlush }
        flushingPendingEdits = true
        defer { flushingPendingEdits = false }
        try terrainEdits.flush {
            try inspectorEdits.flush()
            pendingEdits.flush()
        }
        try finishPendingDocumentEditPreflight()
    }

    /// MapDocument exits transient comparison only after Current is accepted.
    func finishPendingDocumentEditPreflight() throws {}

    /// Use AppKit's normal event grouping (or an explicit caller-owned group).
    /// Closing a top-level group here starts autosave-safety work in the middle
    /// of Save/Close preflight, before the inherited synchronous entry point.
    /// The model checkpoint already provides immediate dirty-state visibility;
    /// we do not need to force a group close or alter groupsByEvent for it.
    func registerDocumentUndo(actionName: String, _ register: (UndoManager) -> Void) {
        guard let manager = undoManager else {
            super.updateChangeCount(.changeDone)
            return
        }
        register(manager)
        manager.setActionName(actionName)
    }

    func discardPendingDocumentEdits() {
        inspectorEdits.cancelAll()
        terrainEdits.cancelAll()
        pendingEdits.cancelAll()
    }

    override func canClose(withDelegate delegate: Any, shouldClose shouldCloseSelector: Selector?,
                           contextInfo: UnsafeMutableRawPointer?) {
        do {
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
        do { try flushPendingDocumentEdits(); super.save(sender) }
        catch { presentError(error) }
    }

    override func saveAs(_ sender: Any?) {
        do { try flushPendingDocumentEdits(); super.saveAs(sender) }
        catch { presentError(error) }
    }

    override func autosave(withImplicitCancellability cancellable: Bool,
                           completionHandler: @escaping (Error?) -> Void) {
        do {
            try flushPendingDocumentEdits()
            // This may already be inside an AppKit-owned activity or file
            // access. Never queue a new activity behind its own completion.
            super.autosave(withImplicitCancellability: cancellable, completionHandler: completionHandler)
        } catch { completionHandler(error) }
    }

    override func autosave(withDelegate delegate: Any?, didAutosave didAutosaveSelector: Selector?,
                           contextInfo: UnsafeMutableRawPointer?) {
        do {
            try flushPendingDocumentEdits()
            super.autosave(withDelegate: delegate, didAutosave: didAutosaveSelector, contextInfo: contextInfo)
        } catch {
            presentError(error)
            if let delegate {
                BCNotifyDocumentCloseDelegate(self, delegate, didAutosaveSelector, contextInfo, false)
            }
        }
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
        // The package read can fail. Keep the original registrations and raw
        // text until AppKit has actually installed the replacement.
        try super.revert(toContentsOf: url, ofType: typeName)
        discardPendingDocumentEdits()
    }
}

struct DocumentModelTransition: Sendable {
    fileprivate let incarnation: UUID
    fileprivate let before: UUID
    fileprivate let after: UUID
}

private struct DocumentModelStamp: Equatable, Sendable {
    let incarnation: UUID
    var undoState: UUID
    var nonUndoable: UUID
    init() { incarnation = UUID(); undoState = UUID(); nonUndoable = UUID() }
}

private final class DocumentModelSaveToken: NSObject {
    let native: Any
    let stamp: DocumentModelStamp
    init(native: Any, stamp: DocumentModelStamp) { self.native = native; self.stamp = stamp }
}

/// The only off-main mutation is a completed document read. The lock protects
/// this small value state; it never covers an engine call, AppKit call or I/O.
private final class DocumentModelCheckpoints: @unchecked Sendable {
    private let lock = NSLock()
    private var state: DocumentModelStamp
    private var saved: DocumentModelStamp
    private var autosaved: DocumentModelStamp
    init() { let initial = DocumentModelStamp(); state = initial; saved = initial; autosaved = initial }
    var current: DocumentModelStamp { lock.withLock { state } }
    var isEdited: Bool { lock.withLock { state != saved } }
    var needsAutosave: Bool { lock.withLock { state != autosaved } }
    func recordCommand() -> DocumentModelTransition {
        lock.withLock {
            let before = state.undoState
            state.undoState = UUID()
            return DocumentModelTransition(incarnation: state.incarnation, before: before, after: state.undoState)
        }
    }
    func recordCommand(ifIncarnation incarnation: UUID) -> DocumentModelTransition? {
        lock.withLock {
            guard state.incarnation == incarnation else { return nil }
            let before = state.undoState
            state.undoState = UUID()
            return DocumentModelTransition(incarnation: state.incarnation, before: before, after: state.undoState)
        }
    }
    func recordNonUndoableChange(ifIncarnation incarnation: UUID) {
        lock.withLock { if state.incarnation == incarnation { state.nonUndoable = UUID() } }
    }
    func restore(_ transition: DocumentModelTransition, undo: Bool) {
        lock.withLock {
            guard transition.incarnation == state.incarnation else { return }
            state.undoState = undo ? transition.before : transition.after
        }
    }
    func recordNonUndoableChange() { lock.withLock { state.nonUndoable = UUID() } }
    func didRead() { lock.withLock { state = DocumentModelStamp(); saved = state; autosaved = state } }
    // Recovered contents are already autosaved, but differ from the original
    // document. NSChangeReadOtherContents must not schedule an in-place write.
    func didReadOtherContents() { lock.withLock { saved = DocumentModelStamp() } }
    func didSave(_ captured: DocumentModelStamp, operation: NSDocument.SaveOperationType) {
        lock.withLock {
            guard captured.incarnation == state.incarnation else { return }
            switch operation {
            case .saveOperation, .saveAsOperation, .autosaveInPlaceOperation, .autosaveAsOperation:
                saved = captured
                autosaved = captured
            case .autosaveElsewhereOperation:
                autosaved = captured
            case .saveToOperation:
                break
            @unknown default:
                break
            }
        }
    }
}
