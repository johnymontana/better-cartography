// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import SwiftUI

/// Local-only subset of Import Terrain. Inspect the selected file with
/// the native TIFF reader before asking the terrain reader for a band.
/// Only a reviewed, bounded managed copy can cross Add to Map.
@MainActor @Observable
final class GuidedTerrainReview {
    struct Inspection: Sendable {
        let digest: String
        let units: String
        let info: TerrainSourceInfoSpec
        var ready: Bool {
            info.verticalUnit != .unknown && info.horizontalCrs != nil && info.width != nil && info.height != nil
        }
    }

    let document: MapDocument
    let file: URL
    let request = MetadataRequest()
    let revision: UInt64
    let owner: DocumentLifecycleControl
    var band = "1" { didSet { clear() } }
    var unit = "detected" { didSet { clear() } }
    var sourceCRS = "" { didSet { clear() } }
    var processingCRS = "" { didSet { discard() } }
    var resolution = "" { didSet { discard() } }
    var confirmed = false
    private(set) var inspection: Inspection?
    private(set) var prepared: PreparedTerrainImport?
    private(set) var problem: String?
    @ObservationIgnored weak var host: NSViewController?
    @ObservationIgnored var isCurrent: () -> Bool = { true }
    @ObservationIgnored var published: ((String) -> Void)?
    @ObservationIgnored private var jobID: String?

    init(document: MapDocument, file: URL) {
        self.document = document
        self.file = file
        revision = document.engine.revision()
        owner = document.engine.documentLifecycleControl()
    }

    private var source: TerrainSourceSpec? {
        guard file.isFileURL, ["tif", "tiff"].contains(file.pathExtension.lowercased()),
              let band = UInt32(band), band > 0 else { return nil }
        let vertical: TerrainUnitSpec? = switch unit {
        case "metres": .metres
        case "feet": .internationalFeet
        case "survey": .usSurveyFeet
        default: nil
        }
        let crs = sourceCRS.trimmingCharacters(in: .whitespacesAndNewlines)
        return .init(location: .linkedFile(path: file.path), band: band,
                     assumeHorizontalCrs: crs.isEmpty ? nil : crs, assumeVerticalUnit: vertical, attribution: "")
    }

    var canPrepare: Bool {
        guard inspection?.ready == true, confirmed, !request.isLoading, prepared == nil,
              !processingCRS.isEmpty, let metres = Double(resolution), metres.isFinite, metres > 0 else { return false }
        return true
    }

    private var current: Bool {
        !document.terrainRequests.isClosed && !document.isLocked && document.engine.revision() == revision &&
            owner.incarnationId() == document.engine.documentLifecycleControl().incarnationId() && isCurrent()
    }

    func discard() {
        if let jobID { _ = try? document.engine.cancelJob(jobId: jobID) }
        jobID = nil
        request.cancel()
        prepared = nil
        problem = nil
    }

    func clear() {
        discard()
        inspection = nil
        confirmed = false
    }

    @discardableResult func inspect() -> Task<Void, Never>? {
        clear()
        guard current, let source, document.terrainRequests.register(request) else {
            problem = "Choose a local GeoTIFF, a valid band and a writable map."
            return nil
        }
        do {
            let engine = document.engine
            let control = try TerrainOperationControl()
            let local = engine.localInspector(path: file.path)
            return request.start(cancelPreparation: { local.cancel(); control.cancel() }, prepare: {
                let report = try CatalogJSON.decode(LocalInspection.self, from: local.inspect())
                guard report.layers.count == 1, let layer = report.layers.first, layer.driver == "GTiff" else {
                    throw EngineError.Failed(message: "Use a numeric GeoTIFF. Review other formats in Import Terrain.")
                }
                let info = try engine.inspectTerrainSource(source: source, control: control)
                return Inspection(digest: report.digest, units: layer.units ?? "unknown", info: info)
            }, apply: { [self] result in
                guard current else { throw AgentMapBrief.BriefError.changed }
                inspection = result
            }, failure: { [self] in problem = CatalogText.message($0) })
        } catch { problem = CatalogText.message(error); return nil }
    }

    @discardableResult func prepare() -> Task<Void, Never>? {
        guard current, canPrepare, let source, let inspection, let metres = Double(resolution),
              document.terrainRequests.register(request) else { return nil }
        do {
            let engine = document.engine
            let control = try TerrainOperationControl()
            let local = engine.localInspector(path: file.path)
            let admission = try document.beginNativeEngineEdit(expectedHistory: owner)
            try engine.setTerrainWritable(writable: !document.isLocked)
            let options = TerrainImportOptions(sources: [source], copyIntoMap: true,
                processingCrs: processingCRS, resolutionM: metres, mapScaleDenominator: 25000, parentId: nil)
            let operation = try engine.beginTerrainImport(options: options, control: control)
            let job = operation.jobId()
            jobID = job
            problem = nil
            return request.start(nativeAdmission: admission, cancelPreparation: {
                local.cancel(); control.cancel()
                _ = try? engine.cancelJob(jobId: job)
            }, prepare: {
                let result = try operation.prepare()
                let report = try CatalogJSON.decode(LocalInspection.self, from: local.inspect())
                guard report.digest == inspection.digest else {
                    throw EngineError.Failed(message: "The elevation file changed. Inspect it again.")
                }
                let grid = result.summary()
                guard let width = grid.width, let height = grid.height, width > 0, height > 0,
                      width <= 64_000_000 / height, grid.resolutionM == metres else {
                    throw EngineError.Failed(message: "Choose larger cells for a grid of at most 64 million cells.")
                }
                return result
            }, apply: { [self] result in
                guard current else { throw AgentMapBrief.BriefError.changed }
                prepared = result
            }, failure: { [self] in discard(); problem = CatalogText.message($0) })
        } catch { problem = CatalogText.message(error); return nil }
    }

    @discardableResult func add() -> Task<Void, Never>? {
        guard let prepared, let inspection, confirmed, !request.isLoading, current,
              document.terrainRequests.register(request) else { return nil }
        let local = document.engine.localInspector(path: file.path)
        return request.start(cancelPreparation: { local.cancel() }, prepare: {
            let report = try CatalogJSON.decode(LocalInspection.self, from: local.inspect())
            guard report.digest == inspection.digest else {
                throw EngineError.Failed(message: "The elevation file changed. Inspect it again.")
            }
        }, apply: { [self] _ in
            guard current, self.prepared === prepared else { throw AgentMapBrief.BriefError.changed }
            let name = file.deletingPathExtension().lastPathComponent
            var layer: String?
            let changed = document.performScopedEngineEdit("Import elevation", expectedHistory: owner,
                onError: { [self] in problem = CatalogText.message($0) }) { engine, _ in
                    layer = try engine.commitPreparedTerrain(prepared: prepared, name: name).id
                    return true
                }
            self.prepared = nil
            jobID = nil
            guard changed, let layer else { return }
            document.state.selectedLayerIDs = [layer]
            published?(layer)
            host?.dismiss(nil)
        }, failure: { [self] in discard(); problem = CatalogText.message($0) })
    }
}

struct GuidedTerrainSheet: View {
    @Bindable var model: GuidedTerrainReview

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text("Prepare local elevation").font(.title2.bold())
            Text(model.file.lastPathComponent).font(.headline)
            Form {
                TextField("Elevation band", text: $model.band)
                TextField("Missing source CRS", text: $model.sourceCRS, prompt: Text("Use detected CRS"))
                Picker("Height units", selection: $model.unit) {
                    Text("Use detected units").tag("detected")
                    Text("Metres").tag("metres")
                    Text("International feet").tag("feet")
                    Text("US survey feet").tag("survey")
                }
            }.disabled(model.request.isLoading)
            if let inspection = model.inspection {
                let info = inspection.info
                Text("\(info.driver) · \(info.width ?? 0) × \(info.height ?? 0) · band \(info.band)")
                Text(info.horizontalCrs ?? "Source CRS unknown")
                    .lineLimit(2).textSelection(.enabled).help(info.horizontalCrs ?? "Source CRS unknown")
                Text("Horizontal units · \(inspection.units)")
                Text("Heights in \(unit(info.verticalUnit)) · scale \(info.scale.formatted()) · offset \(info.offset.formatted()) · nodata \(info.nodata)")
                ForEach(info.warnings, id: \.self) { Text($0).font(.caption) }
                if !inspection.ready {
                    Text("Confirm the missing CRS or height units from the source and inspect again.")
                }
                Form {
                    TextField("Metric processing CRS", text: $model.processingCRS)
                    TextField("Cell size in metres", text: $model.resolution)
                    Toggle("I confirmed this band contains elevations and reviewed its units and gaps.", isOn: $model.confirmed)
                }.disabled(!inspection.ready || model.request.isLoading)
            }
            Text("Prepare a managed copy for the full source extent at 1:25,000. Use a local projected CRS suitable for that area. Check coverage before analysis. Offline use also needs the local PROJ resources.")
                .font(.callout).foregroundStyle(.secondary)
            if let grid = model.prepared?.summary() {
                Text("Ready · \(grid.width ?? 0) × \(grid.height ?? 0) cells · \((grid.resolutionM ?? 0).formatted()) m")
                ForEach(grid.diagnostics, id: \.self) { Text($0).font(.caption) }
            }
            if let problem = model.problem { Text(problem).foregroundStyle(.red).textSelection(.enabled) }
            HStack {
                if model.request.isLoading { ProgressView().controlSize(.small) }
                Spacer()
                Button("Cancel") { model.clear(); model.host?.dismiss(nil) }.keyboardShortcut(.cancelAction)
                Button("Inspect") { model.inspect() }.disabled(model.request.isLoading)
                Button("Prepare") { model.prepare() }.disabled(!model.canPrepare)
                Button("Add to Map") { model.add() }.disabled(model.prepared == nil || !model.confirmed || model.request.isLoading)
            }
        }.padding(22).frame(width: 580).fixedSize(horizontal: false, vertical: true)
        .onAppear { model.inspect() }
        .onDisappear { model.clear() }
    }

    private func unit(_ value: TerrainUnitSpec) -> String {
        switch value {
        case .metres: "metres"
        case .internationalFeet: "international feet"
        case .usSurveyFeet: "US survey feet"
        case .unknown: "unknown units"
        }
    }
}
