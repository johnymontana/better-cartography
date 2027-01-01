// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import Observation
import Synchronization

struct RasterGridRequest: Codable, Equatable, Sendable {
    let source, name: String
    let bands: [UInt32]
    let targetEpsg: UInt32
    let origin, resolution: [Double]
    let size: [UInt32]
    let polygon: [[Double]]?
    let categorical: Bool
    let resampling: String?
    let datatype, scaling: String
    let nodata: Double
    let writeMask: Bool
}

struct RasterGridLegend: Decodable, Sendable {
    let datasetId: String
}

struct RasterGridInput: Decodable, Sendable {
    let classLegend: RasterGridLegend?
    struct Band: Decodable, Sendable {
        let band: UInt32
        let datatype: String
        let nodata: String?
        let scale, offset: Double
        let unit: String
        let masked, alpha: Bool
    }
    let epsg: UInt32
    let affine: [Double]
    let size: [UInt32]
    let bands: [Band]
}

struct RasterGridPlan: Decodable, Sendable {
    struct Extent: Decodable, Sendable {
        let minX, minY, maxX, maxY: Double
    }
    let input: RasterGridInput
    let extent: Extent
    let outputBytes, temporaryBytes, workingBytes: UInt64
}

struct RasterGridRecipe: Decodable, Sendable {
    let classLegend: RasterGridLegend?
    let request: RasterGridRequest
    let input: RasterGridInput
    let validPixels, roundedSamples: UInt64
    let sourceSha256, outputSha256: String
}

struct RasterGridReport: Decodable, Sendable {
    let documentId: String
    let revision, outputBytes: UInt64
    let recipe: RasterGridRecipe
    let ranges: [[Double]]
    let maxError: Double
    let warnings: [String]
}

struct RasterGridStatus: Decodable, Sendable {
    let layer: String
    let recipe: RasterGridRecipe
    let stale: Bool
    let warnings: [String]
}

/// Keep partial numeric input as text. Invalid or incomplete fields never
/// silently revert to the old value when the user requests an estimate.
struct RasterGridDraft: Equatable {
    var source = ""
    var name = "Prepared raster"
    var bands = "1"
    var epsg = ""
    var west = "", north = "", xStep = "", yStep = "", columns = "", rows = ""
    var polygon = ""
    private(set) var classDatasetID: String?
    var categorical = false
    var resampling = ""
    var datatype = "float32"
    var scaling = "preserve"
    var nodata = "-9999"
    var writeMask = true

    mutating func useGrid(_ grid: RasterGridInput, source: String) {
        self.source = source
        if classDatasetID != nil || grid.classLegend != nil {
            classDatasetID = grid.classLegend?.datasetId
            categorical = classDatasetID != nil
            resampling = categorical ? "nearest" : ""
            scaling = "preserve"
            let worldCover = classDatasetID?.hasPrefix("worldcover.map-") == true
            datatype = worldCover ? "uint8" : "float32"
            nodata = worldCover ? "0" : "-9999"
        }
        epsg = String(grid.epsg)
        if grid.affine.count == 6, grid.size.count == 2 {
            west = String(grid.affine[0])
            north = String(grid.affine[3])
            xStep = String(grid.affine[1])
            yStep = String(-grid.affine[5])
            columns = String(grid.size[0])
            rows = String(grid.size[1])
        }
        bands = grid.bands.filter { !$0.alpha }.prefix(4).map { String($0.band) }.joined(separator: ", ")
    }

    mutating func useRecipe(_ request: RasterGridRequest, legend: RasterGridLegend? = nil) {
        classDatasetID = legend?.datasetId
        source = request.source
        name = request.name
        bands = request.bands.map { String($0) }.joined(separator: ", ")
        epsg = String(request.targetEpsg)
        if request.origin.count == 2, request.resolution.count == 2, request.size.count == 2 {
            west = String(request.origin[0])
            north = String(request.origin[1])
            xStep = String(request.resolution[0])
            yStep = String(request.resolution[1])
            columns = String(request.size[0])
            rows = String(request.size[1])
        }
        polygon = request.polygon?.map { pair in
            pair.map { String($0) }.joined(separator: ", ")
        }.joined(separator: "\n") ?? ""
        categorical = request.categorical
        resampling = request.resampling ?? ""
        datatype = request.datatype
        scaling = request.scaling
        nodata = String(request.nodata)
        writeMask = request.writeMask
    }

    var correction: String? {
        guard !source.isEmpty else { return "Choose a local raster." }
        guard !name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { return "Name the new layer." }
        let selected = bands.components(separatedBy: ",").map { UInt32($0.trimmingCharacters(in: .whitespaces)) ?? 0 }
        guard (1...4).contains(selected.count), !selected.contains(0), Set(selected).count == selected.count
            else { return "Enter one to four distinct positive band numbers." }
        guard classDatasetID == nil || (categorical && selected == [1])
            else { return "Keep band 1 and category codes to preserve the class legend." }
        guard (UInt32(epsg) ?? 0) > 0 else { return "Enter a positive target EPSG code." }
        guard Double(west)?.isFinite == true else { return "Enter a finite left edge." }
        guard Double(north)?.isFinite == true else { return "Enter a finite top edge." }
        guard let dx = Double(xStep), dx.isFinite, dx > 0 else { return "Enter a positive pixel width." }
        guard let dy = Double(yStep), dy.isFinite, dy > 0 else { return "Enter a positive pixel height." }
        guard (UInt32(columns) ?? 0) > 0 else { return "Enter a positive number of columns." }
        guard (UInt32(rows) ?? 0) > 0 else { return "Enter a positive number of rows." }
        guard Double(nodata)?.isFinite == true else { return "Enter a finite output NoData value in Band values." }
        guard categorical || ["nearest", "bilinear"].contains(resampling) else { return "Choose sampling in Band values." }
        return nil
    }

    var request: RasterGridRequest? {
        let selected = bands.components(separatedBy: ",").map { $0.trimmingCharacters(in: .whitespaces) }
        let numbers = selected.compactMap { UInt32($0) }
        guard correction == nil, numbers.count == selected.count,
              let code = UInt32(epsg), let originX = Double(west), let originY = Double(north),
              let dx = Double(xStep), let dy = Double(yStep), let sentinel = Double(nodata),
              let width = UInt32(columns), let height = UInt32(rows) else { return nil }
        var points: [[Double]] = []
        for line in polygon.split(whereSeparator: \.isNewline) {
            let pair = line.components(separatedBy: ",").map { $0.trimmingCharacters(in: .whitespaces) }
            guard pair.count == 2, let x = Double(pair[0]), let y = Double(pair[1]),
                  x.isFinite, y.isFinite else { return nil }
            points.append([x, y])
        }
        return RasterGridRequest(source: source, name: name, bands: numbers, targetEpsg: code,
            origin: [originX, originY], resolution: [dx, dy], size: [width, height],
            polygon: points.isEmpty ? nil : points, categorical: categorical,
            resampling: categorical ? "nearest" : resampling, datatype: datatype,
            scaling: categorical ? "preserve" : scaling, nodata: sentinel, writeMask: writeMask)
    }
}

/// Stop may arrive while the engine is still capturing the job. Never hold
/// this mutex while calling the engine, including its cancellation hook.
private final class RasterGridWork: Sendable {
    private struct State {
        var stopped = false
        var job: RasterPreparationJob?
    }
    private let state = Mutex(State())
    var job: RasterPreparationJob? { state.withLock { $0.job } }

    func run(engine: Engine, json: String) throws -> RasterGridReport {
        guard !state.withLock({ $0.stopped }) else { throw CancellationError() }
        let job = try engine.prepareRaster(requestJson: json)
        let start = state.withLock { state in
            guard !state.stopped else { return false }
            state.job = job
            return true
        }
        guard start else { job.cancel(); throw CancellationError() }
        return try CatalogJSON.decode(RasterGridReport.self, from: job.run())
    }

    func cancel() {
        let job = state.withLock { state in
            state.stopped = true
            defer { state.job = nil }
            return state.job
        }
        job?.cancel()
    }
}

@MainActor @Observable
final class RasterPreparationModel {
    let document: MapDocument
    let request = MetadataRequest()
    let listing = MetadataRequest()
    let delivery = MetadataRequest()
    private(set) var info: RasterGridInput?
    private(set) var plan: RasterGridPlan?
    private(set) var preview: RasterGridReport?
    private(set) var saved: [RasterGridStatus] = []
    private(set) var notice: String?
    @ObservationIgnored private var work: RasterGridWork?
    private struct Review {
        let history: DocumentLifecycleControl
        let revision: UInt64
        let input: RasterGridRequest
    }
    private var review: Review?
    @ObservationIgnored private var inputOwner: (history: DocumentLifecycleControl, revision: UInt64)?
    var draft = RasterGridDraft() {
        didSet {
            if (oldValue != draft || !oldValue.name.utf8.elementsEqual(draft.name.utf8)), review != nil {
                discard("Settings changed. Estimate the revised grid.")
            }
        }
    }

    init(document: MapDocument) { self.document = document }

    var progress: UInt64 { work?.job?.progressPercent() ?? 0 }
    var input: RasterGridRequest? { draft.request }
    var layerName: String {
        document.state.layers.first { $0.id == draft.source }?.name ?? "Unavailable source"
    }

    var needsInspection: Bool { info == nil || inputOwner == nil }

    var blocker: String? {
        if needsInspection { return "Check the current source." }
        if let correction = draft.correction { return correction }
        guard let input else { return "Enter one finite x, y pair per line in Polygon mask." }
        if let info, input.bands.contains(where: { number in !info.bands.contains { !$0.alpha && $0.band == number } }) {
            return "Choose available data bands. Alpha supplies the mask."
        }
        return nil
    }

    @discardableResult
    func recheck() -> Task<Void, Never>? { inspect(draft.source, preserving: true) }

    @discardableResult
    func inspect(_ id: String, preserving: Bool = false) -> Task<Void, Never>? {
        guard !id.isEmpty, document.terrainRequests.register(request) else { return nil }
        discard()
        info = nil
        let engine = document.engine
        let history = engine.documentLifecycleControl()
        let revision = engine.revision()
        inputOwner = (history, revision)
        return request.start(prepare: {
            try CatalogJSON.decode(RasterGridInput.self, from: engine.rasterInputInfo(layerId: id))
        }, apply: { input in
            guard !history.isClosed(), history.incarnationId() == self.document.engine.documentLifecycleControl().incarnationId(),
                  revision == self.document.engine.revision() else { self.mapChanged(); return }
            self.info = input
            if !preserving { self.draft.useGrid(input, source: id) }
            else { self.notice = "Source rechecked. Review the target coordinates and bands before estimating." }
        }, failure: { self.inputOwner = nil; self.notice = tableErrorMessage($0) })
    }

    @discardableResult
    func refresh() -> Task<Void, Never>? {
        guard document.terrainRequests.register(listing) else { return nil }
        let engine = document.engine
        let revision = engine.revision()
        let owner = engine.documentLifecycleControl()
        return listing.start(prepare: {
            try CatalogJSON.decode([RasterGridStatus].self, from: engine.preparedRasters())
        }, apply: { rows in
            guard !owner.isClosed(), owner.incarnationId() == engine.documentLifecycleControl().incarnationId(),
                  revision == engine.revision() else { self.mapChanged(); return }
            self.saved = rows
        }, failure: { self.notice = tableErrorMessage($0) })
    }

    func reuse(_ result: RasterGridStatus) {
        discard()
        inputOwner = nil
        info = result.recipe.input
        draft.useRecipe(result.recipe.request, legend: result.recipe.classLegend)
        notice = "Using the saved settings. Recheck the current input before creating a new layer."
    }

    // The native history notification for the import can arrive after the
    // sheet opens even though its source already reflects that edit.
    func documentRefreshed() {
        guard let owner = inputOwner else { return }
        let current = document.engine.documentLifecycleControl()
        if owner.history.isClosed() || current.isClosed() ||
            !owner.history.sharesHistoryWith(other: current) ||
            owner.history.incarnationId() != current.incarnationId() ||
            Int(clamping: owner.revision) != document.state.revision {
            mapChanged()
        }
    }

    func mapChanged() {
        inputOwner = nil
        listing.cancel()
        saved = []
        info = nil
        discard("The map changed. Recheck the source to keep working with your settings.")
    }

    @discardableResult
    func export(_ id: String, to url: URL) -> Task<Void, Never>? {
        guard !delivery.isLoading, saved.contains(where: { $0.layer == id }),
              document.terrainRequests.register(delivery) else { return nil }
        let engine = document.engine
        return delivery.start(prepare: {
            try engine.exportPreparedRaster(layerId: id, path: url.path)
        }, apply: { written in
            self.notice = written ? "Exported \(url.lastPathComponent)" : "Export did not complete."
        }, failure: { self.notice = tableErrorMessage($0) })
    }

    func discard(_ message: String? = nil) {
        if request.isLoading { request.cancel() } else { work?.cancel() }
        work = nil
        review = nil
        plan = nil
        preview = nil
        notice = message
    }

    func retire() {
        inputOwner = nil
        listing.cancel()
        discard()
    }

    private func current(_ review: Review) -> Bool {
        let engine = document.engine
        return !document.isLocked && !document.terrainRequests.isClosed && !review.history.isClosed()
            && review.history.incarnationId() == engine.documentLifecycleControl().incarnationId()
            && review.revision == engine.revision() && review.input == input
    }

    var canEstimate: Bool {
        !delivery.isLoading && !request.isLoading && blocker == nil && input != nil
            && !document.isLocked && !document.terrainRequests.isClosed
    }

    @discardableResult
    func estimate() -> Task<Void, Never>? {
        guard canEstimate, let input, document.terrainRequests.register(request) else { return nil }
        discard()
        let engine = document.engine
        let review = Review(history: engine.documentLifecycleControl(), revision: engine.revision(), input: input)
        self.review = review
        return request.start(prepare: {
            let json = try engine.estimateRasterPreparation(requestJson: CatalogJSON.encodeText(input))
            return try CatalogJSON.decode(RasterGridPlan.self, from: json)
        }, apply: { estimate in
            guard self.current(review) else { self.mapChanged(); return }
            self.info = estimate.input
            self.plan = estimate
        }, failure: { self.discard(tableErrorMessage($0)) })
    }

    @discardableResult
    func run() -> Task<Void, Never>? {
        guard !request.isLoading, plan != nil, preview == nil, let review else { return nil }
        guard current(review), document.terrainRequests.register(request) else { mapChanged(); return nil }
        do {
            let json = try CatalogJSON.encodeText(review.input)
            let engine = document.engine
            let work = RasterGridWork()
            self.work = work
            return request.start(cancelPreparation: { work.cancel() }, prepare: {
                try work.run(engine: engine, json: json)
            }, apply: { report in
                guard self.current(review), report.revision == review.revision,
                      report.documentId == engine.documentId() else { self.mapChanged(); return }
                self.info = report.recipe.input
                self.preview = report
            }, failure: { self.discard(tableErrorMessage($0)) })
        } catch {
            discard(tableErrorMessage(error))
            return nil
        }
    }

    var canApply: Bool {
        guard let preview, let review, work?.job != nil, !request.isLoading, !delivery.isLoading else { return false }
        return current(review) && preview.revision == review.revision && preview.recipe.request == review.input
    }

    @discardableResult
    func apply() -> Bool {
        guard let review, let job = work?.job else { return false }
        guard current(review) else { mapChanged(); return false }
        guard canApply else { return false }
        var layerID = ""
        let changed = document.performScopedEngineEdit("Prepare Raster",
            changesSchema: true, expectedHistory: review.history, onError: { self.discard(tableErrorMessage($0)) }) {
                engine, admission in
                layerID = try engine.commitPreparedRasterNative(admission: admission, job: job)
                return true
            }
        guard changed else { return false }
        work = nil
        discard()
        document.state.selectedLayerIDs = [layerID]
        return true
    }
}
