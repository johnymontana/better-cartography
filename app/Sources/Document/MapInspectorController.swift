// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import Observation
import SwiftUI

struct MapHistoryEntry: Identifiable {
    let id: String
    let label: String
    let actor: String
    let revision: UInt64
}

/// Presentation of already reconciled receipts; never an Undo authority or disk log.
@MainActor @Observable
final class MapHistoryPresentation {
    private(set) var rows: [MapHistoryEntry] = []
    func append(_ receipt: NativeHistoryReceipt) {
        let key = "\(receipt.incarnationId):\(receipt.sequence)"
        guard !rows.contains(where: { $0.id == key }) else { return }
        let actor = switch receipt.origin { case .manual: "You"; case .agent: "Assistant"; case .cli: "CLI" }
        rows.append(.init(id: key, label: receipt.label, actor: actor, revision: receipt.revision))
        if rows.count > 200 { rows.removeFirst(rows.count - 200) }
    }
    func reset() { rows.removeAll() }
}

/// All four hosting controllers remain alive and attached. A tab changes only
/// visibility, never the graph that owns a draft, a conversation or typing Undo.
@MainActor
final class MapInspectorController: NSViewController {
    let document: MapDocument
    private(set) var selectedTab: MapInspectorTab
    private(set) var hosts: [MapInspectorTab: NSViewController] = [:]
    private var contexts: [MapInspectorTab: InspectorPresentationContext] = [:]
    #if CARTO_MAC_UI_SMOKE
    func previewStyle(_ options: CartoAccessibilityPreviewOptions) {
        contexts[.style]?.smokeAppearance = options
    }
    #endif
    private var priorFocus: [MapInspectorTab: WeakShellResponder] = [:]
    private var tabs: InspectorTabControl?
    private var content: NSView?
    var onSelect: ((MapInspectorTab) -> Void)?
    /// A workspace's own inspector (the Catalog's acquisition plan, #52)
    /// shown instead of the tabs; the tab hosts stay attached and hidden.
    private(set) var workspaceOverride: NSViewController?
    var onShowAttributes: (() -> Void)?

    init(document: MapDocument, tab: MapInspectorTab) {
        self.document = document; selectedTab = tab
        super.init(nibName: nil, bundle: nil)
    }
    @available(*, unavailable) required init?(coder: NSCoder) { fatalError("not used") }

    override func loadView() {
        let root = NSVisualEffectView()
        root.material = .sidebar; root.blendingMode = .withinWindow
        let tabs = InspectorTabControl(labels: MapInspectorTab.allCases.map(\.title), trackingMode: .selectOne,
                                       target: self, action: #selector(chooseTab(_:)))
        tabs.setAccessibilityLabel("Inspector tabs")
        tabs.beforeChange = { [weak self] in self?.prepareFocusMove() }
        tabs.translatesAutoresizingMaskIntoConstraints = false
        let content = NSView(); content.translatesAutoresizingMaskIntoConstraints = false
        root.addSubview(tabs); root.addSubview(content)
        NSLayoutConstraint.activate([
            tabs.topAnchor.constraint(equalTo: root.topAnchor, constant: 10),
            tabs.leadingAnchor.constraint(equalTo: root.leadingAnchor, constant: 10),
            tabs.trailingAnchor.constraint(equalTo: root.trailingAnchor, constant: -10),
            content.topAnchor.constraint(equalTo: tabs.bottomAnchor, constant: 10),
            content.leadingAnchor.constraint(equalTo: root.leadingAnchor),
            content.trailingAnchor.constraint(equalTo: root.trailingAnchor),
            content.bottomAnchor.constraint(equalTo: root.bottomAnchor),
        ])
        self.tabs = tabs; self.content = content; view = root
        install(.style, root: InspectorStyleContent(document: document))
        install(.data, root: InspectorDataView(document: document, showAttributes: { [weak self] in self?.onShowAttributes?() }))
        install(.history, root: InspectorHistoryView(model: document.inspectorHistory, document: document))
        install(.assistant, root: AgentChatPanel(model: document.chatModel, document: document))
        select(selectedTab, restoringFocus: false)
    }
    private func install<V: View>(_ tab: MapInspectorTab, root: V) {
        guard let content else { return }
        let context = InspectorPresentationContext(document: document)
        context.isPresented = tab == selectedTab
        context.dismissFocus = { [weak self] in
            guard let window = self?.view.window else { return }
            if let owner = window.windowController as? MapWindowController { owner.dismissPanelField() }
            else { window.makeFirstResponder(window) }
        }
        contexts[tab] = context
        let host = NSHostingController(rootView: root.environment(\.inspectorPresentationContext, context))
        addChild(host); host.view.frame = content.bounds; host.view.autoresizingMask = [.width, .height]
        content.addSubview(host.view)
        hosts[tab] = host
    }
    /// The tabs whose editors count as on screen (tests read it).
    var presentedTabs: Set<MapInspectorTab> { Set(contexts.filter { $0.value.isPresented }.keys) }
    var hasPendingFields: Bool { contexts.values.contains { $0.hasPendingFields } }
    // Raster menus need ownership during async validation. Unlike raw text,
    // they can remain in an open overlay without forcing a reparent mid-click.
    var hasPendingEdits: Bool {
        hasPendingFields || contexts.values.contains { $0.pendingRasterID != nil } || document.pendingEdits.hasPendingEdits
    }

    func refreshDocumentBinding() { contexts.values.forEach { $0.refreshBinding() } }
    func setPresented(_ visible: Bool) {
        for (tab, context) in contexts { context.isPresented = visible && tab == selectedTab && workspaceOverride == nil }
    }
    func prepareFocusMove(resign: Bool = true) {
        guard let context = contexts[selectedTab] else { return }
        if let responder = view.window?.firstResponder as? NSView,
           let host = hosts[selectedTab], responder.isDescendant(of: host.view) {
            priorFocus[selectedTab] = WeakShellResponder(responder)
        }
        context.withoutImplicitCommit {
            guard resign, let window = view.window else { return }; window.makeFirstResponder(window)
        }
    }
    func select(_ tab: MapInspectorTab, restoringFocus: Bool = true) {
        loadViewIfNeeded()
        contexts[selectedTab]?.isPresented = false
        prepareFocusMove()
        selectedTab = tab
        for (key, host) in hosts {
            contexts[key]?.isPresented = key == tab && workspaceOverride == nil
            host.view.isHidden = key != tab || workspaceOverride != nil
            host.view.setAccessibilityHidden(key != tab || workspaceOverride != nil)
        }
        tabs?.selectedSegment = MapInspectorTab.allCases.firstIndex(of: tab) ?? 0
        if restoringFocus, let responder = priorFocus[tab]?.value as? NSView,
           responder.window === view.window, !responder.isHiddenOrHasHiddenAncestor {
            view.window?.makeFirstResponder(responder)
        }
    }
    func setWorkspaceOverride(_ controller: NSViewController?) {
        loadViewIfNeeded()
        guard controller !== workspaceOverride, let content else { return }
        if let old = workspaceOverride { old.view.removeFromSuperview(); old.removeFromParent() }
        workspaceOverride = controller
        if let controller {
            prepareFocusMove()
            addChild(controller)
            controller.view.frame = content.bounds; controller.view.autoresizingMask = [.width, .height]
            content.addSubview(controller.view)
        }
        tabs?.isHidden = controller != nil
        tabs?.setAccessibilityHidden(controller != nil)
        select(selectedTab, restoringFocus: controller == nil)
    }
    @objc private func chooseTab(_ control: NSSegmentedControl) {
        guard MapInspectorTab.allCases.indices.contains(control.selectedSegment) else { return }
        let tab = MapInspectorTab.allCases[control.selectedSegment]
        select(tab); onSelect?(tab)
    }
}

@MainActor private final class WeakShellResponder {
    weak var value: NSResponder?
    init(_ value: NSResponder) { self.value = value }
}
@MainActor private final class InspectorTabControl: NSSegmentedControl {
    var beforeChange: (() -> Void)?
    override func mouseDown(with event: NSEvent) { beforeChange?(); super.mouseDown(with: event) }
    override func keyDown(with event: NSEvent) { beforeChange?(); super.keyDown(with: event) }
}

/// Retain the edited layer identity while a raw field is unfinished. Selection
/// elsewhere may change, but it cannot destroy the editor that owns that draft.
private struct InspectorStyleContent: View {
    let document: MapDocument
    @Environment(\.inspectorPresentationContext) private var presentation
    var body: some View {
        let selected = presentation?.pendingRasterID ?? presentation?.pendingLayerID ?? document.state.selectedLayerID
        ScrollView {
            VStack(spacing: 0) {
                LayerInspectorView(state: document.state, document: document, selectedLayerID: selected)
                StyleInspectorView(state: document.state, document: document, selectedLayerID: selected)
                RasterInspectorView(state: document.state, document: document, selectedLayerID: selected)
                LayerSourceSection(document: document, selectedLayerID: selected)
            }
        }
        .modifier(StudioPanel())
        .id(presentation?.editorID)
    }
}

private struct InspectorDataView: View {
    let document: MapDocument
    let showAttributes: () -> Void
    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 12) {
                if let layer = document.state.layers.first(where: { $0.id == document.state.selectedLayerID }) {
                    Text(layer.name).font(.headline)
                    LabeledContent("Kind", value: layer.kind.capitalized)
                    if layer.kind == "vector" {
                        Button("Show Attribute Table", action: showAttributes)
                        Button("Prepare Vector Layer…") {
                            let controller = document.windowForSheet?.windowController as? MapWindowController
                            controller?.showProcessing(.vectorTools, sourceID: layer.id)
                        }
                        .help("Extract, merge, clip, intersect, subtract or dissolve vector features.")
                        Button("Sample Raster at Points…") {
                            let controller = document.windowForSheet?.windowController as? MapWindowController
                            controller?.showProcessing(.sampleRaster, sourceID: layer.id)
                        }
                        .help("Inspect local GeoTIFF values at stored point coordinates or add them to a new layer.")
                        Button("Check and Repair Geometry…") {
                            let controller = document.windowForSheet?.windowController as? MapWindowController
                            controller?.showProcessing(.repair, sourceID: layer.id)
                        }
                        .help("Find geometry and shared-edge problems. Preview repairs on a separate layer.")
                        Button("Open Extract Recipe…") {
                            let controller = document.windowForSheet?.windowController as? MapWindowController
                            controller?.showProcessing(.extract, sourceID: layer.id)
                        }
                        .help("Inspect and rerun a saved extract, or start an extract from this layer.")
                        LabelDiagnosticsView(document: document, layerID: layer.id)
                            .id(layer.id)
                        ForEach(document.state.schemas.columns[layer.id] ?? [], id: \.name) { column in
                            LabeledContent(column.name, value: column.dataType).font(.caption)
                        }
                    }
                    TerrainRecipeLineageView(document: document, layer: layer).id(layer.id)
                    if layer.source?.datasetId == CatalogLookoutInventory.datasetID {
                        CatalogLookoutInventorySection(engine: document.engine, layerID: layer.id)
                            .id(layer.id)
                    }
                    TerrainSummaryView(state: document.state, document: document)
                } else { Text("Select a layer to inspect its data.").foregroundStyle(.secondary) }
            }.padding(12).frame(maxWidth: .infinity, alignment: .leading)
        }.onChange(of: document.state.selectedLayerID, initial: true) { _, id in
            if let id { document.state.schemas.load(id, engine: document.engine) }
        }
    }
}
private struct InspectorHistoryView: View {
    @Bindable var model: MapHistoryPresentation
    let document: MapDocument
    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 12) {
                Text("Document History").font(.headline)
                if model.rows.isEmpty { Text("No edits observed in this open session.").foregroundStyle(.secondary) }
                ForEach(model.rows.reversed()) { row in
                    VStack(alignment: .leading, spacing: 3) {
                        Text(row.label)
                        Text("\(row.actor) · revision \(row.revision)").font(.caption).foregroundStyle(.secondary)
                    }
                }
            }.padding(12).frame(maxWidth: .infinity, alignment: .leading)
        }
    }
}
