// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import XCTest
@testable import BetterCartography

extension StudioSmokeTests {
    @MainActor
    func testStudioSymbols() async throws {
        let sample = try await StudioSample.open()
        let document = sample.document
        defer { document.close() }
        try await sample.resize(1380, 920)
        sample.controller.showStyle(nil)
        try await sample.settle()
        // XCTest injects the field delegate calls without separate AppKit
        // mouse/key events. Group each submission as its own event.
        let history = try XCTUnwrap(document.undoManager)
        XCTAssertEqual(history.groupingLevel, 0)
        history.groupsByEvent = false
        defer { history.groupsByEvent = true }
        history.beginUndoGrouping()
        XCTAssertTrue(document.performEngineEdit("Apply Roads") {
            try $0.applyStylePreset(layerId: sample.rivers, presetId: "roads")
        })
        history.endUndoGrouping()
        try await sample.settle()
        let initial = try document.engine.styleRules(layerId: sample.rivers)
        let first = try XCTUnwrap(initial.rules.first)
        XCTAssertTrue(initial.symbolLevels)
        XCTAssertEqual(first.layers.count, 2)
        func enter(_ name: String, _ value: String) async throws {
            let field = try await sample.field(name)
            try await sample.reveal(field)
            let editor = try XCTUnwrap(field.delegate as? SQLTextView.Coordinator)
            history.beginUndoGrouping()
            defer { history.endUndoGrouping() }
            field.insertText(value, replacementRange: NSRange(location: 0, length: field.string.utf16.count))
            XCTAssertTrue(editor.textView(field, doCommandBy: #selector(NSResponder.insertNewline(_:))))
            try await sample.settle()
            try await sample.settle()
            XCTAssertEqual(field.string, value)
        }
        try await enter("Dash", "6, 3")
        XCTAssertEqual(document.undoManager?.undoActionName, "Change Stroke Dash")
        try await enter("Offset", "0.5")
        XCTAssertEqual(document.undoManager?.undoActionName, "Change Stroke Offset")
        var expected = initial
        guard case var .stroke(stroke) = first.layers.first else { return XCTFail("Road casing missing") }
        stroke.dash = [6, 3]
        stroke.offset = .constant(0.5)
        expected.rules[0].layers[0] = .stroke(stroke: stroke)
        XCTAssertEqual(try document.engine.styleRules(layerId: sample.rivers), expected)
        let preview = try XCTUnwrap(document.engine.symbolSamplePng(layerId: sample.rivers, index: 0, expected: expected.rules[0]))
        let revision = document.engine.revision()
        try await enter("Filter", "missing_column =")
        XCTAssertThrowsError(try document.flushPendingDocumentEdits())
        XCTAssertEqual(document.engine.revision(), revision)
        XCTAssertEqual(try document.engine.styleRules(layerId: sample.rivers), expected)
        try await sample.capture("symbol-refusal")
        try await enter("Filter", "name = 'Snake River'")
        try document.flushPendingDocumentEdits()
        XCTAssertEqual(document.undoManager?.undoActionName, "Change Rule Filter")
        var filtered = expected
        filtered.rules[0].filter = "name = 'Snake River'"
        XCTAssertEqual(try document.engine.styleRules(layerId: sample.rivers), filtered)
        XCTAssertTrue(sample.window.makeFirstResponder(sample.controller.canvas?.view))
        document.undoManager?.undo()
        try await sample.settle()
        XCTAssertEqual(try document.engine.styleRules(layerId: sample.rivers), expected)
        let dash = try await sample.field("Dash")
        try await sample.reveal(dash)
        try await sample.capture("symbol-passes")
        let url = sample.output.appending(path: "Roads.bcarto", directoryHint: .isDirectory)
        try await withCheckedThrowingContinuation { (continuation: CheckedContinuation<Void, Error>) in
            document.save(to: url, ofType: "com.bettercartography.bcarto.project", for: .saveOperation) { error in
                if let error { continuation.resume(throwing: error) } else { continuation.resume() }
            }
        }
        let reopened = Engine()
        try reopened.openPackage(path: url.path)
        XCTAssertEqual(try reopened.styleRules(layerId: sample.rivers), expected)
        XCTAssertEqual(try reopened.symbolSamplePng(layerId: sample.rivers, index: 0, expected: expected.rules[0]), preview)
        let svg = try await Task.detached {
            try reopened.renderSvg(width: 720, height: 500, options: .init(
                precision: 3, unit: .px, illustrator: true, linkPrefix: nil, outlineText: false, extent: nil)).svg
        }.value
        let output = svg.lowercased()
        let casing = try XCTUnwrap(output.range(of: "#a9a29a"))
        XCTAssertTrue(output[casing.upperBound...].contains("#ffffff"))
        XCTAssertTrue(svg.contains("stroke-dasharray"))
    }
}
