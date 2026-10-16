// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoAgent
import SwiftUI

/// Actual targeted controller state after a supported synchronous native action.
/// No requested selector or model-supplied state can construct this receipt.
enum NativeViewReceipt {
    case labelsTool(active: Bool)
    case layersSidebar(visible: Bool)
    case attributeTable(visible: Bool)

    var result: JSONValue {
        switch self {
        case .labelsTool(let active): .object(["view": .string("labels_tool"), "active": .bool(active)])
        case .layersSidebar(let visible): .object(["view": .string("layers_sidebar"), "visible": .bool(visible)])
        case .attributeTable(let visible): .object(["view": .string("attribute_table"), "visible": .bool(visible)])
        }
    }

    var summary: String {
        switch self {
        case .labelsTool(let active): active ? "Enabled the target map's Labels Tool" : "Disabled the target map's Labels Tool"
        case .layersSidebar(let visible): visible ? "Showed the target map's Layers sidebar" : "Hid the target map's Layers sidebar"
        case .attributeTable(let visible): visible ? "Showed the target map's attribute table" : "Hid the target map's attribute table"
        }
    }
}

final class MapWindowController: NSWindowController {
    /// The canvas, which owns the viewport. The View menu's zoom items are
    /// forwarded to it from here: the window controller is in the responder
    /// chain whatever has focus (the layer list, an inspector field), the
    /// canvas controller only while the canvas has it.
    private var canvas: MapCanvasViewController?
    private var toolControl: NSSegmentedControl?
    private static let canvasTools = NSToolbarItem.Identifier("CanvasTools")
    private static let chatToolbar = NSToolbarItem.Identifier("AgentChat")
    private var attributeTable: NSSplitViewItem?
    private var layersSidebar: NSSplitViewItem?
    private var chatPanel: NSSplitViewItem?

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
        let chat = NSSplitViewItem(viewController: NSHostingController(rootView: AgentChatPanel(model: document.chatModel, document: document)))
        chat.minimumThickness = 300
        chat.canCollapse = true
        chat.isCollapsed = true
        split.addSplitViewItem(chat)
        self.chatPanel = chat
        window.contentViewController = split
        self.canvas = canvas
        canvas.onLabelsModeChanged = { [weak self] enabled in self?.toolControl?.selectedSegment = enabled ? 1 : 0 }
        let toolbar = NSToolbar(identifier: "MapToolbar")
        toolbar.delegate = self
        toolbar.displayMode = .iconOnly
        toolbar.allowsUserCustomization = false
        window.toolbar = toolbar
    }

    // MARK: - View menu

    @IBAction func toggleLabels(_ sender: Any?) { canvas?.toggleLabels(sender) }
    @objc private func chooseCanvasTool(_ sender: NSSegmentedControl) { canvas?.setLabelsMode(sender.selectedSegment == 1) }
    @IBAction func toggleLayersSidebar(_ sender: Any?) {
        guard let layersSidebar else { return }
        layersSidebar.animator().isCollapsed.toggle()
    }

    @IBAction func toggleAttributeTable(_ sender: Any?) {
        guard let attributeTable else { return }
        attributeTable.animator().isCollapsed.toggle()
    }

    @IBAction func toggleAgentChat(_ sender: Any?) {
        chatPanel?.animator().isCollapsed.toggle()
    }

    /// Explicit-document native dispatch reports absence rather than routing a
    /// void responder-chain action to another map's window.
    func performNativeViewAction(_ operationID: String) -> NativeViewReceipt? {
        switch operationID {
        case "host.view.toggle_labels_tool":
            guard let canvas else { return nil }
            canvas.toggleLabels(nil)
            return .labelsTool(active: canvas.labelsMode)
        case "host.view.toggle_layers_sidebar":
            guard let layersSidebar else { return nil }
            // Native tool completion needs settled controller state. The menu
            // may animate, but this synchronous host action reads after setting
            // the actual split item, not an animation proxy's requested value.
            layersSidebar.isCollapsed.toggle()
            return .layersSidebar(visible: !layersSidebar.isCollapsed)
        case "host.view.toggle_attribute_table":
            guard let attributeTable else { return nil }
            attributeTable.isCollapsed.toggle()
            return .attributeTable(visible: !attributeTable.isCollapsed)
        default: return nil
        }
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
        [Self.canvasTools, .flexibleSpace, Self.chatToolbar]
    }
    func toolbarDefaultItemIdentifiers(_ toolbar: NSToolbar) -> [NSToolbarItem.Identifier] {
        [Self.canvasTools, .flexibleSpace, Self.chatToolbar]
    }
    func toolbar(_ toolbar: NSToolbar, itemForItemIdentifier identifier: NSToolbarItem.Identifier,
                 willBeInsertedIntoToolbar flag: Bool) -> NSToolbarItem? {
        if identifier == Self.chatToolbar {
            let item = NSToolbarItem(itemIdentifier: identifier)
            item.label = "Chat"
            item.toolTip = "Show this map's collaborative chat"
            item.image = NSImage(systemSymbolName: "bubble.left.and.bubble.right", accessibilityDescription: "Chat")
            item.target = self; item.action = #selector(toggleAgentChat(_:))
            return item
        }
        guard identifier == Self.canvasTools else { return nil }
        let item = NSToolbarItem(itemIdentifier: identifier)
        item.label = "Canvas Tool"
        let control = NSSegmentedControl(labels: ["Pan", "Labels"], trackingMode: .selectOne,
                                         target: self, action: #selector(chooseCanvasTool(_:)))
        control.selectedSegment = canvas?.labelsMode == true ? 1 : 0
        control.setToolTip("Pan the map. Press L on the canvas to switch tools.", forSegment: 0)
        control.setToolTip("Select, move, rotate and edit labels. Press L on the canvas to switch tools.", forSegment: 1)
        control.setAccessibilityLabel("Canvas tool")
        item.view = control
        toolControl = control
        return item
    }
}
