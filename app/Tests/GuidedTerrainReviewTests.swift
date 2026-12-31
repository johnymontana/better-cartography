// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import Testing

@MainActor @Suite(.serialized)
struct GuidedTerrainReviewTests {
    private func source(_ name: String) -> URL {
        URL(filePath: #filePath).deletingLastPathComponent()
            .appending(path: "../../testdata/catalog-fixtures/raster/" + name).standardized
    }

    @Test func verifyElevationBeforeAndAfterAReviewedImport() async throws {
        let document = MapDocument()
        defer { document.close() }
        let model = GuidedTerrainReview(document: document, file: source("dem-3857-ft.tif"))
        await model.inspect()?.value
        let read = try #require(model.inspection, "\(model.problem ?? "missing inspection")")
        #expect(read.info.verticalUnit == .internationalFeet)
        #expect(read.info.horizontalCrs?.contains("3857") == true)
        let height = try #require(read.info.minimumMetres)
        #expect(abs(height - 304.8) < 0.001)
        model.processingCRS = "EPSG:32632"
        model.resolution = "250"
        #expect(!model.canPrepare)
        model.confirmed = true
        #expect(model.canPrepare)
        let cancelled = try #require(model.prepare())
        model.clear()
        await cancelled.value
        #expect(model.prepared == nil && document.engine.listLayers().isEmpty)
        await model.inspect()?.value
        model.confirmed = true
        await model.prepare()?.value
        let preview = try #require(model.prepared?.summary(), "\(model.problem ?? "no grid")")
        #expect(preview.resolutionM == 250 && preview.sourceCount == 1)
        #expect(document.engine.listLayers().isEmpty)
        var added: String?
        model.published = { added = $0 }
        await model.add()?.value
        let id = try #require(added)
        #expect(document.engine.listLayers().map(\.id) == [id])
        #expect(try document.engine.terrainSummary(layerId: id).processingCrs == "EPSG:32632")
        #expect(try AgentImportReview.terrainDetail(id, engine: document.engine).contains("international feet"))
    }

    @Test func footGridKeepsRequestedIndexUnitsAndPhysicalMetres() async throws {
        let document = MapDocument()
        defer { document.close() }
        let dem = GuidedTerrainReview(document: document, file: source("dem-3857-ft.tif"))
        await dem.inspect()?.value
        // Keep the 8×8 fixture aligned. At 250 m in UTM, cubic resampling leaves
        // no complete 2×2 block of valid samples for marching squares.
        dem.processingCRS = "EPSG:3857"
        dem.resolution = "250"
        dem.confirmed = true
        await dem.prepare()?.value
        await dem.add()?.value
        let sourceID = try #require(document.state.selectedLayerID)
        let plan = try #require(ContourPlan("generate 10 ft contours with every fifth line emphasized"))
        let run = TerrainVectorRecipeRun()
        await run.run(.contours(plan.options(sourceID)), in: document)?.value
        let count = try #require(run.featureCount)
        try #require(count > 0)
        #expect(run.add(to: document, name: "Feet", action: "Generate Contours"))
        let target = try #require(document.state.selectedLayerID)
        let settings = try document.engine.contourSourceInfo(layerId: target)
        #expect(settings.feet && settings.indexEvery == 5 && settings.interval == 10)
        let intermediate = try document.engine.queryTable(layerId: target, query: .init(offset: 0, limit: 1,
            sort: nil, filter: "NOT is_index AND abs(display_elevation - 1040) < 0.001"))
        let index = try document.engine.queryTable(layerId: target, query: .init(offset: 0, limit: 1,
            sort: nil, filter: "is_index AND abs(display_elevation - 1050) < 0.001"))
        #expect(intermediate.total > 0 && index.total > 0)
        let checked = try document.engine.queryTable(layerId: target, query: .init(offset: 0, limit: 1,
            sort: nil, filter: "abs(elevation_m - display_elevation * 0.3048) < 0.001"))
        #expect(checked.total == Int64(count))
    }

    @Test func nodataIsMissingAndAChangedSourceDoesNotPublish() async throws {
        let document = MapDocument()
        defer { document.close() }
        let file = FileManager.default.temporaryDirectory.appending(path: "\(UUID()).tif")
        defer { try? FileManager.default.removeItem(at: file) }
        try FileManager.default.copyItem(at: source("dem-nodata.tif"), to: file)
        let model = GuidedTerrainReview(document: document, file: file)
        await model.inspect()?.value
        let info = try #require(model.inspection?.info)
        #expect(info.verticalUnit == .metres)
        #expect(info.minimumMetres == 101 && info.nodata.contains("-9999"))
        model.processingCRS = "EPSG:32632"
        model.resolution = "1000"
        model.confirmed = true
        await model.prepare()?.value
        try #require(model.prepared != nil)
        try Data(contentsOf: source("dem-3857-ft.tif")).write(to: file, options: .atomic)
        await model.add()?.value
        #expect(model.problem != nil && model.prepared == nil)
        #expect(document.engine.listLayers().isEmpty)
        let other = GuidedTerrainReview(document: document, file: URL(fileURLWithPath: "/tmp/remote.vrt"))
        #expect(other.inspect() == nil && !other.canPrepare)
    }
}
