// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import Observation
import UniformTypeIdentifiers

struct DataExportDraft: Equatable {
    struct Column: Equatable, Identifiable {
        let source, type: String
        var id: String { source }
        var name: String
        var include = true
    }
    struct Layer: Equatable, Identifiable {
        let id, title: String
        let count: Int64
        var name, ids: String
        var columns: [Column]
    }
    var format = "geopackage"
    var csv = "wkt"
    var target = ""
    var discardZm = false
    var layers: [Layer] = []
    var allowsTarget: Bool { format != "geojson" && !(format == "csv" && csv == "attributes") }
    var suffix: String { format == "geopackage" ? "gpkg" : format }

    private struct Field: Encodable { let source, name: String }
    private struct Table: Encodable {
        let layerId, name: String
        let rowIds: [Int64]?
        let fields: [Field]
    }
    private struct Request: Encodable {
        let format: String
        let csv, targetCrs: String?
        let discardZm: Bool
        let layers: [Table]
    }

    func payload() throws -> String {
        let tables: [Table] = try layers.map { layer in
            let fields = layer.columns.filter(\.include).map { Field(source: $0.source, name: $0.name) }
            let raw = layer.ids.trimmingCharacters(in: .whitespacesAndNewlines)
            let parts = raw.isEmpty ? [] : raw.split(separator: ",", omittingEmptySubsequences: false)
            let ids = try parts.map { component -> Int64 in
                guard let id = Int64(String(component).trimmingCharacters(in: .whitespaces)) else {
                    throw NSError(domain: "DataExport", code: 1,
                                  userInfo: [NSLocalizedDescriptionKey: "Use comma-separated integer row IDs."])
                }
                return id
            }
            return Table(layerId: layer.id, name: layer.name, rowIds: raw.isEmpty ? nil : ids, fields: fields)
        }
        let crs = target.trimmingCharacters(in: .whitespacesAndNewlines)
        return try CatalogJSON.encodeText(Request(format: format, csv: format == "csv" ? csv : nil,
            targetCrs: allowsTarget && !crs.isEmpty ? crs : nil, discardZm: discardZm, layers: tables))
    }
}

struct DataExportReview: Decodable {
    struct Column: Decodable {
        let source, name, sourceType, outputType: String
        let nulls: Int
    }
    struct Operation: Decodable {
        let pipeline: String
        let accuracyM: Double?
    }
    struct Layer: Decodable {
        let name, layerId: String
        let sourceCrs, targetCrs: String?
        let operation: Operation?
        let rows, zRows, mRows, nullGeometry: Int
        let derived: Bool
        let fields: [Column]
        let omitted, families, warnings: [String]
    }
    let review, encoding: String
    let revision, dataRevision: UInt64
    let layers: [Layer]
    let warnings: [String]
}

@MainActor @Observable
final class DataExportModel {
    let document: MapDocument
    let request = MetadataRequest()
    @ObservationIgnored weak var host: NSViewController?
    @ObservationIgnored private var ready: DataExportJob?
    private(set) var review: DataExportReview?
    private(set) var output: URL?
    @ObservationIgnored private(set) var publication: Task<Void, Never>?
    private(set) var publishing = false
    private(set) var staging = false
    var message: String?
    var accepted = false
    var draft = DataExportDraft() {
        didSet {
            if draft != oldValue {
                ready?.cancel()
                reset()
                message = nil
            }
        }
    }

    init(document: MapDocument) { self.document = document }

    private func reset() {
        ready = nil
        review = nil
        accepted = false
    }

    @discardableResult
    func load() -> Task<Void, Never> {
        let engine = document.engine
        let state = document.state
        let selected = state.layers.filter { state.selectedLayerIDs.contains($0.id) }
        return request.start(prepare: {
            try selected.map { try engine.describeLayer(layerId: $0.id) }
        }, apply: { [self] tables in
            draft.layers = zip(selected, tables).map { source, table in
                let selectedRows = source.id == state.selectedFeatureLayerID ? state.selectedFeatureIDs.sorted() : []
                let columns = table.columns.compactMap { field -> DataExportDraft.Column? in
                    let key = field.name.lowercased()
                    guard field.name != table.geometryColumn, key != "rowid" else { return nil }
                    let name = ["fid", "oid", "_rowid_", "geom"].contains(key) ? "source_\(key)" : field.name
                    return .init(source: field.name, type: field.dataType, name: name)
                }
                return .init(id: source.id, title: source.name, count: table.rowCount, name: source.name,
                             ids: selectedRows.map { String($0) }.joined(separator: ", "), columns: columns)
            }
        }, failure: { [self] error in message = tableErrorMessage(error) })
    }

    @discardableResult
    func preview() -> Task<Void, Never>? {
        guard !request.isLoading, !publishing, !draft.layers.isEmpty else { return nil }
        reset()
        message = nil
        do {
            let basis = draft
            let job = try document.engine.prepareDataExport(requestJson: basis.payload())
            return request.start(cancelPreparation: { job.cancel() }, prepare: {
                try job.preview()
            }, apply: { [self] result in
                guard draft == basis else { job.cancel(); return }
                review = try CatalogJSON.decode(DataExportReview.self, from: result)
                ready = job
            }, failure: { [self] error in message = tableErrorMessage(error) })
        } catch {
            message = tableErrorMessage(error)
            return nil
        }
    }

    @discardableResult
    func export(to url: URL, replace: Bool) -> Task<Void, Never>? {
        guard !request.isLoading, !publishing, accepted, let job = ready, let digest = review?.review else { return nil }
        staging = true
        ready = nil
        let engine = document.engine
        return request.start(cancelPreparation: { job.cancel() }, prepare: {
            try job.stage(review: digest, path: url.path, replace: replace)
        }, apply: { [self] _ in
            // Only the issued, atomic publication is irreversible. Keep the sheet
            // open for the actual result instead of dismissing it on Stop.
            staging = false
            publishing = true
            publication = Task { [self] in
                defer { publishing = false }
                do {
                    _ = try await Task.detached(priority: .userInitiated) {
                        try engine.publishDataExport(job: job)
                    }.value
                    output = url
                    host?.dismiss(nil)
                } catch {
                    reset()
                    message = tableErrorMessage(error)
                }
            }
        }, failure: { [self] error in
            staging = false
            reset()
            message = tableErrorMessage(error)
        })
    }

    func saveAs() {
        let panel = NSSavePanel()
        panel.title = "Export Geographic Data"
        panel.message = "Replacing a file removes every previous table. Undo cannot restore the old file."
        panel.nameFieldStringValue = "Geographic Data.\(draft.suffix)"
        if let type = UTType(filenameExtension: draft.suffix) { panel.allowedContentTypes = [type] }
        guard panel.runModal() == .OK, let url = panel.url else { return }
        let exists = FileManager.default.fileExists(atPath: url.path)
        if exists {
            let alert = NSAlert()
            alert.messageText = "Replace all of \(url.lastPathComponent)?"
            alert.informativeText = "Every existing table will be removed. This cannot be undone."
            alert.addButton(withTitle: "Cancel")
            alert.addButton(withTitle: "Replace Entire File")
            guard alert.runModal() == .alertSecondButtonReturn else { return }
        }
        export(to: url, replace: exists)
    }

    func cancel() {
        guard !publishing else { return }
        request.cancel()
        ready?.cancel()
        staging = false
        reset()
    }
}
