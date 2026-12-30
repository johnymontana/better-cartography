// Better Cartography — proprietary, see app/LICENSE.
import Foundation
import Observation

/// Terrain text may be temporarily invalid while the engine retains the last
/// valid preview. Such a draft must be corrected or discarded before writing.
/// Unlike the accepted M1 inspector callbacks, these callbacks can fail.
@MainActor @Observable
final class PendingTerrainEdits {
    private struct Entry {
        weak var edit: PendingTerrainEdit?
    }
    private var entries: [Entry] = []
    private var flushing = false
    fileprivate let pendingState: DocumentPendingState?

    init(pendingState: DocumentPendingState? = nil) { self.pendingState = pendingState }

    var hasPendingEdits: Bool { entries.contains { $0.edit?.isPending == true } }

    fileprivate func add(_ edit: PendingTerrainEdit) {
        entries.removeAll { $0.edit == nil }
        if !entries.contains(where: { $0.edit === edit }) { entries.append(Entry(edit: edit)) }
    }

    fileprivate func remove(_ edit: PendingTerrainEdit) {
        entries.removeAll { $0.edit == nil || $0.edit === edit }
    }

    /// Return or Tab in a Studio style field accepts that field alone.
    /// Save and Close continue to validate the entire document below.
    fileprivate func submit(_ field: PendingTerrainEdit) throws {
        guard !flushing else { throw PendingTerrainEditError.reentrantFlush }
        guard let prepared = field.prepare() else { return }
        flushing = true
        defer { flushing = false }
        try prepared.validate()
        try prepared.accept()
    }

    /// Validate every terrain editor before accepting any edit, including the
    /// legacy inspectors. Registration changes during validation/legacy flush
    /// require another attempt; a writer must not pass an unvalidated draft.
    func flush(afterValidation: () throws -> Void = {}) throws {
        guard !flushing else { throw PendingTerrainEditError.reentrantFlush }
        flushing = true
        defer { flushing = false }
        let edits = entries.compactMap(\.edit)
        let prepared = edits.compactMap { $0.prepare() }
        for edit in prepared { try edit.validate() }
        try verify(prepared)
        try afterValidation()
        try verify(prepared)
        for edit in prepared {
            // A preceding commit can invalidate another editor's engine token.
            // Its throwing commit retains that editor's correctable draft.
            try edit.accept()
        }
        guard !hasPendingEdits else { throw PendingTerrainEditError.changedDuringFlush }
    }

    private func verify(_ prepared: [PendingTerrainEdit.Prepared]) throws {
        let current = entries.compactMap(\.edit).filter(\.isPending)
        guard current.count == prepared.count,
              prepared.allSatisfy({ item in
                  item.isCurrent && current.contains { $0 === item.edit }
              }) else { throw PendingTerrainEditError.changedDuringFlush }
    }

    func cancelAll(discardNative: Bool = true) {
        let edits = entries.compactMap(\.edit)
        entries.removeAll()
        for edit in edits { edit.cancel(discardNative: discardNative) }
    }
}

/// View-owned, weakly registered, and registered on the first keystroke rather
/// than on debounce. Replacing callbacks keeps the same in-progress gesture.
@MainActor
final class PendingTerrainEdit {
    @MainActor fileprivate struct Prepared {
        let edit: PendingTerrainEdit
        let revision: UInt64
        let validate: @MainActor () throws -> Void
        let commit: @MainActor () throws -> Void

        var isCurrent: Bool { edit.isPending && edit.revision == revision }

        func accept() throws {
            guard isCurrent else { throw PendingTerrainEditError.changedDuringFlush }
            try commit()
            // A callback may clear itself or register a new draft. Never erase
            // that newer registration as part of accepting the old gesture.
            if isCurrent { edit.clear() }
        }
    }

    private weak var owner: PendingTerrainEdits?
    private var revision: UInt64 = 0
    private var validate: (@MainActor () throws -> Void)?
    private var commit: (@MainActor () throws -> Void)?
    private var discard: (@MainActor () -> Void)?
    private var pendingRegistration: DocumentPendingRegistration?

    var isPending: Bool { commit != nil }

    func set(in owner: PendingTerrainEdits,
             validate: @escaping @MainActor () throws -> Void,
             commit: @escaping @MainActor () throws -> Void,
             discard: @escaping @MainActor () -> Void) {
        if self.owner !== owner { cancel() }
        self.owner = owner
        self.validate = validate
        self.commit = commit
        self.discard = discard
        revision &+= 1
        if pendingRegistration == nil { pendingRegistration = owner.pendingState?.register() }
        owner.add(self)
    }

    func submitField() throws {
        try owner?.submit(self)
    }

    func flush() throws {
        if let owner { try owner.flush() }
    }

    /// Accepted/no-op edits unregister without canceling their engine token.
    func clear() {
        owner?.remove(self)
        owner = nil
        validate = nil
        commit = nil
        discard = nil
        pendingRegistration = nil
        revision &+= 1
    }

    func cancel(discardNative: Bool = true) {
        let action = discard
        clear()
        if discardNative { action?() }
    }

    fileprivate func prepare() -> Prepared? {
        guard let validate, let commit else { return nil }
        return Prepared(edit: self, revision: revision, validate: validate, commit: commit)
    }
}

enum PendingTerrainEditError: LocalizedError, Equatable {
    case reentrantFlush
    case changedDuringFlush

    var errorDescription: String? {
        switch self {
        case .reentrantFlush:
            "A terrain edit is still being accepted. Try again after the edit finishes."
        case .changedDuringFlush:
            "The terrain draft changed while preparing the document. Review the draft and try again."
        }
    }
}
