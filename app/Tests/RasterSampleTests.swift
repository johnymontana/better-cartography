// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import Testing

@MainActor @Suite(.serialized)
struct RasterSampleTests {
    private func group<T>(_ manager: UndoManager, _ action: () -> T) -> T {
        manager.beginUndoGrouping()
        defer { manager.endUndoGrouping() }
        return action()
    }

    @Test func sampleReviewIncludesValuesAndMissingKeysBeforeCommit() async throws {
        _ = NSApplication.shared
        let document = MapDocument()
        defer { document.close() }
        let manager = try #require(document.undoManager)
        manager.groupsByEvent = false
        let dem = URL(filePath: #filePath).deletingLastPathComponent()
            .appending(path: "../../testdata/catalog-fixtures/raster/dem-nodata.tif").standardized
        let points = FileManager.default.temporaryDirectory.appendingPathComponent("\(UUID().uuidString).geojson")
        defer { try? FileManager.default.removeItem(at: points) }
        try Data(#"""
        {"type":"FeatureCollection","features":[
         {"type":"Feature","properties":{"key_id":"a"},"geometry":{"type":"Point","coordinates":[10.015,50.075]}},
         {"type":"Feature","properties":{"key_id":"b"},"geometry":{"type":"Point","coordinates":[10.005,50.075]}},
         {"type":"Feature","properties":{"key_id":"c"},"geometry":{"type":"Point","coordinates":[10.25,50.125]}}
        ]}
        """#.utf8).write(to: points)
        let vector = group(manager) {
            document.performEngineEdit("Import", changesSchema: true, onError: { Issue.record($0) }) { engine in
                _ = try engine.importVector(path: points.path, name: "Stations")
                return true
            }
        }
        try #require(vector)
        let raster = group(manager) {
            document.performEngineEdit("Import", changesSchema: true, onError: { Issue.record($0) }) { engine in
                _ = try engine.importRaster(path: dem.path, name: "Elevation")
                return true
            }
        }
        try #require(raster)
        let model = DerivedVectorRecipeModel(document: document)
        defer { model.retire() }
        model.setRepairMode(false, sample: true)
        let source = try #require(model.sources.first?.id)
        let ready = try #require(model.refresh(selecting: source))
        await ready.value
        model.keyColumn = "key_id"
        model.sampling.raster = try #require(model.rasters.first?.id)
        #expect(!model.canEstimate)
        model.sampling.method = "nearest"
        let estimate = try #require(model.estimate())
        await estimate.value
        let run = try #require(model.run(), "\(model.notice ?? "Cannot run")")
        await run.value
        let sampled = try #require(model.preview?.sample, "\(model.notice ?? "Missing point samples")")
        try #require(sampled.valid == 1 && sampled.rows.count == 3)
        #expect(sampled.rows[0].key == "a" && sampled.rows[0].value == 101)
        #expect(!sampled.rows[1].valid && sampled.rows[1].reason == "nodata")
        #expect(sampled.rows[2].value == nil && sampled.rows[2].reason == "outside_coverage")
        #expect(document.engine.listLayers().count == 2)
        try #require(model.canApply)
        let added = group(manager) { model.apply() }
        try #require(added)
        let id = try #require(document.state.selectedLayerID)
        #expect(manager.undoActionName == "Sample Raster at Points")
        manager.undo()
        #expect(document.engine.listLayers().count == 2)
        manager.redo()
        #expect(document.engine.listLayers().count == 3)
        let refresh = try #require(model.refresh(selecting: id))
        await refresh.value
        #expect(model.selected?.request.sample == sampled.recipe.options)
        #expect(model.selected?.stale == false)
        model.setRepairMode(false)
        #expect(model.saved.isEmpty)
    }
}
