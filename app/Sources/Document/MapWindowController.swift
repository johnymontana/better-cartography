// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import SwiftUI

final class MapWindowController: NSWindowController {
    /// The canvas, which owns the viewport. The View menu's zoom items are
    /// forwarded to it from here: the window controller is in the responder
    /// chain whatever has focus (the layer list, an inspector field), the
    /// canvas controller only while the canvas has it.
    private var canvas: MapCanvasViewController?

    convenience init(document: MapDocument) {
        let window = NSWindow(
            contentRect: NSRect(x: 0, y: 0, width: 1280, height: 800),
            styleMask: [.titled, .closable, .miniaturizable, .resizable],
            backing: .buffered, defer: false)
        window.minSize = NSSize(width: 800, height: 500)
        window.toolbarStyle = .unified
        window.center()
        self.init(window: window)
        shouldCascadeWindows = true
        windowFrameAutosaveName = "MapWindow"

        let split = NSSplitViewController()
        let layers = NSHostingController(rootView: VStack(spacing: 0) {
            LayerListView(state: document.state, document: document)
            LayerInspectorView(state: document.state, document: document)
            StyleInspectorView(state: document.state, document: document)
        })
        let sidebar = NSSplitViewItem(sidebarWithViewController: layers)
        sidebar.minimumThickness = 220
        sidebar.canCollapse = true
        split.addSplitViewItem(sidebar)
        let canvas = MapCanvasViewController(document: document)
        split.addSplitViewItem(NSSplitViewItem(viewController: canvas))
        window.contentViewController = split
        self.canvas = canvas
    }

    // MARK: - View menu

    @IBAction func zoomToFit(_ sender: Any?) { canvas?.zoomToFit(sender) }
    @IBAction func zoomIn(_ sender: Any?) { canvas?.zoomIn(sender) }
    @IBAction func zoomOut(_ sender: Any?) { canvas?.zoomOut(sender) }
}
