// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import Observation

extension SceneKitOptions {
    static var localOnly: Self {
        Self(geographic: false, height: false, normals: false, occlusion: false, camera: false, annotations: false)
    }

    mutating func shareLocation(_ enabled: Bool) {
        geographic = enabled
        if !enabled { height = false }
    }

    var locationDisclosure: String {
        if geographic {
            return height ? "The manifest and height GeoTIFF reveal the exact location."
                          : "The manifest reveals the exact location."
        }
        return "Local coordinates only. Public credits and terrain shapes may still identify this place."
    }

    var includedExtras: String {
        let selected = [(normals, "Normals"), (occlusion, "Occlusion"), (camera, "Camera"),
                        (annotations, "Route labels"), (height, "Height GeoTIFF")]
        let names = selected.filter { $0.0 }.map { $0.1 }
        return names.isEmpty ? "Core files only" : names.joined(separator: " · ")
    }
}

/// Captured once from the saved profile. Never retarget a review after the
/// document changes, even if a replacement has the same scene ID and revision.
@MainActor
struct SceneKitSource {
    let model: StudioSceneModel
    let scene: TerrainSceneSummary
    let profile: PublishedSceneProfile
    let revision: UInt64
    let owner: DocumentLifecycleControl

    var current: Bool {
        model.active && !model.preventsEdits && !profile.stale && model.selection == scene.sceneId
            && model.catalog?.revision == revision && !owner.isClosed()
            && owner.incarnationId() == model.document.engine.documentLifecycleControl().incarnationId()
    }

    var water: Bool { profile.settings.layers.contains { $0.mode == "bake" } }
    var routes: Bool { profile.settings.layers.contains { $0.layerId != scene.layerId && $0.mode == "preserve" } }
}

@MainActor @Observable
final class SceneKitModel: Identifiable {
    let source: SceneKitSource?
    private let engine: Engine
    private let owner: DocumentLifecycleControl
    var approval: SceneTransferApproval?
    var options = SceneKitOptions.localOnly {
        didSet {
            if oldValue != options {
                approval = nil
                error = nil
            }
        }
    }
    private(set) var waiting = false
    private(set) var stopping = false
    private(set) var inspecting = false
    private(set) var savedBeforeStop = false
    private(set) var report: SceneKitReport?
    private(set) var folder: URL?
    private(set) var error: String?
    private var control: TerrainOperationControl?
    private var ticket = UUID()

    init(source: SceneKitSource) {
        self.source = source
        engine = source.model.document.engine
        owner = source.owner
    }

    /// Verification needs no scene or original document.
    init(inspector engine: Engine) {
        source = nil
        self.engine = engine
        owner = engine.documentLifecycleControl()
    }

    func stop() {
        guard let control, waiting else { return }
        stopping = true
        control.cancel()
    }

    func close() {
        ticket = UUID()
        control?.cancel()
        control = nil
        approval = nil
        waiting = false
        stopping = false
    }

    @discardableResult
    func export(to folder: URL) -> Task<Void, Never>? {
        guard !waiting, !inspecting, report == nil, let source, let approval else { return nil }
        self.approval = nil
        guard source.current, engine.revision() == source.revision else {
            error = "The document changed or is locked. Close this sheet and reload the profile."
            return nil
        }
        let stop: TerrainOperationControl
        do { stop = try TerrainOperationControl.forSceneMaterial() } catch {
            self.error = tableErrorMessage(error)
            return nil
        }
        control = stop
        let scene = source.scene.sceneId, profile = source.profile.profileId, revision = source.revision
        return perform(folder) { [engine, options] in
            try engine.exportSceneKit(sceneId: scene, profileId: profile, expectedRevision: revision,
                                      options: options, approval: approval, folder: folder.path, control: stop)
        }
    }

    @discardableResult
    func verify(_ folder: URL) -> Task<Void, Never>? {
        guard !waiting else { return nil }
        inspecting = true
        approval = nil
        return perform(folder) { [engine] in try engine.verifySceneKit(folder: folder.path) }
    }

    private func perform(_ destination: URL, _ operation: @escaping @Sendable () throws -> SceneKitReport) -> Task<Void, Never> {
        waiting = true
        folder = destination
        report = nil
        error = nil
        let request = UUID()
        ticket = request
        return Task { [weak self] in
            guard let self, self.ticket == request else { return }
            defer {
                if self.ticket == request {
                    self.control = nil
                    self.stopping = false
                    self.waiting = false
                }
            }
            let result = await Task.detached(priority: .userInitiated, operation: operation).result
            guard self.ticket == request else { return }
            guard !self.owner.isClosed(),
                  self.owner.incarnationId() == self.engine.documentLifecycleControl().incarnationId() else {
                self.error = "The document closed or changed. Check the destination folder before retrying."
                return
            }
            switch result {
            case .success(let report):
                self.report = report
                if self.stopping { self.savedBeforeStop = true }
            case .failure(let error):
                self.error = tableErrorMessage(error)
            }
        }
    }
}
