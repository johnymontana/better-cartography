// Better Cartography — proprietary, see app/LICENSE.
import AppKit

/// A modeless document tool has its own window/responder chain, without a
/// document window controller. Route command Undo to its owning document;
/// a text editor can still supply its own Undo manager earlier in the chain.
final class DocumentToolPanel: NSPanel {
    weak var documentWindow: NSWindow?

    override var undoManager: UndoManager? { documentWindow?.undoManager }

    /// Call only after an explicitly dismissed tool form. An active text field
    /// keeps its own history until that dismissal, even when its history is empty.
    @discardableResult
    func restoreDocumentFocus() -> Bool {
        guard documentWindow != nil, makeFirstResponder(self) else { return false }
        if isVisible { makeKey() }
        return true
    }

    private var actionUndoManager: UndoManager? {
        // A dismissed popover can leave its field editor as first responder.
        // Only an attached, visible editable text view owns typing history;
        // obsolete editors and non-text rows must use document history.
        guard let text = firstResponder as? NSTextView, text.window === self,
              text.isEditable, !text.isHiddenOrHasHiddenAncestor else { return undoManager }
        // Do not fall through merely because an active field's local manager
        // is empty: Undo must not unexpectedly edit the map while typing.
        return text.undoManager
    }

    // A separate panel has no document window controller to handle these
    // selectors. Supplying an Undo manager alone does not make it a menu-action
    // target. Text views earlier in the responder chain retain their own actions.
    @objc func undo(_ sender: Any?) {
        guard let manager = actionUndoManager, manager.canUndo else { return }
        manager.undo()
    }

    @objc func redo(_ sender: Any?) {
        guard let manager = actionUndoManager, manager.canRedo else { return }
        manager.redo()
    }

    override func validateMenuItem(_ menuItem: NSMenuItem) -> Bool {
        if menuItem.action == #selector(undo(_:)) {
            menuItem.title = actionUndoManager?.undoMenuItemTitle ?? "Undo"
            return actionUndoManager?.canUndo == true
        }
        if menuItem.action == #selector(redo(_:)) {
            menuItem.title = actionUndoManager?.redoMenuItemTitle ?? "Redo"
            return actionUndoManager?.canRedo == true
        }
        return super.validateMenuItem(menuItem)
    }

    override func validateUserInterfaceItem(_ item: any NSValidatedUserInterfaceItem) -> Bool {
        if item.action == #selector(undo(_:)) { return actionUndoManager?.canUndo == true }
        if item.action == #selector(redo(_:)) { return actionUndoManager?.canRedo == true }
        return super.validateUserInterfaceItem(item)
    }
}
