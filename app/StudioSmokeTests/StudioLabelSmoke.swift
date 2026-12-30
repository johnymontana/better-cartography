// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import XCTest
@testable import BetterCartography

extension StudioSmokeTests {
    @MainActor
    func testStudioLabel() async throws {
        let sample = try await StudioSample.open()
        let doc = sample.document
        defer { doc.close() }
        let host = sample.controller
        let canvas = try XCTUnwrap(host.canvas)
        let map = try XCTUnwrap(canvas.view as? MapCanvasView)
        let panel = canvas.board.labels
        let editor = try XCTUnwrap(panel.editor)
        let undo = try XCTUnwrap(doc.undoManager)
        // Direct calls from a hosted test share an AppKit event. Model the
        // individual events the actual responder chain supplies.
        undo.groupsByEvent = false
        defer { undo.groupsByEvent = true }
        func event(_ body: () -> Void) {
            undo.beginUndoGrouping()
            defer { undo.endUndoGrouping() }
            body()
        }
        func wait(_ message: String, until test: () -> Bool) async throws {
            let deadline = ContinuousClock.now.advanced(by: .seconds(110))
            while !test() {
                guard ContinuousClock.now < deadline else { XCTFail(message); throw StudioSample.Failure.terrainDidNotSettle }
                try await sample.settle()
            }
        }
        func save(_ name: String) async throws -> URL {
            let url = sample.output.appending(path: name + ".bcarto", directoryHint: .isDirectory)
            try await withCheckedThrowingContinuation { (continuation: CheckedContinuation<Void, Error>) in
                doc.save(to: url, ofType: "com.bettercartography.bcarto.project", for: .saveOperation) { error in
                    if let error { continuation.resume(throwing: error) } else { continuation.resume() }
                }
            }
            return url
        }
        let relief = try XCTUnwrap(doc.state.layers.first { $0.kind == "terrain" })
        event { XCTAssertTrue(doc.performEngineEdit("Hide Relief") { engine in
            try engine.setLayerVisibility(id: relief.id, visible: false)
            return true
        }) }
        try await sample.resize(960, 660)
        XCTAssertTrue(host.switchStudio(to: .drawing))
        canvas.board.choose(.labels)
        try await sample.settle()
        try await wait("A settled map") { editor.registration() != nil && !doc.engine.placedLabels().isEmpty }
        let names = try await save("Names")
        try FileManager.default.copyItem(at: names, to: sample.output.appending(path: "Riverside.bcarto"))
        try await sample.settle()
        try await wait("Current viewport") { editor.registration() != nil }
        let moose = try XCTUnwrap(doc.engine.placedLabels().first { $0.text == "Moose" })
        let layer = moose.layerId
        let id = moose.featureId
        let query = TableQuery(offset: 0, limit: 200, sort: nil, filter: nil)
        let original = try doc.engine.queryTable(layerId: layer, query: query).rows
        func value() throws -> LabelOverride? { try doc.engine.labelOverrides(layerId: layer).first { $0.featureId == id }?.labelOverride }
        let other = try doc.engine.labelOverrides(layerId: layer).filter { $0.featureId != id }
        func center(_ name: PlacedLabel) -> CGPoint {
            CGPoint(x: name.quad.reduce(0.0) { $0 + Double($1.x) } / 4,
                    y: name.quad.reduce(0.0) { $0 + Double($1.y) } / 4)
        }
        func selected() async throws -> LabelSubject {
            try await wait("Select Moose") { panel.subject?.label.featureId == id && editor.registration() != nil }
            try await sample.settle()
            return try XCTUnwrap(panel.subject)
        }
        let river = try XCTUnwrap(doc.engine.placedLabels().first { $0.layerId == sample.rivers && $0.followsPath })
        map.onLabelMouseDown?(center(river), 1)
        map.onLabelMouseUp?(center(river), false)
        let bending = try XCTUnwrap(panel.subject)
        XCTAssertTrue(bending.label.followsPath)
        let initial = bending.angle
        event { editor.togglePin() }
        try await wait("Pin path") { panel.subject?.pinned == true }
        let onLine = try XCTUnwrap(panel.subject)
        XCTAssertEqual(Double(onLine.label.rotationDeg), initial, accuracy: 0.5)
        undo.undo()
        try await wait("Restore path") { panel.subject?.label.followsPath == true }
        XCTAssertNil(panel.subject?.value.position)
        let start = center(moose)
        let end = CGPoint(x: start.x + 58, y: start.y - 54)
        map.onLabelMouseDown?(start, 1)
        map.onLabelMouseDragged?(end, false)
        XCTAssertNil(try value())
        XCTAssertTrue(canvas.cancelLabelGesture())
        XCTAssertNil(try value())
        map.onLabelMouseDown?(start, 1)
        map.onLabelMouseUp?(start, false)
        let automatic = try await selected()
        XCTAssertFalse(automatic.pinned)
        XCTAssertEqual(automatic.rule, "Rule 1 · Symbol 2")
        let floating = try XCTUnwrap(panel.host)
        XCTAssertNil(floating.hitTest(CGPoint(x: floating.frame.midX, y: floating.frame.maxY - 4)))
        XCTAssertNotNil(floating.hitTest(CGPoint(x: floating.frame.midX, y: floating.frame.minY + 21)))
        try await sample.capture("label-selected")
        editor.editText(nil)
        try await sample.settle()
        let sheet = try XCTUnwrap(sample.window.attachedSheet)
        let field = try XCTUnwrap(sheet.initialFirstResponder as? NSTextField)
        field.stringValue = "Moose Hill"
        undo.beginUndoGrouping()
        sample.window.endSheet(sheet, returnCode: .alertFirstButtonReturn)
        for _ in 0..<12 {
            try await sample.settle()
            if try value()?.text == "Moose Hill" { break }
        }
        undo.endUndoGrouping()
        try XCTUnwrap(try value()?.text)
        XCTAssertEqual(try value()?.text, "Moose Hill")
        XCTAssertEqual(undo.undoActionName, "Edit Label Text")
        undo.undo()
        _ = try await selected()
        XCTAssertNil(try value())
        let old = try XCTUnwrap(editor.registration())
        map.onLabelMouseDown?(start, 1)
        map.onLabelMouseDragged?(end, false)
        event { map.onLabelMouseUp?(end, false) }
        XCTAssertEqual(undo.undoActionName, "Move Label")
        let moved = try await selected()
        XCTAssertTrue(moved.pinned)
        var changed = moved.value
        changed.rotationDeg = -14
        event { editor.applyNumbers(changed, item: moved, at: old) }
        XCTAssertEqual(try value(), moved.value)
        let current = try XCTUnwrap(editor.registration())
        event { editor.applyNumbers(changed, item: moved, at: current) }
        let rotated = try await selected()
        XCTAssertEqual(rotated.label.rotationDeg, -14, accuracy: 0.5)
        XCTAssertEqual(try value(), changed)
        XCTAssertEqual(undo.undoActionName, "Rotate Label")
        try await sample.capture("label-rotated")
        event { editor.togglePin() }
        let free = try await selected()
        XCTAssertFalse(free.pinned)
        XCTAssertEqual(free.value.rotationDeg, -14)
        event { editor.togglePin() }
        let pinned = try await selected()
        XCTAssertTrue(pinned.pinned)
        undo.undo()
        _ = try await selected()
        XCTAssertEqual(try value(), free.value)
        undo.redo()
        _ = try await selected()
        XCTAssertEqual(try value(), pinned.value)
        let last = center(pinned.label)
        map.onPan?(14, 6)
        XCTAssertNil(panel.subject)
        map.onLabelMouseDown?(last, 1)
        XCTAssertFalse(editor.hasActiveGesture)
        event { map.onGestureEnd?() }
        _ = try await selected()
        let saved = try await save("Pinned")
        let reopened = MapDocument()
        defer { reopened.close() }
        try reopened.readTemplate(from: saved, ofType: "com.bettercartography.bcarto.project")
        XCTAssertEqual(try reopened.engine.labelOverrides(layerId: layer).first { $0.featureId == id }?.labelOverride, pinned.value)
        try await sample.resize(800, 500)
        let point = center(try await selected().label)
        let corner = CGPoint(x: 49, y: 47)
        map.onLabelMouseDown?(point, 1)
        map.onLabelMouseDragged?(corner, false)
        event { map.onLabelMouseUp?(corner, false) }
        let near = try await selected()
        XCTAssertTrue(near.pinned)
        let bounds = try XCTUnwrap(canvas.board.labelBounds)
        let palette = try XCTUnwrap(panel.host)
        XCTAssertTrue(map.bounds.contains(palette.frame))
        let top = CGRect(x: palette.frame.minX, y: map.bounds.height - palette.frame.maxY,
                         width: palette.frame.width, height: palette.frame.height)
        XCTAssertFalse(bounds.intersects(top))
        var fine = near.value
        fine.rotationDeg = 12
        let edgeFrame = try XCTUnwrap(editor.registration())
        event { editor.applyNumbers(fine, item: near, at: edgeFrame) }
        let adjusted = try await selected()
        XCTAssertEqual(adjusted.label.rotationDeg, 12, accuracy: 0.5)
        try await sample.capture("label-corner")
        event { editor.togglePin() }
        _ = try await selected()
        XCTAssertNil(try value()?.position)
        undo.undo()
        _ = try await selected()
        XCTAssertEqual(try value(), fine)
        undo.redo()
        _ = try await selected()
        XCTAssertNil(try value()?.position)
        undo.undo()
        _ = try await selected()
        map.onPan?(7, 3)
        event { map.onGestureEnd?() }
        _ = try await selected()
        let nextURL = try await save("Edge")
        let edge = MapDocument()
        defer { edge.close() }
        try edge.readTemplate(from: nextURL, ofType: "com.bettercartography.bcarto.project")
        XCTAssertEqual(try edge.engine.labelOverrides(layerId: layer).first { $0.featureId == id }?.labelOverride, fine)
        _ = try await selected()
        event { editor.resetLabel(nil) }
        _ = try await selected()
        XCTAssertNil(try value())
        undo.undo()
        _ = try await selected()
        XCTAssertEqual(try value(), fine)
        event { XCTAssertTrue(doc.performEngineEdit("Lock") { try $0.setLayerLocked(id: layer, locked: true) }) }
        let locked = try await selected()
        XCTAssertTrue(locked.locked)
        event { editor.togglePin() }
        XCTAssertEqual(try value(), fine)
        XCTAssertEqual(try doc.engine.labelOverrides(layerId: layer).filter { $0.featureId != id }, other)
        XCTAssertEqual(try doc.engine.queryTable(layerId: layer, query: query).rows, original)
        try await sample.capture("label-locked")
    }
}
