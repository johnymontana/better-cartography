// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import Testing

@MainActor
struct DocumentToolPanelTests {
    @Test func focusedToolContentUsesItsDocumentHistoryAndKeepsDocumentsSeparate() throws {
        _ = NSApplication.shared
        let first = NSDocument()
        let second = NSDocument()
        let firstWindow = window()
        let secondWindow = window()
        first.addWindowController(NSWindowController(window: firstWindow))
        second.addWindowController(NSWindowController(window: secondWindow))
        let panel = DocumentToolPanel(contentRect: .zero, styleMask: [.titled], backing: .buffered, defer: true)
        panel.isReleasedWhenClosed = false
        defer { panel.close(); first.close(); second.close() }
        panel.documentWindow = firstWindow
        let content = UndoFocusableView(frame: .zero)
        panel.contentView = content
        #expect(panel.makeFirstResponder(content))
        let firstManager = try #require(first.undoManager)
        let secondManager = try #require(second.undoManager)
        let counter = UndoCounter()
        firstManager.groupsByEvent = false
        firstManager.beginUndoGrouping()
        counter.set(35, using: firstManager)
        firstManager.setActionName("Edit terrain")
        firstManager.endUndoGrouping()

        let routed = try #require(panel.firstResponder?.undoManager)
        #expect(routed === firstManager)
        #expect(routed.canUndo)
        #expect(routed.undoActionName == "Edit terrain")
        #expect(!secondManager.canUndo)
        routed.undo()
        #expect(counter.value == 45)
        #expect(routed.canRedo)
        routed.redo()
        #expect(counter.value == 35)
        #expect(!secondManager.canUndo)

        // Routing follows the owner, never the application's active document.
        panel.documentWindow = secondWindow
        #expect(panel.firstResponder?.undoManager === secondManager)
        #expect(panel.firstResponder?.undoManager?.canUndo == false)
        panel.documentWindow = nil
        #expect(panel.firstResponder?.undoManager == nil)
    }

    @Test func fieldEditorCanKeepItsOwnUndoBeforeThePanelRoute() throws {
        _ = NSApplication.shared
        let document = NSDocument()
        let parent = window()
        document.addWindowController(NSWindowController(window: parent))
        let panel = DocumentToolPanel(contentRect: .zero, styleMask: [.titled], backing: .buffered, defer: true)
        panel.isReleasedWhenClosed = false
        defer { panel.close(); document.close() }
        panel.documentWindow = parent
        let text = LocalUndoView(frame: .zero)
        panel.contentView = text
        #expect(panel.makeFirstResponder(text))
        #expect(panel.firstResponder?.undoManager === text.localUndo)
        #expect(panel.undoManager === document.undoManager)
    }

    private func window() -> NSWindow {
        let result = NSWindow(contentRect: .zero, styleMask: [.titled], backing: .buffered, defer: true)
        result.isReleasedWhenClosed = false
        return result
    }
}

@MainActor
private class UndoFocusableView: NSView {
    override var acceptsFirstResponder: Bool { true }
}

@MainActor
private final class LocalUndoView: UndoFocusableView {
    let localUndo = UndoManager()
    override var undoManager: UndoManager? { localUndo }
}

@MainActor
private final class UndoCounter: NSObject {
    var value = 45
    func set(_ value: Int, using manager: UndoManager) {
        let previous = self.value
        self.value = value
        manager.registerUndo(withTarget: self) { [weak manager] target in
            if let manager { target.set(previous, using: manager) }
        }
    }
}
