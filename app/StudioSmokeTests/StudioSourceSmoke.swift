// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import SwiftUI
import XCTest
@testable import BetterCartography

extension StudioSmokeTests {
    @MainActor
    func testStudioSources() async throws {
        let root = try XCTUnwrap(Bundle.main.object(forInfoDictionaryKey: "CartoAgentQARoot") as? String)
        let output = URL(fileURLWithPath: root)
        let base = URL(fileURLWithPath: #filePath).deletingLastPathComponent().appending(path: "../..").standardized
        let server = Process()
        let pipe = Pipe()
        server.executableURL = URL(fileURLWithPath: "/usr/bin/python3")
        server.arguments = ["-u", base.appending(path: "scripts/catalog-fixture-serve.py").path,
                            "--port", "0", "--rate", "3200"]
        server.standardOutput = pipe
        try server.run()
        defer { if server.isRunning { server.terminate() } }
        var lines = pipe.fileHandleForReading.bytes.lines.makeAsyncIterator()
        let startupLine = try await lines.next()
        let banner = try XCTUnwrap(startupLine)
        let url = try XCTUnwrap(banner.split(whereSeparator: { $0.isWhitespace }).first { $0.hasPrefix("http://127.0.0.1:") })
        let doc = MapDocument()
        defer { doc.close() }
        // Hosted async tests run without separate AppKit mouse events.
        // Separate acquisition and relink from the Refresh Layer click.
        let history = try XCTUnwrap(doc.undoManager)
        XCTAssertEqual(history.groupingLevel, 0)
        history.groupsByEvent = false
        history.beginUndoGrouping()
        defer {
            if history.groupingLevel > 0 { history.endUndoGrouping() }
            history.groupsByEvent = true
        }
        let engine = doc.engine
        try engine.setCatalogFixtureBaseUrl(url: String(url))
        let request = CatalogPlanRequest(datasetId: "fixture.places",
            area: .typedBounds(bounds: .init(west: 10.001, south: 50.001, east: 10.15, north: 50.09)))
        let raw = try engine.catalogPlan(requestJson: CatalogJSON.encodeText(request))
        let plan = try CatalogJSON.decode(CatalogAcquisitionPlan.self, from: raw)
        let job = try engine.catalogAcquisitionRun(planJson: raw, idempotencyKey: plan.planId)
        let deadline = ContinuousClock.now.advanced(by: .seconds(20))
        while engine.jobRecord(jobId: job)?.state != .completed && ContinuousClock.now < deadline {
            try await Task.sleep(for: .milliseconds(100))
        }
        let id = try XCTUnwrap(engine.listLayers().first?.id)
        try engine.setColumn(layerId: id, name: "name", expr: "CASE WHEN id = 'D' THEN 'Local name' ELSE name END")
        try engine.setColumn(layerId: id, name: "id", expr: "CASE WHEN id = 'C' THEN 'LocalKey' ELSE id END")
        let dem = output.appending(path: "Recorded.tif")
        try FileManager.default.copyItem(at: base.appending(path: "testdata/catalog-fixtures/raster/dem-nodata.tif"), to: dem)
        let source = TerrainSourceSpec(location: .linkedFile(path: dem.path), band: 1,
            assumeHorizontalCrs: nil, assumeVerticalUnit: nil, attribution: "")
        try engine.setTerrainWritable(writable: true)
        let operation = try engine.beginTerrainImport(options: TerrainImportOptions(
            sources: [source], copyIntoMap: false, processingCrs: "EPSG:3857", resolutionM: 500,
            mapScaleDenominator: 100_000, parentId: nil), control: TerrainOperationControl())
        let terrain = try engine.commitPreparedTerrain(prepared: operation.prepare(), name: "Relief")
        try engine.savePackage(path: output.appending(path: "Sources.bcarto").path)
        let moved = output.appending(path: "Moved.tif")
        try FileManager.default.moveItem(at: dem, to: moved)

        NSDocumentController.shared.addDocument(doc)
        doc.makeWindowControllers()
        let host = try XCTUnwrap(doc.windowControllers.first as? MapWindowController)
        doc.showWindows()
        let window = try XCTUnwrap(host.window)
        window.setContentSize(.init(width: 800, height: 448))
        window.makeKeyAndOrderFront(nil)
        func settle() async throws { try await Task.sleep(for: .milliseconds(550)) }
        func capture(_ surface: NSWindow, _ name: String) async throws {
            try await settle()
            let bitmap = try await StudioWindowCapture.capture(surface)
            try XCTUnwrap(bitmap.representation(using: .png, properties: [:])).write(
                to: output.appending(path: "studio-\(name).png"), options: .withoutOverwriting)
        }
        try await settle()
        doc.inspectStudioSource(terrain.id)
        let relink = try XCTUnwrap(doc.runTerrainSourceChange(layerID: terrain.id, mode: .linked(path: moved.path)))
        await relink.value
        let linked = try CatalogJSON.decode(TerrainSourceConflicts.self,
            from: engine.terrainSourceConflicts(layerId: terrain.id, sourcesJson: nil))
        XCTAssertEqual(linked.recorded.locations.first.map { URL(fileURLWithPath: $0).lastPathComponent }, "Moved.tif")
        doc.inspectStudioSource(id)
        try await capture(window, "source-receipt")
        let report = try CatalogJSON.decode(CatalogLayerSourceReport.self,
            from: XCTUnwrap(engine.layerSource(layerId: id)))
        let presenter = try XCTUnwrap(window.contentViewController)
        let model = StudioRefreshReview(document: doc, report: report)
        let sheet = NSHostingController(rootView: LayerRefreshSheet(model: model))
        sheet.sizingOptions = .preferredContentSize
        presenter.presentAsSheet(sheet)
        try await settle()
        let panel = try XCTUnwrap(window.attachedSheet)
        try await capture(panel, "source-request")
        let revision = engine.revision()
        await model.compare()
        guard case .ready(let first) = model.phase else { return XCTFail("Preview failed · \(model.phase)") }
        XCTAssertTrue(first.removed.contains("LocalKey"))
        XCTAssertTrue(first.changed.contains { $0.key == "D" })
        XCTAssertFalse(model.canApply)
        try await capture(panel, "source-diff")
        model.discard()
        XCTAssertNil(try engine.catalogRefreshPreviewStaged())
        XCTAssertEqual(engine.revision(), revision)
        await model.inspect()
        await model.compare()
        model.reviewed = true
        model.keepEdits = false
        XCTAssertFalse(model.canApply)
        model.reviewed = true
        history.endUndoGrouping()
        history.beginUndoGrouping()
        XCTAssertTrue(model.apply())
        history.endUndoGrouping()
        XCTAssertEqual(history.undoActionName, LayerRefreshText.undoName(first))
        presenter.dismiss(sheet)
        try await settle()
        XCTAssertNotEqual(engine.revision(), revision)
        XCTAssertNil(try engine.catalogRefreshPreviewStaged())
        history.undo()
        try await settle()
        let prior = try CatalogJSON.decode(CatalogLayerSourceReport.self,
            from: XCTUnwrap(engine.layerSource(layerId: id)))
        XCTAssertEqual(prior.snapshot, report.snapshot)
        _ = try engine.catalogDescribe(datasetId: prior.snapshot.datasetId)
        let after = StudioRefreshReview(document: doc, report: report)
        await after.inspect()
        await after.compare()
        guard case .ready(let restored) = after.phase else { return XCTFail("Undo failed · \(after.phase)") }
        XCTAssertEqual(restored.removed, first.removed)
        XCTAssertEqual(restored.changed, first.changed)
        after.discard()
    }
}
