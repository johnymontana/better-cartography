// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import Testing

@MainActor @Suite(.serialized)
struct StudioSceneProfileTests {
    @Test func destinationsResetOnlyTheDraft() {
        _ = NSApplication.shared
        let doc = MapDocument()
        defer { doc.close() }
        let revision = doc.engine.revision()
        let clip = TerrainSceneExtent(minX: 0, minY: 0, maxX: 100, maxY: 200)
        let layer = ProfileLayerChoice(layerId: "terrain", name: "Relief", role: "Terrain")
        let catalog = SceneProfileCatalog(sceneId: "tetons", revision: revision, layers: [layer], clip: clip, profiles: [])
        let draft = StudioProfileDraft(catalog: catalog, views: [], owner: doc.engine.documentLifecycleControl(), id: nil)
        #expect(draft.settings.target == "model" && draft.settings.heightFactor == 1)
        #expect(draft.settings.layers.first?.required == true)
        draft.reset("page")
        #expect(draft.needsView && draft.settings.viewId == nil)
        #expect(draft.settings.heightFactor == 2 && draft.settings.ppi == 300)
        #expect(draft.settings.width == 12 && draft.settings.height == 8)
        draft.reset("relief")
        #expect(draft.settings.width == 140 && draft.settings.height == 210)
        #expect(draft.settings.ppi == nil && !draft.needsView)
        #expect(doc.engine.revision() == revision)
    }
}
