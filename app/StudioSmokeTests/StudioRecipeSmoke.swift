// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import XCTest
@testable import BetterCartography

extension StudioSmokeTests {
    @MainActor
    func testStudioRecipes() async throws {
        let root = try XCTUnwrap(Bundle.main.object(forInfoDictionaryKey: "CartoAgentQARoot") as? String)
        let output = URL(fileURLWithPath: root)
        let doc = MapDocument()
        defer { doc.close() }
        let undo = try XCTUnwrap(doc.undoManager)
        undo.groupsByEvent = false
        undo.beginUndoGrouping()
        defer {
            if undo.groupingLevel > 0 { undo.endUndoGrouping() }
            undo.groupsByEvent = true
        }
        func add(_ name: String, _ features: String) throws -> String {
            let path = output.appending(path: name + ".geojson")
            let data = #"{"type":"FeatureCollection","features":["# + features + "]}"
            try Data(data.utf8).write(to: path)
            XCTAssertTrue(doc.performEngineEdit("Import", changesSchema: true, onError: { XCTFail(String(describing: $0)) }) {
                _ = try $0.importVector(path: path.path, name: name)
                return true
            })
            return try XCTUnwrap(doc.state.layers.first { $0.name == name }?.id)
        }
        let parcels = try add("Parcels", #"""
        {"type":"Feature","properties":{"code":"Crossing"},"geometry":{"type":"Polygon","coordinates":[[[1,1],[1.2,1.2],[1.2,1],[1,1.2],[1,1]]]}}
        """#)
        let trails = try add("Trails", #"""
        {"type":"Feature","properties":{"code":"Loop"},"geometry":{"type":"LineString","coordinates":[[1,1],[1.1,1.1],[1.25,1.3]]}},
        {"type":"Feature","properties":{"code":"Spur"},"geometry":{"type":"LineString","coordinates":[[1,1],[1.2,1.03]]}}
        """#)
        try doc.engine.savePackage(path: output.appending(path: "Trails.bcarto").path)
        NSDocumentController.shared.addDocument(doc)
        doc.makeWindowControllers()
        let host = try XCTUnwrap(doc.windowControllers.first as? MapWindowController)
        let workspace = try XCTUnwrap(host.processingWorkspace)
        doc.showWindows()
        let window = try XCTUnwrap(host.window)
        window.setContentSize(.init(width: 800, height: 480))
        window.makeKeyAndOrderFront(nil)
        func settle() async throws { try await Task.sleep(for: .milliseconds(520)) }
        func capture(_ name: String) async throws {
            try await settle()
            let bitmap = try await StudioWindowCapture.capture(window)
            try XCTUnwrap(bitmap.representation(using: .png, properties: [:])).write(
                to: output.appending(path: "studio-\(name).png"), options: .withoutOverwriting)
        }
        try await settle()
        doc.state.selectedLayerIDs = [trails]
        host.toggleProcessing(nil)
        try await settle()
        let model = workspace.derived
        XCTAssertTrue(model.processMode)
        XCTAssertEqual(model.sourceID, trails)
        XCTAssertNil(host.overlay)
        model.keyColumn = "code"
        model.spatial.kind = "buffer"
        model.spatial.epsg = "32631"
        model.spatial.distance.radius = "500"
        await model.estimate()?.value
        await model.run()?.value
        XCTAssertEqual(model.preview?.rows, 2)
        model.discard()
        model.sourceID = parcels
        model.keyColumn = "code"
        let revision = doc.engine.revision()
        await model.checkGeometry()?.value
        XCTAssertEqual(model.inspection?.findings.invalid, 1)
        workspace.onReview?()
        try await capture("recipe-geometry")
        XCTAssertEqual(doc.engine.revision(), revision)
        host.dismissOverlay()
        model.sourceID = trails
        model.keyColumn = "code"
        model.name = "Trail corridor"
        model.spatial.kind = "buffer"
        model.spatial.epsg = "32631"
        model.spatial.distance.radius = "500"
        model.useKeys = true
        model.keys = "Loop"
        await model.estimate()?.value
        await model.run()?.value
        XCTAssertEqual(model.preview?.process?.distance?.unit, "metres")
        model.spatial.distance.unit = "feet"
        XCTAssertFalse(model.canApply)
        XCTAssertNil(model.preview)
        await model.estimate()?.value
        await model.run()?.value
        let result = try XCTUnwrap(model.preview, model.notice ?? "No report")
        XCTAssertEqual(result.rows, 1)
        XCTAssertEqual(result.process?.distance?.unit, "feet")
        XCTAssertTrue(model.canApply)
        workspace.onReview?()
        try await capture("recipe-result")
        host.dismissOverlay()
        host.showMap()
        host.showProcessing()
        XCTAssertEqual(model.preview?.snapshot, result.snapshot)
        XCTAssertEqual(doc.engine.revision(), revision)
        undo.endUndoGrouping()
        undo.beginUndoGrouping()
        XCTAssertTrue(model.apply())
        undo.endUndoGrouping()
        XCTAssertFalse(model.apply())
        workspace.onClose?()
        try await capture("recipe-added")
        let layer = try XCTUnwrap(doc.state.selectedLayerID)
        let saved = try CatalogJSON.decode([DerivedVectorStatus].self, from: doc.engine.derivedResults())
        XCTAssertEqual(saved.first(where: { $0.layer == layer })?.request.keys, ["Loop"])
        XCTAssertEqual(saved.first(where: { $0.layer == layer })?.request.process?.operation.settings?.unit, "feet")
        undo.undo()
        XCTAssertEqual(Set(doc.engine.listLayers().map(\.id)), [trails, parcels])
    }
}
