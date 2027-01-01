// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine

/// The engine model owns dirty state. AppKit still owns Undo safety, save
/// serialization and background writing, but its delayed Undo notifications
/// must neither hide an accepted command nor dirty a successfully saved model.
class DraftAwareDocument: BCSnapshotAwareDocument {
    nonisolated let sessionCore: DocumentSessionCore
    nonisolated var engine: Engine { sessionCore.engine }
    var pendingEdits: PendingDocumentEdits { sessionCore.pendingEdits }
    var inspectorEdits: PendingTerrainEdits { sessionCore.inspectorEdits }
    var terrainEdits: PendingTerrainEdits { sessionCore.terrainEdits }
    nonisolated var hasRegisteredDrafts: Bool { sessionCore.hasRegisteredDrafts }

    // AppKit can open concurrently. Neither path creates UI or initializes drafts.
    nonisolated override init() {
        sessionCore = DocumentSessionCore(engine: Engine())
        super.init()
    }

    nonisolated init(engine: Engine) {
        sessionCore = DocumentSessionCore(engine: engine)
        super.init()
    }

    nonisolated override var isDocumentEdited: Bool { sessionCore.isDocumentEdited }
    nonisolated override var hasUnautosavedChanges: Bool { sessionCore.hasUnautosavedChanges }

    nonisolated func recordDocumentModelCommand() -> DocumentModelTransition { sessionCore.recordDocumentModelCommand() }
    nonisolated func captureDocumentModelIncarnation() -> UUID { sessionCore.captureDocumentModelIncarnation() }
    nonisolated func recordNativeModelCommand(incarnation: UUID) -> DocumentModelTransition? {
        sessionCore.recordNativeModelCommand(incarnation: incarnation)
    }
    nonisolated func recordNativeIntegrityChange(incarnation: UUID) {
        sessionCore.recordNativeIntegrityChange(incarnation: incarnation)
    }
    nonisolated func restoreDocumentModelState(_ transition: DocumentModelTransition, undo: Bool) {
        sessionCore.restoreDocumentModelState(transition, undo: undo)
    }

    /// Assets imported without an Undo command remain dirty even when an
    /// unrelated command is undone back to its saved model state.
    func markDocumentNonUndoableChange() {
        sessionCore.recordNonUndoableChange()
        super.updateChangeCount(.changeDone)
    }

    /// A read that migrated a package saved before schema 5 assigned the
    /// document an identity that is not on disk yet (#521): the model differs
    /// from its file until a save writes that identity. Lock-only, so the
    /// background opening queue may call it after `documentModelDidRead()`.
    nonisolated func recordDocumentModelMigration() { sessionCore.recordNonUndoableChange() }

    /// A successful background read establishes a fresh model incarnation.
    /// No MainActor hop or file I/O occurs here. Recovery reads are subsequently
    /// marked by AppKit's documented changeReadOtherContents notification.
    nonisolated func documentModelDidRead() { sessionCore.documentModelDidRead() }

    // AppKit's inherited recovery initializer sends this Objective-C callback
    // on its concurrent opening queue (NSDocument.h, initForURL:...). As with
    // init(), the SDK's class-wide MainActor annotation is too broad here.
    // Touch only the locked ledger, then forward directly to the native base;
    // never hop synchronously to MainActor or initialize draft/UI registries.
    nonisolated override func updateChangeCount(_ change: NSDocument.ChangeType) {
        if change == .changeReadOtherContents { sessionCore.didReadOtherContents() }
        // Do not infer model mutations from framework Undo/safety notifications.
        // In particular, a delayed changeDone after a successful save is not a
        // new command, and changeCleared must not erase a newer accepted edit.
        super.updateChangeCount(change)
    }

    override func changeCountToken(for saveOperation: NSDocument.SaveOperationType) -> Any {
        sessionCore.saveToken(native: super.changeCountToken(for: saveOperation))
    }

    override func updateChangeCount(withToken changeCountToken: Any,
                                     for saveOperation: NSDocument.SaveOperationType) {
        guard let token = changeCountToken as? DocumentModelSaveToken else {
            super.updateChangeCount(withToken: changeCountToken, for: saveOperation)
            return
        }
        // Acknowledge the state captured before this write, never whatever is
        // current at completion. Publish it before AppKit refreshes the title.
        let effect: DocumentSaveEffect
        switch saveOperation {
        case .saveOperation, .saveAsOperation, .autosaveInPlaceOperation, .autosaveAsOperation: effect = .save
        case .autosaveElsewhereOperation: effect = .recovery
        case .saveToOperation: effect = .copy
        @unknown default: effect = .copy
        }
        sessionCore.didSave(token, effect: effect)
        super.updateChangeCount(withToken: token.native, for: saveOperation)
    }

    func flushPendingDocumentEdits() throws {
        try sessionCore.flushPendingDocumentEdits(finish: finishPendingDocumentEditPreflight)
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

    func discardPendingDocumentEdits() { sessionCore.discardPendingDocumentEdits() }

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
