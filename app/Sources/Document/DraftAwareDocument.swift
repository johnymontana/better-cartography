// Better Cartography — proprietary, see app/LICENSE.
import AppKit

/// The actual NSDocument entry points shared by MapDocument and hostless writer
/// probes. Only the main-thread preflight touches drafts; background package
/// writers continue to consume immutable engine snapshots.
class DraftAwareDocument: NSDocument {
    @MainActor lazy var pendingEdits = PendingDocumentEdits()
    @MainActor lazy var terrainEdits = PendingTerrainEdits()
    private var flushingPendingEdits = false
    private var commandRevision: UInt64 = 0
    private var acceptedActivities: [UUID: UInt64] = [:]
    private var decisionReplies: [UUID: DocumentDecisionReply] = [:]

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
        if !acceptedActivities.isEmpty {
            guard !terrainEdits.hasPendingEdits, !pendingEdits.hasPendingEdits,
                  acceptedActivities.values.allSatisfy({ $0 == commandRevision }) else {
                throw PendingTerrainEditError.changedDuringFlush
            }
        }
        flushingPendingEdits = true
        defer { flushingPendingEdits = false }
        try terrainEdits.flush { pendingEdits.flush() }
        try finishPendingDocumentEditPreflight()
    }

    /// MapDocument exits transient comparison only after Current is accepted.
    func finishPendingDocumentEditPreflight() throws {}

    /// One accepted engine command owns one synchronous Undo group. AppKit
    /// updates document change counts when the outer group closes; its default
    /// event-delayed grouping otherwise lets immediate autosave/close miss the
    /// command just accepted by preflight. Leave caller-owned and Undo/Redo
    /// groups intact, and restore event grouping for ordinary AppKit editors.
    func registerDocumentUndo(actionName: String, _ register: (UndoManager) -> Void) {
        commandRevision &+= 1
        guard let manager = undoManager else {
            updateChangeCount(.changeDone)
            return
        }
        let ownsGroup = manager.groupingLevel == 0 && !manager.isUndoing && !manager.isRedoing
        let groupsByEvent = manager.groupsByEvent
        if ownsGroup {
            manager.groupsByEvent = false
            manager.beginUndoGrouping()
        }
        register(manager)
        manager.setActionName(actionName)
        if ownsGroup {
            manager.endUndoGrouping()
            manager.groupsByEvent = groupsByEvent
        }
    }

    func discardPendingDocumentEdits() {
        terrainEdits.cancelAll()
        pendingEdits.cancelAll()
    }

    /// Closing the command's group starts AppKit's autosave-safety activity.
    /// On the first edit after Save, its change-count update can be deferred.
    /// Queue AFTER acceptance, without blocking the main thread it needs, then
    /// use continueActivity for the inherited operation's nested activities.
    /// A newer draft/command must be retried outside this accepted activity.
    private func afterAcceptedEdits(reuseAcceptedActivity: Bool = false,
                                    onError: @escaping (Error) -> Void,
                                    _ operation: @escaping (@escaping () -> Void) -> Void) {
        if reuseAcceptedActivity && !acceptedActivities.isEmpty {
            guard !terrainEdits.hasPendingEdits, !pendingEdits.hasPendingEdits,
                  acceptedActivities.values.allSatisfy({ $0 == commandRevision }) else {
                onError(PendingTerrainEditError.changedDuringFlush)
                return
            }
            // AppKit may invoke autosave -> save(to:) asynchronously, after
            // continueActivity has returned. The parent already owns the
            // activity until this callback chain finishes. A second queued
            // activity here would wait forever behind its own parent.
            operation({})
            return
        }
        let revision = commandRevision
        performActivity(withSynchronousWaiting: false) { activityDone in
            guard revision == self.commandRevision, !self.terrainEdits.hasPendingEdits,
                  !self.pendingEdits.hasPendingEdits else {
                activityDone()
                onError(PendingTerrainEditError.changedDuringFlush)
                return
            }
            let id = UUID()
            self.acceptedActivities[id] = revision
            var completed = false
            let finish = {
                guard !completed else { return }
                completed = true
                self.acceptedActivities.removeValue(forKey: id)
                activityDone()
            }
            self.continueActivity { operation(finish) }
        }
    }

    private func afterAcceptedDecision(onError: @escaping (Error) -> Void,
                                        completed: @escaping (Bool) -> Void = { _ in },
                                        _ operation: @escaping (DocumentDecisionReply) -> Void) {
        afterAcceptedEdits(onError: onError) { finish in
            let id = UUID()
            let reply = DocumentDecisionReply { value in
                self.decisionReplies.removeValue(forKey: id)
                finish()
                completed(value)
            }
            self.decisionReplies[id] = reply
            operation(reply)
        }
    }

    override func canClose(withDelegate delegate: Any, shouldClose shouldCloseSelector: Selector?,
                           contextInfo: UnsafeMutableRawPointer?) {
        do {
            // Commit before AppKit checks dirty state, even on an otherwise
            // clean document. An invalid draft must never disappear on close.
            try flushPendingDocumentEdits()
            afterAcceptedDecision(onError: { error in
                self.presentError(error)
                BCNotifyDocumentCloseDelegate(self, delegate, shouldCloseSelector, contextInfo, false)
            }, completed: { value in
                BCNotifyDocumentCloseDelegate(self, delegate, shouldCloseSelector, contextInfo, value)
            }) { reply in
                super.canClose(withDelegate: reply, shouldClose: DocumentDecisionReply.selector, contextInfo: nil)
            }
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
            afterAcceptedDecision(onError: { self.presentError($0) }) { reply in
                super.save(withDelegate: reply, didSave: DocumentDecisionReply.selector, contextInfo: nil)
            }
        } catch { presentError(error) }
    }

    override func saveAs(_ sender: Any?) {
        do {
            try flushPendingDocumentEdits()
            afterAcceptedDecision(onError: { self.presentError($0) }) { reply in
                super.runModalSavePanel(for: .saveAsOperation, delegate: reply,
                                       didSave: DocumentDecisionReply.selector, contextInfo: nil)
            }
        } catch { presentError(error) }
    }

    override func autosave(withImplicitCancellability cancellable: Bool,
                           completionHandler: @escaping (Error?) -> Void) {
        do {
            try flushPendingDocumentEdits()
            afterAcceptedEdits(reuseAcceptedActivity: true, onError: completionHandler) { finish in
                super.autosave(withImplicitCancellability: cancellable) { error in
                    finish()
                    completionHandler(error)
                }
            }
        } catch { completionHandler(error) }
    }

    override func autosave(withDelegate delegate: Any?, didAutosave didAutosaveSelector: Selector?,
                           contextInfo: UnsafeMutableRawPointer?) {
        // AppKit's timer enters through this delegate API, which starts its
        // own activity before calling completion-based autosave. Accept first
        // and retain the validated parent so that child does not queue behind
        // the activity whose completion is waiting for that same child.
        let complete: (Bool) -> Void = { value in
            if let delegate {
                BCNotifyDocumentCloseDelegate(self, delegate, didAutosaveSelector, contextInfo, value)
            }
        }
        do {
            try flushPendingDocumentEdits()
            afterAcceptedDecision(onError: { error in
                self.presentError(error)
                complete(false)
            }, completed: complete) { reply in
                super.autosave(withDelegate: reply, didAutosave: DocumentDecisionReply.selector,
                               contextInfo: nil)
            }
        } catch {
            presentError(error)
            complete(false)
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
            afterAcceptedEdits(reuseAcceptedActivity: true, onError: completionHandler) { finish in
                super.save(to: url, ofType: typeName, for: saveOperation) { error in
                    finish()
                    completionHandler(error)
                }
            }
        } catch { completionHandler(error) }
    }

    override func revert(toContentsOf url: URL, ofType typeName: String) throws {
        discardPendingDocumentEdits()
        try super.revert(toContentsOf: url, ofType: typeName)
    }
}

@MainActor
private final class DocumentDecisionReply: NSObject {
    static var selector: Selector { #selector(document(_:didComplete:contextInfo:)) }
    private var completion: ((Bool) -> Void)?
    init(_ completion: @escaping (Bool) -> Void) { self.completion = completion }
    @objc func document(_ document: NSDocument, didComplete: Bool,
                         contextInfo: UnsafeMutableRawPointer?) {
        let completion = completion
        self.completion = nil
        completion?(didComplete)
    }
}
