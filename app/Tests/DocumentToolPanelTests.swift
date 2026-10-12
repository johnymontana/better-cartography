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
        documentManager.setActionName("Edit terrain")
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

        // Explicit form dismissal returns focus to the owning panel. The same
        // real text view is still attached and has local Undo, so this proves
        // focus restoration rather than empty-history fallback selects the map.
        try #require(panel.restoreDocumentFocus())
        #expect(panel.firstResponder === panel)
        menu.update()
        #expect(undoItem.isEnabled && undoItem.title == "Undo Edit terrain")
        #expect(application.sendAction(undoAction, to: panel, from: undoItem))
        #expect(documentCounter.value == 45)
        #expect(text.string == "35" && typing.manager.canUndo)
        menu.update()
        #expect(redoItem.isEnabled && redoItem.title == "Redo Edit terrain")
        #expect(application.sendAction(redoAction, to: panel, from: redoItem))
        #expect(documentCounter.value == 35)
        #expect(text.string == "35" && typing.manager.canUndo)
        #expect(!panel.isVisible, "Restoring command focus must not show a hidden tool")
    }

    @Test(arguments: ["hidden", "detached"])
    func retiredPopoverEditorCannotHideDocumentUndo(retirement: String) throws {
        let application = NSApplication.shared
        let document = NSDocument()
        let parent = window()
        document.addWindowController(NSWindowController(window: parent))
        let panel = DocumentToolPanel(contentRect: .zero, styleMask: [.titled], backing: .buffered, defer: true)
        panel.isReleasedWhenClosed = false
        defer { panel.close(); document.close() }
        panel.documentWindow = parent
        let content = NSView(frame: .zero)
        let text = NSTextView(frame: .zero)
        let typing = LocalTextUndoDelegate()
        text.delegate = typing
        defer { withExtendedLifetime(typing) {} }
        text.allowsUndo = true
        text.string = "60"
        content.addSubview(text)
        panel.contentView = content
        try #require(panel.makeFirstResponder(text))

        let documentManager = try #require(document.undoManager)
        let documentCounter = UndoCounter()
        documentManager.groupsByEvent = false
        documentManager.beginUndoGrouping()
        documentCounter.set(35, using: documentManager)
        documentManager.setActionName("Edit terrain")
        documentManager.endUndoGrouping()
        let (menu, undoItem, redoItem) = historyMenu(target: panel)
        let undoAction = try #require(undoItem.action)
        let redoAction = try #require(redoItem.action)
        menu.update()
        #expect(!undoItem.isEnabled, "An attached field with empty typing history must not undo the map")
        #expect(documentManager.canUndo)

        // Actual AppKit text editing creates a local history that must remain
        // untouched after the popover's view is hidden or removed. No visible
        // window or fabricated replacement for panel.firstResponder is used.
        typing.manager.groupsByEvent = false
        typing.manager.beginUndoGrouping()
        let range = NSRange(location: 0, length: 2)
        try #require(text.shouldChangeText(in: range, replacementString: "80"))
        try #require(text.textStorage).replaceCharacters(in: range, with: "80")
        text.didChangeText()
        text.breakUndoCoalescing()
        typing.manager.endUndoGrouping()
        try #require(typing.manager.canUndo)
        if retirement == "hidden" {
            text.isHidden = true
            // AppKit allows a still-attached hidden field to be selected again
            // by a late focus callback. Its local history must not hide the
            // owning document's accepted command.
            try #require(panel.makeFirstResponder(text))
            try #require(panel.firstResponder === text)
            #expect(text.isHiddenOrHasHiddenAncestor)
        } else {
            text.removeFromSuperview()
            // Removing the field makes AppKit reset to the panel. Preserve
            // that real fallback instead of inventing a detached responder.
            #expect(text.window == nil)
            #expect(panel.firstResponder === panel)
        }
        menu.update()
        #expect(undoItem.isEnabled && undoItem.title == "Undo Edit terrain")
        #expect(panel.validateUserInterfaceItem(undoItem))
        let target = try #require(application.target(forAction: undoAction, to: panel, from: undoItem))
        #expect(application.sendAction(undoAction, to: target, from: undoItem))
        #expect(documentCounter.value == 45)
        #expect(text.string == "80" && typing.manager.canUndo)
        menu.update()
        #expect(redoItem.isEnabled && redoItem.title == "Redo Edit terrain")
        #expect(application.sendAction(redoAction, to: target, from: redoItem))
        #expect(documentCounter.value == 35)
        #expect(text.string == "80" && typing.manager.canUndo)
        #expect(!panel.isVisible)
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
