// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import Observation

struct TerrainPlacement {
    let origin: LayoutGestureOrigin
    let scene: String
    let view: String
    let map: String?
}

/// The user chooses a saved camera before picking a box on the page.
/// Keeping the original revision prevents a drawing gesture from silently
/// moving to another page, document or replacement camera.
@MainActor @Observable
final class TerrainFrameChoice: Identifiable {
    let origin: LayoutGestureOrigin
    let replacing: TerrainFrameInfo?
    let scenes: [TerrainSceneSummary]
    let maps: [LayoutArtItem]
    var scene = ""
    var views: [SavedViewSummary] = []
    var view = ""
    var map = ""
    var error: String?

    init(origin: LayoutGestureOrigin, replacing: TerrainFrameInfo?, scenes: [TerrainSceneSummary],
         maps: [LayoutArtItem], engine: Engine) {
        self.origin = origin
        self.replacing = replacing
        self.scenes = scenes
        self.maps = maps
        let first = scenes.first { $0.sceneId == replacing?.sceneId } ?? scenes.first
        if let first { select(first.sceneId, engine: engine) }
    }

    func select(_ id: String, engine: Engine) {
        scene = id
        view = ""
        views = []
        error = nil
        do {
            let catalog = try engine.sceneViews(sceneId: id)
            guard catalog.revision == origin.revision else {
                error = "The document changed. Reopen the frame picker."
                return
            }
            views = catalog.views
            let available = views.filter { !$0.locked }
            view = (available.first { $0.isDefault } ?? available.first)?.viewId ?? ""
        } catch { self.error = tableErrorMessage(error) }
    }

    var choice: TerrainPlacement? {
        guard views.contains(where: { $0.viewId == view && !$0.locked }) else { return nil }
        return TerrainPlacement(origin: origin, scene: scene, view: view, map: map.isEmpty ? nil : map)
    }
}

extension LayoutWorkspaceModel {
    var selectedTerrainItem: LayoutArtItem? {
        let items = selection.items
        guard items.count == 1, items.first?.kind == .terrainFrame else { return nil }
        return items.first
    }

    func terrainInfo(_ id: String) -> TerrainFrameInfo? {
        guard let page = selectedPage else { return nil }
        let key = "\(id)#\(document.state.refreshGeneration)"
        if let found = cachedTerrain, found.key == key { return found.info }
        guard let info = try? document.engine.artTerrainFrameGet(artId: id),
              info.pageId == page.id, info.revision == pageSnapshotRevision else { return nil }
        cachedTerrain = (key, info)
        return info
    }

    var canInsertTerrain: Bool {
        canRelinkTerrain && isolatedGroupID == nil
    }

    var canRelinkTerrain: Bool {
        canSwitchSheet && selectedPage != nil && !document.isLocked &&
            activeFrameContents == nil && crop == nil && artworkDialog == nil
    }

    func chooseTerrainFrame(replacing: TerrainFrameInfo? = nil) {
        guard replacing == nil ? canInsertTerrain : canRelinkTerrain, let origin = gestureOrigin() else {
            refuse("Finish the active edit and select an unlocked page outside group isolation.")
            return
        }
        do {
            let catalog = try document.engine.terrainScenes()
            if let blocker = catalog.editBlocker { refuse(blocker); return }
            guard catalog.revision == origin.revision else { refuse("Refresh the page before inserting terrain."); return }
            terrainPicker = TerrainFrameChoice(origin: origin, replacing: replacing, scenes: catalog.scenes,
                maps: pageItems.filter { $0.kind == .frame && $0.visible }, engine: document.engine)
            clearError()
        } catch { fail(error) }
    }

    func acceptTerrainChoice(_ draft: TerrainFrameChoice, draw: Bool) {
        guard terrainPicker === draft, let placement = draft.choice else { return }
        guard let page = selectedPage, page.id == draft.origin.pageID,
              session() == draft.origin.history.incarnationId(), document.engine.revision() == draft.origin.revision,
              !document.isLocked, !document.hasRegisteredDrafts else {
            draft.error = "The page changed or is locked. Close the picker and review the current page."
            return
        }
        if let frame = draft.replacing {
            guard setTerrainFrame(frame, camera: nil, replacement: placement, action: "Relink Terrain Frame") else {
                draft.error = errorMessage
                return
            }
        } else {
            guard chooseTool(.select) else { return }
            if draw {
                terrainPlacement = placement
            } else {
                let rect = CGRect(x: page.margin(.left), y: page.margin(.top),
                    width: page.width - page.margin(.left) - page.margin(.right),
                    height: page.height - page.margin(.top) - page.margin(.bottom))
                guard addTerrainFrame(placement, rect: rect) != nil else { draft.error = errorMessage; return }
            }
        }
        terrainPicker = nil
    }

    @discardableResult
    func addTerrainFrame(_ placement: TerrainPlacement, rect: CGRect) -> String? {
        let origin = placement.origin
        guard selectedPage?.id == origin.pageID, !document.isLocked, !document.hasRegisteredDrafts,
              !rect.isEmpty, !rect.isInfinite, isolatedGroupID == nil else {
            refuse("Draw a rectangle on the original unlocked page.")
            return nil
        }
        let spec = TerrainFrameSpec(x: rect.minX, y: rect.minY, width: rect.width, height: rect.height,
                                     sceneId: placement.scene, viewId: placement.view, copyMapId: placement.map)
        var added: String?
        let changed = document.performScopedEngineEdit("Insert Terrain Frame", expectedHistory: origin.history,
                                                       onError: fail) { engine, admission in
            added = try engine.artAddTerrainFrame(admission: admission, pageId: origin.pageID, frame: spec,
                                                  expectedRevision: origin.revision).artId
            return true
        }
        guard changed, let added else { return nil }
        setSelection([added])
        clearError()
        return added
    }

    @discardableResult
    func setTerrainFrame(_ info: TerrainFrameInfo, camera: SceneCamera?,
                         replacement: TerrainPlacement? = nil, action: String) -> Bool {
        guard !document.isLocked, let origin = gestureOrigin(), origin.revision == info.revision,
              origin.pageID == info.pageId, let item = selectedTerrainItem, item.id == info.artId, !item.locked,
              replacement != nil || (!info.viewLocked && info.problem == nil),
              activeFrameContents?.gesture == nil else {
            refuse("This frame changed or is locked. Review its saved view before editing.")
            return false
        }
        var accepted = false
        document.performScopedEngineEdit(action, expectedHistory: origin.history, onError: fail) { engine, admission in
            _ = try engine.artTerrainFrameSet(admission: admission, artId: info.artId, sceneId: replacement?.scene ?? info.sceneId,
                viewId: replacement?.view ?? info.viewId, cameraOverride: camera, expectedRevision: info.revision)
            accepted = true
            return engine.revision() != info.revision
        }
        if accepted { clearError() }
        refreshFrameContents()
        return accepted
    }

    func resetTerrainFrame(_ info: TerrainFrameInfo) {
        guard info.localCamera, !document.hasRegisteredDrafts else { return }
        setTerrainFrame(info, camera: nil, action: "Reset Terrain Camera")
    }

    @discardableResult
    func enterTerrainFrame(_ id: String) -> Bool {
        guard !document.isLocked, canSwitchSheet, let item = pageItems.first(where: { $0.id == id }),
              !item.locked, let info = terrainInfo(id), let epoch = session() else {
            refuse("Unlock the frame and finish any pending edits first.")
            return false
        }
        guard let contents = LayoutFrameContents(terrain: info, item: item, items: pageItems, epoch: epoch) else {
            refuse(info.problem ?? "The saved view is locked or unavailable. Choose another view in the inspector.")
            return false
        }
        guard chooseTool(.select) else { return false }
        selectItems([id])
        frameContents = contents
        clearError()
        return true
    }

    func previewTerrain(_ contents: inout LayoutFrameContents) {
        guard let frame = contents.terrain else { return }
        contents.draftCamera = nil
        do {
            guard let key = terrainKey, key.revision == frame.revision, key.incarnation == contents.terrainEpoch,
                  !document.isLocked, !document.hasRegisteredDrafts else { pageTerrain.clear(); return }
            guard let camera = try contents.movedCamera(document.engine) else { pageTerrain.clear(); return }
            contents.draftCamera = camera
            pageTerrain.show(camera, frame: frame.artId, key: key, engine: document.engine)
        } catch { pageTerrain.clear(); fail(error) }
    }

    func commitTerrain(_ contents: LayoutFrameContents) -> Bool {
        pageTerrain.clear()
        var ended = contents
        ended.end()
        frameContents = ended
        guard let frame = contents.terrain, let camera = contents.draftCamera else {
            refreshFrameContents()
            return true
        }
        guard contents.terrainEpoch == session(), !document.hasRegisteredDrafts else {
            exitFrameContents()
            return false
        }
        return setTerrainFrame(frame, camera: camera, action: "Change Terrain Camera")
    }
}
