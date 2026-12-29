// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import XCTest
@testable import BetterCartography

extension StudioSmokeTests {
    @MainActor
    func testStudioCommandRouting() async throws {
        let sample = try await StudioSample.open()
        let doc = sample.document
        defer { doc.close() }
        let window = sample.window
        let owner = sample.controller
        let canvas = try XCTUnwrap(owner.canvas?.view as? MapCanvasView)
        let manager = try XCTUnwrap(doc.undoManager)
        try await sample.resize(1280, 800)
        window.makeFirstResponder(canvas)
        func command(_ name: String) throws {
            let menu = try XCTUnwrap(NSApp.mainMenu?.item(withTitle: "View")?.submenu)
            menu.update()
            let item = try XCTUnwrap(menu.item(withTitle: name))
            let action = try XCTUnwrap(item.action)
            XCTAssertTrue(item.isEnabled)
            XCTAssertTrue(NSApp.sendAction(action, to: item.target, from: item))
        }
        try command("Edit Anchors Tool")
        XCTAssertTrue(canvas.anchorsMode)
        try command("Pan Tool")
        XCTAssertFalse(canvas.anchorsMode || canvas.labelsMode)
        try command("Labels Tool")
        XCTAssertTrue(canvas.labelsMode)
        let deadline = ContinuousClock.now.advanced(by: .seconds(120))
        var placement: (CGPoint, PlacedLabel)?
        repeat {
            try await sample.settle()
            for label in doc.engine.placedLabels() where label.quad.count == 4 {
                let center = CGPoint(x: label.quad.reduce(0.0) { $0 + Double($1.x) } / 4,
                                     y: label.quad.reduce(0.0) { $0 + Double($1.y) } / 4)
                guard let menu = canvas.labelContextMenu?(center), menu.items.first?.isEnabled == true else { continue }
                placement = (center, label)
                break
            }
        } while placement == nil && ContinuousClock.now < deadline
        let (point, label) = try XCTUnwrap(placement)
        let original = try doc.engine.labelOverrides(layerId: label.layerId)
        let revision = doc.engine.revision()
        canvas.onLabelMouseDown?(point, 2)
        try await sample.settle()
        let sheet = try XCTUnwrap(window.attachedSheet)
        let field = try XCTUnwrap(sheet.firstResponder as? NSTextView)
        let initial = field.string
        field.insertText("Draft", replacementRange: NSRange(location: 0, length: 0))
        try await sample.settle()
        let typing = try XCTUnwrap(field.undoManager)
        XCTAssertFalse(typing === manager)
        XCTAssertTrue(typing.canUndo)
        typing.undo()
        XCTAssertEqual(field.string, initial)
        owner.toggleLabels(nil)
        XCTAssertTrue(canvas.labelsMode)
        XCTAssertEqual(doc.engine.revision(), revision)
        window.endSheet(sheet, returnCode: .alertSecondButtonReturn)
        try await sample.settle()
        window.makeFirstResponder(canvas)
        let target = CGPoint(x: point.x + 18, y: point.y - 12)
        canvas.onLabelMouseDown?(point, 1)
        canvas.onLabelMouseDragged?(target, false)
        XCTAssertTrue(owner.canvas?.hasActiveLabelGesture == true)
        owner.cancelOperation(nil)
        canvas.onLabelMouseUp?(target, false)
        XCTAssertEqual(doc.engine.revision(), revision)
        canvas.needsDisplay = true
        try await sample.settle()
        canvas.onLabelMouseDown?(point, 1)
        canvas.onLabelMouseDragged?(target, false)
        canvas.onLabelMouseUp?(target, false)
        try await sample.settle()
        let moved = try doc.engine.labelOverrides(layerId: label.layerId)
        XCTAssertNotEqual(original, moved)
        XCTAssertEqual(manager.undoActionName, "Move Label")
        XCTAssertEqual(doc.engine.revision(), revision + 1)
        manager.undo()
        XCTAssertEqual(try doc.engine.labelOverrides(layerId: label.layerId), original)
        XCTAssertEqual(manager.redoActionName, "Move Label")
        manager.redo()
        XCTAssertEqual(try doc.engine.labelOverrides(layerId: label.layerId), moved)
        try await sample.settle()
        try await sample.capture("command-labels")
    }
}
