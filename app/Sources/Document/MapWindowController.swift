// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import SwiftUI

final class MapWindowController: NSWindowController {
    /// The canvas, which owns the viewport. The View menu's zoom items are
    /// forwarded to it from here: the window controller is in the responder
    /// chain whatever has focus (the layer list, an inspector field), the
    /// canvas controller only while the canvas has it.
    private var canvas: MapCanvasViewController?
    private var toolControl: NSSegmentedControl?
    private static let canvasTools = NSToolbarItem.Identifier("CanvasTools")
    private var attributeTable: NSSplitViewItem?
    private var layersSidebar: NSSplitViewItem?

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
        let layers = NSHostingController(rootView: SidebarView(document: document))
        let sidebar = NSSplitViewItem(sidebarWithViewController: layers)
        sidebar.minimumThickness = 220
        sidebar.canCollapse = true
        split.addSplitViewItem(sidebar)
        self.layersSidebar = sidebar
        let canvas = MapCanvasViewController(document: document)
        let content = NSSplitViewController()
        content.splitView.isVertical = false
        content.addSplitViewItem(NSSplitViewItem(viewController: canvas))
        let table = NSSplitViewItem(viewController: NSHostingController(rootView: AttributeTableView(document: document)))
        table.minimumThickness = 160
        table.canCollapse = true
        table.isCollapsed = true
        content.addSplitViewItem(table)
        split.addSplitViewItem(NSSplitViewItem(viewController: content))
        self.attributeTable = table
        window.contentViewController = split
        self.canvas = canvas
        canvas.onLabelsModeChanged = { [weak self] enabled in self?.toolControl?.selectedSegment = enabled ? 1 : 0 }
        canvas.onTerrainBrushModeChanged = { [weak self] enabled in
            guard let self else { return }
            self.toolControl?.selectedSegment = enabled ? 2 : (self.canvas?.labelsMode == true ? 1 : 0)
        }
        let toolbar = NSToolbar(identifier: "MapToolbar")
        toolbar.delegate = self
        toolbar.displayMode = .iconOnly
        toolbar.allowsUserCustomization = false
        window.toolbar = toolbar
    }

    // MARK: - View menu

    @IBAction func toggleLabels(_ sender: Any?) { canvas?.toggleLabels(sender) }
    @objc private func chooseCanvasTool(_ sender: NSSegmentedControl) {
        if sender.selectedSegment == 2 {
            if let document = document as? MapDocument,
               let id = document.state.selectedLayerID,
               document.state.layers.contains(where: { $0.id == id && $0.kind == "terrain" }) {
                document.showTerrainRetouch(layerID: id)
            }
            sender.selectedSegment = canvas?.terrainBrushMode == true ? 2 : (canvas?.labelsMode == true ? 1 : 0)
        } else { canvas?.setLabelsMode(sender.selectedSegment == 1) }
    }
    func setTerrainBrushMode(_ enabled: Bool) { canvas?.setTerrainBrushMode(enabled) }
    @IBAction func toggleLayersSidebar(_ sender: Any?) {
        guard let layersSidebar else { return }
        layersSidebar.animator().isCollapsed.toggle()
    }

    @IBAction func toggleAttributeTable(_ sender: Any?) {
        guard let attributeTable else { return }
        attributeTable.animator().isCollapsed.toggle()
    }

    @IBAction func zoomToFit(_ sender: Any?) { canvas?.zoomToFit(sender) }
    @IBAction func zoomIn(_ sender: Any?) { canvas?.zoomIn(sender) }
    @IBAction func zoomOut(_ sender: Any?) { canvas?.zoomOut(sender) }
}

/// The layer list over the inspectors of the selected layer. The inspectors
/// scroll: they take the height they need, as far as the window leaves the
/// list at least its minimum, and the list has the rest.
private struct SidebarView: View {
    let document: MapDocument

    @State private var inspectorHeight: CGFloat = 0

    var body: some View {
        VStack(spacing: 0) {
            LayerListView(state: document.state, document: document)
                .frame(minHeight: 160)
            ScrollView {
                VStack(spacing: 0) {
                    LayerInspectorView(state: document.state, document: document)
                    // Each shows itself only for its kind of layer.
                    StyleInspectorView(state: document.state, document: document)
                    RasterInspectorView(state: document.state, document: document)
                    TerrainSummaryView(state: document.state, document: document)
                }
                .onGeometryChange(for: CGFloat.self) { $0.size.height } action: { inspectorHeight = $0 }
            }
            .scrollBounceBehavior(.basedOnSize)
            .frame(maxHeight: inspectorHeight)
            .layoutPriority(1)
        }
    }
}


extension MapWindowController: NSToolbarDelegate {
    func toolbarAllowedItemIdentifiers(_ toolbar: NSToolbar) -> [NSToolbarItem.Identifier] {
        [Self.canvasTools, .flexibleSpace]
    }
    func toolbarDefaultItemIdentifiers(_ toolbar: NSToolbar) -> [NSToolbarItem.Identifier] {
        [Self.canvasTools, .flexibleSpace]
    }
    func toolbar(_ toolbar: NSToolbar, itemForItemIdentifier identifier: NSToolbarItem.Identifier,
                 willBeInsertedIntoToolbar flag: Bool) -> NSToolbarItem? {
        guard identifier == Self.canvasTools else { return nil }
        let item = NSToolbarItem(itemIdentifier: identifier)
        item.label = "Canvas Tool"
        let control = NSSegmentedControl(labels: ["Pan", "Labels", "Retouch"], trackingMode: .selectOne,
                                         target: self, action: #selector(chooseCanvasTool(_:)))
        control.selectedSegment = canvas?.terrainBrushMode == true ? 2 : (canvas?.labelsMode == true ? 1 : 0)
        control.setToolTip("Pan the map. Press L on the canvas to switch tools.", forSegment: 0)
        control.setToolTip("Select, move, rotate and edit labels. Press L on the canvas to switch tools.", forSegment: 1)
        control.setToolTip("Open retouch controls for the selected terrain layer, then choose Paint on Map.", forSegment: 2)
        control.setAccessibilityLabel("Canvas tool")
        item.view = control
        toolControl = control
        return item
    }
}
