// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import XCTest
@testable import BetterCartography

extension StudioSmokeTests {
    @MainActor
    func testStudioHistoryAndBrief() async throws {
        let sample = try await StudioSample.open()
        let doc = sample.document
        defer { doc.close() }
        try await sample.resize(1320, 800)
        let host = sample.controller
        host.showStyle(nil)
        let original = try doc.engine.styleRules(layerId: sample.rivers)
        let width = try await sample.field("Width")
        try await sample.reveal(width)
        let value = width.string == "1.75" ? "2.25" : "1.75"
        let editor = try XCTUnwrap(width.delegate as? SQLTextView.Coordinator)
        width.insertText(value, replacementRange: NSRange(location: 0, length: width.string.utf16.count))
        XCTAssertTrue(editor.textView(width, doCommandBy: #selector(NSResponder.insertNewline(_:))))
        for _ in 0..<25 {
            try await sample.settle()
            if try doc.engine.styleRules(layerId: sample.rivers) != original { break }
        }
        XCTAssertNotEqual(try doc.engine.styleRules(layerId: sample.rivers), original)
        let change = try XCTUnwrap(doc.inspectorHistory.rows.last)
        XCTAssertEqual(change.actor, "You")
        XCTAssertEqual(change.targets.first?.name, "Rivers")
        XCTAssertEqual(change.targets.first?.id, sample.rivers)
        try await sample.reveal(width)
        let selection = NSRange(location: 1, length: 1)
        width.setSelectedRange(selection)
        let scroll = try XCTUnwrap(width.enclosingScrollView?.enclosingScrollView)
        let position = scroll.contentView.bounds.origin.y
        host.showHistory(nil)
        try await sample.settle()
        try await sample.capture("history")
        doc.inspectStudioSource(sample.rivers)
        try await sample.settle()
        XCTAssertEqual(host.inspector?.selectedTab, .data)
        try await sample.capture("lineage")
        host.showInspector(tab: .brief)
        try await sample.settle()
        XCTAssertNil(doc.chatModel.mapBrief)
        doc.chatModel.composer = "Map population"
        for _ in 0..<25 where !doc.chatModel.canSend { try await sample.settle() }
        XCTAssertTrue(doc.chatModel.canSend)
        doc.chatModel.requestBrief()
        for _ in 0..<50 where doc.chatModel.mapBrief == nil { try await sample.settle() }
        XCTAssertNotNil(doc.chatModel.mapBrief?.question)
        try await sample.capture("brief")
        host.showStyle(nil)
        try await sample.settle()
        let returned = try await sample.field("Width")
        XCTAssertTrue(returned === width)
        XCTAssertEqual(returned.selectedRange(), selection)
        XCTAssertEqual(position, scroll.contentView.bounds.origin.y, accuracy: 1)
        XCTAssertEqual(doc.state.selectedLayerID, sample.rivers)
        XCTAssertEqual(doc.engine.revision(), change.revision)
        doc.undoManager?.undo()
        try await sample.settle()
        XCTAssertEqual(try doc.engine.styleRules(layerId: sample.rivers), original)
        XCTAssertEqual(doc.inspectorHistory.rows.last?.action, "Undid")
        XCTAssertEqual(doc.inspectorHistory.rows.last?.targets.first?.name, "Rivers")

        let other = MapDocument()
        NSDocumentController.shared.addDocument(other)
        other.makeWindowControllers()
        other.showWindows()
        other.windowControllers.first?.window?.makeKeyAndOrderFront(nil)
        try await sample.settle()
        XCTAssertNil(other.chatModel.mapBrief)
        XCTAssertTrue(other.inspectorHistory.rows.isEmpty)
        other.close()
        sample.window.makeKeyAndOrderFront(nil)
        try await sample.settle()
        XCTAssertEqual(doc.state.selectedLayerID, sample.rivers)
        XCTAssertNotNil(doc.chatModel.mapBrief)
        let lakes = try XCTUnwrap(doc.state.layers.first { $0.name == "Lakes" })
        host.toggleAttributeTable(nil)
        let filter = try await sample.field("Attribute table filter")
        try await sample.reveal(filter)
        filter.insertText("CASE WHEN (", replacementRange: NSRange(location: 0, length: filter.string.utf16.count))
        try await sample.settle()
        XCTAssertTrue(host.hasPendingTableFilter)
        doc.inspectStudioSource(lakes.id)
        try await sample.settle()
        XCTAssertNotNil(host.transitionRefusal)
        XCTAssertEqual(doc.state.selectedLayerID, sample.rivers)
        XCTAssertEqual(filter.string, "CASE WHEN (")
    }
}
