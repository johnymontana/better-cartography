// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import SwiftUI
import XCTest
@testable import BetterCartography

extension StudioSmokeTests {
    @MainActor
    func testStudioRasterRecipes() async throws {
        let root = try XCTUnwrap(Bundle.main.object(forInfoDictionaryKey: "CartoAgentQARoot") as? String)
        let screenshots = URL(fileURLWithPath: root)
        let output = try fixtureDirectory(in: screenshots)
        let doc = MapDocument()
        defer { doc.close() }
        let undo = try XCTUnwrap(doc.undoManager)
        undo.groupsByEvent = false
        undo.beginUndoGrouping()
        defer {
            if undo.groupingLevel > 0 { undo.endUndoGrouping() }
            undo.groupsByEvent = true
        }
        let engine = doc.engine
        let dem = URL(fileURLWithPath: #filePath).deletingLastPathComponent()
            .appending(path: "../../testdata/catalog-fixtures/raster/dem-nodata.tif").standardized
        let local = output.appending(path: "Elevation.tif")
        try FileManager.default.copyItem(at: dem, to: local)
        let points = output.appending(path: "Stations.geojson")
        try Data(#"""
        {"type":"FeatureCollection","features":[
         {"type":"Feature","properties":{"code":"A","name":"Inside"},"geometry":{"type":"Point","coordinates":[10.015,50.075]}},
         {"type":"Feature","properties":{"code":"B","name":"Missing"},"geometry":{"type":"Point","coordinates":[10.005,50.075]}},
         {"type":"Feature","properties":{"code":"C","name":"Outside"},"geometry":{"type":"Point","coordinates":[10.25,50.125]}}
        ]}
        """#.utf8).write(to: points)
        _ = try engine.importVector(path: points.path, name: "Stations")
        _ = try engine.importRaster(path: local.path, name: "Elevation")
        let raster = try XCTUnwrap(engine.listLayers().first { $0.kind == "raster" }?.id)
        let sites = try XCTUnwrap(engine.listLayers().first { $0.kind == "vector" }?.id)
        try engine.savePackage(path: output.appending(path: "Field.bcarto").path)
        NSDocumentController.shared.addDocument(doc)
        doc.makeWindowControllers()
        doc.showWindows()
        let host = try XCTUnwrap(doc.windowControllers.first as? MapWindowController)
        let window = try XCTUnwrap(host.window)
        window.setContentSize(.init(width: 800, height: 464))
        window.makeKeyAndOrderFront(nil)
        func settle() async throws { try await Task.sleep(for: .milliseconds(600)) }
        func capture(_ surface: NSWindow, _ name: String) async throws {
            try await settle()
            let bitmap = try await StudioWindowCapture.capture(surface)
            try XCTUnwrap(bitmap.representation(using: .png, properties: [:])).write(
                to: screenshots.appending(path: "studio-\(name).png"), options: .withoutOverwriting)
        }
        try await settle()
        doc.inspectStudioSource(raster)
        try await settle()
        let presenter = try XCTUnwrap(window.contentViewController)
        let prep = RasterPreparationModel(document: doc)
        let sheet = NSHostingController(rootView: RasterPreparationSheet(model: prep, layerID: raster))
        sheet.sizingOptions = .preferredContentSize
        presenter.presentAsSheet(sheet)
        try await settle()
        let panel = try XCTUnwrap(window.attachedSheet)
        try await capture(panel, "grid-input")
        XCTAssertEqual(prep.info?.size, [8,8])
        prep.draft.resampling = "nearest"
        await prep.estimate()?.value
        await prep.run()?.value
        XCTAssertEqual(prep.preview?.recipe.validPixels, 60, prep.notice ?? "No grid")
        try await capture(panel, "grid-review")
        undo.endUndoGrouping()
        undo.beginUndoGrouping()
        XCTAssertTrue(prep.apply())
        presenter.dismiss(sheet)
        try await settle()
        let prepared = try XCTUnwrap(doc.state.selectedLayerID)
        XCTAssertNotEqual(prepared, raster)
        host.showProcessing(.sampleRaster, sourceID: sites)
        try await settle()
        let workspace = try XCTUnwrap(host.processingWorkspace)
        let model = workspace.derived
        model.keyColumn = "code"
        model.sampling.raster = prepared
        model.sampling.method = "nearest"
        try await settle()
        await model.estimate()?.value
        await model.run()?.value
        let sample = try XCTUnwrap(model.preview?.sample, model.notice ?? "No sample")
        XCTAssertEqual(sample.valid, 1)
        XCTAssertEqual(sample.rows.first { $0.key == "A" }?.value, 101)
        XCTAssertEqual(sample.rows.first { $0.key == "B" }?.reason, "nodata")
        XCTAssertEqual(sample.rows.first { $0.key == "C" }?.reason, "outside_coverage")
        workspace.onReview?()
        try await capture(window, "grid-samples")
        undo.endUndoGrouping()
        undo.beginUndoGrouping()
        XCTAssertTrue(model.apply())
        workspace.onClose?()
        try await settle()
        let result = try XCTUnwrap(doc.state.selectedLayerID)
        XCTAssertTrue(doc.performEngineEdit("Edit station", changesSchema: true) {
            try $0.setColumn(layerId: sites, name: "name", expr: "CASE WHEN code='A' THEN 'Moved' ELSE name END")
            return true
        })
        try await settle()
        let revision = engine.revision()
        host.showProcessing(.sampleRaster, sourceID: result)
        try await settle()
        XCTAssertTrue(model.selected?.stale == true)
        XCTAssertEqual(model.selected?.request.sample, sample.recipe.options)
        XCTAssertEqual(revision, engine.revision())
        XCTAssertEqual(engine.listLayers().count, 4)
        try await capture(window, "grid-stale")
        try engine.savePackage(path: output.appending(path: "Stations.bcarto").path)
    }
}
