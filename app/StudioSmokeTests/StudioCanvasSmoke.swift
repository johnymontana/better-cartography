// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import XCTest
@testable import BetterCartography

extension StudioSmokeTests {
    @MainActor
    func testStudioCanvas() async throws {
        let sample = try await StudioSample.open()
        let doc = sample.document
        defer { doc.close() }
        let canvas = try XCTUnwrap(sample.controller.canvas)
        let view = try XCTUnwrap(canvas.view as? MapCanvasView)
        let table = try XCTUnwrap(canvas.table)
        let inspector = canvas.inspection
        func wait(_ condition: () -> Bool, _ message: String) async throws {
            let end = ContinuousClock.now.advanced(by: .seconds(60))
            while !condition() {
                guard ContinuousClock.now < end else {
                    XCTFail(message)
                    throw StudioSample.Failure.terrainDidNotSettle
                }
                try await sample.settle()
            }
        }
        try await sample.resize(1280, 800)
        sample.controller.toggleAttributeTable(nil)
        try await wait({ inspector.frame != nil && table.layerID == sample.rivers && !table.rows.isEmpty }, "Rivers table and frame")
        let row = try XCTUnwrap(table.rows.first)
        let start = doc.engine.revision()
        table.selection = [row.id]
        try await wait({ canvas.canZoomToSelection }, "Real row selection should have bounds")
        let bounds = try XCTUnwrap(try doc.engine.featuresExtent(layerId: sample.rivers, featureIds: [row.id]))
        XCTAssertEqual(inspector.box, bounds)
        XCTAssertEqual(doc.engine.revision(), start)
        sample.window.makeFirstResponder(view)
        sample.controller.zoomToSelection(nil)
        try await wait({ doc.engine.revision() > start && canvas.canZoomToSelection }, "Keep the same feature across zoom")
        XCTAssertEqual(table.hostSelection, [row.id])
        XCTAssertEqual(doc.undoManager?.undoActionName, "Zoom to Selection")
        let frame = try XCTUnwrap(inspector.frame)
        let painted = try XCTUnwrap(try doc.engine.canvasSelectionBounds(width: frame.width, height: frame.height,
                                                                        layerId: sample.rivers, featureIds: [row.id]))
        XCTAssertEqual(inspector.overlay?.selection, frame.marquee(painted))
        XCTAssertEqual(inspector.painted, painted)
        XCTAssertThrowsError(try doc.engine.canvasSelectionBounds(width: frame.width - 10, height: frame.height,
                                                                  layerId: sample.rivers, featureIds: [row.id]))
        XCTAssertEqual(frame.backing, sample.window.backingScaleFactor)
        XCTAssertEqual(doc.state.scaleDenominator,
                       doc.engine.viewScaleDenominator(width: UInt32(frame.size.width.rounded()),
                                                      height: UInt32(frame.size.height.rounded())))
        let revision = doc.engine.revision()
        view.onPointer?(CGPoint(x: 120, y: 80))
        try await sample.settle()
        try await sample.capture("map-selection")
        view.onMagnify?(0.25, CGPoint(x: 120, y: 80))
        XCTAssertNil(inspector.overlay?.selection)
        XCTAssertNil(inspector.frame)
        view.cancelViewportGesture()
        XCTAssertFalse(canvas.hasActiveCanvasGesture)
        try await wait({ inspector.frame != nil }, "Restored frame")
        try await sample.resize(800, 500)
        try await wait({ inspector.frame?.size == view.bounds.size }, "Compact frame")
        XCTAssertEqual(doc.engine.revision(), revision)
        XCTAssertTrue(sample.controller.switchStudio(to: .drawing))
        try await wait({ inspector.frame != nil && inspector.selection?.ids == [row.id] }, "Drawing Board selection")
        try await sample.capture("map-compact")
        XCTAssertEqual(doc.engine.revision(), revision)
        canvas.zoomToFit(nil)
        try await wait({ inspector.frame?.extent == doc.engine.viewExtent() }, "Fit")
        XCTAssertEqual(doc.undoManager?.undoActionName, "Zoom to Fit")
    }
}
