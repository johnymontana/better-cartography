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
        let water = ProfileLayerChoice(layerId: "water", name: "Lakes", role: "Water")
        let catalog = SceneProfileCatalog(sceneId: "tetons", revision: revision, layers: [layer, water], clip: clip, profiles: [])
        let draft = StudioProfileDraft(catalog: catalog, views: [], owner: doc.engine.documentLifecycleControl(), id: nil)
        #expect(draft.settings.target == "model" && draft.settings.heightFactor == 1)
        #expect(draft.settings.layers.first?.required == true)
        #expect(draft.settings.layers.map(\.mode) == ["preserve", "omit"])
        #expect(draft.settings.layers.last?.required == false)
        draft.settings.heightFactor = 2
        draft.halveClip()
        #expect(draft.settings.clip == TerrainSceneExtent(minX: 25, minY: 50, maxX: 75, maxY: 150))
        draft.reset("model")
        #expect(draft.settings.heightFactor == 1 && draft.settings.clip == clip)
        draft.reset("page")
        #expect(draft.needsView && draft.settings.viewId == nil)
        #expect(draft.settings.heightFactor == 2 && draft.settings.ppi == 300)
        #expect(draft.settings.width == 12 && draft.settings.height == 8)
        #expect(draft.settings.layers.map(\.mode) == ["preserve", "bake"])
        draft.reset("relief")
        #expect(draft.settings.width == 140 && draft.settings.height == 210)
        #expect(draft.settings.ppi == nil && !draft.needsView)
        #expect(doc.engine.revision() == revision)
    }

    @Test func materialsRequireExplicitComponentChoices() {
        _ = NSApplication.shared
        let doc = MapDocument()
        defer { doc.close() }
        let terrain = ProfileLayerChoice(layerId: "terrain", name: "Relief", role: "Terrain")
        let water = ProfileLayerChoice(layerId: "water", name: "Lakes", role: "Water")
        let routes = ProfileLayerChoice(layerId: "river", name: "Rivers", role: "Feature")
        let catalog = SceneProfileCatalog(sceneId: "scene", revision: doc.engine.revision(),
            layers: [terrain, water, routes], clip: TerrainSceneExtent(minX: 0, minY: 0, maxX: 100, maxY: 200), profiles: [])
        let draft = StudioProfileDraft(catalog: catalog, views: [], owner: doc.engine.documentLifecycleControl(), id: nil)
        #expect(draft.settings.layers.map(\.mode) == ["preserve", "omit", "omit"])
        #expect(terrain.modelChoices.map(\.mode) == ["preserve"])
        #expect(water.modelChoices.map(\.mode) == ["omit", "bake"])
        #expect(routes.modelChoices.map(\.mode) == ["omit", "preserve"])
        draft.settings.layers[1].mode = "bake"
        draft.settings.layers[2].mode = "preserve"
        draft.reconcileLayers()
        #expect(draft.settings.layers.map(\.mode) == ["preserve", "bake", "preserve"])
        draft.reset("model")
        #expect(draft.settings.layers.map(\.mode) == ["preserve", "omit", "omit"])
        #expect(doc.engine.revision() == catalog.revision)
    }

    @Test(arguments: [nil, .baked, .relightable] as [SceneGlbMaterial?])
    func stoppingBeforeGeometryStartsDoesNotPublishOrReportSuccess(material: SceneGlbMaterial?) async throws {
        _ = NSApplication.shared
        let doc = MapDocument()
        defer { doc.close() }
        let build = SceneBuildModel()
        let destination = FileManager.default.temporaryDirectory.appending(path: UUID().uuidString)
        let step = SceneBuildModel.Step.geometry(destination, SceneTransferApproval(fingerprint: "", layers: []),
                                                 material: material)
        let work = try #require(build.run(step, engine: doc.engine, scene: "test", profile: "model",
                                          revision: doc.engine.revision()))
        build.stop()
        await work.value
        #expect(!build.waiting && !build.stopping && !build.failed)
        #expect(build.report == nil && build.folder == nil && build.control == nil)
        #expect(build.message == "Stopped before export.")
        #expect(!FileManager.default.fileExists(atPath: destination.path))
    }
}
