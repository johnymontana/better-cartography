// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine

/// The native mirror reads the independent publication queue. Model event
/// consumers cannot steal these receipts. Adoption is complete before ack, so
/// a native edit can also adopt the same prefix while observer delivery lags.
final class NativeDocumentHistory: NativeHistoryObserver, @unchecked Sendable {
    private let lock = NSLock()
    private weak var document: MapDocument?
    private var control: DocumentLifecycleControl?
    private var lastSequence: UInt64 = 0
    private var pending: [NativeHistoryReceipt] = []
    private var transitions: [String: DocumentModelTransition] = [:]
    private var registered: Set<String> = []
    private let beforeModelMutation: @Sendable () -> Void

    nonisolated init(beforeModelMutation: @escaping @Sendable () -> Void = {}) { self.beforeModelMutation = beforeModelMutation }
    nonisolated func attach(_ document: MapDocument) { self.document = document }

    nonisolated func historyAvailable(control: DocumentLifecycleControl) {
        guard let document else { return }
        let current = document.engine.documentLifecycleControl()
        guard current.sharesHistoryWith(other: control) else { return }
        adopt(current.takeHistoryReceipts(), from: current)
    }

    nonisolated func adopt(_ receipts: [NativeHistoryReceipt], from captured: DocumentLifecycleControl) {
        guard let document else { return }
        let modelIncarnation = document.captureDocumentModelIncarnation()
        let current = document.engine.documentLifecycleControl()
        guard !current.isClosed(), current.sharesHistoryWith(other: captured) else { return }
        beforeModelMutation()
        let accepted = lock.withLock { () -> Bool in
            if let control, !control.sharesHistoryWith(other: current) {
                lastSequence = 0
                pending.removeAll()
                transitions.removeAll()
                registered.removeAll()
            }
            control = current
            var changed = false
            for receipt in receipts.sorted(by: { $0.sequence < $1.sequence }) {
                // Save As retains this exact History and its immutable step
                // identities. A different History can never migrate receipts.
                guard receipt.sequence > lastSequence else { continue }
                lastSequence = receipt.sequence
                switch receipt.stackChange {
                case .added:
                    if let step = receipt.stepId {
                        transitions[step] = document.recordNativeModelCommand(incarnation: modelIncarnation)
                    }
                case .undone, .redone:
                    if let step = receipt.stepId, let transition = transitions[step] {
                        document.restoreDocumentModelState(transition, undo: receipt.stackChange == .undone)
                    }
                case .removedUndo, .removedRedo:
                    document.recordNativeIntegrityChange(incarnation: modelIncarnation)
                case .unchanged:
                    if receipt.integrityFailure {
                        document.recordNativeIntegrityChange(incarnation: modelIncarnation)
                    }
                }
                pending.append(receipt)
                changed = true
            }
            return changed
        }
        if let sequence = receipts.last?.sequence { current.acknowledgeHistoryReceipts(sequence: sequence) }
        if accepted {
            Task { @MainActor [weak document] in document?.consumeNativeHistory() }
        }
    }

    nonisolated func didRead() {
        guard let document else { return }
        let current = document.engine.documentLifecycleControl()
        lock.withLock {
            control = current
            pending.removeAll()
            transitions.removeAll()
            registered.removeAll()
            lastSequence = 0
        }
        Task { @MainActor [weak document] in
            guard let document else { return }
            let actual = document.engine.documentLifecycleControl()
            guard !actual.isClosed(), actual.sharesHistoryWith(other: current) else { return }
            document.nativeHistoryDidReplace(actual)
        }
    }

    @MainActor func consume(manualActionName: String? = nil, changesSchema: Bool = false) {
        guard let document else { return }
        let current = document.engine.documentLifecycleControl()
        let (source, batch) = lock.withLock { () -> (DocumentLifecycleControl?, [NativeHistoryReceipt]) in
            let batch = pending
            pending.removeAll(keepingCapacity: true)
            return (control, batch)
        }
        guard let source, source.sharesHistoryWith(other: current), !current.isClosed() else { return }
        for receipt in batch {
            guard !current.isClosed() else { continue }
            if receipt.stackChange == .added, let step = receipt.stepId {
                let fresh = lock.withLock { registered.insert(step).inserted }
                if fresh {
                    let treatment = receipt.operationId.flatMap { document.titleTreatmentAction[$0] }
                    let label = receipt.origin == .manual ? (treatment ?? manualActionName ?? receipt.label) : receipt.label
                    document.registerNativeHistoryStep(step, actionName: label,
                        changesSchema: changesSchema || receipt.document.contains(.tree)
                            || receipt.layers.contains(where: { $0.facets.contains(.data) }),
                        independent: receipt.origin == .agent || treatment != nil, history: source)
                }
            }
            // Undo/Redo are registered by the actual native callback. A failed
            // traversal adds no replacement native Undo unit.
            document.nativeHistoryDidReconcile(receipt)
            if receipt.integrityFailure { document.nativeHistoryIntegrityFailed(receipt) }
        }
        if !batch.isEmpty { document.refreshAfterNativeHistory() }
    }
}

/// Native caller/event groups own an ordering lease. Agent units create their
/// own group only at level zero; no caller-owned group is force-closed.
@MainActor
final class NativeDocumentUndoManager: UndoManager {
    weak var document: MapDocument?
    private var groupAdmission: NativeEditAdmission?
    private var ownsAgentGroup = false

    override func undo() {
        guard let document else { return }
        do {
            // Adopt committed agent units before AppKit chooses/pops a target.
            // Draining from a target callback would already be too late.
            let admission = try document.beginNativeEngineEdit()
            defer { admission.finish() }
            guard canUndo else { return }
            super.undo()
        } catch { document.presentError(error) }
    }
    override func redo() {
        guard let document else { return }
        do {
            let admission = try document.beginNativeEngineEdit()
            defer { admission.finish() }
            // A new committed agent edit may just have invalidated Redo.
            guard canRedo else { return }
            super.redo()
        } catch { document.presentError(error) }
    }

    override func beginUndoGrouping() {
        if groupingLevel == 0, !ownsAgentGroup, !isUndoing, !isRedoing {
            groupAdmission = try? document?.beginNativeEngineEdit()
        }
        super.beginUndoGrouping()
    }
    override func endUndoGrouping() {
        super.endUndoGrouping()
        if groupingLevel == 0 {
            groupAdmission?.finish()
            groupAdmission = nil
        }
    }
    func registerIndependentUnit(_ register: () -> Void) {
        // Agent publication is excluded for any existing native group. Earlier
        // receipts are consumed before such a group opens.
        guard groupingLevel == 0 else { register(); return }
        // AppKit may implicitly surround beginUndoGrouping() with an
        // event group, leaving subsequent edits inside the agent unit. At
        // level zero open just the explicit group for this one receipt.
        let automatic = groupsByEvent
        ownsAgentGroup = true
        groupsByEvent = false
        defer {
            groupsByEvent = automatic
            ownsAgentGroup = false
        }
        beginUndoGrouping()
        register()
        endUndoGrouping()
    }
    func closeAdmissions() { groupAdmission?.finish(); groupAdmission = nil }
}

@MainActor
final class NativeHistoryUndoTarget: NSObject {
    weak var document: MapDocument?
    let step: String
    let actionName: String
    let changesSchema: Bool
    let history: DocumentLifecycleControl
    init(document: MapDocument, step: String, actionName: String, changesSchema: Bool, history: DocumentLifecycleControl) {
        self.document = document; self.step = step; self.actionName = actionName; self.changesSchema = changesSchema
        self.history = history
    }
    func invoke(undo: Bool) {
        document?.traverseNativeHistory(step, actionName: actionName, changesSchema: changesSchema, undo: undo, history: history)
    }
}
