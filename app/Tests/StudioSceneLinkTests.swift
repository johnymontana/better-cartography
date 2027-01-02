// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import Testing

@MainActor @Suite(.serialized)
struct StudioSceneLinkTests {
    @Test func onlyTheReviewedResetLinkCanBeReplaced() {
        _ = NSApplication.shared
        let document = MapDocument()
        defer { document.close() }
        let owner = document.engine.documentLifecycleControl()
        let catalog = SceneReferenceCatalog(sceneId: "guide", sceneName: "Guide", revision: 1,
            layerId: "terrain", layerName: "Terrain", users: [], frames: [], replacements: [])
        let camera = SceneCamera(targetEM: 0, targetNM: 0, targetHM: 0, headingDeg: 0,
            depressionDeg: 35, widthM: 9000, pivotM: 0, exaggeration: 1)
        let pose = SavedViewPose(camera: camera, crop: nil, showColors: true)
        func view(_ name: String, locked: Bool, isDefault: Bool) -> SavedViewSummary {
            SavedViewSummary(viewId: name, name: name, revision: 1, locked: locked, pose: pose,
                canReset: false, isDefault: isDefault, consumers: [])
        }
        let views = [view("Valley", locked: false, isDefault: true),
                     view("Peak", locked: true, isDefault: false)]
        let draft = SceneLinkDraft(.removeView, owner: owner, links: catalog, views: views)
        draft.viewID = "Valley"
        #expect(draft.needsReplacement && draft.edit == nil)
        for id in ["Valley", "Deleted"] {
            draft.replacement = id
            #expect(draft.edit == nil)
        }
        draft.replacement = "Peak"
        #expect(draft.edit != nil)
        draft.viewID = "Peak"
        #expect(draft.replacement.isEmpty && draft.edit == nil)
        let deletion = SceneLinkDraft(.delete, owner: owner, links: catalog, views: views)
        #expect(deletion.edit == nil)
        let rebind = SceneLinkDraft(.rebind, owner: owner, links: catalog, views: views)
        rebind.layerID = "Deleted"
        #expect(rebind.edit == nil)
        let last = SceneLinkDraft(.removeView, owner: owner, links: catalog, views: [views[0]])
        last.viewID = "Valley"
        #expect(!last.needsReplacement && last.edit != nil)
    }
}
