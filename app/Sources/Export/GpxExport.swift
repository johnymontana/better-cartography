// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import SwiftUI
import UniformTypeIdentifiers

struct GpxDraft: Equatable {
    var kind = "track"
    var selectedOnly = false
    var name = ""
    var order = ""
    var elevation = ""
    var time = ""
    var vertices = ""
    var zMetres = false
    var extensions = "reject"

    struct Mapping: Encodable {
        var kind: String
        var rowIds: [Int64]?
        var name, order, elevation, time, vertices: String?
        var zMetres: Bool
        var extensions: String
    }

    func mapping(selected: [Int64]) throws -> String {
        func field(_ value: String) -> String? { value.isEmpty ? nil : value }
        let point = kind == "waypoint"
        return try CatalogJSON.encodeText(Mapping(
            kind: kind, rowIds: selectedOnly ? selected : nil,
            name: field(name), order: field(order),
            elevation: point && !zMetres ? field(elevation) : nil,
            time: point ? field(time) : nil,
            vertices: point || zMetres ? nil : field(vertices),
            zMetres: zMetres, extensions: extensions))
    }
}

struct GpxReview: Decodable {
    let review: String
    let features, segments, positions, elevations, timestamps, bytes: Int
    let unmapped, warnings: [String]
    let operation: Operation

    struct Operation: Decodable {
        let sourceCrs, targetCrs: String
        let accuracyM: Double?
    }
}

@MainActor @Observable
final class GpxExportModel {
    let document: MapDocument
    let layerID: String
    let selected: [Int64]
    let request = MetadataRequest()
    @ObservationIgnored weak var host: NSViewController?
    @ObservationIgnored private var ready: GpxExportJob?
    private(set) var schema: LayerSchema?
    private(set) var review: GpxReview?
    private(set) var writing = false
    private(set) var output: URL?
    private(set) var message: String?
    var draft = GpxDraft() {
        didSet {
            if draft != oldValue {
                ready?.cancel()
                ready = nil
                review = nil
                message = nil
            }
        }
    }

    init(document: MapDocument, layerID: String) {
        self.document = document
        self.layerID = layerID
        selected = document.state.selectedFeatureLayerID == layerID
            ? document.state.selectedFeatureIDs.sorted() : []
    }

    @discardableResult
    func load() -> Task<Void, Never> {
        let engine = document.engine, id = layerID
        return request.start(prepare: {
            try engine.describeLayer(layerId: id)
        }, apply: { [self] source in
            schema = source
            let fields = Set(source.columns.map(\.name))
            draft.selectedOnly = !selected.isEmpty
            draft.kind = source.geometryType == "POINT" ? "waypoint" : "track"
            if fields.contains("gpx_vertices") {
                draft.vertices = "gpx_vertices"
                if source.geometryType == "LINESTRING" { draft.kind = "route" }
            }
            if fields.contains("gpx_order") { draft.order = "gpx_order" }
            if fields.contains("name") { draft.name = "name" }
            if fields.contains("ele_m") { draft.elevation = "ele_m" }
            if fields.contains("time") { draft.time = "time" }
        }, failure: { [self] error in message = tableErrorMessage(error) })
    }

    @discardableResult
    func preview() -> Task<Void, Never>? {
        guard !request.isLoading, schema != nil else { return nil }
        ready = nil
        message = nil
        review = nil
        do {
            let basis = draft
            let job = try document.engine.prepareGpx(layerId: layerID, mappingJson: basis.mapping(selected: selected))
            return request.start(cancelPreparation: { job.cancel() }, prepare: {
                try job.preview()
            }, apply: { [self] text in
                guard draft == basis else { job.cancel(); return }
                review = try CatalogJSON.decode(GpxReview.self, from: text)
                ready = job
            }, failure: { [self] error in message = tableErrorMessage(error) })
        } catch {
            message = tableErrorMessage(error)
            return nil
        }
    }

    @discardableResult
    func export(to url: URL) -> Task<Void, Never>? {
        guard !request.isLoading, let job = ready, let digest = review?.review else { return nil }
        writing = true
        ready = nil
        let engine = document.engine
        return request.start(prepare: {
            try engine.exportGpx(job: job, review: digest, path: url.path)
        }, apply: { [self] done in
            writing = false
            if done {
                output = url
                host?.dismiss(nil)
            }
        }, failure: { [self] error in
            writing = false
            review = nil
            message = tableErrorMessage(error)
        })
    }

    func saveAs() {
        let panel = NSSavePanel()
        panel.title = "Export GPX"
        panel.message = "Choose a new file. Existing files cannot be replaced."
        panel.nameFieldStringValue = "Locations.gpx"
        if let type = UTType(filenameExtension: "gpx") { panel.allowedContentTypes = [type] }
        guard panel.runModal() == .OK, let url = panel.url else { return }
        export(to: url)
    }

    func cancel() {
        guard !writing else { return }
        request.cancel()
        ready?.cancel()
        ready = nil
        review = nil
    }
}

private struct GpxExportSheet: View {
    @Bindable var model: GpxExportModel

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text("Export GPX").font(.title2.bold()).accessibilityAddTraits(.isHeader)
            Text("GPX converts stored coordinates to WGS 84. Map displacement and styling stay in the document.")
                .font(.callout).foregroundStyle(.secondary)
            ScrollView {
                VStack(alignment: .leading, spacing: 10) {
                    if let source = model.schema {
                        Text("\(source.table) · \(source.geometryType ?? "Unknown geometry") · ^[\(source.rowCount) row](inflect: true)")
                            .font(.headline)
                        choices(source).disabled(model.request.isLoading)
                    }
                    if let report = model.review { summary(report) }
                    if let message = model.message {
                        Text(message).foregroundStyle(.red).textSelection(.enabled)
                    }
                }.frame(maxWidth: .infinity, alignment: .leading).padding(.horizontal, 4)
            }
            HStack {
                if model.request.isLoading {
                    ProgressView(model.writing ? "Saving…" : "Inspecting…").controlSize(.small)
                }
                Spacer()
                Button("Cancel") { model.cancel(); model.host?.dismiss(nil) }.keyboardShortcut(.cancelAction).disabled(model.writing)
                Button("Review") { model.preview() }.disabled(model.request.isLoading || model.schema == nil)
                Button("Export…") { model.saveAs() }.keyboardShortcut(.defaultAction)
                    .disabled(model.request.isLoading || model.review == nil)
            }
        }
        .padding(20)
        .frame(width: 560, height: max(320, min(600, (model.document.windowForSheet?.contentLayoutRect.height ?? 650) - 64)))
        .onAppear { model.load() }
        .onDisappear { model.cancel() }
        .interactiveDismissDisabled(model.writing)
    }

    private func choices(_ source: LayerSchema) -> some View {
        Form {
            if !model.selected.isEmpty {
                Toggle("Only the ^[\(model.selected.count) selected table row](inflect: true)", isOn: $model.draft.selectedOnly)
            }
            Picker("Write", selection: $model.draft.kind) {
                Text("Waypoints").tag("waypoint")
                Text("Routes").tag("route")
                Text("Tracks").tag("track")
            }.pickerStyle(.segmented)
            field("Name", $model.draft.name, source)
            field("Order", $model.draft.order, source, fallback: "Table row ID")
            Toggle("Use geometry Z as metres", isOn: $model.draft.zMetres)
            if model.draft.kind == "waypoint" {
                if !model.draft.zMetres { field("Elevation (metres)", $model.draft.elevation, source) }
                field("Time (RFC 3339)", $model.draft.time, source)
            } else if !model.draft.zMetres {
                field("Vertex metadata", $model.draft.vertices, source)
            }
            Picker("Source extensions", selection: $model.draft.extensions) {
                Text("Stop if present").tag("reject")
                Text("Omit").tag("omit")
            }
        }
    }

    private func field(_ title: String, _ value: Binding<String>, _ source: LayerSchema, fallback: String = "Omit") -> some View {
        Picker(title, selection: value) {
            Text(fallback).tag("")
            ForEach(source.columns.filter { $0.name != source.geometryColumn }, id: \.name) { field in
                Text("\(field.name) · \(field.dataType)").tag(field.name)
            }
        }
    }

    @ViewBuilder private func summary(_ report: GpxReview) -> some View {
        Divider()
        Text("^[\(report.features) feature](inflect: true) · ^[\(report.segments) segment](inflect: true) · ^[\(report.positions) position](inflect: true)").font(.headline)
        Text("^[\(report.elevations) elevation](inflect: true) · ^[\(report.timestamps) timestamp](inflect: true) · ^[\(report.bytes) byte](inflect: true)")
        Text("\(report.operation.sourceCrs) → \(report.operation.targetCrs)").textSelection(.enabled)
        if let accuracy = report.operation.accuracyM { Text("Published accuracy \(accuracy) m") }
        if !report.unmapped.isEmpty {
            Text("Omitted fields — \(report.unmapped.joined(separator: ", "))").textSelection(.enabled)
        }
        ForEach(report.warnings, id: \.self) { warning in
            Label(warning, systemImage: "exclamationmark.triangle").foregroundStyle(.secondary)
        }
    }
}

extension MapDocument {
    @IBAction func exportGPX(_ sender: Any?) {
        guard let id = state.selectedLayerID, let presenter = windowForSheet?.contentViewController else { return }
        let model = GpxExportModel(document: self, layerID: id)
        let sheet = NSHostingController(rootView: GpxExportSheet(model: model))
        sheet.sizingOptions = .preferredContentSize
        model.host = sheet
        presenter.presentAsSheet(sheet)
    }
}
