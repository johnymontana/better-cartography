// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import SwiftUI

private struct KeySelection: Codable, Sendable {
    let kind: String
    let values: [String]?
}
private struct ExtractDraft: Encodable {
    let operation_id: String
    let source: String
    let name: String
    let key_column: String
    let selection: KeySelection
    let replace: String?
}
private struct ResultSummaryInfo: Decodable, Identifiable, Sendable {
    let result_id: String
    let name: String
    let source: String
    let source_key: String?
    let operation: String
    let records: UInt64
    var id: String { result_id }
}
private struct SavedExtract: Decodable, Sendable {
    struct Recipe: Decodable, Sendable {
        struct Parameters: Decodable, Sendable { let selection: KeySelection }
        let parameters: Parameters
    }
    let recipe: Recipe
}
private struct ResultPreviewInfo: Decodable, Sendable {
    struct Descriptor: Decodable, Sendable {
        struct Output: Decodable, Sendable {
            let records: UInt64
            let content_sha256: String
            let layer_id: String?
        }
        let warnings: [String]
        let outputs: [Output]
    }
    struct Delta: Decodable, Sendable {
        let added, removed, changed, unchanged: UInt64
        let examples, affected_override_keys: [String]
        let affected_label_ids: [Int64]
    }
    let result: Descriptor
    let delta: Delta
    let schema_changed, source_changed, requires_review: Bool
    let revision: UInt64
    let preview_digest: String
}
private struct EstimateInfo: Decodable, Sendable {
    struct Estimate: Decodable, Sendable { let input_rows, source_bytes: UInt64 }
    let estimate: Estimate
    let revision: UInt64
}
private struct SourceCheck: Decodable, Sendable {
    struct Status: Decodable, Sendable { let state: String; let reason: String? }
    let source: Status
    let revision: UInt64
}
private func decodeResult<T: Decodable>(_ type: T.Type, _ json: String) throws -> T {
    try JSONDecoder().decode(type, from: Data(json.utf8))
}

@MainActor @Observable
final class SpatialResultModel {
    @ObservationIgnored unowned let document: MapDocument
    @ObservationIgnored private let metadata = MetadataRequest()
    @ObservationIgnored private let worker = MetadataRequest()
    @ObservationIgnored private var prepared: PreparedExtractResult?
    @ObservationIgnored private var owner: DocumentLifecycleControl?
    @ObservationIgnored private var jobId: String?
    fileprivate private(set) var saved: [ResultSummaryInfo] = []
    fileprivate private(set) var preview: ResultPreviewInfo?
    var previewFeatureCount: UInt64? { preview?.result.outputs.first?.records }
    fileprivate private(set) var fields: [String] = []
    private(set) var message = ""
    private(set) var status = ""
    var source = ""
    var savedId = ""
    var key = ""
    var name = "Selected features"
    var selectAll = true
    var keys = ""

    init(document: MapDocument) { self.document = document }
    var busy: Bool { worker.isLoading || metadata.isLoading }
    var canRun: Bool { !busy && !document.isLocked && !source.isEmpty && fields.contains(key) && !name.isEmpty && (selectAll || !keys.isEmpty) }

    @discardableResult func reload() -> Task<Void, Never>? {
        retire()
        do {
            saved = try decodeResult([ResultSummaryInfo].self, document.engine.listAnalysisResults()).filter { $0.operation == "extract_by_key_v1" }
            let eligible = document.state.layers.filter { $0.kind == "vector" }
            if source.isEmpty {
                source = eligible.first(where: { $0.id == document.state.selectedLayerID })?.id ?? eligible.first?.id ?? ""
            }
            return chooseSaved(saved.contains { $0.id == savedId } ? savedId : "")
        } catch { message = tableErrorMessage(error); return nil }
    }
    @discardableResult func chooseSaved(_ id: String) -> Task<Void, Never>? {
        retire()
        savedId = id
        if let result = saved.first(where: { $0.id == id }) {
            source = result.source
            name = result.name
            key = result.source_key ?? ""
        }
        return loadSource()
    }
    func chooseSource(_ id: String) { retire(); source = id; key = ""; loadSource() }
    @discardableResult private func loadSource() -> Task<Void, Never>? {
        fields = []
        status = ""
        guard !source.isEmpty, document.terrainRequests.register(metadata) else { return nil }
        let engine = document.engine, id = source, result = savedId
        let history = engine.documentLifecycleControl(), revision = engine.revision()
        do {
            let control = try TerrainOperationControl()
            return metadata.start(cancelPreparation: { control.cancel() }, prepare: {
                let sourceStatus = try result.isEmpty ? nil : decodeResult(SourceCheck.self,
                    engine.analysisResultStatus(resultId: result, control: control))
                let selection = try result.isEmpty ? nil : decodeResult(SavedExtract.self,
                    engine.analysisResultDescriptor(resultId: result)).recipe.parameters.selection
                let fields: [String]
                if sourceStatus?.source.state == "unavailable" {
                    fields = []
                } else {
                    fields = try engine.extractResultKeyColumns(sourceLayer: id, control: control)
                }
                return (fields, sourceStatus, selection)
            }, apply: { [weak self] (fields, report, selection) in
                guard let self, !history.isClosed(), self.document.engine.documentLifecycleControl().sharesHistoryWith(other: history), engine.revision() == revision else { return }
                self.fields = fields
                if self.key.isEmpty {
                    let preferred = ["site_id", "source_key", "feature_id", "gnis_id", "id"]
                    self.key = preferred.lazy.compactMap { name in
                        fields.first { $0.lowercased() == name }
                    }.first ?? fields.first ?? ""
                }
                if let selection {
                    self.selectAll = selection.kind == "all"
                    self.keys = selection.values?.joined(separator: "\n") ?? ""
                }
                if let report, report.revision == revision {
                    self.status = report.source.state.capitalized + (report.source.reason.map { " · " + $0 } ?? "")
                }
            }, failure: { [weak self] error in self?.message = tableErrorMessage(error) })
        } catch { message = tableErrorMessage(error); return nil }
    }
    func invalidate() {
        if let id = jobId { _ = try? document.engine.cancelJob(jobId: id) }
        jobId = nil
        worker.cancel()
        if let prepared { try? prepared.discard() }
        prepared = nil
        preview = nil
        owner = nil
        message = ""
    }
    func retire() { metadata.cancel(); invalidate() }

    func estimate() {
        invalidate()
        guard document.terrainRequests.register(metadata) else { return }
        let engine = document.engine, id = source, field = key
        let history = engine.documentLifecycleControl()
        do {
            let control = try TerrainOperationControl()
            metadata.start(cancelPreparation: { control.cancel() }, prepare: {
                try decodeResult(EstimateInfo.self, engine.estimateExtractResult(sourceLayer: id, keyColumn: field, control: control))
            }, apply: { [weak self] report in
                guard !history.isClosed(), self?.document.engine.documentLifecycleControl().sharesHistoryWith(other: history) == true, engine.revision() == report.revision else { self?.message = "The map changed. Check the estimate again."; return }
                self?.message = "\(report.estimate.input_rows) source features · \(ByteCountFormatter.string(fromByteCount: Int64(report.estimate.source_bytes), countStyle: .file)) estimated source data"
            }, failure: { [weak self] in self?.message = tableErrorMessage($0) })
        } catch { message = tableErrorMessage(error) }
    }
    @discardableResult func run() -> Task<Void, Never>? {
        invalidate()
        guard canRun, document.terrainRequests.register(worker) else { return nil }
        do {
            let values = keys.split(separator: "\n", omittingEmptySubsequences: true).map(String.init).sorted { $0.utf8.lexicographicallyPrecedes($1.utf8) }
            let draft = ExtractDraft(operation_id: UUID().uuidString, source: source, name: name, key_column: key,
                                     selection: KeySelection(kind: selectAll ? "all" : "keys", values: selectAll ? nil : values),
                                     replace: savedId.isEmpty ? nil : savedId)
            let engine = document.engine, history = engine.documentLifecycleControl()
            try engine.setTerrainWritable(writable: !document.isLocked)
            let operation = try engine.beginExtractResult(requestJson: String(decoding: JSONEncoder().encode(draft), as: UTF8.self))
            guard let id = operation.jobId() else { message = "This request has already been applied."; return nil }
            owner = history
            jobId = id
            return worker.start(cancelPreparation: { _ = try? engine.cancelJob(jobId: id) }, prepare: {
                let prepared = try operation.prepare()
                return (prepared, try decodeResult(ResultPreviewInfo.self, prepared.previewJson()))
            }, apply: { [weak self] (prepared, report) in
                guard let self else { return }
                guard !self.document.isLocked, !history.isClosed(), engine.revision() == report.revision else {
                    try? prepared.discard(); self.invalidate(); self.message = "The map changed. Prepare a fresh preview."; return
                }
                self.prepared = prepared
                self.preview = report
            }, failure: { [weak self] error in self?.invalidate(); self?.message = tableErrorMessage(error) })
        } catch { invalidate(); message = tableErrorMessage(error); return nil }
    }
    func accept() {
        guard let prepared, let preview, let owner, !preview.requires_review, !document.isLocked else { return }
        do {
            let admission = try document.beginNativeEngineEdit(expectedHistory: owner)
            defer { admission.finish() }
            _ = try document.engine.commitExtractResultNative(admission: admission, prepared: prepared, acceptedDigest: preview.preview_digest)
            let action = savedId.isEmpty ? "Extract features" : "Refresh extracted features"
            self.prepared = nil; self.preview = nil; jobId = nil
            document.registerEngineUndo(actionName: action)
            document.changed()
            if let id = preview.result.outputs.first?.layer_id { document.state.selectedLayerIDs = [id] }
            reload()
            message = "Added the reviewed result to the map."
        } catch { invalidate(); message = tableErrorMessage(error) }
    }
}

struct SpatialResultForm: View {
    @Bindable var model: SpatialResultModel
    private func binding<T: Equatable>(_ value: Binding<T>) -> Binding<T> {
        Binding(get: { value.wrappedValue }, set: { next in
            if value.wrappedValue != next { model.invalidate(); value.wrappedValue = next }
        })
    }
    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Picker("Result", selection: Binding(get: { model.savedId }, set: { model.chooseSaved($0) })) {
                Text("New result").tag("")
                ForEach(model.saved) { Text($0.name).tag($0.id) }
            }
            Picker("Source layer", selection: Binding(get: { model.source }, set: model.chooseSource)) {
                if model.source.isEmpty { Text("Choose a vector layer").tag("") }
                else if !model.document.state.layers.contains(where: { $0.id == model.source }) {
                    Text("Removed source layer").tag(model.source)
                }
                ForEach(model.document.state.layers.filter { $0.kind == "vector" }, id: \.id) { Text($0.name).tag($0.id) }
            }.disabled(!model.savedId.isEmpty)
            Picker("Stable source identifier", selection: binding($model.key)) {
                if model.key.isEmpty { Text("Choose an attribute").tag("") }
                else if !model.fields.contains(model.key) { Text(model.key).tag(model.key) }
                ForEach(model.fields, id: \.self) { Text($0).tag($0) }
            }.disabled(!model.savedId.isEmpty)
            TextField("Result name", text: binding($model.name)).disabled(!model.savedId.isEmpty)
            Toggle("Include every source feature", isOn: binding($model.selectAll))
            if !model.selectAll {
                Text("Enter one source identifier per line, including any leading zeros.").font(.caption)
                TextEditor(text: binding($model.keys)).frame(minHeight: 65).accessibilityLabel("Selected source identifiers")
            }
            if !model.status.isEmpty { Text(model.status) }
            HStack {
                Button("Estimate") { model.estimate() }.disabled(model.busy || !model.fields.contains(model.key))
                Button("Prepare Preview") { model.run() }.disabled(!model.canRun)
                if model.busy { ProgressView().controlSize(.small); Button("Stop") { model.retire() } }
            }
            if !model.message.isEmpty { Text(model.message).textSelection(.enabled) }
            if let p = model.preview {
                Divider()
                Text("Review changes").font(.headline)
                Text("\(p.result.outputs.first?.records ?? 0) result features · \(p.delta.added) added · \(p.delta.removed) removed · \(p.delta.changed) changed · \(p.delta.unchanged) unchanged")
                if p.schema_changed { Text("The output schema changed.") }
                if !p.delta.examples.isEmpty { Text("Affected identifiers: " + p.delta.examples.joined(separator: ", ")).textSelection(.enabled) }
                ForEach(p.result.warnings, id: \.self) { Text($0) }
                if p.requires_review {
                    Text("\(p.delta.affected_label_ids.count) manual labels and \(p.delta.affected_override_keys.count) feature overrides may be affected. Keep this result and create a new one, or resolve the edits before refreshing.")
                }
                HStack {
                    Button(model.savedId.isEmpty ? "Add to Map" : "Refresh Result") { model.accept() }.disabled(p.requires_review || model.document.isLocked)
                    Button("Discard Preview") { model.invalidate() }
                }
            }
        }
    }
}
