// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoAgent
import CartoEngine
import SwiftUI
import UniformTypeIdentifiers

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
        if request.kind == .terrain {
            panel.title = "Inspect local elevation"
            panel.message = "Choose a numeric elevation GeoTIFF."
            panel.allowedContentTypes = [.tiff]
            panel.canChooseDirectories = false
        }
        panel.beginSheetModal(for: window) { [weak self, weak document, weak chat] response in
            guard let self, let document, let chat, response == .OK, let file = panel.url else { return }
            switch self.request.kind {
            case .local: self.present(file, document: document, chat: chat)
            case .terrain: self.presentTerrain(file, document: document, chat: chat)
            }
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

    @discardableResult
    func presentTerrain(_ file: URL, document: MapDocument, chat: AgentChatModel) -> GuidedTerrainReview? {
        guard file.isFileURL, request.kind == .terrain, chat.canReviewImport(self),
              document.activeChat === chat, document.engine.revision() == request.revision, resultRevision == nil,
              let presenter = document.windowForSheet?.contentViewController else { return nil }
        let model = GuidedTerrainReview(document: document, file: file)
        model.isCurrent = { [weak self, weak chat] in
            guard let self, let chat else { return false }
            return chat.canReviewImport(self)
        }
        model.published = { [weak self, weak chat, weak document] id in
            guard let self, let chat, let document, chat.canReviewImport(self) else { return }
            self.verify(id, document: document, chat: chat)
        }
        let sheet = NSHostingController(rootView: GuidedTerrainSheet(model: model))
        sheet.sizingOptions = .preferredContentSize
        model.host = sheet
        presenter.presentAsSheet(sheet)
        return model
    }

    func reuseTerrain(_ id: String, document: MapDocument, chat: AgentChatModel) {
        guard request.kind == .terrain, chat.canReviewImport(self), document.activeChat === chat,
              document.engine.revision() == request.revision, resultRevision == nil,
              document.state.layers.contains(where: { $0.id == id && $0.kind == "terrain" && $0.visible }) else { return }
        verify(id, document: document, chat: chat, reuse: true)
    }

    static nonisolated func terrainDetail(_ id: String, engine: Engine) throws -> String {
        let summary = try engine.terrainSummary(layerId: id)
        let sources = try CatalogJSON.decode(TerrainSourceConflicts.self,
            from: engine.terrainSourceConflicts(layerId: id, sourcesJson: nil))
        let facts = sources.recorded
        guard sources.layerId == id, let resolution = summary.resolutionM, resolution > 0,
              summary.diagnostics.isEmpty, summary.sourceCount > 0,
              facts.locationKinds.count == Int(summary.sourceCount),
              facts.locations.count == facts.locationKinds.count,
              zip(facts.locationKinds, facts.locations).allSatisfy({ kind, path in
                  kind == "managed" || (kind == "linked_file" && ["tif", "tiff"].contains(URL(fileURLWithPath: path).pathExtension.lowercased()))
              }) else {
            throw EngineError.Failed(message: "Check local sources and diagnostics in Terrain.")
        }
        let check = try engine.verifyTerrainSources(layerId: id, control: TerrainOperationControl())
        guard check.ready else { throw EngineError.Failed(message: "The elevation source could not be verified.") }
        let bounds = facts.extent?.map { $0.formatted(.number.precision(.fractionLength(0...5))) }.joined(separator: ", ")
        let area = bounds.map { "Source bounds " + $0 } ?? "Unknown source bounds"
        return "\(TerrainSourceText.facts(facts)) · \(resolution.formatted()) m grid. \(area). Check gaps and area before analysis."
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
            } else if layer.kind == "terrain" {
                detail = try terrainDetail(layer.id, engine: engine)
            } else { detail = layer.kind }
            output.append(.init(id: layer.id, name: layer.name, detail: detail))
        }
        return output
    }

    private func verify(_ id: String, document: MapDocument, chat: AgentChatModel, reuse: Bool = false) {
        let engine = document.engine
        let revision = engine.revision()
        resultRevision = revision
        message = "Checking imported layers…"
        Task { [weak self, weak chat] in
            let read = await Task.detached { try? Self.read(id, engine: engine) }.value
            guard let self, let chat, chat.canReviewImport(self) else { return }
            guard engine.revision() == revision, let read, !read.isEmpty else {
                message = request.kind == .terrain
                    ? "Could not verify local elevation. Check source status in Terrain. No analysis was started."
                    : "Import finished. Check the current layers and row counts in the table."
                return
            }
            layers = read
            chat.rateReview?.imported(self, document: document)
            message = reuse ? "Verified existing terrain · revision \(revision)"
                : "Imported \(read.count) layer(s) · revision \(revision)"
        }
    }
}

struct AgentImportReviewView: View {
    let review: AgentImportReview
    let chat: AgentChatModel
    let document: MapDocument

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            Label(review.request.kind == .terrain ? "Local elevation" : "Local data", systemImage: "doc.text.magnifyingglass").font(.headline)
            if let result = review.message {
                Text(result)
                ForEach(review.layers.prefix(4)) { layer in
                    Text("\(layer.name) · \(layer.detail)").help(layer.id).textSelection(.enabled)
                }
                if review.layers.count > 4 { Text("See all imported tables in Layers.") }
            } else if review.request.revision != UInt64(clamping: document.state.revision) {
                Text("The map changed. Ask again to inspect the current layers.")
            } else if review.request.kind == .terrain {
                Text("Verify prepared terrain or review the band, height units and source coverage of a local GeoTIFF.")
                ForEach(document.state.layers.filter { $0.kind == "terrain" && $0.visible }.prefix(3), id: \.id) { layer in
                    Button("Check existing \(layer.name)") { review.reuseTerrain(layer.id, document: document, chat: chat) }
                        .disabled(!chat.canReviewImport(review))
                }
                Button("Choose elevation GeoTIFF…") { review.chooseFile(document: document, chat: chat) }
                    .disabled(!chat.canReviewImport(review))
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
