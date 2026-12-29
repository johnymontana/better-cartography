// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import SwiftUI
import UniformTypeIdentifiers

struct CatalogRegionSource: Decodable, Sendable {
    let datasetId, title, language, publisher, edition, delivery, host, limits, terms, credit: String
    let bounds: CatalogGeographicBounds
    static func lookup(_ terms: String, in engine: Engine) throws -> Self {
        try CatalogJSON.decode(Self.self, from: engine.catalogRegion(terms: terms))
    }

    /// The sheet and the app-hosted test both take the same scoped edit path.
    @MainActor
    func addVector(to document: MapDocument, from url: URL?, control: ServiceDescribeControl) async throws -> String {
        let engine = document.engine
        let history = engine.documentLifecycleControl()
        let reviewed = try await Task.detached { [datasetId] in
            let scoped = url?.startAccessingSecurityScopedResource() == true
            defer { if scoped { url?.stopAccessingSecurityScopedResource() } }
            return try engine.prepareRegion(datasetId: datasetId, path: url?.path, control: control)
        }.value
        guard !control.isCancelled() else { throw CancellationError() }
        var layer = ""
        var failure: Error?
        let changed = document.performScopedEngineEdit("Add Regional Layer", changesSchema: true,
            expectedHistory: history, onError: { failure = $0 }) { engine, admission in
                layer = try engine.commitRegionNative(admission: admission, review: reviewed)
                return true
            }
        if let failure { throw failure }
        guard changed else { throw CancellationError() }
        document.state.selectedLayerIDs = [layer]
        return layer
    }
}

@MainActor
struct CatalogRegionSheet: View {
    @Bindable var model: CatalogSearchModel
    @Environment(\.dismiss) private var dismiss
    @State private var terms = "hydrographie Québec"
    @State private var record: CatalogRegionSource?
    @State private var failure: String?
    @State private var active: ServiceDescribeControl?
    @State private var selected: URL?
    @State private var cover = false
    private var document: MapDocument { model.document }

    private func lookup() {
        active?.cancel()
        active = nil
        failure = nil
        selected = nil
        do { record = try CatalogRegionSource.lookup(terms, in: document.engine) }
        catch { record = nil; failure = tableErrorMessage(error) }
    }

    private func choose() {
        let panel = NSOpenPanel()
        panel.title = "Choose a LINZ river centreline export"
        panel.allowedContentTypes = [UTType(filenameExtension: "geojson") ?? .json]
        panel.allowsMultipleSelection = false
        if panel.runModal() == .OK { selected = panel.url }
    }

    private func add(_ item: CatalogRegionSource) {
        guard active == nil else { return }
        let token = ServiceDescribeControl()
        let url = selected
        failure = nil
        active = token
        Task {
            defer { if active === token { active = nil } }
            do {
                _ = try await item.addVector(to: document, from: url, control: token)
                if active === token { dismiss() }
            } catch {
                if !token.isCancelled() { failure = tableErrorMessage(error) }
            }
        }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            Label("Regional sources", systemImage: "globe").font(.title2.bold())
            HStack {
                Menu("Choose a region") {
                    Button("Canada · Québec") { terms = "hydrographie Québec" }
                    Button("Switzerland") { terms = "Höhenmodell" }
                    Button("New Zealand") { terms = "LINZ" }
                    Button("Australia") { terms = "Shorelines" }
                    Button("Africa") { terms = "eau Afrique" }
                    Button("Brasil") { terms = "Cobertura" }
                }.fixedSize()
                TextField("Search in the local language", text: $terms)
            }.disabled(active != nil)
            ScrollView {
                if let row = record {
                    details(row)
                }
                if let failure { Text(failure).foregroundStyle(.red).textSelection(.enabled) }
            }
            Divider()
            HStack {
                if active != nil { ProgressView().controlSize(.small) }
                Spacer()
                Button("Cancel") { active?.cancel(); dismiss() }.keyboardShortcut(.cancelAction)
                if let row = record {
                    actions(row).disabled(document.isLocked || active != nil)
                }
            }
        }.padding(22).frame(width: 570, height: 492)
            .onAppear { lookup() }
            .onChange(of: terms) { _, _ in lookup() }
            .onDisappear { active?.cancel() }
            .sheet(isPresented: $cover) {
                if let record {
                    CatalogLocalCoverSheet(document: document, regionalID: record.datasetId)
                }
            }
    }

    private func details(_ row: CatalogRegionSource) -> some View {
        VStack(alignment: .leading, spacing: 10) {
            Text(row.title).font(.headline)
            Text("\(row.publisher) · \(row.language.uppercased())")
            Text(row.edition).font(.callout).foregroundStyle(.secondary)
            GroupBox("Distribution") {
                VStack(alignment: .leading, spacing: 6) {
                    Text(row.delivery).bold()
                    Text(row.host).font(.callout.monospaced())
                    Text(row.limits)
                }.frame(maxWidth: .infinity, alignment: .leading)
            }
            Text(row.terms).font(.subheadline.weight(.medium))
            Text(row.credit).textSelection(.enabled)
            if let selected { Text(selected.lastPathComponent).lineLimit(1) }
        }.frame(maxWidth: .infinity, alignment: .leading)
    }

    @ViewBuilder private func actions(_ row: CatalogRegionSource) -> some View {
        switch row.datasetId {
        case CatalogSwissSurvey.dataset:
            Button("Review Surveys") {
                model.reviewSavedSource(row.datasetId)
                dismiss()
            }
        case "deafrica.clear-2023", "mapbiomas.cover-11":
            Button("Review GeoTIFF…") { cover = true }
        case "linz.rivers-50327":
            Button("Choose GeoJSON…", action: choose)
            Button("Add to Map") { add(row) }.disabled(selected == nil)
        case "qc.bassins", "dea.shorelines":
            Button("Add Sample to Map") { add(row) }.buttonStyle(.borderedProminent)
        default: Text("No reviewed distribution")
        }
    }
}
