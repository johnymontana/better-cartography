// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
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
final class DocumentIdentitySaves: Sendable {
    private struct State: Sendable {
        /// Set as a save starts: its write is of a copy.
        var writesCopy = false
        /// Set as that copy is written by a Save As: adopted on success.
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
    /// starts, before AppKit calls the writer.
    func willSave(_ operation: NSDocument.SaveOperationType, hasSavedLocation: Bool) {
        let copy = Self.writesCopy(operation, hasSavedLocation: hasSavedLocation)
        state.withLock { $0 = State(writesCopy: copy) }
    }

    /// The contents `write(to:ofType:for:originalContentsURL:)` writes, on
    /// AppKit's writer thread: the engine's, or a copy of them with a new
    /// identity. The engine is not changed.
    func contents(for operation: NSDocument.SaveOperationType,
                  engine: Engine) throws -> PreparedPackageContents {
        let contents = try engine.preparePackageWrite()
        let copy = state.withLock { state in
            defer { state.writesCopy = false }
            return state.writesCopy
        }
        guard copy else { return contents }
        let forked = try contents.withNewDocumentIdentity()
        if operation == .saveAsOperation {
            state.withLock { $0.adoption = forked }
        }
        return forked
    }

    /// Call when the save finished: a Save As that succeeded makes the
    /// engine the copy it wrote. Returns whether the identity changed.
    @discardableResult
    func didSave(error: Error?, engine: Engine) -> Bool {
        let adoption = state.withLock { state in
            defer { state = State() }
            return state.adoption
        }
        guard error == nil, let adoption else { return false }
        return engine.adoptDocumentIdentity(contents: adoption)
    }

    /// A duplicate is a copy: give its engine (the new document's, read
    /// from the original's contents) its own identity.
    static func didDuplicate(_ copy: Engine) {
        _ = copy.forkDocumentIdentity()
    }
}
