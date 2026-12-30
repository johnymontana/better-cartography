// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import XCTest
@testable import BetterCartography

extension StudioSmokeTests {
    @MainActor
    func testStudioLight() async throws {
        let sample = try await StudioSample.open()
        let doc = sample.document
        defer { doc.close() }
        let controller = sample.controller
        let canvas = try XCTUnwrap(controller.canvas)
        let board = canvas.board
        let engine = doc.engine
        let id = try XCTUnwrap(doc.state.layers.first { $0.kind == "terrain" }?.id)
        let initial = try engine.terrainPipeline(layerId: id)
        let grid = try engine.terrainSummary(layerId: id)
        let query = TableQuery(offset: 0, limit: 50, sort: nil, filter: nil)
        let original = try engine.queryTable(layerId: sample.rivers, query: query).rows
        let labels = try engine.styleRules(layerId: sample.rivers)
        let undo = try XCTUnwrap(doc.undoManager)
        undo.groupsByEvent = false
        defer { undo.groupsByEvent = true }
        func event(_ body: () -> Void) {
            undo.beginUndoGrouping()
            defer { undo.endUndoGrouping() }
            body()
        }
        func wait(_ message: String, until test: () throws -> Bool) async throws {
            let deadline = ContinuousClock.now.advanced(by: .seconds(150))
            while try !test() {
                guard ContinuousClock.now < deadline else { XCTFail(message); throw StudioSample.Failure.terrainDidNotSettle }
                try await sample.settle()
            }
        }
        func current() -> TerrainRenderStatusSpec? {
            ReliefStatus.latest(in: doc.state.terrainRenderStatus, layerID: id)
        }
        let url = sample.output.appending(path: "Light.bcarto", directoryHint: .isDirectory)
        try await withCheckedThrowingContinuation { (continuation: CheckedContinuation<Void, Error>) in
            doc.save(to: url, ofType: "com.bettercartography.bcarto.project", for: .saveOperation) { error in
                if let error { continuation.resume(throwing: error) } else { continuation.resume() }
            }
        }
        try await sample.resize(1280, 800)
        XCTAssertTrue(controller.switchStudio(to: .drawing))
        board.showLight(id)
        let light = try XCTUnwrap(board.light)
        let first = try XCTUnwrap(light.selected)
        if case .multidirectional = first.operation { event { light.makeDirectional(first) } }
        let baseline = try engine.terrainPipeline(layerId: id)
        let azimuth = try XCTUnwrap(light.parameters.first { $0.key == "azimuth_deg" }, light.messages.joined())
        let altitude = try XCTUnwrap(light.parameters.first { $0.key == "altitude_deg" })
        let saved = engine.revision()
        light.gesture(true)
        light.number(azimuth, text: "76") { .number(value: $0) }
        XCTAssertThrowsError(try doc.flushPendingDocumentEdits())
        XCTAssertTrue(light.gestureActive)
        controller.showLayout()
        XCTAssertFalse(controller.isLayoutVisible)
        XCTAssertTrue(board.light === light)
        controller.cancelOperation(nil)
        XCTAssertFalse(light.gestureActive)
        XCTAssertFalse(light.draft.isDirty)
        light.gesture(false)
        XCTAssertEqual(try engine.terrainPipeline(layerId: id), baseline)
        XCTAssertEqual(engine.revision(), saved)
        event {
            light.gesture(true)
            for angle in [350, 359, 0, 1, 14] {
                light.number(azimuth, text: String(angle)) { .number(value: $0) }
            }
            XCTAssertEqual(engine.revision(), saved)
            light.gesture(false)
        }
        let rotated = try engine.terrainPipeline(layerId: id)
        XCTAssertNotEqual(rotated, baseline)
        XCTAssertEqual(engine.revision(), saved + 1)
        undo.undo()
        light.refreshAfterDocumentChange()
        XCTAssertEqual(try engine.terrainPipeline(layerId: id), baseline)
        undo.redo()
        light.refreshAfterDocumentChange()
        XCTAssertEqual(try engine.terrainPipeline(layerId: id), rotated)
        event {
            light.number(altitude, text: "28") { .number(value: $0) }
            XCTAssertTrue(light.flush(), light.messages.joined())
        }
        let edited = try engine.terrainPipeline(layerId: id)
        XCTAssertNotEqual(edited, rotated)
        let revision = engine.revision()
        light.requestLightPreview(true)
        XCTAssertTrue(light.previewingLight, light.messages.joined())
        try await wait("Request Preview") { current()?.quality == .preview }
        if let running = current(), [.queued, .preparing, .waitingForCapacity, .executing].contains(running.stage) {
            light.renderAction(running, retry: false)
            print("Studio light cancellation requested", running.generation)
            try await wait("Stopped") { current()?.stage == .cancelled || current()?.stage == .ready }
            if let stopped = current(), stopped.stage == .cancelled {
                print("Studio light cancellation confirmed", stopped.generation)
                light.renderAction(stopped, retry: true)
            }
        }
        try await wait("Preview on screen") { current()?.displayedQuality == .preview && current()?.compatibleFallback == false }
        try await sample.capture("light-preview")
        light.requestLightPreview(false)
        XCTAssertEqual(engine.revision(), revision)
        try await wait("Final on screen") {
            current()?.quality == .final && current()?.displayedQuality == .final && current()?.compatibleFallback == false
        }
        try await sample.capture("light-final")
        let node = try XCTUnwrap(light.selected)
        event { light.restoreLight(node) }
        XCTAssertEqual(try engine.terrainPipeline(layerId: id), baseline)
        undo.undo()
        light.refreshAfterDocumentChange()
        XCTAssertEqual(try engine.terrainPipeline(layerId: id), edited)
        event {
            light.number(altitude, text: "-") { .number(value: $0) }
            controller.showLayout()
            XCTAssertFalse(controller.isLayoutVisible)
            board.showLight(nil)
            XCTAssertTrue(board.light === light)
            XCTAssertFalse(controller.switchStudio(to: .workbench))
            light.cancelDraft()
        }
        XCTAssertEqual(try engine.terrainPipeline(layerId: id), edited)
        XCTAssertEqual(try engine.terrainSummary(layerId: id).sourceDetails, grid.sourceDetails)
        XCTAssertEqual(try engine.queryTable(layerId: sample.rivers, query: query).rows, original)
        XCTAssertEqual(try engine.styleRules(layerId: sample.rivers), labels)
        XCTAssertEqual(initial.nodes.filter { $0.id != first.id }, edited.nodes.filter { $0.id != first.id })
        try await sample.resize(800, 500)
        try await wait("Compact Final") { current()?.displayedQuality == .final && current()?.compatibleFallback == false }
        try await sample.capture("light-compact")
        board.showLight(nil)
        XCTAssertNil(board.light)
        XCTAssertTrue(controller.switchStudio(to: .workbench))
    }
}
