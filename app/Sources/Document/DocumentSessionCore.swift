// Better Cartography — proprietary, see app/LICENSE.
import Foundation
import CartoEngine

/// A host owns file locking, native history delivery, grouping and presentation.
/// Pass it for the duration of an edit. The only retained callback, the target
/// in the host's Undo manager, holds it weakly.
@MainActor
protocol DocumentChangeSink: AnyObject {
    var isLocked: Bool { get }
    var undoManager: UndoManager? { get }
    func adoptHistory(_ receipts: [NativeHistoryReceipt], from owner: DocumentLifecycleControl,
                      actionName: String?, changesSchema: Bool)
    func registerDocumentUndo(actionName: String, _ register: (UndoManager) -> Void)
    func registerIndependentDocumentUndo(_ register: () -> Void)
    func traverseNativeHistory(_ step: String, actionName: String, changesSchema: Bool, undo: Bool,
                               history: DocumentLifecycleControl)
    func resolveDocumentHistory(revision: UInt64, layers: [LayerSummary])
    func presentEngineError(_ error: Error, title: String)
}

enum DocumentSaveEffect { case save, recovery, copy }

/// One per document. The worker-facing surface is restricted to the engine
/// and the locked model and registration mirrors. All UI state stays lazy.
@MainActor
final class DocumentSessionCore {
    nonisolated let engine: Engine
    private(set) lazy var state = DocumentState()
    private var nativeUndoTargets: [String: NativeHistoryUndoTarget] = [:]
    private var nativeRedoSteps: Set<String> = []
    private var nativeRefreshTask: Task<Void, Never>?
    private var nativeRefreshGeneration: UInt64 = 0

    nonisolated init(engine: Engine) { self.engine = engine }

    private(set) lazy var pendingEdits = PendingDocumentEdits(pendingState: pendingState)
    /// Raw inspector fields validate together before legacy value/style owners flush.
    private(set) lazy var inspectorEdits = PendingTerrainEdits(pendingState: pendingState)
    private(set) lazy var terrainEdits = PendingTerrainEdits(pendingState: pendingState)
    private var flushingPendingEdits = false
    nonisolated private let modelChanges = DocumentModelCheckpoints()
    nonisolated private let pendingState = DocumentPendingState()

    /// All windows share the same pending text, inspector and terrain edits.
    nonisolated var hasRegisteredDrafts: Bool { pendingState.hasPendingEdits }

    // Native recovery's updateChangeCount queries these off-main. Consult only
    // locked value mirrors; do not touch or initialize MainActor draft stores.
    nonisolated var isDocumentEdited: Bool {
        pendingState.hasPendingEdits || modelChanges.isEdited
    }
    nonisolated var hasUnautosavedChanges: Bool {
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

    nonisolated func recordNonUndoableChange() { modelChanges.recordNonUndoableChange() }
    nonisolated func documentModelDidRead() { modelChanges.didRead() }
    nonisolated func didReadOtherContents() { modelChanges.didReadOtherContents() }

    func saveToken(native: Any) -> DocumentModelSaveToken {
        DocumentModelSaveToken(native: native, stamp: modelChanges.current)
    }

    /// Acknowledge only what this write captured. A replaced document refuses
    /// even a successful callback from the old incarnation.
    func didSave(_ token: DocumentModelSaveToken, effect: DocumentSaveEffect) {
        modelChanges.didSave(token.stamp, operation: effect)
    }

    func flushPendingDocumentEdits(finish: () throws -> Void) throws {
        guard !flushingPendingEdits else { throw PendingTerrainEditError.reentrantFlush }
        flushingPendingEdits = true
        defer { flushingPendingEdits = false }
        try terrainEdits.flush {
            try inspectorEdits.flush()
            pendingEdits.flush()
        }
        try finish()
    }

    func discardPendingDocumentEdits() {
        inspectorEdits.cancelAll()
        terrainEdits.cancelAll()
        pendingEdits.cancelAll()
    }

    /// Sample the current host lock before each scoped edit, Undo and Redo.
    /// Admission itself must not take the engine session lock.
    private(set) var isLocked = false
    private func synchronizeLock(from sink: any DocumentChangeSink) throws {
        isLocked = sink.isLocked
        try engine.setTerrainWritable(writable: !isLocked)
    }

    /// Begin before any native engine edit and retain through its actual Undo
    /// registration. This cached admission never acquires Engine.session.
    func beginNativeEngineEdit(_ sink: any DocumentChangeSink, expectedHistory: DocumentLifecycleControl? = nil) throws -> NativeEditAdmission {
        let current = engine.documentLifecycleControl()
        if let expectedHistory, !current.sharesHistoryWith(other: expectedHistory) {
            throw EngineError.Failed(message: "This native Undo step belongs to a replaced map")
        }
        return try beginNativeEngineEdit(sink, in: current)
    }

    /// A draft bound to an incarnation gets its commit permit from that exact
    /// owner, even if the engine is replaced while the draft is on screen.
    func beginNativeEngineEdit(_ sink: any DocumentChangeSink, in owner: DocumentLifecycleControl) throws -> NativeEditAdmission {
        let admission = try owner.beginNativeEdit()
        sink.adoptHistory(admission.takePriorReceipts(), from: owner, actionName: nil, changesSchema: false)
        return admission
    }

    func registerEngineUndo(_ sink: any DocumentChangeSink, actionName: String, changesSchema: Bool) {
        let current = engine.documentLifecycleControl()
        sink.adoptHistory(current.takeHistoryReceipts(), from: current,
                          actionName: actionName, changesSchema: changesSchema)
    }

    func registerNativeHistoryStep(_ sink: any DocumentChangeSink, step: String, actionName: String,
                                   changesSchema: Bool, independent: Bool, history: DocumentLifecycleControl) {
        let target = NativeHistoryUndoTarget(document: sink, step: step, actionName: actionName,
                                             changesSchema: changesSchema, history: history)
        nativeUndoTargets[step] = target
        let register = {
            sink.registerDocumentUndo(actionName: actionName) { manager in
                manager.registerUndo(withTarget: target) { target in target.invoke(undo: true) }
            }
        }
        if independent { sink.registerIndependentDocumentUndo(register) } else { register() }
    }

    func traverseNativeHistory(_ sink: any DocumentChangeSink, step: String, actionName: String,
                               changesSchema: Bool, undo: Bool, history: DocumentLifecycleControl) {
        do {
            let admission = try beginNativeEngineEdit(sink, expectedHistory: history)
            defer { admission.finish() }
            try synchronizeLock(from: sink)
            let result = undo ? try engine.undoNativeStep(admission: admission, stepId: step)
                              : try engine.redoNativeStep(admission: admission, stepId: step)
            guard result != nil else { return }
            // The synchronous refresh below must see this traversal's facets.
            // Otherwise the table can discard valid IDs before the observer's
            // asynchronous refresh. Only .added receipts register new steps.
            let current = engine.documentLifecycleControl()
            sink.adoptHistory(current.takeHistoryReceipts(), from: current, actionName: nil, changesSchema: false)
            if let target = nativeUndoTargets[step] {
                sink.registerDocumentUndo(actionName: actionName) { manager in
                    manager.registerUndo(withTarget: target) { target in target.invoke(undo: !undo) }
                }
            }
            if changesSchema { state.schemas.reset() }
            changed(sink)
        } catch {
            sink.presentEngineError(error, title: undo ? "The edit couldn’t be undone." : "The edit couldn’t be redone.")
        }
    }

    func reconcileUndo(_ receipt: NativeHistoryReceipt, in sink: any DocumentChangeSink) {
        switch receipt.stackChange {
        case .added:
            removeRedo(in: sink)
        case .undone:
            if let step = receipt.stepId { nativeRedoSteps.insert(step) }
        case .redone:
            if let step = receipt.stepId { nativeRedoSteps.remove(step) }
        case .removedUndo, .removedRedo:
            if let step = receipt.stepId, let target = nativeUndoTargets.removeValue(forKey: step) {
                sink.undoManager?.removeAllActions(withTarget: target)
            }
        case .unchanged: break
        }
    }

    func discardReplacedHistory(_ current: DocumentLifecycleControl, in sink: any DocumentChangeSink) {
        let removed = nativeUndoTargets.filter { !$0.value.history.sharesHistoryWith(other: current) }
        for (step, target) in removed {
            sink.undoManager?.removeAllActions(withTarget: target)
            nativeUndoTargets.removeValue(forKey: step)
            nativeRedoSteps.remove(step)
        }
    }

    func removeRedo(in sink: any DocumentChangeSink) {
        for step in nativeRedoSteps {
            if let target = nativeUndoTargets.removeValue(forKey: step) {
                sink.undoManager?.removeAllActions(withTarget: target)
            }
        }
        nativeRedoSteps.removeAll()
    }

    func waitForHistoryRefresh() async {
        while let refresh = nativeRefreshTask { await refresh.value }
    }

    func refreshAfterNativeHistory(_ sink: any DocumentChangeSink) {
        nativeRefreshGeneration &+= 1
        guard nativeRefreshTask == nil else { return }
        nativeRefreshTask = Task { [weak self, weak sink] in
            guard let self else { return }
            defer { self.nativeRefreshTask = nil }
            guard let sink else { return }
            repeat {
                let generation = self.nativeRefreshGeneration
                let engine = self.engine
                let current = engine.documentLifecycleControl()
                let size = self.state.canvasSize
                let snapshot = await Task.detached(priority: .userInitiated) {
                    DocumentStateSnapshot.capture(engine: engine, size: size)
                }.value
                guard !current.isClosed(), current.incarnationId() == engine.documentLifecycleControl().incarnationId() else { return }
                // An asynchronous history snapshot may finish on another
                // display or after a divider drag. Its scale and hidden-layer
                // set belong to the original logical canvas dimensions.
                if size != self.state.canvasSize { continue }
                if let snapshot {
                    sink.resolveDocumentHistory(revision: UInt64(clamping: snapshot.revision), layers: snapshot.layers)
                    self.state.apply(snapshot)
                }
                if self.nativeRefreshGeneration == generation { return }
            } while !Task.isCancelled
        }
    }

    /// Call after any engine mutation.
    func changed(_ sink: any DocumentChangeSink) {
        let revision = engine.revision()
        state.refresh(from: engine)
        if UInt64(clamping: state.revision) == revision {
            sink.resolveDocumentHistory(revision: revision, layers: state.layers)
        }
    }

    /// The engine returns false when it recorded no Undo step. A change
    /// is mirrored as `actionName` and refreshed. A caller that supplies
    /// `onError` can keep an error inline instead of presenting it.
    /// Schema edits invalidate SQL completion on apply, undo and redo.
    /// Returns whether the project changed.
    @discardableResult
    func performEngineEdit(_ sink: any DocumentChangeSink, actionName: String, changesSchema: Bool = false,
                           onError: ((Error) -> Void)? = nil, _ edit: (Engine) throws -> Bool) -> Bool {
        performScopedEngineEdit(sink, actionName: actionName, changesSchema: changesSchema, onError: onError) { engine, _ in
            try edit(engine)
        }
    }

    @discardableResult
    func performScopedEngineEdit(_ sink: any DocumentChangeSink, actionName: String, changesSchema: Bool = false,
                                 expectedHistory: DocumentLifecycleControl? = nil, onError: ((Error) -> Void)? = nil,
                                 _ edit: (Engine, NativeEditAdmission) throws -> Bool) -> Bool {
        do {
            let admission = try beginNativeEngineEdit(sink, expectedHistory: expectedHistory)
            defer { admission.finish() }
            try synchronizeLock(from: sink)
            guard try edit(engine, admission) else { return false }
            registerEngineUndo(sink, actionName: actionName, changesSchema: changesSchema)
            if changesSchema { state.schemas.reset() }
            changed(sink)
            return true
        } catch {
            if let onError { onError(error) }
            else { sink.presentEngineError(error, title: "“\(actionName)” couldn’t be done.") }
            return false
        }
    }
}

@MainActor
private final class NativeHistoryUndoTarget: NSObject {
    weak var document: (any DocumentChangeSink)?
    let step: String
    let actionName: String
    let changesSchema: Bool
    let history: DocumentLifecycleControl
    init(document: any DocumentChangeSink, step: String, actionName: String,
         changesSchema: Bool, history: DocumentLifecycleControl) {
        self.document = document
        self.step = step
        self.actionName = actionName
        self.changesSchema = changesSchema
        self.history = history
    }
    func invoke(undo: Bool) {
        document?.traverseNativeHistory(step, actionName: actionName, changesSchema: changesSchema, undo: undo, history: history)
    }
}

struct DocumentModelTransition: Sendable {
    fileprivate let incarnation: UUID
    fileprivate let before: UUID
    fileprivate let after: UUID
}

fileprivate struct DocumentModelStamp: Equatable, Sendable {
    let incarnation: UUID
    var undoState: UUID
    var nonUndoable: UUID
    init() { incarnation = UUID(); undoState = UUID(); nonUndoable = UUID() }
}

final class DocumentModelSaveToken: NSObject {
    let native: Any
    fileprivate let stamp: DocumentModelStamp
    fileprivate init(native: Any, stamp: DocumentModelStamp) { self.native = native; self.stamp = stamp }
}

/// A background read, native receipt or recovery callback can update these
/// stamps. No lock spans engine calls, host callbacks or I/O.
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
    func didSave(_ captured: DocumentModelStamp, operation: DocumentSaveEffect) {
        lock.withLock {
            guard captured.incarnation == state.incarnation else { return }
            switch operation {
            case .save:
                saved = captured
                autosaved = captured
            case .recovery:
                autosaved = captured
            case .copy:
                break
            }
        }
    }
}
