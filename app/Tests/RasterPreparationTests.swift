// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import Testing

@MainActor @Suite(.serialized)
struct RasterPreparationTests {
    private func step<T>(_ manager: UndoManager, _ action: () -> T) -> T {
        manager.beginUndoGrouping()
        defer { manager.endUndoGrouping() }
        return action()
    }

    @Test func reviewedRasterUsesRealGeoTIFFAndNativeUndo() async throws {
        _ = NSApplication.shared
        let document = MapDocument()
        defer { document.close() }
        let manager = try #require(document.undoManager)
        manager.groupsByEvent = false
        let dem = URL(filePath: #filePath).deletingLastPathComponent()
            .appending(path: "../../testdata/catalog-fixtures/raster/dem-nodata.tif").standardized
        let imported = step(manager) {
            document.performEngineEdit("Import", changesSchema: true, onError: { Issue.record($0) }) { engine in
                _ = try engine.importRaster(path: dem.path, name: "Source")
                return true
            }
        }
        try #require(imported)
        let input = try #require(document.state.layers.first?.id)
        let model = RasterPreparationModel(document: document)
        defer { model.retire() }
        let loading = try #require(model.inspect(input))
        await loading.value
        let info = try #require(model.info, "\(model.notice ?? "Missing raster metadata")")
        #expect(info.size == [8, 8] && info.epsg == 4326)
        #expect(!model.canEstimate)
        model.draft.resampling = "nearest"
        let estimate = try #require(model.estimate())
        document.changed()
        model.documentRefreshed()
        await estimate.value
        document.changed()
        model.documentRefreshed()
        let plan = try #require(model.plan, "\(model.notice ?? "No storage estimate")")
        #expect(plan.outputBytes > 0 && plan.temporaryBytes >= plan.outputBytes)
        let first = try #require(model.run())
        model.discard()
        await first.value
        #expect(!model.canApply && document.state.layers.count == 1)
        let next = try #require(model.estimate())
        await next.value
        let run = try #require(model.run())
        await run.value
        let report = try #require(model.preview, "\(model.notice ?? "Missing preview")")
        #expect(report.recipe.validPixels == 60 && report.recipe.roundedSamples == 0)
        #expect(document.state.layers.count == 1)
        let added = step(manager) { model.apply() }
        try #require(added, "\(model.notice ?? "Cannot commit")")
        #expect(!model.apply() && document.state.layers.count == 2)
        manager.undo()
        #expect(document.engine.listLayers().count == 1)
        manager.redo()
        #expect(document.engine.listLayers().count == 2)
        let refresh = try #require(model.refresh())
        await refresh.value
        let status = try #require(model.saved.first)
        #expect(!status.stale && status.recipe.request == report.recipe.request)
        let destination = FileManager.default.temporaryDirectory.appendingPathComponent("\(UUID().uuidString).tif")
        defer { try? FileManager.default.removeItem(at: destination) }
        let writing = try #require(model.export(status.layer, to: destination))
        await writing.value
        let data = try Data(contentsOf: destination)
        #expect(UInt64(data.count) == report.outputBytes)
        model.reuse(status)
        #expect(model.input == report.recipe.request)
    }

    @Test func classMapsKeepTheirEditionAndNearestSamplingAcrossReruns() throws {
        let grid = #"""
        {"epsg":4326,"size":[2,2],"affine":[0,1,0,2,0,-1],
        "bands":[{"band":1,"datatype":"Byte","nodata":"0","scale":1,"offset":0,"unit":"","masked":false,"alpha":false}],
        "class_legend":{"dataset_id":"worldcover.map-2021-v200","classes":[[10,"#006400","Tree cover"]]}}
        """#
        let info = try CatalogJSON.decode(RasterGridInput.self, from: grid)
        var draft = RasterGridDraft()
        draft.resampling = "bilinear"
        draft.useGrid(info, source: UUID().uuidString)
        let request = try #require(draft.request)
        #expect(request.targetEpsg == 4326 && request.origin == [0, 2])
        #expect(request.categorical && request.resampling == "nearest")
        #expect(request.bands == [1] && request.scaling == "preserve")
        #expect(request.datatype == "uint8" && request.nodata == 0)
        draft.bands = "2"
        #expect(draft.correction?.contains("class legend") == true && draft.request == nil)
        draft.bands = "1"
        draft.categorical = false
        #expect(draft.correction?.contains("class legend") == true && draft.request == nil)
        draft.useRecipe(request, legend: info.classLegend)
        #expect(draft.classDatasetID == "worldcover.map-2021-v200" && draft.request == request)
        let ordinary = try CatalogJSON.decode(RasterGridInput.self, from: grid.replacingOccurrences(of: "class_legend", with: "other"))
        draft.useGrid(ordinary, source: UUID().uuidString)
        #expect(draft.classDatasetID == nil && !draft.categorical && draft.request == nil)
    }

    @Test func malformedFieldsNeverFallBackToPreviousValues() throws {
        var draft = RasterGridDraft()
        draft.source = UUID().uuidString
        draft.epsg = "4326"
        draft.west = "-110.25"
        draft.north = "41.5"
        draft.xStep = "0.125"
        draft.yStep = "0.25"
        draft.columns = "5"
        draft.rows = "10"
        draft.bands = "3, 1"
        draft.polygon = "-110,41\n-109,41\n-109,39"
        #expect(draft.request == nil)
        draft.categorical = true
        let request = try #require(draft.request)
        #expect(request.targetEpsg == 4326 && request.origin == [-110.25, 41.5])
        #expect(request.polygon?.first == [-110, 41])
        #expect(request.bands == [3, 1] && request.resampling == "nearest" && request.polygon?.count == 3)
        let json = try CatalogJSON.encodeText(request)
        #expect(json.contains("\"target_epsg\"") && json.contains("\"write_mask\""))
        draft.epsg = ""
        #expect(draft.request == nil)
        draft.epsg = "26912"
        draft.north = "nan"
        #expect(draft.request == nil)
        draft.north = "4200000"
        draft.west = "500000"
        draft.polygon = ""
        let revised = try #require(draft.request)
        #expect(revised.targetEpsg == 26912 && revised.origin == [500000, 4200000])
        draft.bands = "3, , 1"
        #expect(draft.request == nil)
        draft.bands = "1"
        draft.polygon = "0,0\n1,\n1,1"
        #expect(draft.request == nil)
        draft.polygon = ""
        draft.nodata = "nan"
        #expect(draft.request == nil)
    }
}
