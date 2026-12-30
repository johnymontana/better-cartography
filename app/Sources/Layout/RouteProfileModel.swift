// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import Observation

/// A request edits the sampling recipe and chart defaults. The engine owns
/// distances, elevations, preserved manual overrides and all artwork.
@MainActor @Observable
final class RouteProfileModel: Identifiable {
    struct Source: Codable, Equatable, Sendable {
        var route: String
        var keyColumn = "gpx_id"
        var key = "trk:1"
        var dem: String
        var band = 1
        var interpolation = "nearest"
        var intervalM = 50.0
        var missingUnit: String?
    }

    struct Chart: Codable, Equatable, Sendable {
        var title = "Elevation profile"
        var sizePt = [360.0, 168.0]
        var units = "metric"
        var showTotals = false
        var showFill = true
        var strokeRgb: [UInt8] = [28, 92, 88]
        var fillRgb: [UInt8] = [188, 221, 200]
        var strokePt = 1.5
    }

    struct Request: Codable, Equatable, Sendable {
        let page: String
        let atPt: [Double]?
        let target: String?
        var source: Source
        var chart: Chart
    }

    struct Metrics: Decodable, Sendable {
        let lengthM, minM, maxM: Double
        let segments, positions, missing: Int
        let ascentM, descentM: Double?
    }

    struct Lineage: Decodable, Sendable {
        let sourceRevision: UInt64
        let routeCrs, verticalUnit, bandUnit: String
        let rasterEpsg: UInt32
        let scale, offset: Double
    }

    struct Saved: Decodable, Sendable {
        let group: String
        let request: Request
        let revision: UInt64
        let manualEdits: Bool
        let metrics: Metrics
        let lineage: Lineage
    }

    struct Report: Decodable, Sendable {
        let metrics: Metrics
        let lineage: Lineage
        let sourceChanged: Bool
        let warnings: [String]
    }

    struct Position: Decodable, Sendable {
        let segment: Int
        let distanceM: Double
        let elevationM: Double?
    }

    struct Preview: Decodable, Sendable {
        let report: Report
        let positions: [Position]
    }

    let id = UUID()
    let routes, rasters: [LayerSummary]
    var document: MapDocument { layout.document }
    private let layout: LayoutWorkspaceModel
    private let observed: SpecialistSelection
    var targetIsCurrent: Bool {
        observed.matches(layout, history: history, revision: revision)
    }

    private let history: DocumentLifecycleControl
    private let revision: UInt64
    private(set) var saved: Saved?
    private(set) var preparing = false
    private(set) var review: Preview?
    private(set) var errorMessage: String?
    var request: Request {
        didSet {
            // Canonically equivalent strings can select different routes.
            if oldValue != request ||
                !oldValue.source.key.utf8.elementsEqual(request.source.key.utf8) ||
                !oldValue.source.keyColumn.utf8.elementsEqual(request.source.keyColumn.utf8) {
                stop()
                errorMessage = nil
            }
        }
    }
    @ObservationIgnored private var generation: UInt64 = 0
    @ObservationIgnored private var job: RouteProfileJob?

    init(layout: LayoutWorkspaceModel, pageID: String) {
        self.layout = layout
        self.observed = SpecialistSelection(layout)
        let engine = layout.document.engine
        history = engine.documentLifecycleControl()
        revision = engine.revision()
        let layers = layout.document.state.layers
        let vectors = layers.filter { $0.kind == "vector" }
        let rasters = layers.filter { $0.kind == "raster" }
        self.routes = vectors
        self.rasters = rasters
        let route = vectors.first { $0.id == layout.document.state.selectedLayerID } ?? vectors.first
        request = Request(page: pageID, atPt: [24, 24], target: nil,
                          source: Source(route: route?.id ?? "", dem: rasters.first?.id ?? ""), chart: Chart())
        if layout.selection.items.count == 1, let item = layout.selection.items.first, item.kind == .group {
            inspect(item.id)
        }
    }

    private func inspect(_ group: String) {
        // An ordinary selected group has no profile. In that case this sheet
        // offers to insert new artwork without modifying the selection.
        guard let json = try? layout.document.engine.describeRouteProfile(artId: group) else { return }
        do {
            let status = try CatalogJSON.decode(Saved.self, from: json)
            saved = status
            request = status.request
        } catch { fail(error) }
    }

    private(set) var invalidFields: Set<String> = []

    static func numericValue(_ text: String, locale: Locale = .current) -> Double? {
        let value = text.trimmingCharacters(in: .whitespaces)
            .replacingOccurrences(of: locale.decimalSeparator ?? ".", with: ".")
        guard let parsed = Double(value), parsed.isFinite, parsed > 0 else { return nil }
        return parsed
    }

    func editNumber(_ text: String, field: String, path: WritableKeyPath<Request, Double>) {
        guard let value = Self.numericValue(text) else {
            invalidFields.insert(field)
            stop()
            return
        }
        invalidFields.remove(field)
        request[keyPath: path] = value
    }

    var canPreview: Bool {
        targetIsCurrent && invalidFields.isEmpty && !preparing && saved?.manualEdits != true &&
        routes.contains { $0.id == request.source.route } && rasters.contains { $0.id == request.source.dem } &&
        !request.source.keyColumn.isEmpty && !request.source.key.isEmpty
    }

    var canApply: Bool { !document.isLocked && targetIsCurrent && invalidFields.isEmpty && review != nil && !preparing && errorMessage == nil }

    func preview() async {
        guard canPreview, !Task.isCancelled else { return }
        stop()
        let generation = self.generation
        preparing = true
        errorMessage = nil
        let engine = layout.document.engine
        do {
            let json = try CatalogJSON.encodeText(request)
            let incarnation = history.incarnationId()
            let revision = self.revision
            let work = try await Task.detached(priority: .userInitiated) {
                try engine.prepareRouteProfile(incarnation: incarnation, revision: revision, requestJson: json)
            }.value
            guard generation == self.generation else { work.cancel(); return }
            job = work
            let preview = try await withTaskCancellationHandler {
                try await Task.detached(priority: .userInitiated) {
                    try CatalogJSON.decode(Preview.self, from: work.run())
                }.value
            } onCancel: { work.cancel() }
            guard generation == self.generation else { return }
            guard !Task.isCancelled else { stop(); return }
            guard targetIsCurrent, revision == engine.revision(),
                  incarnation == engine.documentLifecycleControl().incarnationId() else {
                stop()
                errorMessage = "The document changed. Close and reopen Route Profile."
                return
            }
            review = preview
            preparing = false
        } catch {
            guard generation == self.generation else { return }
            stop()
            if !Task.isCancelled { fail(error) }
        }
    }

    func stop() {
        generation &+= 1
        job?.cancel()
        job = nil
        preparing = false
        review = nil
    }

    @discardableResult
    func apply() -> Bool {
        guard targetIsCurrent else { stop(); errorMessage = SpecialistSelection.stale; return false }
        guard !document.isLocked else { errorMessage = SpecialistSelection.locked; return false }
        guard canApply, let job else { return false }
        let document = layout.document
        var group = ""
        let action = saved == nil ? "Add Route Profile" : "Refresh Route Profile"
        let changed = document.performScopedEngineEdit(action, expectedHistory: history,
                                                       onError: { self.fail($0) }) { engine, admission in
            guard !document.isLocked else {
                throw EngineError.Failed(message: "Unlock the document before editing artwork.")
            }
            group = try engine.applyRouteProfile(admission: admission, job: job)
            return true
        }
        stop()
        guard changed else { return false }
        layout.select(request.page)
        layout.tool = .select
        let items = layout.pageItems
        var parent = items.first { $0.id == group }?.parentID
        layout.isolatedGroupID = parent
        while let id = parent {
            layout.expandedItemGroups.insert(id)
            parent = items.first { $0.id == id }?.parentID
        }
        layout.expandedItemGroups.insert(group)
        layout.setSelection([group])
        return true
    }

    @discardableResult
    func detach() -> Bool {
        guard targetIsCurrent else { stop(); errorMessage = SpecialistSelection.stale; return false }
        guard !document.isLocked else { errorMessage = SpecialistSelection.locked; return false }
        guard let saved, !preparing else { return false }
        stop()
        let document = layout.document
        return document.performScopedEngineEdit("Detach Route Profile", expectedHistory: history,
                                                 onError: { self.fail($0) }) { engine, admission in
            guard !document.isLocked else {
                throw EngineError.Failed(message: "Unlock the document before detaching this profile.")
            }
            return try engine.detachRouteProfile(admission: admission, artId: saved.group, revision: saved.revision)
        }
    }

    private func fail(_ error: Error) {
        errorMessage = if case let EngineError.Failed(message) = error { message } else { error.localizedDescription }
    }
}
