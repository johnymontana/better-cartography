// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import Testing

@MainActor @Suite(.serialized)
struct StudioGridTests {
    @Test func gridAndMissingReasonsStaySeparate() {
        let grid = RasterGridInput(classLegend: nil, epsg: 4326, affine: [10, 0.01, 0, 50.08, 0, -0.01],
            size: [8, 8], bands: [.init(band: 1, datatype: "Int16", nodata: "-9999",
                scale: 1, offset: 0, unit: "m", masked: false, alpha: false)])
        #expect(StudioGridText.dimensions(grid.size) == "8 × 8")
        #expect(StudioGridText.alignment(grid).contains("10.0"))
        #expect(StudioGridText.alignment(grid).contains("50.08"))
        #expect(StudioGridText.dimensions([]) == "Unknown grid")
        #expect(StudioGridText.value(.init(key: "A", valid: true, value: 0, reason: nil), unit: "m") == "0.0 m")
        #expect(StudioGridText.value(.init(key: "B", valid: false, value: nil, reason: "nodata"), unit: "m") == "NoData")
        #expect(StudioGridText.value(.init(key: "C", valid: false, value: nil, reason: "outside_coverage"), unit: "m") == "Outside coverage")
        var draft = RasterGridDraft()
        draft.useGrid(grid, source: "elevation")
        draft.resampling = "nearest"
        #expect(draft.request != nil)
        draft.epsg = "0"
        #expect(draft.correction?.contains("EPSG") == true)
        draft.epsg = "4326"
        draft.rows = "0"
        #expect(draft.correction?.contains("rows") == true)
        draft.rows = "8"
        draft.bands = "1, 1"
        #expect(draft.correction?.contains("distinct") == true)
        draft.bands = "1"
        draft.xStep = "0"
        #expect(draft.request == nil)
        draft.xStep = "0.01"
        draft.bands = "0"
        #expect(draft.request == nil)
    }

    @Test func manualBandAndPendingWorkSurviveReturn() {
        _ = NSApplication.shared
        let doc = MapDocument()
        defer { doc.close() }
        let workspace = TerrainWorkspaceController(document: doc)
        defer { workspace.retire() }
        workspace.present(.sampleRaster, sourceID: nil)
        let model = workspace.derived
        model.sampling.raster = "elevation"
        model.sampling.band = "2"
        model.sampleBands = [1]
        #expect(model.sampleBandIssue?.contains("Band 2") == true)
        workspace.hide()
        #expect(workspace.needsChoice(.sampleRaster, sourceID: "saved"))
        #expect(workspace.needsChoice(.vectorTools, sourceID: nil))
        #expect(!workspace.needsChoice(.sampleRaster, sourceID: nil))
        workspace.present(nil, sourceID: nil)
        #expect(model.sampling.band == "2")
        model.sampling.band = "1"
        #expect(model.sampleBandIssue == nil)
    }

    @Test func staleInspectCannotRepopulateAfterInvalidation() async throws {
        _ = NSApplication.shared
        let doc = MapDocument()
        defer { doc.close() }
        let dem = URL(filePath: #filePath).deletingLastPathComponent()
            .appending(path: "../../testdata/catalog-fixtures/raster/dem-nodata.tif").standardized
        try #require(doc.performEngineEdit("Import", changesSchema: true) {
            _ = try $0.importRaster(path: dem.path, name: "Elevation")
            return true
        })
        let id = try #require(doc.state.layers.first?.id)
        let model = RasterPreparationModel(document: doc)
        defer { model.retire() }
        let task = try #require(model.inspect(id))
        model.mapChanged()
        await task.value
        #expect(model.info == nil && !model.canEstimate)
        await model.inspect(id)?.value
        model.draft.resampling = "nearest"
        model.draft.name = "Field survey"
        await model.estimate()?.value
        await model.run()?.value
        try #require(model.canApply)
        model.draft.nodata = "-9000"
        #expect(!model.canApply && model.plan == nil && model.draft.name == "Field survey")
        model.mapChanged()
        #expect(!model.canEstimate && !model.canApply)
        #expect(model.draft.name == "Field survey")
        await model.recheck()?.value
        #expect(model.canEstimate && model.draft.nodata == "-9000" && model.draft.name == "Field survey")
    }
}
