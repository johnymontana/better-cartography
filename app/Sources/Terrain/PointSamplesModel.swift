// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import Observation

struct SamplingOptions: Codable, Equatable, Sendable {
    var band: UInt32 = 1
    var method = "nearest"
    var values = "apply_scale_offset"
    var alpha = "separate"
}
struct SampleFieldsDraft: Codable, Equatable, Sendable {
    var prefix = "dem"
    var collision = "refuse"
}
struct SampleEvidence: Decodable, Sendable {
    struct Band: Decodable, Sendable { let units: String; let scale, offset: Double }
    struct Vertical: Decodable, Sendable { let name: String? }
    struct Operation: Decodable, Sendable { let pipeline: String }
    let source_sha256: String
    let raster_crs, points_crs: PreparationCRS
    let operation: Operation
    let band: Band
    let sampling: SamplingOptions
    let vertical_reference: Vertical
}
struct PointReadReport: Decodable, Sendable {
    struct Value: Decodable, Sendable { let value: Double?, reason: String? }
    let revision: UInt64
    let evidence: SampleEvidence?
    let values: [Value]
    let warnings: [String]
}
struct SampledDescriptor: Decodable, Sendable {
    struct Recipe: Decodable, Sendable {
        struct Source: Decodable, Sendable { let layer_id: String }
        struct Parameters: Decodable, Sendable { let record: Record }
        struct Record: Decodable, Sendable {
            struct Terrain: Decodable, Sendable { let source_id: String }
            struct Counts: Decodable, Sendable { let valid: UInt64; let missing: [String: UInt64] }
            let evidence: SampleEvidence, fields: SampleFieldsDraft, counts: Counts
            let terrain: Terrain?
        }
        let parameters: Parameters, sources: [Source]
    }
    let recipe: Recipe
}
private struct ReadDraft: Encodable {
    let input: PreparationInput, points_crs: PreparationCRS, sampling: SamplingOptions
    let coordinates: [[Double]]
}
private struct SamplesDraft: Encodable {
    let expected_revision: UInt64
    let operation_id, name, source, key_column: String
    let raster: PreparationInput, sampling: SamplingOptions, fields: SampleFieldsDraft
    let replace: String?
}
private func encodeSamples<T: Encodable>(_ value: T) throws -> String {
    String(decoding: try JSONEncoder().encode(value), as: UTF8.self)
}

@MainActor @Observable
final class PointSamplesModel {
    @ObservationIgnored unowned let document: MapDocument
    @ObservationIgnored private let io = MetadataRequest()
    @ObservationIgnored private var prepared: PreparedExtractResult?
    @ObservationIgnored private var owner: DocumentLifecycleControl?
    @ObservationIgnored private var job: String?
    private(set) var choices: [RasterInputChoice] = []
    private(set) var saved: [ResultSummaryInfo] = []
    private(set) var keys: [String] = []
    private(set) var savedID = ""
    private(set) var pointID = ""
    private(set) var read: PointReadReport?
    private(set) var preview: ResultPreviewInfo?
    private var savedDescriptor: SampledDescriptor?
    private var stagedDescriptor: SampledDescriptor?
    var descriptor: SampledDescriptor? { stagedDescriptor ?? savedDescriptor }
    var raster: PreparationInput?
    var key = ""
    var name = "Sampled points"
    var x = ""
    var y = ""
    var coordinateCRS = "EPSG:4326"
    var options = SamplingOptions()
    var fields = SampleFieldsDraft()
    var message = ""
    var sourceStatus = ""

    init(document: MapDocument) { self.document = document }
    var busy: Bool { io.isLoading }
    var canPrepare: Bool {
        !busy && !document.isLocked && raster != nil && !pointID.isEmpty && keys.contains(key) && !name.isEmpty
    }
    func invalidate() {
        io.cancel()
        if let job { _ = try? document.engine.cancelJob(jobId: job) }
        if let prepared { try? prepared.discard() }
        prepared = nil
        job = nil
        owner = nil
        read = nil
        preview = nil
        stagedDescriptor = nil
        message = ""
    }
    private func owns(_ captured: DocumentLifecycleControl, revision: UInt64) -> Bool {
        !captured.isClosed() && document.engine.revision() == revision
            && document.engine.documentLifecycleControl().sharesHistoryWith(other: captured)
    }
    @discardableResult func reload() -> Task<Void, Never>? {
        invalidate()
        do {
            choices = try decodeResult([RasterInputChoice].self, document.engine.rasterPreparationInputs())
            saved = try decodeResult([ResultSummaryInfo].self, document.engine.sampledPointResults())
            return choose(saved.contains { $0.id == savedID } ? savedID : "")
        } catch { message = tableErrorMessage(error); return nil }
    }
    @discardableResult func choose(_ id: String) -> Task<Void, Never>? {
        invalidate()
        savedID = id
        savedDescriptor = nil
        sourceStatus = ""
        if let entry = saved.first(where: { $0.id == id }) {
            do {
                let info = try decodeResult(SampledDescriptor.self, document.engine.analysisResultDescriptor(resultId: id))
                guard info.recipe.sources.count == 2 else { throw PreparationProblem("Missing saved point or raster source.") }
                let record = info.recipe.parameters.record
                savedDescriptor = info
                name = entry.name
                options = record.evidence.sampling
                fields = record.fields
                raster = PreparationInput(layer: info.recipe.sources[1].layer_id, terrain_source: record.terrain?.source_id)
                key = entry.source_key
                return loadKeys(entry.source)
            } catch { message = tableErrorMessage(error); return nil }
        } else {
            options = SamplingOptions()
            fields = SampleFieldsDraft()
            name = "Sampled points"
            raster = choices.first(where: { $0.input.layer == document.state.selectedLayerID })?.input ?? choices.first?.input
            let vectors = document.state.layers.filter { $0.kind == "vector" }
            key = ""
            return loadKeys(vectors.first(where: { $0.id == document.state.selectedLayerID })?.id ?? vectors.first?.id ?? "")
        }
    }
    @discardableResult func loadKeys(_ id: String) -> Task<Void, Never>? {
        invalidate()
        pointID = id
        keys = []
        guard !id.isEmpty, document.terrainRequests.register(io) else { return nil }
        let engine = document.engine, history = engine.documentLifecycleControl(), revision = engine.revision(), saved = savedID
        do {
            let control = try TerrainOperationControl()
            return io.start(cancelPreparation: { control.cancel() }, prepare: {
                let state = try saved.isEmpty ? nil : decodeResult(SourceCheck.self, engine.analysisResultStatus(resultId: saved, control: control))
                let names = try state?.source.state == "unavailable" ? [] : engine.extractResultKeyColumns(sourceLayer: id, control: control)
                return (names, state)
            }, apply: { [weak self] names, state in
                guard let self, self.owns(history, revision: revision) else { return }
                self.keys = names
                if saved.isEmpty && !names.contains(self.key) {
                    self.key = ["site_id", "source_key", "feature_id", "gnis_id", "id"].lazy
                        .compactMap { preferred in names.first { $0.lowercased() == preferred } }.first ?? names.first ?? ""
                }
                self.sourceStatus = state.map { $0.source.state.capitalized + ($0.source.reason.map { " · " + $0 } ?? "") } ?? ""
            }, failure: { [weak self] in self?.message = tableErrorMessage($0) })
        } catch { message = tableErrorMessage(error); return nil }
    }
    @discardableResult func inspect() -> Task<Void, Never>? {
        invalidate()
        guard let raster, let east = Double(x), let north = Double(y), east.isFinite, north.isFinite,
              !coordinateCRS.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else {
            message = "Enter two finite coordinates and their horizontal CRS."
            return nil
        }
        guard document.terrainRequests.register(io) else { return nil }
        let engine = document.engine, history = engine.documentLifecycleControl()
        do {
            let control = try TerrainOperationControl()
            let json = try encodeSamples(ReadDraft(input: raster, points_crs: PreparationCRS(coordinateCRS),
                                                   sampling: options, coordinates: [[east, north]]))
            return io.start(cancelPreparation: { control.cancel() }, prepare: {
                try decodeResult(PointReadReport.self, engine.inspectRasterAtPoints(requestJson: json, control: control))
            }, apply: { [weak self] report in
                guard let self else { return }
                guard self.owns(history, revision: report.revision) else { self.message = "The map changed. Inspect the point again."; return }
                self.read = report
            }, failure: { [weak self] in self?.message = tableErrorMessage($0) })
        } catch { message = tableErrorMessage(error); return nil }
    }
    @discardableResult func run() -> Task<Void, Never>? {
        guard canPrepare, let raster else { return nil }
        invalidate()
        guard document.terrainRequests.register(io) else { return nil }
        let engine = document.engine, history = engine.documentLifecycleControl()
        do {
            try engine.setTerrainWritable(writable: !document.isLocked)
            let draft = SamplesDraft(expected_revision: engine.revision(), operation_id: UUID().uuidString,
                                     name: name, source: pointID, key_column: key, raster: raster,
                                     sampling: options, fields: fields, replace: savedID.isEmpty ? nil : savedID)
            let operation = try engine.beginPointSamples(requestJson: encodeSamples(draft))
            guard let id = operation.jobId() else { throw PreparationProblem("This request was already applied.") }
            owner = history
            job = id
            return io.start(cancelPreparation: { _ = try? engine.cancelJob(jobId: id) }, prepare: {
                let value = try operation.prepare()
                let json = value.previewJson()
                struct Detail: Decodable { let result: SampledDescriptor }
                return (value, try decodeResult(ResultPreviewInfo.self, json), try decodeResult(Detail.self, json).result)
            }, apply: { [weak self] prepared, report, descriptor in
                guard let self else { return }
                guard self.owns(history, revision: report.revision), !self.document.isLocked else {
                    try? prepared.discard(); self.invalidate(); self.message = "The map changed. Prepare a new preview."
                    return
                }
                self.prepared = prepared
                self.preview = report
                self.stagedDescriptor = descriptor
            }, failure: { [weak self] in self?.invalidate(); self?.message = tableErrorMessage($0) })
        } catch { invalidate(); message = tableErrorMessage(error); return nil }
    }
    func accept() {
        guard let prepared, let preview, let owner, !document.isLocked, !preview.requires_review else { return }
        do {
            let admission = try document.beginNativeEngineEdit(expectedHistory: owner)
            defer { admission.finish() }
            _ = try document.engine.commitExtractResultNative(admission: admission, prepared: prepared, acceptedDigest: preview.preview_digest)
            self.prepared = nil
            job = nil
            document.registerEngineUndo(actionName: savedID.isEmpty ? "Sample raster at points" : "Refresh sampled points")
            document.changed()
            if let id = preview.result.outputs.first?.layer_id { document.state.selectedLayerIDs = [id]; savedID = id }
            reload()
            message = "Added sampled attributes to the map."
        } catch { invalidate(); message = tableErrorMessage(error) }
    }
}
