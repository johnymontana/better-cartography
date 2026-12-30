// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import XCTest
@testable import BetterCartography

extension StudioSmokeTests {
    @MainActor
    func testStudioBoard() async throws {
        let sample = try await StudioSample.open()
        let doc = sample.document
        defer { doc.close() }
        let host = sample.controller
        let canvas = try XCTUnwrap(host.canvas)
        let map = try XCTUnwrap(canvas.view as? MapCanvasView)
        let table = try XCTUnwrap(canvas.table)
        func wait(_ message: String, until test: () -> Bool) async throws {
            let deadline = ContinuousClock.now.advanced(by: .seconds(60))
            while !test() {
                guard ContinuousClock.now < deadline else { XCTFail(message); throw StudioSample.Failure.terrainDidNotSettle }
                try await sample.settle()
            }
        }
        try await sample.resize(1280, 800)
        let url = sample.output.appending(path: "Tetons.bcarto", directoryHint: .isDirectory)
        try await withCheckedThrowingContinuation { (continuation: CheckedContinuation<Void, Error>) in
            doc.save(to: url, ofType: "com.bettercartography.bcarto.project", for: .saveOperation) { error in
                if let error { continuation.resume(throwing: error) } else { continuation.resume() }
            }
        }
        host.toggleAttributeTable(nil)
        try await wait("Load river features") { table.layerID == sample.rivers && !table.rows.isEmpty }
        let river = try XCTUnwrap(table.rows.first)
        table.selection = [river.id]
        try await wait("Locate the selected river") { canvas.canZoomToSelection }
        sample.window.makeFirstResponder(map)
        let undo = try XCTUnwrap(doc.undoManager)
        let preferences = host.shellPreferences
        let panels = host.layoutState
        let revision = doc.engine.revision()
        let extent = doc.engine.viewExtent()
        let name = undo.undoActionName
        XCTAssertTrue(host.switchStudio(to: .drawing))
        try await wait("Settle Drawing Board") {
            canvas.inspection.frame?.size == map.bounds.size && canvas.canZoomToSelection && canvas.inspection.painted != nil
        }
        try await sample.settle()
        XCTAssertTrue(host.canvas?.view === map && canvas.board.active)
        XCTAssertTrue(host.studio.restoreTable)
        XCTAssertEqual(revision, doc.engine.revision())
        XCTAssertEqual(name, undo.undoActionName)
        XCTAssertEqual(extent, doc.engine.viewExtent())
        XCTAssertEqual(table.hostSelection, [river.id])
        if let frame = canvas.board.placement.frame(in: map.bounds.size), let rect = canvas.inspection.overlay?.selection {
            XCTAssertFalse(frame.intersects(rect))
        }
        let rail = try XCTUnwrap(canvas.board.rail)
        if !rail.isHidden {
            let origin = rail.frame.origin
            XCTAssertNil(rail.hitTest(CGPoint(x: origin.x + 1, y: origin.y + 1)))
            XCTAssertNil(rail.hitTest(CGPoint(x: origin.x + 24, y: origin.y + 44)))
            XCTAssertNotNil(rail.hitTest(CGPoint(x: origin.x + 24, y: origin.y + 24)))
        }
        try await sample.capture("board-focus")
        map.onPan?(38, 22)
        map.onGestureEnd?()
        try await wait("Pan once") { doc.engine.viewExtent() != extent && canvas.inspection.frame != nil }
        let panned = doc.engine.viewExtent()
        canvas.zoomIn(nil)
        try await wait("Zoom once") { doc.engine.viewExtent() != panned && canvas.inspection.frame != nil }
        let updated = doc.engine.viewExtent()
        let nextRevision = doc.engine.revision()
        try await sample.resize(800, 500)
        try await wait("Compact current selection") { canvas.inspection.frame?.size == map.bounds.size && canvas.canZoomToSelection }
        canvas.board.choose(.labels)
        try await sample.settle()
        XCTAssertTrue(canvas.labelsMode)
        try await sample.capture("board-compact")
        canvas.board.choose(.anchors)
        try await sample.settle()
        XCTAssertTrue(canvas.anchorsMode && canvas.board.placement == .docked)
        try await sample.capture("board-docked")
        canvas.board.choose(.pan)
        XCTAssertFalse(canvas.labelsMode || canvas.anchorsMode)
        XCTAssertTrue(host.switchStudio(to: .workbench))
        try await sample.resize(1280, 800)
        try await wait("Restore table and map") { canvas.inspection.frame?.size == map.bounds.size && canvas.canZoomToSelection }
        XCTAssertFalse(canvas.board.active)
        XCTAssertTrue(host.canvas?.view === map)
        XCTAssertEqual(table.hostSelection, [river.id])
        XCTAssertEqual(doc.engine.viewExtent(), updated)
        XCTAssertEqual(doc.engine.revision(), nextRevision)
        XCTAssertEqual(host.shellPreferences.inspectorRequested, preferences.inspectorRequested)
        XCTAssertEqual(host.shellPreferences.sidebarRequested, preferences.sidebarRequested)
        XCTAssertEqual(host.layoutState, panels)
        XCTAssertFalse(host.studio.restoreTable && table.rows.isEmpty)
        try await sample.capture("board-return")
    }
}
