// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import Observation

/// The renderer consumes prepared terrain through the page display list.
/// No document edit is involved in preparation or pointer previews.
@MainActor @Observable
final class LayoutPageTerrain {
    struct Key: Equatable, Sendable {
        let page: String
        let revision: UInt64
        let incarnation: String

        func matches(_ engine: Engine) -> Bool {
            let owner = engine.documentLifecycleControl()
            return !owner.isClosed() && incarnation == owner.incarnationId() && revision == engine.revision()
        }
    }

    private struct Preview {
        let key: Key
        let engine: Engine
        let frame: String
        let camera: SceneCamera
        let ticket: UUID
    }

    private(set) var generation = 0
    private(set) var ready: Key?
    private(set) var preparing = false
    private(set) var warnings: [String] = []
    private var owner: (engine: Engine, control: TerrainOperationControl)?
    private var ticket = UUID()
    private var preview: Preview?
    private var pending: Preview?
    private var active: TerrainOperationControl?
    private var draining = false

    func prepare(_ key: Key?, model: LayoutWorkspaceModel) async {
        guard !Task.isCancelled, model.terrainKey == key else { return }
        if let key, ready == key { return }
        retire()
        let engine = model.document.engine
        guard let key, !Task.isCancelled, key.matches(engine), model.terrainKey == key else { return }
        let id = ticket
        preparing = true
        defer {
            if ticket == id {
                preparing = false
                if Task.isCancelled { retire() }
            }
        }
        do {
            let control = try TerrainOperationControl.forSceneMaterial()
            owner = (engine, control)
            let notices = try await withTaskCancellationHandler {
                try await Task.detached(priority: .userInitiated) {
                    try engine.preparePageTerrain(pageId: key.page, expectedRevision: key.revision, control: control)
                }.value
            } onCancel: { control.cancel() }
            guard !Task.isCancelled, ticket == id, key.matches(engine), model.terrainKey == key else { return }
            warnings = notices
            ready = key
            generation &+= 1
            if let drag = model.activeFrameContents, drag.terrainEpoch == key.incarnation,
               drag.terrain?.revision == key.revision, let camera = drag.draftCamera {
                show(camera, frame: drag.frameID, key: key, engine: engine)
            }
        } catch {
            if !Task.isCancelled, ticket == id, key.matches(engine), model.terrainKey == key {
                warnings = [tableErrorMessage(error)]
            }
        }
    }

    /// One active frame and only the most recent queued pose. Releasing
    /// the pointer cancels both before the camera command is admitted.
    func show(_ camera: SceneCamera, frame: String, key: Key, engine: Engine) {
        guard key == ready, key.matches(engine) else { return }
        let next = Preview(key: key, engine: engine, frame: frame, camera: camera, ticket: UUID())
        preview = next
        pending = next
        guard !draining else { return }
        draining = true
        Task { [weak self] in await self?.drain() }
    }

    private func drain() async {
        defer { draining = false; active = nil }
        while let next = pending {
            pending = nil
            guard next.key == ready, next.key.matches(next.engine) else { continue }
            do {
                let control = try TerrainOperationControl.forSceneMaterial()
                active = control
                let key = next.key, engine = next.engine, frame = next.frame, camera = next.camera
                try await Task.detached(priority: .userInitiated) {
                    try engine.previewPageTerrain(pageId: key.page, artId: frame, expectedRevision: key.revision,
                                                  camera: camera, control: control)
                }.value
                if preview?.ticket == next.ticket, key.matches(engine) { generation &+= 1 }
            } catch {
                if preview?.ticket == next.ticket, next.key.matches(next.engine) {
                    warnings = [tableErrorMessage(error)]
                }
            }
        }
    }

    func clear() {
        pending = nil
        active?.cancel()
        guard let old = preview else { return }
        preview = nil
        guard old.key.matches(old.engine) else { return }
        do { try old.engine.clearPageTerrainPreview(pageId: old.key.page) }
        catch { warnings = [tableErrorMessage(error)] }
        generation &+= 1
    }

    func retire() {
        ticket = UUID()
        pending = nil
        preview = nil
        active?.cancel()
        if let owner {
            owner.control.cancel()
            try? owner.engine.retirePageTerrain(control: owner.control)
            self.owner = nil
            generation &+= 1
        }
        preparing = false
        warnings = []
        ready = nil
    }
}

extension LayoutWorkspaceModel {
    /// A hidden group may contain the only terrain on a page. Its children
    /// must not turn a printable plan sheet into a draft in Proof Room.
    static func showsTerrain(_ items: [LayoutArtItem]) -> Bool {
        let frames = items.filter { $0.kind == .terrainFrame && $0.visible }
        guard !frames.isEmpty else { return false }
        if frames.contains(where: { $0.parentID == nil }) { return true }
        let parents = Dictionary(uniqueKeysWithValues: items.map { ($0.id, $0) })
        return frames.contains { frame in
            var item = frame
            var visited = Set<String>()
            while let id = item.parentID {
                guard visited.insert(id).inserted, let group = parents[id], group.visible,
                      group.clipID != item.id, group.groupMask?.by != item.id else { return false }
                item = group
            }
            return true
        }
    }

    var terrainKey: LayoutPageTerrain.Key? {
        guard isShown, let page = selectedPage, let owner = pageSnapshotOwner,
              Self.showsTerrain(pageItems) else { return nil }
        return LayoutPageTerrain.Key(page: page.id, revision: pageSnapshotRevision, incarnation: owner.incarnationId())
    }
}
