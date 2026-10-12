// Better Cartography — proprietary, see app/LICENSE.
import AppKit

/// A modeless document tool has its own window/responder chain, without a
/// document window controller. Route command Undo to its owning document;
/// a text editor can still supply its own Undo manager earlier in the chain.
final class DocumentToolPanel: NSPanel {
    weak var documentWindow: NSWindow?

    override var undoManager: UndoManager? { documentWindow?.undoManager }
}
