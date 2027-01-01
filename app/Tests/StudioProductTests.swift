// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import Testing

@MainActor @Suite(.serialized)
struct StudioProductTests {
    private let sentinel = "stac.sentinel-2-l2a-01fccd95"

    @Test func imageryOptionsBelongToTheSourceAndScenePinsToTheArea() async throws {
        let doc = MapDocument()
        defer { doc.close() }
        let launcher = RecordingLauncher()
        let client = RecordingCatalogClient(engine: doc.engine)
        let model = CatalogSearchModel(document: doc, client: client, launcher: launcher)
        model.select(sentinel)
        await model.settle()
        model.layerName = "September"
        model.setMaxCloud(10)
        model.setStretch(.fixed(min: 0, max: 0.3))
        model.setScenes(["morning", "afternoon"])
        await model.settle()
        model.select("copernicus.glo-30")
        await model.settle()
        #expect(model.imagery.scenes.isEmpty && model.layerName == nil)
        model.select(sentinel)
        await model.settle()
        #expect(model.layerName == "September")
        #expect(model.imagery.scenes == ["morning", "afternoon"])
        #expect(model.imagery.maxCloud == 10)
        model.isActive = true
        model.documentChanged()
        await model.settle()
        #expect(model.imagery.scenes == ["morning", "afternoon"])
        model.chooseCurrentView()
        await model.settle()
        #expect(model.imagery.scenes.isEmpty)
        #expect(model.imagery.maxCloud == 10 && model.imagery.stretch == .fixed(min: 0, max: 0.3))
        #expect(model.layerName == "September")
        #expect(!client.calls.contains { if case .stac = $0 { true } else { false } })
        #expect(launcher.planIds.isEmpty)
    }

    @Test func changingAConflictCannotSubmitTheOldRelease() async throws {
        let doc = MapDocument()
        defer { doc.close() }
        let launcher = RecordingLauncher()
        let model = CatalogSearchModel(document: doc, client: doc.engine, launcher: launcher)
        let id = "usgs.3dep-1as-tetons"
        _ = try doc.engine.setCrs(crs: "EPSG:4326")
        try doc.engine.setViewExtent(extent: ViewExtent(minX: -110.85, minY: 43.65, maxX: -110.65, maxY: 43.85))
        model.select(id)
        await model.settle()
        let request = try #require(model.plan)
        #expect(model.canAdd)
        model.beginProducts(id)
        #expect(model.add() == nil)
        let partial = CatalogElevationProductSearch(datasetId: id, tnmDataset: "3DEP", area: request.area,
            requestUrl: "", total: 0, candidates: [], excluded: [],
            conflicts: [.init(code: "metadata_missing", blocking: true, accepted: true, reason: "Metadata"),
                        .init(code: "vertical_reference_outside_conus", blocking: true, accepted: false, reason: "Datum")],
            selection: nil, stored: false)
        model.remember(partial)
        model.select("copernicus.glo-30")
        await model.settle()
        model.select(id)
        await model.settle()
        #expect(model.productSearch?.acceptedCodes == ["metadata_missing"])
        #expect(model.add() == nil && launcher.planIds.isEmpty)
        var accepted = partial
        accepted.selection = CatalogTnmSelection(datasetId: id, release: request.release, assets: [],
                                                 accepted: ["metadata_missing", "vertical_reference_outside_conus"])
        accepted.stored = true
        model.remember(accepted)
        await model.settle()
        #expect(model.canAdd)
        model.chooseArea(.typedBounds(bounds: request.area.bounds))
        await model.settle()
        #expect(model.productSearch?.selection == accepted.selection)
    }

    @Test func repeatedRecipeConfirmationDoesNotAddTheSameGroupTwice() async throws {
        let doc = MapDocument()
        defer { doc.close() }
        _ = try doc.engine.setCrs(crs: "EPSG:4326")
        try doc.engine.setViewExtent(extent: ViewExtent(minX: -110.85, minY: 43.65, maxX: -110.65, maxY: 43.85))
        let launcher = RecordingRecipeLauncher()
        let recipe = CatalogRecipeModel(document: doc, client: doc.engine, launcher: launcher)
        recipe.refresh(area: .mapExtent)
        await recipe.settle()
        #expect(recipe.roleLines.count == 5)
        #expect(recipe.add() == nil && launcher.ids.isEmpty)
        recipe.review()
        #expect(recipe.add() != nil)
        recipe.review()
        #expect(recipe.add() == nil && launcher.ids.count == 1)
        recipe.refresh(area: .mapExtent)
        await recipe.settle()
        #expect(!recipe.canAdd)
    }
}
