// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import Observation
import Synchronization

/// A saved selection contains actual key values, never attribute-table row numbers.
struct DerivedVectorRequest: Codable, Equatable, Sendable {
    let source, keyColumn: String
    let keys: [String]?
    let name: String
    let replace: String?
    let repair: Bool?
    let process: SpatialProcessInput?
    let sample: RasterSampleOptions?
}

struct DerivedVectorStatus: Decodable, Sendable {
    let layer: String
    let sample: RasterSampleReport.Recipe?
    let request: DerivedVectorRequest
    let version: UInt32
    let snapshot, crs: String
    let stale: Bool
    let rows: UInt64
    let warnings: [String]
}

struct DerivedVectorEstimate: Decodable, Sendable {
    let sourceRows, maximumRows, maxOutputBytes: UInt64
    let crs: String
}

struct DerivedVectorReport: Decodable, Sendable {
    let request: DerivedVectorRequest
    let documentId: String
    let revision: UInt64
    let operationId, snapshot, crs: String
    let sourceRows, rows, estimatedBytes: UInt64
    let added, removed, changed: UInt64
    let schemaChanged: Bool
    let affectedLabels, affectedOverrides: UInt64
    let warnings, conflicts: [String]
    let repair: GeometryRepairReview?
    let process: SpatialReviewDetails?
    let sample: RasterSampleReport?
}

/// Stop may arrive while the engine is still capturing the job. Never hold
/// this mutex while calling the engine, including its cancellation hook.
private final class DerivedVectorWork: Sendable {
    private struct State {
        var stopped = false
        var job: DerivedResultJob?
        var inspection: GeometryCheckJob?
    }
    private let state = Mutex(State())
    var job: DerivedResultJob? { state.withLock { $0.job } }

    func run(engine: Engine, json: String) throws -> DerivedVectorReport {
        guard !state.withLock({ $0.stopped }) else { throw CancellationError() }
        let job = try engine.prepareDerivedResult(requestJson: json)
        let start = state.withLock { state in
            guard !state.stopped else { return false }
            state.job = job
            return true
        }
        guard start else { job.cancel(); throw CancellationError() }
        return try CatalogJSON.decode(DerivedVectorReport.self, from: job.run())
    }

    func inspect(engine: Engine, json: String) throws -> GeometryInspection {
        guard !state.withLock({ $0.stopped }) else { throw CancellationError() }
        let check = try engine.prepareGeometryCheck(requestJson: json)
        let start = state.withLock { state in
            guard !state.stopped else { return false }
            state.inspection = check
            return true
        }
        guard start else { check.cancel(); throw CancellationError() }
        return try CatalogJSON.decode(GeometryInspection.self, from: check.run())
    }

    func cancel() {
        let (job, inspection) = state.withLock { state in
            state.stopped = true
            defer { state.job = nil; state.inspection = nil }
            return (state.job, state.inspection)
        }
        job?.cancel()
        inspection?.cancel()
    }
}

@MainActor @Observable
final class DerivedVectorRecipeModel {
    let document: MapDocument
    let listing = MetadataRequest()
    let request = MetadataRequest()
    private var allResults: [DerivedVectorStatus] = []
    private(set) var repairMode = false
    private(set) var processMode = false
    private(set) var sampleMode = false
    var sampleBands: [UInt32]?
    var sampleBandIssue: String? {
        guard let sampleBands, !sampling.raster.isEmpty, !sampling.band.isEmpty else { return nil }
        guard !sampleBands.isEmpty else { return "Check the available raster bands." }
        return sampleBands.map(String.init).contains(sampling.band) ? nil :
            "Band \(sampling.band) is unavailable. Choose another data band."
    }
    var sampling = RasterSampleDraft() {
        didSet {
            if oldValue.raster != sampling.raster { sampleBands = nil }
            if oldValue != sampling || !sameWireInput(oldValue.options, sampling.options) { inputsChanged() }
        }
    }
    var spatial = SpatialOptions() {
        didSet {
            // Swift canonical equality can conceal a different SQL literal or field.
            if oldValue != spatial || !sameWireInput(oldValue.input, spatial.input) { inputsChanged() }
        }
    }

    private func sameWireInput<T: Encodable>(_ left: T, _ right: T) -> Bool {
        guard let a = try? CatalogJSON.encoder.encode(left), let b = try? CatalogJSON.encoder.encode(right) else { return false }
        return a == b
    }
    private(set) var inspection: GeometryInspection?
    private(set) var projection: LocalProjection?
    var coverage = false { didSet { if oldValue != coverage { inputsChanged() } } }
    var tolerance = "0" { didSet { if oldValue != tolerance { inputsChanged() } } }
    var saved: [DerivedVectorStatus] {
        allResults.filter { ($0.request.repair == true) == repairMode && ($0.request.process != nil) == processMode && ($0.request.sample != nil) == sampleMode }
    }
    private(set) var listingError: String?
    private(set) var plan: DerivedVectorEstimate?
    private(set) var preview: DerivedVectorReport?
    private(set) var notice: String?
    @ObservationIgnored private var work: DerivedVectorWork?
    private struct Review {
        let history: DocumentLifecycleControl
        let revision: UInt64
        let input: DerivedVectorRequest
        var inspecting = false
    }
    private var review: Review?
    @ObservationIgnored private var listingOwner: (history: DocumentLifecycleControl, revision: UInt64)?

    var resultID = "" { didSet { if oldValue != resultID { inputsChanged() } } }
    var sourceID = "" {
        didSet {
            if oldValue != sourceID {
                projection = nil
                keyColumn = ""
                keys = ""
                useKeys = false
                // Layer-specific fields must never migrate to another source.
                spatial.filterField = ""
                spatial.groups = []
                spatial.aggregates = []
                spatial.distance.field = ""
                spatial.distance.expression = ""
                if spatial.other == sourceID { spatial.other = "" }
                inputsChanged()
            }
        }
    }
    var keyColumn = "" {
        didSet {
            if !oldValue.utf8.elementsEqual(keyColumn.utf8) { projection = nil; inputsChanged() }
        }
    }
    var useKeys = false { didSet { if oldValue != useKeys { inputsChanged() } } }
    // Swift String equality folds canonically equivalent keys. The engine keeps them distinct.
    var keys = "" { didSet { if !oldValue.utf8.elementsEqual(keys.utf8) { inputsChanged() } } }
    var name = "Vector extract" { didSet { if !oldValue.utf8.elementsEqual(name.utf8) { inputsChanged() } } }

    init(document: MapDocument) { self.document = document }

    func setRepairMode(_ repair: Bool, process: Bool = false, sample: Bool = false) {
        guard repair != repairMode || process != processMode || sample != sampleMode else { return }
        retire()
        repairMode = repair
        processMode = process
        sampleMode = sample
        sampling = RasterSampleDraft()
        spatial = SpatialOptions()
        resultID = ""
        sourceID = ""
        name = process ? "Processed features" : (repair ? "Repaired geometry" : "Vector extract")
        if sample { name = "Sampled points" }
        useKeys = false
    }

    var rasters: [LayerSummary] { document.state.layers.filter { $0.kind == "raster" } }

    var sources: [LayerSummary] {
        let results = Set(allResults.filter { !processMode || $0.request.repair != true }.map(\.layer))
        return document.state.layers.filter { $0.kind == "vector" && !results.contains($0.id) }
    }
    var selected: DerivedVectorStatus? { saved.first { $0.layer == resultID } }

    func layerName(_ id: String) -> String {
        document.state.layers.first { $0.id == id }?.name ?? "Missing layer (\(id))"
    }

    var listedKeys: [String] {
        keys.split(whereSeparator: { $0 == "\n" || $0 == "\r" || $0 == "\r\n" }).map(String.init)
    }

    var input: DerivedVectorRequest? {
        if !resultID.isEmpty { return selected?.request }
        let title = name.trimmingCharacters(in: .whitespacesAndNewlines)
        guard sources.contains(where: { $0.id == sourceID }), !keyColumn.isEmpty, !title.isEmpty else { return nil }
        // Unicode line and paragraph separators can be literal parts of a diagnostic key.
        // Only split on the control characters excluded by the engine's key contract.
        let values = useKeys ? listedKeys : nil
        guard values?.isEmpty != true else { return nil }
        if processMode {
            guard spatial.input != nil else { return nil }
            if spatial.needsOther, spatial.other == sourceID || !sources.contains(where: { $0.id == spatial.other }) { return nil }
        }
        if sampleMode, sampling.options == nil || !rasters.contains(where: { $0.id == sampling.raster }) { return nil }
        return DerivedVectorRequest(source: sourceID, keyColumn: keyColumn, keys: values, name: title, replace: nil,
                                    repair: repairMode ? true : nil, process: processMode ? spatial.input : nil,
                                    sample: sampleMode ? sampling.options : nil)
    }

    /// Comparing the current inputs with saved snapshots can read source
    /// tables. Do this only on opening the recipe or requesting a refresh.
    @discardableResult
    func refresh(selecting layer: String? = nil) -> Task<Void, Never>? {
        guard document.terrainRequests.register(listing) else { return nil }
        discard()
        listingError = nil
        let engine = document.engine
        let owner = engine.documentLifecycleControl()
        let revision = engine.revision()
        listingOwner = (owner, revision)
        return listing.start(prepare: {
            try CatalogJSON.decode([DerivedVectorStatus].self, from: engine.derivedResults())
        }, apply: { rows in
            guard !owner.isClosed(), owner.incarnationId() == engine.documentLifecycleControl().incarnationId(),
                  revision == engine.revision() else { self.mapChanged(); return }
            self.allResults = rows
            if let layer {
                self.resultID = self.saved.contains { $0.layer == layer } ? layer : ""
                if self.resultID.isEmpty {
                    self.sourceID = self.sources.contains { $0.id == layer } ? layer : ""
                }
            }
            if self.sourceID.isEmpty && self.resultID.isEmpty {
                if let requested = layer ?? self.document.state.selectedLayerID {
                    if self.sources.contains(where: { $0.id == requested }) {
                        self.sourceID = requested
                    } else {
                        self.notice = "This input is unavailable for the selected recipe. Choose a source or reopen its recipe from Data."
                    }
                } else {
                    self.sourceID = self.sources.first?.id ?? ""
                }
            }
        }, failure: { error in
            self.allResults = []
            self.listingError = tableErrorMessage(error)
        })
    }

    /// An edit can refresh DocumentState immediately and then deliver the
    /// corresponding history snapshot after the user opens this workspace.
    /// Only a different document or revision invalidates that new review.
    func documentRefreshed() {
        guard let owner = listingOwner else { return }
        let documentOwner = document.engine.documentLifecycleControl()
        guard !owner.history.isClosed(), !documentOwner.isClosed(),
              owner.history.incarnationId() == documentOwner.incarnationId(),
              owner.history.sharesHistoryWith(other: documentOwner),
              document.state.revision == Int(clamping: owner.revision) else {
            mapChanged()
            return
        }
    }

    func mapChanged() {
        projection = nil
        listingOwner = nil
        listing.cancel()
        discard()
        allResults = []
        listingError = "The map changed. Refresh the recipe list before continuing."
    }

    private func inputsChanged() {
        let changed = review != nil
        discard(changed ? "Inputs changed. Estimate again before running." : nil)
    }

    func discard(_ message: String? = nil) {
        if request.isLoading { request.cancel() } else { work?.cancel() }
        work = nil
        review = nil
        plan = nil
        preview = nil
        inspection = nil
        notice = message
    }

    func stopRecipe() {
        guard request.isLoading else { return }
        discard("Stop requested. Any late result will be discarded.")
    }

    func retire() {
        listingOwner = nil
        listing.cancel()
        discard()
    }

    private func current(_ review: Review) -> Bool {
        let engine = document.engine
        return !document.isLocked && !document.terrainRequests.isClosed && !review.history.isClosed()
            && review.history.incarnationId() == engine.documentLifecycleControl().incarnationId()
            && review.revision == engine.revision()
            && sameWireInput(Optional(review.input), review.inspecting ? inspectionInput : input)
    }

    var canEstimate: Bool {
        !listing.isLoading && listingError == nil && !request.isLoading && input != nil && studioBlocker == nil
            && !document.isLocked && !document.terrainRequests.isClosed
    }

    @discardableResult
    func checkGeometry() -> Task<Void, Never>? {
        guard canInspect, let input = inspectionInput, document.terrainRequests.register(request) else { return nil }
        let width = Double(tolerance)
        if coverage, width?.isFinite != true || (width ?? -1) < 0 {
            discard("Enter a non-negative gap width in source coordinates.")
            return nil
        }
        discard()
        let engine = document.engine
        let review = Review(history: engine.documentLifecycleControl(), revision: engine.revision(), input: input, inspecting: true)
        self.review = review
        do {
            let settings = GeometryInspectionInput(source: input.source, keyColumn: input.keyColumn,
                                                   coverageTolerance: coverage ? width : nil)
            let json = try CatalogJSON.encodeText(settings)
            let work = DerivedVectorWork()
            self.work = work
            return request.start(cancelPreparation: { work.cancel() }, prepare: {
                try work.inspect(engine: engine, json: json)
            }, apply: { result in
                guard self.current(review), result.revision == review.revision,
                      result.documentId == engine.documentId() else { self.mapChanged(); return }
                self.inspection = result
            }, failure: { self.discard(tableErrorMessage($0)) })
        } catch {
            discard(tableErrorMessage(error))
            return nil
        }
    }

    /// A row number is for a single reviewed revision. Recipe selection and
    /// all later reruns use the durable key.
    func selectIssue(_ issue: GeometryIssue, zoom: Bool) {
        guard let review, current(review), let inspection, inspection.revision == review.revision,
              inspection.findings.diagnostics.contains(issue) else { mapChanged(); return }
        let id = review.input.source
        document.state.selectedLayerIDs = [id]
        document.state.selectedFeatureLayerID = id
        document.state.selectedFeatureIDs = [issue.rowId]
        if zoom, issue.bounds != nil {
            document.performScopedEngineEdit("Zoom to Geometry Issue", expectedHistory: review.history,
                onError: { self.discard(tableErrorMessage($0)) }) { engine, _ in
                guard engine.revision() == review.revision else { self.mapChanged(); return false }
                return try engine.zoomToFeatures(layerId: id, featureIds: [issue.rowId])
            }
        }
    }

    /// Only use host row IDs from this exact revision. Durable reruns use keys.
    func selectMatches() {
        guard let review, current(review), let report = preview, report.revision == review.revision,
              let location = report.process?.location else { mapChanged(); return }
        let layer = report.request.source
        document.state.selectedLayerIDs = [layer]
        document.state.selectedFeatureLayerID = layer
        document.state.selectedFeatureIDs = Set(location.selectedRowIds)
    }

    func useIssue(_ issue: GeometryIssue) {
        guard let review, current(review), let inspection,
              inspection.findings.diagnostics.contains(issue), resultID.isEmpty else { mapChanged(); return }
        useKeys = true
        keys = issue.key
    }

    var canSuggestProjection: Bool {
        processMode && resultID.isEmpty && !request.isLoading && !listing.isLoading && !document.isLocked
            && !document.terrainRequests.isClosed && !sourceID.isEmpty && !keyColumn.isEmpty
    }

    @discardableResult
    func suggestProjection() -> Task<Void, Never>? {
        guard canSuggestProjection, document.terrainRequests.register(request) else { return nil }
        discard()
        projection = nil
        let engine = document.engine
        let owner = engine.documentLifecycleControl()
        let revision = engine.revision()
        let id = sourceID
        let key = keyColumn
        return request.start(prepare: {
            let json = try engine.suggestSpatialCrs(layerId: id, keyColumn: key)
            return try CatalogJSON.decode(LocalProjection.self, from: json)
        }, apply: { suggestion in
            guard !owner.isClosed(), owner.incarnationId() == engine.documentLifecycleControl().incarnationId(),
                  revision == engine.revision(), self.sourceID == id,
                  self.keyColumn.utf8.elementsEqual(key.utf8) else {
                self.mapChanged()
                return
            }
            self.projection = suggestion
        }, failure: { self.discard(tableErrorMessage($0)) })
    }

    @discardableResult
    func estimate() -> Task<Void, Never>? {
        guard canEstimate, let input, document.terrainRequests.register(request) else { return nil }
        discard()
        let engine = document.engine
        let review = Review(history: engine.documentLifecycleControl(), revision: engine.revision(), input: input)
        self.review = review
        return request.start(prepare: {
            let json = try engine.estimateDerivedResult(requestJson: CatalogJSON.encodeText(input))
            return try CatalogJSON.decode(DerivedVectorEstimate.self, from: json)
        }, apply: { estimate in
            guard self.current(review) else { self.mapChanged(); return }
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
            let work = DerivedVectorWork()
            self.work = work
            return request.start(cancelPreparation: { work.cancel() }, prepare: {
                try work.run(engine: engine, json: json)
            }, apply: { report in
                guard self.current(review), report.revision == review.revision,
                      report.documentId == engine.documentId() else { self.mapChanged(); return }
                self.preview = report
            }, failure: { self.discard(tableErrorMessage($0)) })
        } catch {
            discard(tableErrorMessage(error))
            return nil
        }
    }

    var canApply: Bool {
        guard let preview, let review, !review.inspecting, !request.isLoading,
              preview.conflicts.isEmpty, preview.revision == review.revision,
              work?.job != nil, current(review) else { return false }
        return preview.request.replace.map { !document.state.isLocked($0) } ?? true
    }

    @discardableResult
    func apply() -> Bool {
        guard let review, let job = work?.job else { return false }
        guard current(review) else { mapChanged(); return false }
        guard canApply else { return false }
        let replacing = review.input.replace != nil
        var layerID = ""
        let action = sampleMode ? "Sample Raster at Points" : processMode ? "Prepare Vector Layer" :
            (review.input.repair == true ? "Repair Geometry" : (replacing ? "Replace Extract" : "Extract Vector"))
        let changed = document.performScopedEngineEdit(action,
            changesSchema: true, expectedHistory: review.history, onError: { self.discard(tableErrorMessage($0)) }) {
                engine, admission in
                layerID = try engine.commitDerivedResultNative(admission: admission, job: job)
                return true
            }
        guard changed else { return false }
        work = nil
        discard()
        document.state.selectedLayerIDs = [layerID]
        return true
    }
}
