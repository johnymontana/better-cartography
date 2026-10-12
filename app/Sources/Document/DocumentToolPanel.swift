// Better Cartography — proprietary, see app/LICENSE.
import AppKit

/// A modeless document tool has its own window/responder chain, without a
/// document window controller. Route command Undo to its owning document;
/// a text editor can still supply its own Undo manager earlier in the chain.
final class DocumentToolPanel: NSPanel {
    weak var documentWindow: NSWindow?

    override var undoManager: UndoManager? { documentWindow?.undoManager }

    private var actionUndoManager: UndoManager? {
        guard let responder = firstResponder, responder !== self else { return undoManager }
        // NSTextView can forward undo: to its window while supplying a local
        // typing manager. Other views inherit this panel's document manager.
        return responder.undoManager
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
