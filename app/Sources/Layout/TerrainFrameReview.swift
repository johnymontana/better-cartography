// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import Observation

/// Draft comparisons and route review belong to this sheet. Only explicit
/// Save Requirements and Apply Local Camera actions change the frame.
@MainActor @Observable
final class TerrainFrameReview: Identifiable {
    enum Purpose: Sendable { case cameras, routes }
    private enum Report: Sendable {
        case cameras(SceneComparison)
        case routes(SceneRouteReport)
    }

    let purpose: Purpose
    let frame: TerrainFrameInfo
    let catalog: SceneFeatureCatalog
    private let owner: DocumentLifecycleControl
    private(set) var required: Set<String> = []
    private(set) var result: SceneComparison?
    private(set) var routeReport: SceneRouteReport?
    private(set) var stale = false
    private(set) var message: String?
    private(set) var stopping = false
    private var control: TerrainOperationControl?
    var choice = ""
    var focus: String?

    init(frame: TerrainFrameInfo, catalog: SceneFeatureCatalog, owner: DocumentLifecycleControl, purpose: Purpose = .cameras) {
        self.frame = frame
        self.catalog = catalog
        self.owner = owner
        self.purpose = purpose
        if purpose == .cameras {
            for item in catalog.features where frame.requiredFeatureIds.contains(item.featureId) {
                require(item, selected: true)
            }
        }
    }

    var running: Bool { control != nil }
    var hasReport: Bool { result != nil || routeReport != nil }
    var available: [SceneFeatureSummary] {
        purpose == .routes ? catalog.features.filter { $0.role == "Route" } : catalog.features
    }
    var chosen: SceneCameraCandidate? { result?.candidates.first { $0.name == choice } }
    var canApply: Bool {
        guard !stale, !running, let chosen else { return false }
        return chosen.camera != frame.pose?.camera
    }

    func restriction(_ item: SceneFeatureSummary) -> String? {
        if item.suppressed { return "Review the source link in 3D Scenes." }
        if !item.visible { return "Show this feature in Scene Layers." }
        if purpose == .routes {
            if item.role != "Route" { return "Choose a line feature." }
            if item.mode != "ground" { return "Elevated routes need separate height information." }
        } else if item.role != "Marker" && item.role != "Area" { return "Use Review Routes for line features." }
        if item.mode != "ground" { return "Set the feature elevation to Ground." }
        return nil
    }

    func require(_ item: SceneFeatureSummary, selected: Bool) {
        guard !running, !stale, !hasReport, catalog.features.contains(item) else { return }
        if selected {
            guard restriction(item) == nil, required.count < 8 else { return }
            required.insert(item.featureId)
        } else { required.remove(item.featureId) }
        message = nil
    }

    func inspectFinding(_ id: String, in model: LayoutWorkspaceModel) {
        guard let feature = available.first(where: { $0.featureId == id }), restriction(feature) == nil else {
            message = "The reported feature is unavailable. Check its link and visibility in 3D Scenes."
            return
        }
        require(feature, selected: true)
        guard required.contains(id) else { return }
        if purpose == .cameras { focus = id }
        compare(in: model)
    }

    var features: [SceneFeatureSummary] { catalog.features.filter { required.contains($0.featureId) } }

    var unavailableRequirements: [String] {
        guard purpose == .cameras else { return [] }
        return frame.requiredFeatureIds.filter { id in
            !catalog.features.contains { $0.featureId == id && restriction($0) == nil }
        }
    }

    var canSaveRequirements: Bool {
        purpose == .cameras && !running && !stale && required != Set(frame.requiredFeatureIds)
    }

    @discardableResult
    func saveRequirements(in model: LayoutWorkspaceModel) -> Bool {
        guard canSaveRequirements, validate(in: model) else { return false }
        let ids = features.map(\.featureId)
        let title = ids.isEmpty ? "Clear Required Features" : "Save Required Features"
        let changed = model.document.performScopedEngineEdit(title, expectedHistory: owner,
            onError: { self.message = tableErrorMessage($0) }) { engine, admission in
            let saved = try engine.artTerrainFrameSetRequirements(admission: admission, artId: self.frame.artId,
                featureIds: ids, expectedRevision: self.frame.revision)
            return saved.revision != self.frame.revision
        }
        if changed {
            model.terrainReview = nil
            model.refreshFrameContents()
        }
        return changed
    }

    func reviewFeatures() {
        guard !running, !stale else { return }
        focus = nil
        choice = ""
        result = nil
        routeReport = nil
        message = nil
    }

    func stop() {
        guard let control else { return }
        stopping = true
        control.cancel()
    }

    /// Selection and revision must still identify the same live frame,
    /// including after a revert which preserves project and artwork IDs.
    @discardableResult
    func validate(in model: LayoutWorkspaceModel) -> Bool {
        guard model.terrainReview === self, !stale else { return false }
        guard !owner.isClosed(), model.session() == owner.incarnationId(), model.isShown,
              !model.document.isLocked, !model.document.hasRegisteredDrafts,
              model.selectedPage?.id == frame.pageId, model.selectedTerrainItem?.id == frame.artId,
              model.selectedTerrainItem?.isSelectable == true, model.activeFrameContents?.gesture == nil,
              model.document.engine.revision() == frame.revision, frame.revision == catalog.revision else {
            stale = true
            result = nil
            routeReport = nil
            message = "The frame, selection or source changed. Close this sheet and review the current frame again."
            stop()
            return false
        }
        return true
    }

    @discardableResult
    func compare(in model: LayoutWorkspaceModel) -> Task<Void, Never>? {
        guard !running, !hasReport, !required.isEmpty, validate(in: model) else { return nil }
        let operation: TerrainOperationControl
        do { operation = try TerrainOperationControl.forSceneMaterial() }
        catch { message = tableErrorMessage(error); return nil }
        control = operation
        stopping = false
        message = nil
        let ids = features.map(\.featureId), revision = frame.revision
        let engine = model.document.engine, id = frame.artId, kind = purpose
        return Task { [weak self, weak model] in
            let review = await Task.detached(priority: .userInitiated) { () throws -> Report in
                switch kind {
                case .cameras:
                    return .cameras(try engine.compareTerrainFrame(artId: id, featureIds: ids,
                                                                  expectedRevision: revision, control: operation))
                case .routes:
                    return .routes(try engine.inspectTerrainRoutes(artId: id, featureIds: ids,
                                                                  expectedRevision: revision, control: operation))
                }
            }.result
            guard let self, let model, self.control === operation else { return }
            defer { self.control = nil; self.stopping = false }
            guard self.validate(in: model) else { return }
            guard !self.stopping else { self.message = "Review stopped. Your selection is unchanged."; return }
            switch review {
            case .success(.routes(let report)):
                guard report.artId == id, report.revision == revision,
                      report.routes.count == ids.count, Set(report.routes.map(\.featureId)) == self.required,
                      let first = report.routes.first else {
                    self.message = "The route report no longer matches your selection. Run it again."
                    return
                }
                self.routeReport = report
                self.choice = (report.routes.first { $0.requiredGap } ?? first).featureId
            case .success(.cameras(let report)):
                guard report.artId == id, report.revision == revision, (1...4096).contains(report.width),
                      (1...4096).contains(report.height), report.candidates.count <= 3,
                      let first = report.candidates.first,
                      report.candidates.allSatisfy({
                          $0.rgba.count == 4 * Int(report.width) * Int(report.height)
                              && $0.anchors.count == ids.count && Set($0.anchors.map(\.featureId)) == self.required
                      }) else {
                    self.message = "The comparison no longer matches your selection. Run it again."
                    return
                }
                self.result = report
                self.choice = first.name
            case .failure(let error):
                self.message = tableErrorMessage(error)
            }
        }
    }

    @discardableResult
    func apply(in model: LayoutWorkspaceModel) -> Bool {
        guard validate(in: model), canApply, let camera = chosen?.camera else { return false }
        guard model.setTerrainFrame(frame, camera: camera, action: "Apply Terrain Camera") else {
            message = model.errorMessage ?? "Couldn’t update this frame. Check the saved view and compare again."
            return false
        }
        model.terrainReview = nil
        return true
    }
}

extension LayoutWorkspaceModel {
    var canRequireFeatures: Bool {
        guard canSwitchSheet, isShown, !document.isLocked, let item = selectedTerrainItem, item.isSelectable,
              let frame = terrainInfo(item.id), frame.pose != nil, !frame.viewLocked, frame.problem == nil else { return false }
        return true
    }

    func requireFeatures(_ purpose: TerrainFrameReview.Purpose = .cameras) {
        guard canRequireFeatures, let item = selectedTerrainItem, let frame = terrainInfo(item.id),
              let origin = gestureOrigin(), origin.revision == frame.revision else {
            refuse("Select a current, unlocked terrain frame and finish pending edits first.")
            return
        }
        do {
            let catalog = try document.engine.sceneFeatures(sceneId: frame.sceneId)
            guard catalog.revision == frame.revision else { refuse("Refresh this frame before reviewing it."); return }
            terrainReview = TerrainFrameReview(frame: frame, catalog: catalog, owner: origin.history, purpose: purpose)
            clearError()
        } catch { fail(error) }
    }
}

extension SceneVisibility {
    var title: String {
        switch self {
        case .clear: "Clear"
        case .occluded: "Occluded"
        case .outside: "Outside"
        case .unknown: "Unknown"
        case .borderline: "Borderline"
        }
    }

    var symbol: String {
        switch self {
        case .clear: "checkmark.circle.fill"
        case .occluded: "eye.slash"
        case .outside: "arrow.up.right.square"
        case .unknown: "questionmark.diamond"
        case .borderline: "exclamationmark.triangle"
        }
    }
}

extension SceneCameraCandidate {
    var viewpoint: String {
        switch camera.headingDeg {
        case 270: "From east"
        case 90: "From west"
        case 180: "From north"
        case 0: "From south"
        default: "Facing \(camera.headingDeg.formatted(.number.precision(.fractionLength(0...1))))°"
        }
    }
    var clearCount: Int { anchors.filter { $0.status == .clear }.count }
    func status(for feature: String) -> SceneVisibility {
        anchors.first { $0.featureId == feature }?.status ?? .unknown
    }
}

extension SceneVisibilityCounts {
    var sampleCount: Int { Int(clear) + Int(occluded) + Int(outside) + Int(unknown) + Int(borderline) }
    var occludedShare: Double? { sampleCount == 0 ? nil : Double(occluded) / Double(sampleCount) }
}
