// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import XCTest
@testable import BetterCartography

extension StudioSmokeTests {
    @MainActor
    func testStudioReviewNavigation() async throws {
        let output = URL(fileURLWithPath: try XCTUnwrap(Bundle.main.object(forInfoDictionaryKey: "CartoAgentQARoot") as? String))
        let doc = MapDocument()
        defer { doc.close() }
        NSDocumentController.shared.addDocument(doc)
        doc.makeWindowControllers()
        try await StudioSample.activateHost()
        doc.showWindows()
        let host = try XCTUnwrap(doc.windowControllers.first as? MapWindowController)
        let window = try XCTUnwrap(host.window)
        window.makeKeyAndOrderFront(nil)
        let ui = StudioSample(document: doc, window: window, controller: host, rivers: "", output: output)
        let model = try XCTUnwrap(host.layoutWorkspace?.model)
        try await ui.resize(800, 500)
        let initial = try doc.engine.projectJson()
        XCTAssertTrue(host.switchStudio(to: .proof))
        try await ui.settle()
        try await ui.capture("review-empty")
        XCTAssertTrue(host.switchStudio(to: .workbench))
        XCTAssertEqual(try doc.engine.projectJson(), initial)
        XCTAssertTrue(model.pages.isEmpty)
        XCTAssertFalse(doc.undoManager?.canUndo == true)

        let source = output.appending(path: "Harbor.geojson")
        try #"{"type":"FeatureCollection","crs":{"type":"name","properties":{"name":"EPSG:3857"}},"features":[{"type":"Feature","properties":{"name":"Inlet"},"geometry":{"type":"Polygon","coordinates":[[[0,0],[260,70],[550,0],[800,40],[650,280],[410,160],[230,380],[0,420],[0,0]]]}}]}"#
            .write(to: source, atomically: true, encoding: .utf8)
        XCTAssertTrue(doc.performEngineEdit("Import", changesSchema: true) { engine in
            _ = try engine.importVector(path: source.path, name: "Inlet")
            _ = try engine.setCrs(crs: "EPSG:3857")
            try engine.setViewExtent(extent: ViewExtent(minX: -120, minY: -125, maxX: 970, maxY: 570))
            return true
        })
        try await ui.settle()
        let map = try doc.engine.projectJson()
        let extent = doc.state.extent
        XCTAssertTrue(host.switchStudio(to: .proof))
        let mapSession = try XCTUnwrap(host.studio.review)
        XCTAssertNil(mapSession.pageID)
        let zoom = NSMenuItem(title: "Zoom In", action: #selector(MapWindowController.zoomIn(_:)), keyEquivalent: "")
        XCTAssertTrue(host.validateMenuItem(zoom))
        host.canvas?.zoomIn(nil)
        XCTAssertEqual(mapSession.mapCamera.zoom, 1.5)
        try await ui.settle()
        try await ui.settle()
        try await ui.capture("review-map")
        XCTAssertTrue(host.switchStudio(to: .workbench))
        XCTAssertTrue(model.pages.isEmpty)
        XCTAssertEqual(doc.state.extent, extent)
        XCTAssertEqual(try doc.engine.projectJson(), map)

        host.showLayout()
        let first = try XCTUnwrap(model.addPage(.a4, landscape: false))
        XCTAssertTrue(model.addRectangle())
        let second = try XCTUnwrap(model.addPage(.a4, landscape: true))
        let frame = try XCTUnwrap(model.addMapFrame())
        XCTAssertTrue(model.setFrameBox(frame, .init(origin: [52, 56], size: [725, 480]), actionName: "Move Frame"))
        XCTAssertTrue(model.setFrame(frame, .init(center: [400, 210], scaleDenominator: 4000, clip: true),
                                     actionName: "Frame View"))
        try await ui.settle()
        let url = output.appending(path: "Harbor.bcarto", directoryHint: .isDirectory)
        try await withCheckedThrowingContinuation { (continuation: CheckedContinuation<Void, Error>) in
            doc.save(to: url, ofType: "com.bettercartography.bcarto.project", for: .saveAsOperation) { error in
                if let error { continuation.resume(throwing: error) } else { continuation.resume() }
            }
        }
        model.select(second.id)
        model.selectItems([frame])
        XCTAssertTrue(host.switchStudio(to: .drawing))
        try await ui.settle()
        XCTAssertTrue(model.toggleFrameContents())
        model.zoom(in: true)
        model.pan(dx: 17, dy: 9)
        try await ui.settle()
        let camera = model.pasteboard
        let original = try doc.engine.projectJson()
        let undo = doc.undoManager?.undoActionName
        XCTAssertTrue(host.switchStudio(to: .proof))
        let proof = try XCTUnwrap(host.studio.review)
        XCTAssertEqual(proof.pageID, second.id)
        XCTAssertEqual(proof.origin, .drawing)
        try await ui.settle()
        try await ui.capture("review-sheet")
        XCTAssertEqual(proof.frame, frame)
        XCTAssertTrue(host.validateMenuItem(zoom))
        host.zoomIn(nil)
        XCTAssertFalse(proof.pageCamera.isFit)
        XCTAssertEqual(model.pasteboard, camera)
        host.zoomOut(nil)
        host.zoomToFit(nil)
        XCTAssertTrue(proof.pageCamera.isFit)
        proof.inspect(.init(x: 0.25, y: 0.25), page: second)
        try await ui.settle()
        try await ui.capture("review-region")
        proof.choose(first.id)
        try await ui.settle()
        try await ui.capture("review-other")
        XCTAssertEqual(model.selectedPage?.id, second.id)
        XCTAssertTrue(host.switchStudio(to: proof.origin))
        try await ui.settle()
        try await ui.capture("review-return")
        XCTAssertNil(host.studio.review)
        XCTAssertEqual(model.pasteboard, camera)
        XCTAssertEqual(model.selectedFrameItem?.id, frame)
        XCTAssertEqual(model.frameContents?.frameID, frame)
        XCTAssertEqual(doc.undoManager?.undoActionName, undo)
        XCTAssertEqual(try doc.engine.projectJson(), original)
        XCTAssertFalse(doc.isDocumentEdited)
    }
}
