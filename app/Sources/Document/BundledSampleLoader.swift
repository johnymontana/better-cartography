// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoAgent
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
        let document = try await makeDocument(sampleURL: sample)
        let rows = document.state.layers.map { ($0.name, $0.id) }
        if let incarnation = UUID(uuidString: document.engine.documentLifecycleControl().incarnationId()) {
            let bindings = await Task.detached(priority: .utility) {
                notices(directory: sample.deletingLastPathComponent(), layers: rows)
            }.value
            document.sampleNotices = (incarnation, bindings)
        }
        return document
    }

    /// Only the packaged template gets these bindings. Transcribe the
    /// reviewed credits by source ID, using the shipped derivations to
    /// resolve the original vector layer IDs once, before any user edits.
    /// Failure to read a notice leaves the corresponding source unresolved.
    nonisolated private static func notices(directory: URL, layers: [(String, String)]) -> [String: SourceNotice] {
        func load(_ file: String) throws -> JSONValue {
            try JSONDecoder().decode(JSONValue.self, from: Data(contentsOf: directory.appending(path: file)))
        }
        guard let sources = try? load("sources.json"), let derived = try? load("derived.json"),
              let notice = try? String(contentsOf: directory.appending(path: "Notices.txt"), encoding: .utf8),
              sources["pack"] == .string("tetons-fixture-pack"), sources["pack_version"] == .integer(1),
              sources["pack"] == derived["pack"], sources["pack_version"] == derived["pack_version"],
              let dem = sources["dem"], let vectors = sources["vectors"]?.arrayValue,
              let digest = dem["window_sha256"]?.stringValue, digest.count == 64, notice.contains(digest),
              notice.contains("U.S. Geological Survey (U.S. public domain)") else { return [:] }
        func line(_ source: JSONValue) -> String? {
            guard let review = source["license_review"], review["status"] == .string("owner_approved_baseline"),
                  review["basis"]?.stringValue?.contains("U.S. public domain") == true,
                  let credit = review["attribution"]?.stringValue, !credit.isEmpty else { return nil }
            return credit
        }
        var bindings = [String: SourceNotice]()
        for (name, layer) in layers {
            if name == "Relief", let text = line(dem) {
                bindings[layer] = SourceNotice(source: "USGS 3DEP · n44w111", lines: [text],
                                               required: false, terrainDigest: digest)
                continue
            }
            let file = name.lowercased() + ".geojson"
            guard let inputs = derived["outputs"]?[file]?["inputs"]?.arrayValue, !inputs.isEmpty else { continue }
            let full = inputs.compactMap { id in vectors.first { $0["id"] == id }.flatMap(line) }
            guard full.count == inputs.count else { continue }
            let short: String
            switch inputs.compactMap(\.stringValue) {
            case ["gnis-wy"]: short = "USGS GNIS · Wyoming domestic names"
            case ["nhd-17040101", "nhd-17040103"]: short = "USGS NHD · HU8 17040101 and 17040103"
            default: continue
            }
            bindings[layer] = SourceNotice(source: file, lines: full, required: false, courtesyLabel: short)
        }
        return bindings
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
