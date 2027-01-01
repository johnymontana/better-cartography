// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import SwiftUI
import XCTest
@testable import BetterCartography

extension StudioSmokeTests {
    @MainActor
    func testStudioMapDelivery() async throws {
        let screenshots = URL(fileURLWithPath: try XCTUnwrap(Bundle.main.object(forInfoDictionaryKey: "CartoAgentQARoot") as? String))
        let output = try fixtureDirectory(in: screenshots)
        let doc = MapDocument()
        defer { doc.close() }
        let source = output.appending(path: "Routes.geojson")
        let data = #"""
        {"type":"FeatureCollection","features":[
          {"type":"Feature","properties":{"name":"High Route"},"geometry":{"type":"LineString","coordinates":[[-114,46],[-112,46],[-110,46]]}},
          {"type":"Feature","properties":{"name":"Lookout"},"geometry":{"type":"LineString","coordinates":[[-114,47.5],[-113,48],[-110,47.5]]}}]}
        """#
        try Data(data.utf8).write(to: source)
        _ = try doc.engine.setCrs(crs: "EPSG:4326")
        let layer = try doc.engine.importVector(path: source.path, name: "Routes")
        try doc.engine.setViewExtent(extent: ViewExtent(minX: -115, minY: 45, maxX: -109, maxY: 47))
        doc.changed()
        doc.state.selectedLayerIDs = [layer.id]
        let editor = RepresentationAnchorEditor(document: doc)
        editor.activate(.map(width: 600, height: 200))
        editor.down(CGPoint(x: 100, y: 100))
        await editor.pending?.value
        let initial = try XCTUnwrap(editor.inspection)
        XCTAssertTrue(editor.selectVertex(1))
        func render(_ name: String, full: Bool = false) async throws -> Data {
            let runner = ExportRunner(engine: doc.engine, documentName: "Routes", directory: output,
                                      canvasSize: CGSize(width: 600, height: 200), preflight: {})
            runner.options = ExportOptions.defaults(for: .png, canvasSize: CGSize(width: 600, height: 200))
            runner.options.pixelWidth = 600
            runner.options.pixelHeight = 200
            if full {
                runner.extentMode = .all
                for _ in 0..<500 where runner.exportExtent == nil { try await Task.sleep(for: .milliseconds(10)) }
                XCTAssertGreaterThan(try XCTUnwrap(runner.exportExtent).maxY, 47)
            }
            let url = output.appending(path: name + ".png")
            runner.run(to: url)
            for _ in 0..<500 where runner.isRunning { try await Task.sleep(for: .milliseconds(10)) }
            guard case .finished = runner.phase else { throw CocoaError(.fileWriteUnknown) }
            return try Data(contentsOf: url)
        }
        let original = try await render("before")
        editor.place(x: "300", y: "76")
        await editor.pending?.value
        let ink = try XCTUnwrap(editor.inspection)
        XCTAssertEqual(ink.geometry.sourcePath, initial.geometry.sourcePath)
        XCTAssertNotEqual(ink.drawnDisplay.vertices[1].position.y, initial.drawnDisplay.vertices[1].position.y)
        editor.retire()
        let revision = doc.engine.revision()
        doc.state.selectedFeatureLayerID = layer.id
        doc.state.selectedFeatureIDs = [0]
        let changed = try await render("changed")
        let full = try await render("full", full: true)
        func hasInk(_ bytes: Data, y: Int) throws -> Bool {
            let image = try XCTUnwrap(NSBitmapImageRep(data: bytes))
            let pixel = try XCTUnwrap(image.colorAt(x: 300, y: y)?.usingColorSpace(.sRGB))
            return pixel.alphaComponent > 0.5 && pixel.redComponent < 0.7
        }
        XCTAssertTrue(try hasInk(original, y: 100))
        XCTAssertFalse(try hasInk(original, y: 76))
        XCTAssertFalse(try hasInk(changed, y: 100))
        XCTAssertTrue(try hasInk(changed, y: 76))
        // The 2.4-unit padded height maps to 200 px. Check both routes.
        XCTAssertTrue(try hasInk(full, y: 163))
        XCTAssertFalse(try hasInk(full, y: 183))
        XCTAssertTrue(try (12...50).contains { try hasInk(full, y: $0) })
        NSDocumentController.shared.addDocument(doc)
        doc.makeWindowControllers()
        try await StudioSample.activateHost()
        doc.showWindows()
        let host = try XCTUnwrap(doc.windowControllers.first as? MapWindowController)
        let window = try XCTUnwrap(host.window)
        window.makeKeyAndOrderFront(nil)
        let ui = StudioSample(document: doc, window: window, controller: host, rivers: layer.id, output: screenshots)
        try await ui.resize(1280, 780)
        doc.state.selectedLayerIDs = [layer.id]
        doc.state.selectedFeatureLayerID = layer.id
        doc.state.selectedFeatureIDs = [0]
        func wait(_ ready: () -> Bool) async throws {
            let deadline = ContinuousClock.now + .seconds(30)
            while !ready(), ContinuousClock.now < deadline { try await ui.settle() }
            guard ready() else { throw CocoaError(.userCancelled) }
        }
        host.exportMap(nil)
        try await wait { window.attachedSheet != nil }
        let sheet = try XCTUnwrap(window.attachedSheet)
        let view = try XCTUnwrap(sheet.contentViewController as? NSHostingController<ExportSheet>)
        let map = view.rootView.runner
        map.select(format: .svg)
        map.options.outlineText = true
        try await ui.settle()
        try await ui.capture("map-svg")
        map.extentMode = .all
        try await wait { map.outputBounds != nil }
        try await ui.capture("map-full")
        map.done()
        try await wait { window.attachedSheet == nil }
        let model = DataExportModel(document: doc)
        await model.load().value
        model.draft.format = "geojson"
        await model.preview()?.value
        XCTAssertEqual(model.review?.layers.first?.rows, 1, model.message ?? "")
        model.accepted = true
        let json = output.appending(path: "Selected.geojson")
        await model.export(to: json, replace: false)?.value
        await model.publication?.value
        XCTAssertEqual(model.output, json)
        let dataFile = try XCTUnwrap(JSONSerialization.jsonObject(with: Data(contentsOf: json)) as? [String: Any])
        let features = try XCTUnwrap(dataFile["features"] as? [[String: Any]])
        XCTAssertEqual(features.count, 1)
        let geometry = try XCTUnwrap(features.first?["geometry"] as? [String: Any])
        XCTAssertEqual(geometry["coordinates"] as? [[Double]], [[-114,46],[-112,46],[-110,46]])
        let other = Engine()
        let copied = try other.importVector(path: json.path, name: "Copied")
        XCTAssertEqual(try other.describeLayer(layerId: copied.id).rowCount, 1)
        let gpx = GpxExportModel(document: doc, layerID: layer.id)
        await gpx.load().value
        await gpx.preview()?.value
        XCTAssertEqual(gpx.review?.positions, 3, gpx.message ?? "")
        let file = output.appending(path: "High Route.gpx")
        await gpx.export(to: file)?.value
        XCTAssertEqual(gpx.output, file)
        let track = try String(contentsOf: file, encoding: .utf8)
        for longitude in [-114, -112, -110] {
            XCTAssertTrue(track.contains("lat=\"46\" lon=\"\(longitude)\""))
        }
        let imported = MapDocument()
        defer { imported.close() }
        let intake = LocalIntakeModel(document: imported, path: file)
        await intake.inspect().value
        let layers = try XCTUnwrap(intake.report?.layers)
        let index = try XCTUnwrap(layers.firstIndex { $0.name == "Tracks" })
        for i in layers.indices {
            intake.drafts[i].include = i == index
            intake.drafts[i].accepted = true
        }
        let undo = try XCTUnwrap(imported.undoManager)
        undo.groupsByEvent = false
        undo.beginUndoGrouping()
        await intake.add()?.value
        undo.endUndoGrouping()
        undo.groupsByEvent = true
        let id = try XCTUnwrap(imported.state.selectedLayerID, intake.message ?? "")
        let roundTrip = GpxExportModel(document: imported, layerID: id)
        await roundTrip.load().value
        await roundTrip.preview()?.value
        XCTAssertEqual(roundTrip.review?.features, 1)
        XCTAssertEqual(roundTrip.review?.positions, 3)
        XCTAssertEqual(roundTrip.review?.segments, 1)
        XCTAssertEqual(doc.engine.revision(), revision)
    }
}
