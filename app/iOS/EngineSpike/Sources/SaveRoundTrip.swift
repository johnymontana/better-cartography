// Better Cartography — proprietary, see app/LICENSE.
#if !SPIKE_HOST_ONLY
import CartoEngine
#endif
import Foundation

/// `--save-roundtrip`: the document write path the Mac's `MapDocument` uses
/// (`Engine.preparePackageWrite`, then `PreparedPackageContents.writeContents`
/// into a directory that does not exist yet), followed by opening what was
/// written in a second engine and comparing the two documents.
///
/// The document is changed first (its view, and the name of its first layer),
/// so the package that is written is not the package that was opened: the
/// comparison would fail if the writer copied the opened files.
///
/// SPIKE(ios): the package goes to `Documents/RoundTrip/` under a new name on
/// every run and nothing removes old ones. A product saves through a document
/// class (file coordination, the candidate directory and the atomic
/// replacement the Mac leaves to AppKit), which this does not exercise.
enum SaveRoundTrip {
    struct Outcome: Sendable {
        /// `SPIKE save-roundtrip …` lines, in order.
        var lines: [String] = []
        var failure: String?
        /// The written package, opened in its own engine.
        var reopened: OpenedDocument?
    }

    /// Call off the main thread. `view` becomes the document's saved view.
    static func run(_ document: OpenedDocument, view: ViewExtent) -> Outcome {
        var outcome = Outcome()
        #if SPIKE_HOST_ONLY
        outcome.failure = "host-only stub: no engine is linked into this build"
        #else
        do {
            let engine = document.engine
            let before = try Facts(engine)

            // 1. Change the document.
            guard let layer = engine.listLayers().first else {
                throw Refusal(text: "the document has no layer to rename")
            }
            let newName = layer.name + " (saved on iOS)"
            try engine.setViewExtent(extent: view)
            guard try engine.renameLayer(id: layer.id, name: newName) else {
                throw Refusal(text: "renameLayer reported no change for \(layer.name)")
            }
            let edited = try Facts(engine)
            outcome.lines.append("edited document=\(edited.documentId) revision \(before.revision)→\(edited.revision)"
                + " view=\(edited.view.text) first-layer=“\(newName)”")

            // 2. Write it to a new package directory.
            let files = FileManager.default
            let documents = try files.url(for: .documentDirectory, in: .userDomainMask, appropriateFor: nil, create: true)
            let directory = documents.appending(path: "RoundTrip", directoryHint: .isDirectory)
            try files.createDirectory(at: directory, withIntermediateDirectories: true)
            let stem = (document.packageURL?.deletingPathExtension().lastPathComponent ?? "Untitled")
            let stamp = String(UUID().uuidString.prefix(8)).lowercased()
            let destination = directory.appending(path: "\(stem)-\(stamp).bcarto", directoryHint: .isDirectory)
            let preparing = ContinuousClock.now
            let contents = try engine.preparePackageWrite()
            let prepared = ContinuousClock.now
            try contents.writeContents(destination: destination.path, original: nil)
            let written = ContinuousClock.now
            let listing = try files.contentsOfDirectory(atPath: destination.path).sorted()
            outcome.lines.append("wrote Documents/RoundTrip/\(destination.lastPathComponent)"
                + " bytes=\(SamplePackage.size(of: destination))"
                + " prepare-ms=\(Int((prepared - preparing) / .milliseconds(1)))"
                + " write-ms=\(Int((written - prepared) / .milliseconds(1)))"
                + " snapshot-revision=\(contents.revision()) entries=\(listing.joined(separator: ","))")
            for required in ["manifest.json", "project.json", "data.duckdb"] where !listing.contains(required) {
                throw Refusal(text: "the written package has no \(required)")
            }

            // 3. Open what was written in a second engine.
            let opening = ContinuousClock.now
            let second = Engine()
            try second.openPackage(path: destination.path)
            let openMilliseconds = Int((ContinuousClock.now - opening) / .milliseconds(1))
            let after = try Facts(second)

            // 4. Compare with the document as it was when it was written.
            let differences = edited.differences(from: after)
            outcome.lines.append("reopened open-ms=\(openMilliseconds) document=\(after.documentId) revision=\(after.revision)"
                + " crs=\(after.crs) view=\(after.view.text) layers=\(after.layers.count)"
                + " tables=[\(after.tables.joined(separator: "; "))] terrain=\(after.terrain)")
            guard differences.isEmpty else {
                throw Refusal(text: "the reopened document differs: " + differences.joined(separator: "; "))
            }
            guard after.layers.first?.contains(newName) == true, after.revision == contents.revision() else {
                throw Refusal(text: "the reopened document does not carry the edit: first layer "
                    + "\(after.layers.first ?? "none"), revision \(after.revision), snapshot \(contents.revision())")
            }
            var reopened = OpenedDocument.describe(second, sample: document.sample, packageURL: destination,
                                                   copyMilliseconds: 0, openMilliseconds: openMilliseconds)
            reopened.reopened = true
            outcome.reopened = reopened
        } catch let refusal as Refusal {
            outcome.failure = refusal.text
        } catch {
            outcome.failure = engineMessage(error)
        }
        #endif
        return outcome
    }

    private struct Refusal: Error {
        let text: String
    }

    #if !SPIKE_HOST_ONLY
    /// What must survive a save and a reopen.
    private struct Facts {
        var documentId: String
        var revision: UInt64
        var crs: String
        var view: ViewExtent
        var layers: [String]
        var tables: [String]
        var terrain: Bool

        init(_ engine: Engine) throws {
            documentId = engine.documentId()
            revision = engine.revision()
            crs = engine.crs()
            view = engine.viewExtent()
            let list = engine.listLayers()
            layers = list.map { "\($0.id) “\($0.name)” \($0.kind)\($0.visible ? "" : " hidden")" }
            tables = try list.filter { $0.kind == "vector" }.map { layer in
                let schema = try engine.describeLayer(layerId: layer.id)
                return "\(schema.table) \(schema.rowCount) rows \(schema.geometryType ?? "?") \(schema.crs)"
                    + " \(schema.columns.count) columns"
            }
            terrain = try engine.hasTerrainLayers()
        }

        func differences(from other: Facts) -> [String] {
            var found: [String] = []
            func compare<T: Equatable>(_ name: String, _ mine: T, _ theirs: T) {
                if mine != theirs { found.append("\(name): written \(mine), reopened \(theirs)") }
            }
            compare("document id", documentId, other.documentId)
            compare("revision", revision, other.revision)
            compare("crs", crs, other.crs)
            compare("view", view.text, other.view.text)
            compare("layers", layers, other.layers)
            compare("tables", tables, other.tables)
            compare("terrain", terrain, other.terrain)
            return found
        }
    }
    #endif
}
