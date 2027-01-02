// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoAgent
import CartoEngine
import SwiftUI
import UniformTypeIdentifiers

/// Keep one immutable copy of the chosen CSV for the lifetime of the
/// native review. Do not reopen a path the user may have replaced.
final class ReviewedCSV: Identifiable, Sendable {
    let url: URL
    let text: String
    init(_ source: URL) throws {
        let limit = 16 * 1024 * 1024
        guard source.isFileURL, source.pathExtension.lowercased() == "csv",
              try source.resourceValues(forKeys: [.isRegularFileKey]).isRegularFile == true else {
            throw CocoaError(.fileReadUnsupportedScheme)
        }
        let handle = try FileHandle(forReadingFrom: source)
        defer { try? handle.close() }
        var bytes = Data()
        while let block = try handle.read(upToCount: min(1024 * 1024, limit + 1 - bytes.count)), !block.isEmpty {
            bytes.append(block)
            if bytes.count > limit { throw CocoaError(.fileReadTooLarge) }
        }
        guard bytes.count <= limit,
              !bytes.isEmpty, let text = String(data: bytes, encoding: .utf8) else {
            throw CocoaError(.fileReadCorruptFile)
        }
        self.text = text
        let folder = FileManager.default.temporaryDirectory.appending(path: UUID().uuidString)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: false,
                                                attributes: [.posixPermissions: 0o700])
        // Never pass file glob characters from an untrusted name to a reader.
        url = folder.appending(path: "Table.csv")
        do { try bytes.write(to: url, options: .withoutOverwriting) }
        catch {
            try? FileManager.default.removeItem(at: folder)
            throw error
        }
    }
    deinit { try? FileManager.default.removeItem(at: url.deletingLastPathComponent()) }
}

@MainActor
struct JoinTableApproval {
    let model: AgentChatModel
    let review: AttributeJoin
    let snapshot: ReviewedCSV
    let displayName: String

    func current(_ document: MapDocument) -> Bool {
        model.canReviewJoin(review) && document.state.selectedLayerID == review.layer &&
            !document.isLocked && !document.state.isLocked(review.layer) &&
            !document.state.isProtectedFromAssistant(review.layer) &&
            UInt64(clamping: document.state.revision) == review.revision &&
            document.engine.revision() == review.revision
    }

    /// Called by the native Join Table button. The same read-only snapshot
    /// supplied the column pickers and the inspected key representation.
    func apply(_ document: MapDocument, key: String, fileKey: String, columns: [String], prefix: String?,
               error: @escaping (Error) -> Void) -> JoinSummary? {
        guard current(document), key == review.key, !columns.isEmpty, !columns.contains(fileKey) else { return nil }
        var summary: JoinSummary?
        document.performEngineEdit("Join “\(displayName)”", changesSchema: true, onError: error) { engine in
            guard current(document) else { return false }
            let schema = try engine.describeLayer(layerId: review.layer)
            let file = try engine.tableColumns(path: snapshot.url.path)
            guard schema.rowCount == review.rows, schema.geometryColumn != key,
                  schema.columns.contains(where: { $0.name == key && $0.dataType == review.type }),
                  let field = file.first(where: { $0.name == fileKey }),
                  AttributeJoin.compatible(layer: review.type, file: field.dataType, key: fileKey, csv: snapshot.text) else { return false }
            summary = try engine.joinTable(layerId: review.layer, path: snapshot.url.path, key: key,
                                           otherKey: fileKey, columns: columns, prefix: prefix)
            return true
        }
        if let summary { model.rateReview?.joined(review, document: document, result: summary) }
        return summary
    }
}

struct JoinTableOffer: View {
    let document: MapDocument
    let model: AgentChatModel
    let review: AttributeJoin
    @State private var chosen: ReviewedCSV?
    @State private var name = ""
    @State private var problem: String?
    @State private var reading = false

    var body: some View {
        VStack(alignment: .leading, spacing: 5) {
            if let layer = document.state.layers.first(where: { $0.id == review.layer }),
               document.state.selectedLayerID == layer.id, !document.isLocked,
               !document.state.isLocked(layer.id), !document.state.isProtectedFromAssistant(layer.id),
               UInt64(clamping: document.state.revision) == review.revision {
                Text("\(layer.name) · \(review.rows) rows").font(.headline)
                Text("Match \(review.key) (\(review.type)) to one table row per key. Missing matches stay NULL.")
                    .font(.callout)
                Button("Choose CSV…", action: choose).disabled(reading)
                if let problem { Text(problem).foregroundStyle(.secondary) }
            } else {
                Text("Select the inspected, editable layer and check its key again before joining a table.")
            }
        }.sheet(item: $chosen) { csv in
            JoinTableSheet(document: document, layerID: review.layer, file: csv.url,
                approval: JoinTableApproval(model: model, review: review, snapshot: csv, displayName: name))
        }
    }

    private func choose() {
        guard let window = document.windowForSheet, model.canReviewJoin(review) else { return }
        let panel = NSOpenPanel()
        panel.title = "Choose a table for \(review.key)"
        panel.allowedContentTypes = [.commaSeparatedText]
        panel.allowsMultipleSelection = false
        panel.beginSheetModal(for: window) { response in
            guard response == .OK, let url = panel.url, model.canReviewJoin(review) else { return }
            reading = true
            problem = nil
            Task { @MainActor in
                defer { reading = false }
                do {
                    let copy = try await Task.detached(priority: .userInitiated) { try ReviewedCSV(url) }.value
                    guard model.canReviewJoin(review) else { return }
                    name = url.lastPathComponent
                    chosen = copy
                } catch { problem = "Choose a local UTF-8 CSV up to 16 MB. The map is unchanged." }
            }
        }
    }
}
