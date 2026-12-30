// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import Foundation

/// A bundled example is an immutable template. Only a private, freshly keyed
/// untitled document is returned to the Welcome window for presentation.
@MainActor
enum BundledSampleLoader {
    /// Generated alongside the exact template by prepare-beta-sample.py.
    static func preview(bundle: Bundle = .main) -> NSImage? {
        guard let url = bundle.url(forResource: "Tetons Reference", withExtension: "png", subdirectory: "Samples")
        else { return nil }
        return NSImage(contentsOf: url)
    }

    static func makeDocument(bundle: Bundle = .main) async throws -> MapDocument {
        guard let sample = bundle.url(forResource: "Tetons", withExtension: "bcarto", subdirectory: "Samples") else {
            throw failure(detail: "The bundled Tetons sample is missing. Reinstall Better Cartography, or choose New Map or Open Map to continue with your own files.")
        }
        return try await makeDocument(sampleURL: sample)
    }

    /// The URL entry also lets native tests exercise the actual packaged sample
    /// without depending on the test runner's main bundle.
    static func makeDocument(sampleURL: URL,
                             identityRegistry: DocumentFileIdentityRegistry = .app) async throws -> MapDocument {
        guard sampleURL.isFileURL else {
            throw failure(detail: "The sample must be a local bundled map. Choose New Map or Open Map to continue with your own files.")
        }
        let document = MapDocument(identityRegistry: identityRegistry)
        let engine = document.engine
        let preparation = Task.detached(priority: .userInitiated) {
            try Task.checkCancellation()
            // Templates can have the same identity in several installations
            // and on a read-only disk image. Privately read their data without
            // claiming or durably forking the bundled package.
            try document.readTemplate(from: sampleURL, ofType: "com.bettercartography.bcarto.project")
            try Task.checkCancellation()
            _ = engine.forkDocumentIdentity()
            try engine.setDocumentPackageLocation(path: nil)
            return (engine.documentId(), engine.revision())
        }
        do {
            let (id, revision) = try await withTaskCancellationHandler {
                try await preparation.value
            } onCancel: {
                preparation.cancel()
            }
            try Task.checkCancellation()
            document.fileType = "com.bettercartography.bcarto.project"
            document.fileURL = nil
            document.conversationSession.documentOpened(documentID: id, revision: revision, packagePath: nil)
            document.documentModelDidRead()
            document.undoManager?.removeAllActions()
            document.state.refresh(from: engine)
            // First Save must ask for the user's destination. Closing without
            // saving gets the ordinary NSDocument unsaved-work decision.
            document.markDocumentNonUndoableChange()
            return document
        } catch {
            document.close()
            if error is CancellationError { throw error }
            let native = error as NSError
            let detail = native.localizedRecoverySuggestion ?? native.localizedDescription
            throw failure(detail: "\(detail) Choose New Map or Open Map to continue with your own files; reinstall Better Cartography if the bundled sample is damaged.", underlying: error)
        }
    }

    private static func failure(detail: String, underlying: Error? = nil) -> NSError {
        var info: [String: Any] = [
            NSLocalizedDescriptionKey: "The Tetons sample could not be opened.",
            NSLocalizedRecoverySuggestionErrorKey: detail,
        ]
        if let underlying { info[NSUnderlyingErrorKey] = underlying }
        return NSError(domain: "BetterCartography.BundledSample", code: 1, userInfo: info)
    }
}
