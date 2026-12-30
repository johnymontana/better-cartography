// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import Testing

@MainActor
struct StudioRasterTests {
    @Test func displayCausesAreIndependentOfTheSource() throws {
        let doc = MapDocument()
        defer { doc.close() }
        let manager = try #require(doc.undoManager)
        let url = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString + ".tif")
        defer { try? FileManager.default.removeItem(at: url) }
        let dem = URL(filePath: #filePath).deletingLastPathComponent()
            .appending(path: "../../testdata/catalog-fixtures/raster/dem-nodata.tif").standardized
        try FileManager.default.copyItem(at: dem, to: url)
        manager.groupsByEvent = false
        manager.beginUndoGrouping()
        doc.importFile(at: url)
        manager.endUndoGrouping()
        let id = try #require(doc.state.layers.first?.id)
        doc.state.setCanvasSize(.init(width: 600, height: 420), engine: doc.engine)
        let report = try doc.engine.layerRasterInspection(layerId: id)
        #expect(report.info.width == 8)
        #expect(report.info.height == 8)
        #expect(report.displayCrs == doc.engine.crs())
        #expect(report.sampledExtent != nil)
        func cause() -> RasterDisplay.Cause? { RasterDisplay.cause(id: id, state: doc.state) }
        #expect(cause() == nil)
        _ = try doc.engine.setLayerScaleRange(id: id, minScale: nil, maxScale: 1)
        doc.state.refresh(from: doc.engine)
        let name = try #require(doc.state.layers.first).name
        #expect(cause() == .scale(name))
        try doc.engine.setLayerVisibility(id: id, visible: false)
        doc.state.refresh(from: doc.engine)
        #expect(cause() == .hidden(name))
        let prior = doc.engine.revision()
        let style = try doc.engine.rasterStyle(layerId: id)
        var bad = style
        bad.bands = .singleBand(band: 99, ramp: .named(name: "viridis"), min: nil, max: nil, interpolate: true)
        #expect(RasterDisplay.problem(bad.bands, count: report.info.bands)?.contains("99") == true)
        #expect(throws: (any Error).self) { _ = try doc.engine.prepareRasterStyle(layerId: id, style: bad) }
        try FileManager.default.removeItem(at: url)
        #expect(throws: (any Error).self) { _ = try doc.engine.layerRasterInspection(layerId: id) }
        #expect(throws: (any Error).self) { _ = try doc.engine.prepareInspectedRasterStyle(layerId: id, style: style) }
        try doc.recheckRaster(id)
        #expect(try doc.engine.rasterStyle(layerId: id) == style)
        #expect(doc.engine.revision() == prior)
    }

    @Test func diagnosticsKeepLocalReasonsAndHideRemoteCredentials() {
        let local = "The drive is unavailable."
        #expect(RasterDisplay.diagnostic(local) == local)
        for error in ["See /vsicurl/https://user:secret@example.com/cog.tif?token=secret#secret",
                      "Read /vsicurl?url=https%3A%2F%2Fexample.com%2Fsecret failed",
                      "Failed https://example.net/?signature=secret"] {
            #expect(!RasterDisplay.diagnostic(error).contains("secret"))
        }
    }

    @Test func missingAlphaOrReversedStretchRequiresCorrection() {
        let bands = BandStyleSpec.singleBand(band: 1, ramp: .named(name: "viridis"), min: 11, max: 9, interpolate: true)
        #expect(RasterDisplay.problem(bands, count: 1)?.contains("Min") == true)
        let rgb = BandStyleSpec.rgb(red: 1, green: 2, blue: 3, alpha: 4,
                                    levels: .init(black: 0, white: 255, gamma: 1))
        #expect(RasterDisplay.problem(rgb, count: 3)?.contains("4") == true)
        #expect(RasterDisplay.problem(rgb, count: 4) == nil)
        let square = ViewExtent(minX: 0, minY: 0, maxX: 10, maxY: 10)
        #expect(RasterDisplay.intersects(square, square))
        #expect(!RasterDisplay.intersects(square, ViewExtent(minX: 11, minY: 0, maxX: 20, maxY: 10)))
    }
}
