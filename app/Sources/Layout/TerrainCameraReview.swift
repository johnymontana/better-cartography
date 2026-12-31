// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import Observation

/// The brief belongs to this sheet. Selection, previews and review marks
/// never enter the document or the page display list.
@MainActor @Observable
final class TerrainCameraReview: Identifiable {
    let frame: TerrainFrameInfo
    let catalog: SceneFeatureCatalog
    private let owner: DocumentLifecycleControl
    private(set) var required: Set<String> = []
    private(set) var result: SceneComparison?
    private(set) var stale = false
    private(set) var message: String?
    private(set) var stopping = false
    private var control: TerrainOperationControl?
    var choice = ""
    var focus: String?

    init(frame: TerrainFrameInfo, catalog: SceneFeatureCatalog, owner: DocumentLifecycleControl) {
        self.frame = frame
        self.catalog = catalog
        self.owner = owner
    }

    var running: Bool { control != nil }
    var chosen: SceneCameraCandidate? { result?.candidates.first { $0.name == choice } }
    var canApply: Bool {
        guard !stale, !running, let chosen else { return false }
        return chosen.camera != frame.pose?.camera
    }

    static func restriction(_ item: SceneFeatureSummary) -> String? {
        if item.suppressed { return "Review the source link in 3D Scenes." }
        if !item.visible { return "Show this feature in Scene Layers." }
        if item.role != "Marker" && item.role != "Area" { return "Only markers and areas have a single anchor." }
        if item.mode != "ground" { return "Set the feature elevation to Ground." }
        return nil
    }

    func require(_ item: SceneFeatureSummary, selected: Bool) {
        guard !running, !stale, result == nil, catalog.features.contains(item) else { return }
        if selected {
            guard Self.restriction(item) == nil, required.count < 8 else { return }
            required.insert(item.featureId)
        } else { required.remove(item.featureId) }
        message = nil
    }

    var features: [SceneFeatureSummary] { catalog.features.filter { required.contains($0.featureId) } }

    func reviewFeatures() {
        guard !running, !stale else { return }
        focus = nil
        choice = ""
        result = nil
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
            message = "The frame, selection or source changed. Close this sheet and compare the current frame again."
            stop()
            return false
        }
        return true
    }

    @discardableResult
    func compare(in model: LayoutWorkspaceModel) -> Task<Void, Never>? {
        guard !running, result == nil, !required.isEmpty, validate(in: model) else { return nil }
        let operation: TerrainOperationControl
        do { operation = try TerrainOperationControl.forSceneMaterial() }
        catch { message = tableErrorMessage(error); return nil }
        control = operation
        stopping = false
        message = nil
        let ids = features.map(\.featureId), revision = frame.revision
        let engine = model.document.engine, id = frame.artId
        return Task { [weak self, weak model] in
            let review = await Task.detached(priority: .userInitiated) {
                try engine.compareTerrainFrame(artId: id, featureIds: ids, expectedRevision: revision, control: operation)
            }.result
            guard let self, let model, self.control === operation else { return }
            defer { self.control = nil; self.stopping = false }
            guard self.validate(in: model) else { return }
            guard !self.stopping else { self.message = "Comparison stopped. Your selection is unchanged."; return }
            switch review {
            case .success(let report):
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

    func requireFeatures() {
        guard canRequireFeatures, let item = selectedTerrainItem, let frame = terrainInfo(item.id),
              let origin = gestureOrigin(), origin.revision == frame.revision else {
            refuse("Select a current, unlocked terrain frame and finish pending edits first.")
            return
        }
        do {
            let catalog = try document.engine.sceneFeatures(sceneId: frame.sceneId)
            guard catalog.revision == frame.revision else { refuse("Refresh this frame before comparing."); return }
            terrainReview = TerrainCameraReview(frame: frame, catalog: catalog, owner: origin.history)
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
