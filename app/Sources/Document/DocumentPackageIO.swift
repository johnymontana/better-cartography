// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import Darwin
import Foundation
import Synchronization

/// Shared by the native document and its hostless AppKit save/read probes.
/// AppKit owns the candidate URL and its atomic final replacement.
enum DocumentPackageIO {
    static func read(engine: Engine, from url: URL) throws {
        do { try engine.openPackage(path: url.path) }
        catch { throw DocumentReadError.adapt(error) }
    }

    static func write(contents: PreparedPackageContents, to url: URL, original: URL?) throws {
        try contents.writeContents(destination: url.path, original: original?.path)
    }
}

/// writeSafely and its synchronous candidate-writer callback run on the same
/// native writer thread. Keep their immutable snapshot paired even when a
/// different Save/Save As is writing concurrently on another thread.
final class DocumentPreparedWrites: Sendable {
    private let contents = Mutex<[UInt32: PreparedPackageContents]>([:])

    func current() -> PreparedPackageContents? {
        let thread = pthread_mach_thread_np(pthread_self())
        return contents.withLock { $0[thread] }
    }

    func withContents<T>(_ value: PreparedPackageContents, write: () throws -> T) rethrows -> T {
        let thread = pthread_mach_thread_np(pthread_self())
        let previous = contents.withLock { $0.updateValue(value, forKey: thread) }
        defer { contents.withLock { $0[thread] = previous } }
        return try write()
    }
}

/// Per-document native write admission. A native writer owns this exact binding
/// until its actual callback; normal overlapping autosaves cannot borrow it.
struct NativeDocumentSaveBinding: Sendable {
    let documentID: String
    let revision: UInt64
    let operation: NSDocument.SaveOperationType
    let prepareIssued: (@Sendable () throws -> PreparedPackageContents)?
    init(documentID:String,revision:UInt64,operation:NSDocument.SaveOperationType,prepareIssued:(@Sendable () throws -> PreparedPackageContents)? = nil) {
        self.documentID=documentID;self.revision=revision;self.operation=operation;self.prepareIssued=prepareIssued
    }
}
final class NativeDocumentSaveOwnership: Sendable {
    private struct State: Sendable { var native: NativeDocumentSaveBinding?; var ordinary = 0; var replacing = false }
    private let state = Mutex(State())
    func begin(_ binding: NativeDocumentSaveBinding?) -> Bool {
        state.withLock { state in
            guard !state.replacing else { return false }
            if let binding {
                guard state.native == nil, state.ordinary == 0 else { return false }
                state.native = binding
            } else {
                guard state.native == nil else { return false }
                state.ordinary += 1
            }
            return true
        }
    }
    func beginReplacement() -> Bool {
        state.withLock { state in
            guard state.native == nil, !state.replacing else { return false }
            state.replacing = true
            return true
        }
    }
    func finishReplacement() { state.withLock { $0.replacing = false } }
    func finish(native: Bool) {
        state.withLock { if native { $0.native = nil } else { $0.ordinary = max(0,$0.ordinary - 1) } }
    }
    func binding(for operation: NSDocument.SaveOperationType) throws -> NativeDocumentSaveBinding? {
        try state.withLock { state in
            guard let native = state.native else { return nil }
            guard native.operation == operation else { throw CocoaError(.userCancelled) }
            return native
        }
    }
}

/// The document identity a save writes (#496, #324), shared by the native
/// document and its hostless probe so tests run the app's own policy.
///
/// - A copy gets its own identity, the document's id becoming its parent:
///   Save As of a document that has a saved location, Save To (the copy
///   is written, the open document keeps its id) and Duplicate.
/// - Save, autosave and the first save of an untitled document (Save As
///   with no saved location yet, even after autosaves elsewhere) keep it.
///
/// Save As writes the copy's identity into the package without changing the
/// engine, and the engine adopts it only once AppKit reports the save
/// succeeded. A failed, cancelled or abandoned Save As leaves the open
/// document's identity as it was, so a later Save never writes a forked id
/// into the original package.
///
/// Every decision is made from the save operation AppKit passes, never from
/// state another operation could have changed (#520). The writer calls
/// `unblockUserInteraction()`, so an autosave can start, write and finish
/// while a Save As is still writing its copy: only Save As reads or changes
/// the Save As state, Save To forks without remembering anything, and every
/// other operation writes the engine's own identity. At most one Save As is
/// in flight per document (its panel is modal to the document's window), so
/// one slot for it is enough.
final class DocumentIdentitySaves: Sendable {
    private struct State: Sendable {
        /// Set as a Save As starts: whether its write is of a copy.
        var saveAsForks = false
        /// Set as that copy is written: adopted when the Save As succeeds.
        var adoption: PreparedPackageContents?
    }

    private let state = Mutex(State())

    /// Whether `operation` writes a copy with its own identity, given
    /// whether the document had a saved location (`fileURL != nil`) when
    /// the save started.
    static func writesCopy(_ operation: NSDocument.SaveOperationType,
                           hasSavedLocation: Bool) -> Bool {
        switch operation {
        case .saveAsOperation: hasSavedLocation
        case .saveToOperation: true
        default: false
        }
    }

    /// Call on the main actor as `save(to:ofType:for:completionHandler:)`
    /// starts, before AppKit calls the writer. Only a Save As changes the
    /// state: Save To always forks, and the other operations never do.
    func willSave(_ operation: NSDocument.SaveOperationType, hasSavedLocation: Bool) {
        guard operation == .saveAsOperation else { return }
        let forks = Self.writesCopy(operation, hasSavedLocation: hasSavedLocation)
        state.withLock { $0 = State(saveAsForks: forks) }
    }

    /// The contents `write(to:ofType:for:originalContentsURL:)` writes, on
    /// AppKit's writer thread: the engine's, or a copy of them with a new
    /// identity. The engine is not changed.
    func contents(for operation: NSDocument.SaveOperationType,
                  engine: Engine, nativeBinding: NativeDocumentSaveBinding? = nil) throws -> PreparedPackageContents {
        let contents: PreparedPackageContents
        if let nativeBinding {
            if let prepare=nativeBinding.prepareIssued { contents=try prepare() }
            else { contents = try engine.preparePackageWriteForDocument(documentId:nativeBinding.documentID,expectedRevision:nativeBinding.revision) }
        } else { contents = try engine.preparePackageWrite() }
        func forkWithLocalGrants() throws -> PreparedPackageContents {
            let copy = try contents.withNewDocumentIdentity()
            try LinkedImageGrantStore.standard.copyGrants(contents.linkedImageBookmarks(),
                                                           from: contents.documentId(), to: copy.documentId())
            try LinkedImageGrantStore.catalogFolders.copyGrants(contents.catalogFolderBookmarks(),
                                                               from: contents.documentId(), to: copy.documentId())
            return copy
        }
        switch operation {
        case .saveToOperation:
            // The open document keeps its id; nothing to adopt.
            return try forkWithLocalGrants()
        case .saveAsOperation:
            // Read, not consumed: `didSave(.saveAsOperation…)` clears it.
            guard state.withLock({ $0.saveAsForks }) else { return contents }
            let forked = try forkWithLocalGrants()
            state.withLock { $0.adoption = forked }
            return forked
        default:
            // Save and every autosave write the engine's own identity.
            return contents
        }
    }

    /// Call on the main actor when the save finished: a Save As that
    /// succeeded makes the engine the copy it wrote. Any other operation
    /// leaves the state, and the engine, alone. Returns whether the
    /// identity changed.
    @discardableResult
    func didSave(_ operation: NSDocument.SaveOperationType, error: Error?, engine: Engine) -> Bool {
        guard operation == .saveAsOperation else { return false }
        let adoption = state.withLock { state in
            defer { state = State() }
            return state.adoption
        }
        guard error == nil, let adoption else { return false }
        return engine.adoptDocumentIdentity(contents: adoption)
    }

    /// A duplicate is a copy: give its engine (the new document's, read
    /// from the contents AppKit wrote for it) its own identity, unless the
    /// write already gave it one. `NSDocument.duplicate()` writes through
    /// `write(to:…)` without `save(to:…)`, so the operation it passes
    /// decides whether `contents(for:engine:)` forked; checking the ids
    /// makes a duplicate fork exactly once either way, its parent always
    /// the original's id (hostless tests record `.autosaveElsewhereOperation`
    /// on macOS 27, which keeps the id). Returns whether it forked.
    @discardableResult
    static func didDuplicate(_ copy: Engine, of original: Engine) -> Bool {
        guard copy.documentId() == original.documentId() else { return false }
        _ = copy.forkDocumentIdentity()
        return true
    }
}
