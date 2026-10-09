// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import SwiftUI

final class MapWindowController: NSWindowController {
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
        split.addSplitViewItem(NSSplitViewItem(viewController: MapCanvasViewController(document: document)))
        window.contentViewController = split
    }
}
