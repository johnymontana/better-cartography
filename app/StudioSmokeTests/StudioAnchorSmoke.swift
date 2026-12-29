// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import XCTest
@testable import BetterCartography

extension StudioSmokeTests {
    @MainActor
    func testStudioAnchor() async throws {
        let output = URL(fileURLWithPath: try XCTUnwrap(Bundle.main.object(forInfoDictionaryKey: "CartoAgentQARoot") as? String))
        let doc = MapDocument()
        defer { doc.close() }
        let path = output.appending(path: "Estuary.geojson")
        let data = #"""
        {"type":"FeatureCollection","crs":{"type":"name","properties":{"name":"EPSG:3857"}},"features":[
          {"type":"Feature","properties":{"district":"Marsh"},"geometry":{"type":"Polygon","coordinates":[[[0,0],[250,60],[475,40],[500,180],[496,190],[502,200],[500,210],[520,420],[340,460],[150,435],[0,260],[0,0]]]}},
          {"type":"Feature","properties":{"district":"Harbour"},"geometry":{"type":"Polygon","coordinates":[[[475,40],[620,60],[760,110],[850,245],[810,360],[655,375],[520,420],[500,210],[502,200],[496,190],[500,180],[475,40]]]}}
        ]}
        """#
        try Data(data.utf8).write(to: path)
        XCTAssertTrue(doc.performEngineEdit("Import", changesSchema: true, onError: { XCTFail(String(describing: $0)) }) { engine in
            _ = try engine.importVector(path: path.path, name: "Estuary")
            _ = try engine.setCrs(crs: "EPSG:3857")
            try engine.setViewExtent(extent: ViewExtent(minX: -120, minY: -125, maxX: 970, maxY: 570))
            return true
        })
        let id = try XCTUnwrap(doc.state.layers.first?.id)
        doc.state.selectedLayerIDs = [id]
        let variants = ScaleRepresentationModel(document: doc)
        await variants.load()?.value
        XCTAssertEqual(variants.info?.metresPerUnit, 1, variants.message ?? "")
        variants.settings = .init(name: "Estuary study", keyColumn: "district",
                                  minScale: 2_000, targetScale: 5_000, maxScale: 9_000,
                                  unit: "ground_metres", tolerance: 12, protectedKeys: [])
        await variants.preview()?.value
        XCTAssertTrue(variants.apply(), variants.message ?? "Preview unavailable")
        variants.discard()
        try doc.engine.savePackage(path: output.appending(path: "Drawing.bcarto").path)
        NSDocumentController.shared.addDocument(doc)
        doc.makeWindowControllers()
        try await StudioSample.activateHost()
        doc.showWindows()
        let host = try XCTUnwrap(doc.windowControllers.first as? MapWindowController)
        let window = try XCTUnwrap(host.window)
        window.makeKeyAndOrderFront(nil)
        let sample = StudioSample(document: doc, window: window, controller: host, rivers: id, output: output)
        try await sample.resize(1280, 800)
        XCTAssertTrue(host.switchStudio(to: .drawing))
        let canvas = try XCTUnwrap(host.canvas)
        canvas.board.choose(.anchors)
        let editor = canvas.anchorEditor
        // Direct calls here have no intervening AppKit gesture events.
        let undo = try XCTUnwrap(doc.undoManager)
        while undo.groupingLevel > 0 { undo.endUndoGrouping() }
        undo.groupsByEvent = false
        defer { undo.groupsByEvent = true }
        func event<T>(_ body: () -> T) -> T {
            undo.beginUndoGrouping()
            defer { undo.endUndoGrouping() }
            return body()
        }
        func settle() async throws {
            for _ in 0..<50 {
                try await sample.settle()
                if let registration = canvas.inspection.frame, registration.revision == doc.state.revision,
                   !editor.waitingForFrame, !editor.inspecting { return }
            }
            throw StudioSample.Failure.terrainDidNotSettle
        }
        func pick() async throws -> AnchorInspection {
            try await settle()
            let frame = try XCTUnwrap(canvas.inspection.frame)
            let location = CGPoint(x: (270 - frame.fitted.minX) / frame.step, y: (frame.fitted.maxY - 220) / frame.step)
            editor.down(location)
            editor.up(at: location)
            await editor.pending?.value
            return try XCTUnwrap(editor.inspection, editor.message ?? "Missing inspection")
        }
        func export(_ name: String) async throws -> Data {
            let model = DataExportModel(document: doc)
            await model.load().value
            model.draft.format = "csv"
            await model.preview()?.value
            model.accepted = true
            let url = output.appending(path: name + ".csv")
            await model.export(to: url, replace: false)?.value
            await model.publication?.value
            XCTAssertEqual(model.output, url, model.message ?? "No export")
            return try Data(contentsOf: url)
        }
        let original = try await export("before")
        try await settle()
        let rows = try doc.engine.queryTable(layerId: id, query: TableQuery(offset: 0, limit: 10, sort: nil, filter: nil)).rows
        let feature = try XCTUnwrap(rows.first?.featureId)
        doc.state.selectedFeatureLayerID = id
        doc.state.selectedFeatureIDs = [feature]
        try await settle()
        XCTAssertTrue(editor.canPickSelection)
        editor.inspectSelection()
        await editor.pending?.value
        XCTAssertEqual(editor.inspection?.drawing?.key, "Marsh", editor.message ?? "Missing key")
        XCTAssertTrue(editor.cancel())
        doc.state.selectedFeatureIDs = []
        doc.state.selectedFeatureLayerID = nil
        let start = try await pick()
        XCTAssertEqual(start.drawing?.key, "Marsh")
        XCTAssertEqual(start.drawing?.edited, false)
        let corner = try XCTUnwrap(start.drawnDisplay.vertices.min { $0.position.x < $1.position.x })
        let point = CGPoint(x: corner.position.x, y: corner.position.y)
        let end = CGPoint(x: point.x - 42, y: point.y - 18)
        let revision = doc.engine.revision()
        editor.down(point)
        editor.drag(to: end)
        XCTAssertTrue(editor.cancel())
        editor.up(at: end)
        XCTAssertEqual(doc.engine.revision(), revision)
        editor.down(point)
        editor.drag(to: end)
        event { editor.up(at: end) }
        try await settle()
        XCTAssertEqual(doc.engine.revision(), revision + 1, editor.message ?? "Move refused")
        let drawn = try XCTUnwrap(editor.inspection)
        XCTAssertEqual(drawn.drawing?.edited, true)
        XCTAssertNotEqual(drawn.drawnDisplay, start.drawnDisplay)
        XCTAssertEqual(drawn.sourceDisplay, start.sourceDisplay)
        try await sample.capture("anchor-moved")
        editor.showSource = false
        try await sample.settle()
        try await sample.capture("anchor-ink")
        editor.showSource = true
        let after = try await export("after")
        XCTAssertEqual(original, after)
        XCTAssertTrue(event { canvas.zoomToDrawing(13_000) })
        let outside = try await pick()
        XCTAssertNil(outside.drawing)
        XCTAssertNotNil(outside.editBlocked)
        XCTAssertEqual(outside.sourceDisplay, outside.drawnDisplay)
        try await sample.capture("anchor-outside")
        XCTAssertTrue(event { canvas.zoomToDrawing(5_000) })
        let returned = try await pick()
        XCTAssertEqual(returned.drawing?.edited, true)
        event { editor.reset() }
        try await settle()
        XCTAssertEqual(editor.inspection?.drawing?.edited, false)
        XCTAssertEqual(undo.undoActionName, "Reset Scale Drawing")
        let afterReset = doc.engine.revision()
        undo.undo()
        XCTAssertEqual(doc.engine.revision(), afterReset + 1)
        let restored = try await pick()
        XCTAssertEqual(restored.drawing?.edited, true)
        XCTAssertEqual(restored.geometry.sourcePath, start.geometry.sourcePath)
        try await sample.resize(800, 500)
        let compact = try await pick()
        XCTAssertEqual(compact.drawing?.key, "Marsh")
        try await sample.capture("anchor-compact")
    }
}
