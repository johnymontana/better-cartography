// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import XCTest
@testable import BetterCartography

extension StudioSmokeTests {
    @MainActor
    func testStudioTerrain() async throws {
        let root = try XCTUnwrap(Bundle.main.object(forInfoDictionaryKey: "CartoAgentQARoot") as? String)
        let screenshots = URL(fileURLWithPath: root)
        let output = try fixtureDirectory(in: screenshots)
        let doc = MapDocument()
        defer { doc.close() }
        let engine = doc.engine
        let dem = URL(fileURLWithPath: #filePath).deletingLastPathComponent()
            .appending(path: "../../testdata/catalog-fixtures/raster/dem-nodata.tif").standardized
        let local = output.appending(path: "Elevation.tif")
        try FileManager.default.copyItem(at: dem, to: local)
        try engine.savePackage(path: output.appending(path: "Blank.bcarto").path)
        NSDocumentController.shared.addDocument(doc)
        doc.makeWindowControllers()
        doc.showWindows()
        let host = try XCTUnwrap(doc.windowControllers.first as? MapWindowController)
        let workspace = try XCTUnwrap(host.processingWorkspace)
        let window = try XCTUnwrap(host.window)
        window.setContentSize(.init(width: 800, height: 448))
        window.makeKeyAndOrderFront(nil)
        let undo = try XCTUnwrap(doc.undoManager)
        undo.groupsByEvent = false
        defer {
            if undo.groupingLevel > 0 { undo.endUndoGrouping() }
            undo.groupsByEvent = true
        }
        func settle() async throws { try await Task.sleep(for: .milliseconds(550)) }
        func capture(_ name: String) async throws {
            try await settle()
            let bitmap = try await StudioWindowCapture.capture(window)
            try XCTUnwrap(bitmap.representation(using: .png, properties: [:])).write(
                to: screenshots.appending(path: "studio-\(name).png"), options: .withoutOverwriting)
        }
        try await settle()
        doc.importTerrain(nil)
        let intake = workspace.intake
        intake.source = local.path
        intake.processingCRS = "EPSG:3857"
        intake.resolution = "100"
        intake.mapScale = "100000"
        intake.name = "Highlands"
        await intake.inspect()?.value
        await intake.prepare()?.value
        XCTAssertTrue(intake.canAdd, intake.error ?? intake.problem ?? "Expected a prepared DEM")
        try await settle()
        workspace.onReview?()
        try await capture("terrain-grid")
        undo.beginUndoGrouping()
        intake.add()
        undo.endUndoGrouping()
        try await settle()
        let source = try XCTUnwrap(doc.state.selectedLayerID)
        undo.beginUndoGrouping()
        host.zoomToFit(nil)
        undo.endUndoGrouping()
        try await settle()
        try engine.savePackage(path: output.appending(path: "Highlands.bcarto").path)
        doc.generateContours(nil)
        let contours = try XCTUnwrap(workspace.terrain)
        contours.draft.interval = "10"
        let first = try XCTUnwrap(contours.start())
        contours.draft.interval = "12"
        await first.value
        XCTAssertNil(contours.run.featureCount)
        contours.draft.interval = "10"
        await contours.start()?.value
        let count = try XCTUnwrap(contours.run.featureCount)
        XCTAssertGreaterThan(count, 0)
        XCTAssertTrue(workspace.terrainStatus.contains(count.formatted()))
        XCTAssertTrue(contours.canAdd)
        XCTAssertEqual(engine.listLayers().count, 1)
        try await settle()
        workspace.onReview?()
        try await capture("terrain-contours")
        undo.beginUndoGrouping()
        XCTAssertTrue(contours.add())
        undo.endUndoGrouping()
        workspace.onClose?()
        try await capture("terrain-added")
        XCTAssertEqual(engine.listLayers().count, 2)
        undo.undo()
        try await settle()
        XCTAssertEqual(engine.listLayers().map(\.id), [source])
        doc.state.selectedLayerIDs = [source]
        doc.generateTerrainClasses(nil)
        let classes = try XCTUnwrap(workspace.terrain)
        let stopped = try XCTUnwrap(classes.start())
        workspace.stopRecipe()
        await stopped.value
        XCTAssertFalse(classes.canAdd)
        let older = try XCTUnwrap(classes.start())
        classes.draft.boundaries = "0, 3, 6, 90"
        await older.value
        XCTAssertNil(classes.run.featureCount)
        XCTAssertFalse(classes.canAdd)
        await classes.start()?.value
        let polygons = try XCTUnwrap(classes.run.featureCount)
        XCTAssertGreaterThan(polygons, 0)
        XCTAssertTrue(workspace.terrainStatus.contains(polygons.formatted()))
        try await settle()
        workspace.onReview?()
        try await capture("terrain-classes")
        undo.beginUndoGrouping()
        XCTAssertTrue(classes.add())
        undo.endUndoGrouping()
        workspace.onClose?()
        XCTAssertEqual(engine.listLayers().count, 2)
        undo.undo()
        try await settle()
        XCTAssertEqual(engine.listLayers().map(\.id), [source])
        doc.state.selectedLayerIDs = [source]
        host.showProcessing(.surface)
        let surface = workspace.surface
        surface.sourceID = source
        surface.contourInterval = "10"
        await surface.run()?.value
        XCTAssertNotNil(surface.stage.surfacePreview, surface.stage.message ?? "No relief preview")
        try await settle()
        workspace.onReview?()
        try await capture("terrain-surface")
        XCTAssertEqual(engine.listLayers().map(\.id), [source])
        workspace.retire()
    }
}
