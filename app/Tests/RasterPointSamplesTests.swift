// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import Testing

@MainActor @Suite(.serialized)
struct RasterPointSamplesTests {
    @Test func inspectKnownCellsThenMaterializeAndReopenTheSamplingRecipe() async throws {
        _ = NSApplication.shared
        let document = MapDocument()
        defer { document.close() }
        let folder = FileManager.default.temporaryDirectory.appending(path: UUID().uuidString)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: folder) }
        let source = URL(filePath: #filePath).deletingLastPathComponent()
            .appending(path: "../../testdata/catalog-fixtures/raster/dem-nodata.tif").standardized
        let points = folder.appending(path: "Waypoints.geojson")
        let geojson = #"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{"site_id":"Summit"},"geometry":{"type":"Point","coordinates":[10.015,50.035,1200]}},{"type":"Feature","properties":{"site_id":"Gap"},"geometry":{"type":"Point","coordinates":[10.025,50.025,900]}}]}"#
        try Data(geojson.utf8).write(to: points)
        let raster = try document.engine.importFile(path: source.path, name: "Elevation")
        _ = try document.engine.importFile(path: points.path, name: "Waypoints")
        document.state.refresh(from: document.engine)
        let model = PointSamplesModel(document: document)
        defer { model.invalidate() }
        await model.reload()?.value
        #expect(model.raster?.layer == raster.id && model.key == "site_id")
        let revision = document.engine.revision()
        model.x = "10.015"
        model.y = "50.035"
        await model.inspect()?.value
        #expect(model.read?.values.first?.value == 141)
        model.x = "10.025"
        model.y = "50.025"
        await model.inspect()?.value
        #expect(model.read?.values.first?.reason == "nodata")
        #expect(document.engine.revision() == revision)
        model.fields.prefix = "height"
        await model.run()?.value
        let preview = try #require(model.preview)
        #expect(preview.result.outputs.first?.records == 2)
        #expect(model.descriptor?.recipe.parameters.record.counts.valid == 1)
        #expect(model.descriptor?.recipe.parameters.record.counts.missing["nodata"] == 1)
        #expect(document.engine.revision() == revision)
        let manager = try #require(document.undoManager)
        manager.groupsByEvent = false
        manager.beginUndoGrouping()
        model.accept()
        manager.endUndoGrouping()
        #expect(document.engine.revision() == revision + 1)
        let id = try #require(preview.result.outputs.first?.layer_id)
        await model.choose(id)?.value
        #expect(model.pointID != id && model.savedID == id && model.sourceStatus == "Current")
        #expect(model.descriptor?.recipe.parameters.record.fields.prefix == "height")
        #expect(document.engine.listLayers().count == 3)
        model.invalidate()
        manager.undo()
        #expect(document.engine.listLayers().count == 2)
    }
}
