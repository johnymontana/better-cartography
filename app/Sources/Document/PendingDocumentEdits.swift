// Better Cartography — proprietary, see app/LICENSE.
import Foundation
import Observation
import SwiftUI

/// Inspector drafts are not Cocoa Bindings editors. Explicit Save must first
/// hand text drafts to their controls, then hand complete styles to the engine.
@MainActor @Observable
final class PendingDocumentEdits {
    enum Phase { case text, style }

    private struct Entry {
        weak var edit: PendingDocumentEdit?
    }
    private var entries: [UUID: Entry] = [:]
    private var flushing = false
    fileprivate let pendingState: DocumentPendingState?

    init(pendingState: DocumentPendingState? = nil) { self.pendingState = pendingState }

    var hasPendingEdits: Bool { entries.values.contains { $0.edit != nil } }

    fileprivate func add(_ edit: PendingDocumentEdit) { entries[edit.id] = Entry(edit: edit) }
    fileprivate func remove(_ id: UUID) { entries.removeValue(forKey: id) }

    /// Revert/close abandons drafts; callbacks must never edit a replacement
    /// session merely because its saved layer identifiers are the same.
    func cancelAll() {
        let edits = entries.values.compactMap(\.edit)
        entries.removeAll()
        for edit in edits { edit.cancel() }
    }

    func flush() {
        guard !flushing else { return }
        flushing = true
        defer { flushing = false }
        for phase in [Phase.text, .style] {
            // Text callbacks can schedule a style or remove another field.
            // Snapshot each phase separately, and take callbacks before calling
            // them so nested flushing and view disappearance are harmless.
            let edits = entries.values.compactMap(\.edit).filter { $0.phase == phase }
            for edit in edits { edit.take()?() }
        }
        entries = entries.filter { $0.value.edit != nil }
    }
}

/// A view owns its pending edit; the document only weakly references it.
@MainActor
final class PendingDocumentEdit {
    fileprivate let id = UUID()
    fileprivate var phase = PendingDocumentEdits.Phase.text
    private weak var owner: PendingDocumentEdits?
    private var action: (@MainActor () -> Void)?
    private var delayedCommit: Task<Void, Never>?
    private var pendingRegistration: DocumentPendingRegistration?

    func set(in owner: PendingDocumentEdits?, phase: PendingDocumentEdits.Phase,
             action: @escaping @MainActor () -> Void) {
        cancel()
        guard let owner else { return }
        self.owner = owner
        self.phase = phase
        self.action = action
        pendingRegistration = owner.pendingState?.register()
        owner.add(self)
    }

    func schedule(in owner: PendingDocumentEdits, after delay: Duration,
                  action: @escaping @MainActor () -> Void) {
        set(in: owner, phase: .style, action: action)
        delayedCommit = Task { [weak self] in
            try? await Task.sleep(for: delay)
            guard !Task.isCancelled else { return }
            self?.take()?()
        }
    }

    func cancel() {
        delayedCommit?.cancel()
        delayedCommit = nil
        owner?.remove(id)
        owner = nil
        action = nil
        pendingRegistration = nil
    }

    fileprivate func take() -> (@MainActor () -> Void)? {
        let action = action
        cancel()
        return action
    }
}

extension EnvironmentValues {
    @Entry var pendingDocumentEdits: PendingDocumentEdits?
}

/// Dirty-state queries can originate on AppKit's concurrent recovery queue.
/// Mirror only registration lifetime here, never callbacks or UI references.
final class DocumentPendingState: @unchecked Sendable {
    private let lock = NSLock()
    private var registrations = 0
    var hasPendingEdits: Bool { lock.withLock { registrations != 0 } }
    func register() -> DocumentPendingRegistration {
        lock.withLock { registrations += 1 }
        return DocumentPendingRegistration(state: self)
    }
    fileprivate func remove() { lock.withLock { registrations -= 1 } }
}

/// Owned by the view's draft, not the weak registry. Releasing a view therefore
/// clears the mirror even when no explicit cancel/clear callback is delivered.
final class DocumentPendingRegistration: Sendable {
    private let state: DocumentPendingState
    fileprivate init(state: DocumentPendingState) { self.state = state }
    deinit { state.remove() }
}
