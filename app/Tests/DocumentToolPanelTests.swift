// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import Testing

@MainActor
struct DocumentToolPanelTests {
    @Test func focusedToolMenuActionsUseItsDocumentHistoryAndKeepDocumentsSeparate() throws {
        let application = NSApplication.shared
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

        // A hostless unordered panel cannot become NSApp.keyWindow. Exercise
        // actual target validation/dispatch and responder-chain forwarding here;
        // nil-target resolution from the visible tool is a separate native gate.
        #expect(!panel.isVisible)
        let (menu, undoItem, redoItem) = historyMenu(target: panel)
        let undoAction = try #require(undoItem.action)
        let redoAction = try #require(redoItem.action)
        menu.update()
        let target = try #require(application.target(forAction: undoAction, to: panel, from: undoItem))
        #expect(target as AnyObject === panel)
        #expect(undoItem.isEnabled)
        #expect(undoItem.title == "Undo Edit terrain")
        #expect(!redoItem.isEnabled)
        #expect(!secondManager.canUndo)
        #expect(application.sendAction(undoAction, to: target, from: undoItem))
        #expect(counter.value == 45)
        menu.update()
        #expect(!undoItem.isEnabled)
        #expect(redoItem.isEnabled)
        #expect(redoItem.title == "Redo Edit terrain")
        #expect(panel.firstResponder?.tryToPerform(redoAction, with: redoItem) == true)
        #expect(counter.value == 35)
        #expect(!secondManager.canUndo)

        // Routing follows the owner, never the application's active document.
        panel.documentWindow = secondWindow
        #expect(panel.firstResponder?.undoManager === secondManager)
        menu.update()
        #expect(!undoItem.isEnabled && !redoItem.isEnabled)
        #expect(panel.validateUserInterfaceItem(undoItem) == false)
        panel.documentWindow = nil
        #expect(panel.firstResponder?.undoManager == nil)
        menu.update()
        #expect(!undoItem.isEnabled && !redoItem.isEnabled)
        #expect(counter.value == 35)
        #expect(!panel.isVisible)
    }

    @Test func fieldEditorCanKeepItsOwnUndoBeforeThePanelRoute() throws {
        let application = NSApplication.shared
        let document = NSDocument()
        let parent = window()
        document.addWindowController(NSWindowController(window: parent))
        let panel = DocumentToolPanel(contentRect: .zero, styleMask: [.titled], backing: .buffered, defer: true)
        panel.isReleasedWhenClosed = false
        defer { panel.close(); document.close() }
        panel.documentWindow = parent
        let text = NSTextView(frame: .zero)
        let typing = LocalTextUndoDelegate()
        text.delegate = typing
        defer { withExtendedLifetime(typing) {} }
        text.allowsUndo = true
        text.string = "45"
        panel.contentView = text
        #expect(panel.makeFirstResponder(text))
        #expect(panel.firstResponder?.undoManager === typing.manager)
        #expect(panel.undoManager === document.undoManager)

        let documentCounter = UndoCounter()
        let documentManager = try #require(document.undoManager)
        documentManager.groupsByEvent = false
        documentManager.beginUndoGrouping()
        documentCounter.set(35, using: documentManager)
        documentManager.endUndoGrouping()

        // Use NSTextView's documented editing notifications so this is a real
        // text Undo action, not an unrelated callback placed on a spare manager.
        typing.manager.groupsByEvent = false
        typing.manager.beginUndoGrouping()
        let range = NSRange(location: 0, length: 2)
        try #require(text.shouldChangeText(in: range, replacementString: "35"))
        try #require(text.textStorage).replaceCharacters(in: range, with: "35")
        text.didChangeText()
        text.breakUndoCoalescing()
        typing.manager.endUndoGrouping()
        #expect(text.string == "35")
        try #require(typing.manager.canUndo)
        #expect(!panel.isVisible)
        let (menu, undoItem, redoItem) = historyMenu(target: panel)
        let undoAction = try #require(undoItem.action)
        let redoAction = try #require(redoItem.action)
        menu.update()
        let target = try #require(application.target(forAction: undoAction, to: panel, from: undoItem))
        #expect(target as AnyObject === panel)
        #expect(undoItem.isEnabled)
        // NSTextView may forward undo: to the panel. That action must still use
        // the first responder's typing history, not the document's history.
        #expect(panel.firstResponder?.tryToPerform(undoAction, with: undoItem) == true)
        #expect(text.string == "45")
        #expect(documentCounter.value == 35)
        #expect(documentManager.canUndo)
        menu.update()
        #expect(redoItem.isEnabled)
        #expect(application.sendAction(redoAction, to: target, from: redoItem))
        #expect(text.string == "35")
        #expect(documentCounter.value == 35)
    }

    private func historyMenu(target: AnyObject) -> (NSMenu, NSMenuItem, NSMenuItem) {
        let menu = NSMenu(title: "Edit")
        let undo = menu.addItem(withTitle: "Undo", action: Selector(("undo:")), keyEquivalent: "z")
        let redo = menu.addItem(withTitle: "Redo", action: Selector(("redo:")), keyEquivalent: "Z")
        undo.target = target
        redo.target = target
        return (menu, undo, redo)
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
private final class LocalTextUndoDelegate: NSObject, NSTextViewDelegate {
    let manager = UndoManager()
    func undoManager(for view: NSTextView) -> UndoManager? { manager }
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
