// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoAgent
import CartoEngine
import SwiftUI

/// This transient card never stores a path. Only the native panel can
/// provide a URL and only the ordinary Import action can publish a layer.
@MainActor @Observable
final class AgentImportReview {
    struct Layer: Equatable, Identifiable, Sendable {
        let id: String
        let name: String
        let detail: String
    }

    let request: GuidedImport
    private(set) var layers: [Layer] = []
    private(set) var resultRevision: UInt64?
    private(set) var message: String?

    init(_ request: GuidedImport) { self.request = request }

    func chooseFile(document: MapDocument, chat: AgentChatModel) {
        guard chat.canReviewImport(self), let window = document.windowForSheet else { return }
        let panel = MapDocument.localDataPanel()
        panel.beginSheetModal(for: window) { [weak self, weak document, weak chat] response in
            guard let self, let document, let chat, response == .OK, let file = panel.url else { return }
            self.present(file, document: document, chat: chat)
        }
    }

    @discardableResult
    func present(_ file: URL, document: MapDocument, chat: AgentChatModel) -> LocalIntakeModel? {
        guard file.isFileURL, request.kind == .local, chat.canReviewImport(self),
              document.activeChat === chat, document.engine.revision() == request.revision,
              resultRevision == nil else { return nil }
        let model = LocalIntakeModel(document: document, path: file)
        model.reviewIsCurrent = { [weak self, weak chat, weak document] in
            guard let self, let chat, let document else { return false }
            return chat.canReviewImport(self) && self.request.revision == document.engine.revision()
        }
        model.published = { [weak self, weak chat, weak document] id in
            guard let self, let chat, let document, chat.canReviewImport(self) else { return }
            self.verify(id, document: document, chat: chat)
        }
        document.presentLocalIntake(model)
        return model
    }

    /// Read only the actual published root and its descendants. Do not
    /// report requested table names or pre-import estimates as results.
    static nonisolated func read(_ root: String, engine: Engine) throws -> [Layer] {
        let all = engine.listLayers()
        guard all.contains(where: { $0.id == root }) else { return [] }
        var ids: Set<String> = [root]
        var output: [Layer] = []
        for layer in all {
            if let parent = layer.parentId, ids.contains(parent) { ids.insert(layer.id) }
            guard ids.contains(layer.id), layer.kind != "group" else { continue }
            let detail: String
            if layer.kind == "vector" {
                let table = try engine.describeLayer(layerId: layer.id)
                detail = "\(table.rowCount) rows · \(table.geometryType ?? "Check geometry in the table")"
            } else { detail = layer.kind }
            output.append(.init(id: layer.id, name: layer.name, detail: detail))
        }
        return output
    }

    private func verify(_ id: String, document: MapDocument, chat: AgentChatModel) {
        let engine = document.engine
        let revision = engine.revision()
        resultRevision = revision
        message = "Checking imported layers…"
        Task { [weak self, weak chat] in
            let read = await Task.detached { try? Self.read(id, engine: engine) }.value
            guard let self, let chat, chat.canReviewImport(self) else { return }
            guard engine.revision() == revision, let read, !read.isEmpty else {
                message = "Import finished. Check the current layers and row counts in the table."
                return
            }
            layers = read
            message = "Imported \(read.count) layer(s) · revision \(revision)"
        }
    }
}

struct AgentImportReviewView: View {
    let review: AgentImportReview
    let chat: AgentChatModel
    let document: MapDocument

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            Label("Local data", systemImage: "doc.text.magnifyingglass").font(.headline)
            if let result = review.message {
                Text(result)
                ForEach(review.layers.prefix(4)) { layer in
                    Text("\(layer.name) · \(layer.detail)").help(layer.id).textSelection(.enabled)
                }
                if review.layers.count > 4 { Text("See all imported tables in Layers.") }
            } else if review.request.revision != UInt64(clamping: document.state.revision) {
                Text("The map changed. Ask again to inspect the current layers.")
            } else {
                Text("Choose tables and confirm their coordinates, CRS and warnings before importing. Keep codes as Text.")
                Button("Choose local file…") { review.chooseFile(document: document, chat: chat) }
                    .disabled(!chat.canReviewImport(review))
            }
        }
        .font(.callout).controlSize(.small)
        .fixedSize(horizontal: false, vertical: true)
        .padding(9).background(.quaternary, in: RoundedRectangle(cornerRadius: 8))
    }
}
