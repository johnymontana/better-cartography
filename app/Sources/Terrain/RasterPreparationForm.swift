// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import SwiftUI
import UniformTypeIdentifiers

struct RasterInputChoice: Decodable, Identifiable, Sendable {
    let input: PreparationInput, name: String
    var id: PreparationInput { input }
}
private struct SavedGrid: Decodable, Identifiable, Sendable {
    let result_id, name, source: String
    var id: String { result_id }
}
private struct BandMetadata: Decodable, Sendable {
    let source_band: UInt32, data_type, units, description, mask: String
    let scale, offset: Double
    let nodata: PreparationSpec.Missing?
    let omitted_metadata: [String]
    var missingLabel: String {
        guard let nodata else { return "none declared" }
        return nodata.value.map { String($0) } ?? "NaN"
    }
}
private struct SourceReport: Decodable, Sendable {
    struct Band: Decodable, Sendable { let band: BandMetadata?; let reason: String? }
    struct Header: Decodable, Sendable { let size: [Int], affine: [Double], crs: PreparationCRS, bands: [Band] }
    let revision: UInt64, header: Header
}
private struct GridEstimate: Decodable, Sendable {
    struct Info: Decodable, Sendable {
        struct Layout: Decodable, Sendable { let size: [UInt32] }
        let grid: Layout, staging_bytes: UInt64
    }
    let revision: UInt64, info: Info
}
private struct GridDescriptor: Decodable, Sendable {
    struct Terrain: Decodable, Sendable { let source_id: String }
    struct Sample: Decodable, Sendable {
        let valid, missing, rounded: UInt64
        let max_rounding_error: Double
        let stored_range: [Double]?
    }
    struct Record: Decodable, Sendable {
        let spec: PreparationSpec, input: GridEstimate.Info, samples: [Sample], terrain: Terrain?
    }
    struct Recipe: Decodable, Sendable {
        struct Source: Decodable, Sendable { let layer_id, content_sha256: String }
        struct Params: Decodable, Sendable { let record: Record }
        let parameters: Params, sources: [Source]
    }
    struct Output: Decodable, Sendable { let layer_id: String?, content_sha256: String }
    let recipe: Recipe, outputs: [Output], warnings: [String]
}
private struct GridPreview: Decodable, Sendable {
    let result: GridDescriptor, revision: UInt64, preview_digest: String, source_changed, grid_changed: Bool
}
private struct RasterRequest: Encodable {
    let name: String, operation_id: String, input: PreparationInput
    let expected_revision: UInt64, spec: PreparationSpec, replace: String?
}
private struct Check: Decodable, Sendable {
    struct State: Decodable, Sendable { let state: String, reason: String? }
    let source: State, revision: UInt64
}
private struct Exported: Decodable, Sendable { let state: String, bytes: UInt64?, sha256: String? }
private func decode<T: Decodable>(_ type: T.Type, _ text: String) throws -> T {
    try JSONDecoder().decode(type, from: Data(text.utf8))
}
private func encode<T: Encodable>(_ value: T) throws -> String {
    try String(decoding: JSONEncoder().encode(value), as: UTF8.self)
}

@MainActor @Observable
final class RasterPreparationModel {
    @ObservationIgnored unowned let document: MapDocument
    @ObservationIgnored private let io = MetadataRequest()
    @ObservationIgnored private var prepared: PreparedAnalysisRaster?
    @ObservationIgnored private var owner: DocumentLifecycleControl?
    private(set) var jobId: String?
    fileprivate(set) var draft = PreparationDraft()
    func editDraft(_ next: PreparationDraft) { if next != draft { invalidate(); draft = next } }
    func editName(_ next: String) { if next != name { invalidate(); name = next } }
    var name = "Prepared raster"
    fileprivate private(set) var choices: [RasterInputChoice] = []
    fileprivate private(set) var saved: [SavedGrid] = []
    fileprivate private(set) var header: SourceReport?
    fileprivate private(set) var preview: GridPreview?
    private(set) var selected: PreparationInput?
    private(set) var savedId = ""
    private(set) var message = ""
    private(set) var status = ""
    private var revision: UInt64?
    init(document: MapDocument) { self.document = document }
    var busy: Bool { io.isLoading }
    var hasPreview: Bool { preview != nil }
    private func owns(_ control: DocumentLifecycleControl) -> Bool {
        !control.isClosed() && control.incarnationId() == document.engine.documentLifecycleControl().incarnationId()
    }
    var canRun: Bool { !busy && !document.isLocked && selected != nil && revision != nil && !name.isEmpty }
    func invalidate() {
        io.cancel()
        if let jobId { _ = try? document.engine.cancelJob(jobId: jobId) }
        if let prepared { try? prepared.discard() }
        jobId = nil; prepared = nil; preview = nil; owner = nil; message = ""
    }
    func reload() {
        invalidate()
        do {
            choices = try decode([RasterInputChoice].self, document.engine.rasterPreparationInputs())
            saved = try decode([SavedGrid].self, document.engine.preparedRasterResults())
            chooseResult(saved.contains { $0.id == savedId } ? savedId : "")
        } catch { message = tableErrorMessage(error) }
    }
    func chooseResult(_ id: String) {
        invalidate(); savedId = id; header = nil; revision = nil; status = ""
        if let entry = saved.first(where: { $0.id == id }) {
            do {
                let detail = try decode(GridDescriptor.self, document.engine.analysisResultDescriptor(resultId: id))
                let record = detail.recipe.parameters.record
                name = entry.name; draft.load(record.spec)
                let input = PreparationInput(layer: entry.source, terrain_source: record.terrain?.source_id)
                loadSource(input, resetGrid: false)
            } catch { message = tableErrorMessage(error) }
        } else {
            name = "Prepared raster"
            let current = document.state.selectedLayerID
            loadSource(choices.first(where: { $0.input.layer == current })?.input ?? choices.first?.input, resetGrid: true)
        }
    }
    func loadSource(_ input: PreparationInput?, resetGrid: Bool) {
        invalidate(); selected = input; header = nil; revision = nil
        if resetGrid { draft = PreparationDraft() }
        guard let input, document.terrainRequests.register(io) else { return }
        let engine = document.engine, saved = savedId, history = document.engine.documentLifecycleControl()
        do {
            let control = try TerrainOperationControl(), arguments = try encode(input)
            io.start(cancelPreparation: { control.cancel() }, prepare: {
                let state = try saved.isEmpty ? nil : decode(Check.self, engine.analysisResultStatus(resultId: saved, control: control))
                let source = try state?.source.state == "unavailable" ? nil : decode(SourceReport.self,
                    engine.inspectPreparationSource(inputJson: arguments, control: control))
                return (source, state)
            }, apply: { [weak self] source, check in
                guard let self else { return }
                let inspected = source?.revision ?? check?.revision
                guard self.owns(history), inspected == engine.revision() else { self.message = "The map changed. Inspect the source again."; return }
                self.header = source; self.revision = inspected
                self.status = check.map { $0.source.state.capitalized + ($0.source.reason.map { " · " + $0 } ?? "") } ?? ""
                if resetGrid, let h = source?.header {
                    self.draft.crs = h.crs.text
                    let g = h.affine
                    if g.count == 6, h.size.count == 2, g[1] > 0, g[5] < 0, g[2] == 0, g[4] == 0 {
                        self.draft.origin = PreparationDraft.join([g[0], g[3]])
                        self.draft.resolution = PreparationDraft.join([g[1], -g[5]])
                        self.draft.extent = PreparationDraft.join([g[0], g[3] + Double(h.size[1]) * g[5],
                                                                  g[0] + Double(h.size[0]) * g[1], g[3]])
                    } else { self.message = "Choose the north-up target grid for this rotated source." }
                }
            }, failure: { [weak self] in self?.message = tableErrorMessage($0) })
        } catch { message = tableErrorMessage(error) }
    }
    func estimate() {
        invalidate()
        guard let selected, document.terrainRequests.register(io) else { return }
        do {
            let c = try TerrainOperationControl(), engine = document.engine, history = document.engine.documentLifecycleControl()
            let input = try encode(selected), spec = try encode(draft.spec())
            io.start(cancelPreparation: { c.cancel() }, prepare: {
                try decode(GridEstimate.self, engine.estimateRasterPreparation(inputJson: input, specJson: spec, control: c))
            }, apply: { [weak self] report in
                guard let self else { return }
                guard self.owns(history), report.revision == engine.revision() else { self.message = "The map changed. Estimate again."; return }
                self.revision = report.revision
                self.message = Self.space(report.info)
            }, failure: { [weak self] in self?.message = tableErrorMessage($0) })
        } catch { message = tableErrorMessage(error) }
    }
    fileprivate static func space(_ info: GridEstimate.Info) -> String {
        let dims = info.grid.size.map(String.init).joined(separator: " × ")
        return "\(dims) cells · up to \(ByteCountFormatter.string(fromByteCount: Int64(clamping: info.staging_bytes), countStyle: .file)) of temporary storage"
    }
    func run() {
        invalidate()
        guard canRun, let selected, let revision, document.terrainRequests.register(io) else { return }
        let engine = document.engine
        do {
            let request = try RasterRequest(name: name, operation_id: UUID().uuidString, input: selected,
                expected_revision: revision, spec: draft.spec(), replace: savedId.isEmpty ? nil : savedId)
            let history = engine.documentLifecycleControl()
            try engine.setTerrainWritable(writable: !document.isLocked)
            let op = try engine.beginPrepareRaster(requestJson: encode(request))
            guard let id = op.jobId() else { message = "This request already published a result."; return }
            jobId = id; owner = history
            io.start(cancelPreparation: { _ = try? engine.cancelJob(jobId: id) }, prepare: {
                let p = try op.prepare(); return (p, try decode(GridPreview.self, p.previewJson()))
            }, apply: { [weak self] p, r in
                guard let self else { return }
                guard r.revision == engine.revision(), !self.document.isLocked, self.owns(history) else {
                    try? p.discard(); self.invalidate(); self.message = "The map changed. Prepare a new preview."; return
                }
                self.prepared = p; self.preview = r
            }, failure: { [weak self] in self?.invalidate(); self?.message = tableErrorMessage($0) })
        } catch { message = tableErrorMessage(error) }
    }
    func accept() {
        guard let prepared, let preview, let owner, !document.isLocked else { return }
        do {
            let a = try document.beginNativeEngineEdit(expectedHistory: owner)
            defer { a.finish() }
            let receipt = try document.engine.commitPreparedRasterNative(admission: a, prepared: prepared, acceptedDigest: preview.preview_digest)
            self.prepared = nil; self.preview = nil; jobId = nil
            document.registerEngineUndo(actionName: savedId.isEmpty ? "Prepare Raster" : "Refresh Prepared Raster")
            document.changed()
            if let id = preview.result.outputs.first?.layer_id { document.state.selectedLayerIDs = [id] }
            struct Receipt: Decodable { let result_id: String }
            let id = try decode(Receipt.self, receipt).result_id
            saved = try decode([SavedGrid].self, document.engine.preparedRasterResults())
            chooseResult(id)
        } catch { invalidate(); message = tableErrorMessage(error) }
    }
    func export() {
        guard !savedId.isEmpty, !busy else { return }
        let panel = NSSavePanel()
        panel.allowedContentTypes = [.tiff]; panel.nameFieldStringValue = name + ".tif"
        let engine = document.engine, id = savedId, rev = engine.revision(), history = engine.documentLifecycleControl()
        guard panel.runModal() == .OK, let url = panel.url, !history.isClosed(),
              history.sharesHistoryWith(other: engine.documentLifecycleControl()), document.terrainRequests.register(io) else { return }
        do {
            let control = try TerrainOperationControl()
            io.start(cancelPreparation: { control.cancel() }, prepare: {
                try decode(Exported.self, engine.exportPreparedRaster(resultId: id, expectedRevision: rev, path: url.path,
                    control: control, idempotencyKey: UUID().uuidString))
            }, apply: { [weak self] receipt in
                self?.message = receipt.state == "published" ? "Exported \(receipt.bytes ?? 0) bytes to \(url.path)." : "Inspect the earlier export job."
            }, failure: { [weak self] in self?.message = tableErrorMessage($0) })
        } catch { message = tableErrorMessage(error) }
    }
}

struct RasterPreparationForm: View {
    @Bindable var model: RasterPreparationModel
    private func entry<T>(_ key: WritableKeyPath<PreparationDraft,T>) -> Binding<T> {
        Binding(get: { model.draft[keyPath: key] }, set: { next in
            var draft = model.draft; draft[keyPath: key] = next; model.editDraft(draft)
        })
    }
    private func field(_ title: String, _ value: Binding<String>) -> some View {
        LabeledContent(title) { TextField(title, text: value).frame(minWidth: 180).accessibilityLabel(title) }
    }
    private func choices(_ title: String, _ items: [(String, String)], _ selection: Binding<String>) -> some View {
        Picker(title, selection: selection) {
            ForEach(items.indices, id: \.self) { i in Text(items[i].0).tag(items[i].1) }
        }
    }
    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Picker("Saved raster", selection: Binding(get: { model.savedId }, set: model.chooseResult)) {
                Text("New result").tag("")
                ForEach(model.saved) { Text($0.name).tag($0.id) }
            }
            if !model.savedId.isEmpty {
                Button("Export GeoTIFF…") { model.export() }.disabled(model.busy)
                if !model.status.isEmpty { Text("Source status · \(model.status)") }
            }
            Picker("Source raster or terrain tile", selection: Binding(get: { model.selected }, set: { model.loadSource($0, resetGrid: true) })) {
                Text("Choose a local raster").tag(nil as PreparationInput?)
                if let selected = model.selected, !model.choices.contains(where: { $0.input == selected }) {
                    Text("Source unavailable").tag(Optional(selected))
                }
                ForEach(model.choices) { Text($0.name).tag(Optional($0.input)) }
            }.disabled(!model.savedId.isEmpty)
            if let h = model.header?.header {
                Text("Input · \(h.size.map(String.init).joined(separator: " × ")) cells · \(h.crs.text)").font(.caption).textSelection(.enabled)
                ForEach(h.bands.indices, id: \.self) { n in
                    if let b = h.bands[n].band {
                        Text("Band \(b.source_band) · \(b.data_type) \(b.units) · scale \(b.scale), offset \(b.offset) · \(b.mask) mask")
                            .font(.caption)
                        Text("Source nodata · \(b.missingLabel)").font(.caption)
                        if !b.omitted_metadata.isEmpty {
                            Text("Auxiliary metadata omitted · " + b.omitted_metadata.joined(separator: ", ")).font(.caption)
                        }
                    } else if let problem = h.bands[n].reason { Text(problem).font(.caption) }
                }
            }
            GroupBox("Target grid") {
                VStack(alignment: .leading) {
                    field("Target CRS", entry(\.crs))
                    field("Grid origin (x, y)", entry(\.origin))
                    field("Cell size (width, height)", entry(\.resolution))
                    field("Extent (west, south, east, north)", entry(\.extent))
                    Text("Enter outer cell edges in target CRS units. Positive cell sizes define a north-up grid.").font(.caption)
                    field("Polygon mask (optional WKT)", entry(\.polygon))
                    Text("Use target CRS coordinates. A cell is included when its centre lies inside the polygon.").font(.caption)
                }.padding(3)
            }
            GroupBox("Samples") {
                VStack(alignment: .leading) {
                    field("Bands in output order", entry(\.bands))
                    choices("Data meaning", [("Continuous", "continuous"), ("Categorical", "categorical")], entry(\.meaning))
                    choices("Resampling", [("Choose (categorical defaults to nearest)", ""), ("Nearest neighbour", "nearest"), ("Bilinear", "bilinear")], entry(\.sampling))
                    choices("Output type", ["uint8", "int16", "uint16", "int32", "uint32", "float32", "float64"].map { ($0, $0) }, entry(\.type))
                    field("Output nodata", entry(\.missing))
                    choices("Values", [("Keep raw samples and scale metadata", "preserve_raw"), ("Apply scale and offset to samples", "apply_scale_offset")], entry(\.values))
                    choices("Source alpha", [("Separate from sample validity", "separate"), ("Use alpha as coverage", "coverage")], entry(\.alpha))
                    Toggle("Allow and report rounding", isOn: entry(\.allowRounding))
                }.padding(3)
            }
            field("Result name", Binding(get: { model.name }, set: model.editName)).disabled(!model.savedId.isEmpty)
            HStack {
                Button("Estimate") { model.estimate() }.disabled(model.busy || model.selected == nil)
                Button("Prepare Preview") { model.run() }.disabled(!model.canRun)
                if model.busy { Button("Stop") { model.invalidate() } }
            }
            if model.busy {
                TimelineView(.periodic(from: .now, by: 0.5)) { _ in
                    if let p = model.jobId.flatMap({ model.document.engine.jobRecord(jobId: $0)?.progress }),
                       let total = p.total, total > 0 {
                        ProgressView(p.stage, value: Double(p.done), total: Double(total))
                    } else { ProgressView().controlSize(.small) }
                }
            }
            if !model.message.isEmpty { Text(model.message).textSelection(.enabled) }
        }
    }
}

struct RasterPreparationReview: View {
    @Bindable var model: RasterPreparationModel
    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            if let p = model.preview {
                let record = p.result.recipe.parameters.record
                Text("Review prepared grid").font(.headline)
                Text(RasterPreparationModel.space(record.input)).font(.caption)
                ForEach(record.samples.indices, id: \.self) { n in
                    let sample = record.samples[n]
                    VStack(alignment: .leading) {
                        Text("Band \(n + 1) · \(sample.valid) valid cells · \(sample.missing) missing")
                        if let range = sample.stored_range { Text("Stored range · " + PreparationDraft.join(range)).font(.caption) }
                    }
                }
                if p.source_changed { Text("The input snapshot changed since the saved run.") }
                if p.grid_changed { Text("The target grid changed since the saved run.") }
                ForEach(p.result.warnings.indices, id: \.self) { Text(p.result.warnings[$0]) }
                HStack {
                    Button(model.savedId.isEmpty ? "Add to Map" : "Refresh Prepared Raster") { model.accept() }.disabled(model.document.isLocked)
                    Button("Discard Preview") { model.invalidate() }
                }
            } else {
                Text(model.status.isEmpty ? "Prepare a preview to review the grid and check how many cells contain data." : "Saved raster · " + model.status)
            }
        }
    }
}
