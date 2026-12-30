// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import Observation
import SwiftUI

struct MapHistoryEntry: Identifiable {
    struct Target: Identifiable, Equatable {
        let id: String
        let name: String
        let source: String?
        let versionKnown: Bool
    }
    let id: String
    let label: String
    let actor: String
    let action: String
    let revision: UInt64
    let operationID: String?
    let incarnation: String
    var proposalTargets: [String: String]?
    private(set) var targets: [Target]
    private(set) var resolved = false
    let scope: String

    init(_ receipt: NativeHistoryReceipt, layers: [LayerSummary]) {
        id = "\(receipt.incarnationId):\(receipt.sequence)"
        actor = switch receipt.origin { case .manual: "You"; case .agent: "Assistant"; case .cli: "CLI" }
        if receipt.integrityFailure {
            action = "Failed"
        } else {
            action = switch receipt.kind {
            case .apply: "Applied"
            case .undo: "Undid"
            case .redo: "Redid"
            }
        }
        label = receipt.label
        revision = receipt.revision
        operationID = receipt.operationId
        incarnation = receipt.incarnationId
        // The tree may still describe the previous revision, e.g. on
        // removal. Retain a known name, never attribute its release to
        // the change until we have the matching post-commit snapshot.
        targets = receipt.layers.map { change in
            let name = layers.first { $0.id == change.id }?.name
            return Target(id: change.id, name: name ?? "Unavailable layer", source: nil, versionKnown: false)
        }
        scope = receipt.document.contains(.page) ? "Page" :
            receipt.document.contains(.view) ? "Map view" :
            receipt.document.contains(.tree) ? "Layers" : "Document"
    }

    mutating func resolve(revision snapshot: UInt64, layers: [LayerSummary]) {
        guard !resolved, snapshot >= revision else { return }
        resolved = true
        guard snapshot == revision else { return }
        targets = targets.map { target in
            guard let layer = layers.first(where: { $0.id == target.id }) else { return target }
            let source = layer.source.map { "\($0.providerName ?? $0.providerId) · \($0.releaseId)" }
            return Target(id: layer.id, name: layer.name, source: source, versionKnown: true)
        }
    }
}

/// Presentation of already reconciled receipts; never an Undo authority or disk log.
@MainActor @Observable
final class MapHistoryPresentation {
    private(set) var rows: [MapHistoryEntry] = []
    static let capacity = 200
    func append(_ receipt: NativeHistoryReceipt, layers: [LayerSummary]) {
        let row = MapHistoryEntry(receipt, layers: layers)
        guard !rows.contains(where: { $0.id == row.id }) else { return }
        rows.append(row)
        if rows.count > Self.capacity { rows.removeFirst(rows.count - Self.capacity) }
    }
    // Delayed agent batches can skip revisions. Never fill in a past
    // source from a newer revision or follow a later rename.
    func resolve(revision: UInt64, layers: [LayerSummary]) {
        for i in rows.indices where !rows[i].resolved {
            rows[i].resolve(revision: revision, layers: layers)
        }
    }
    func noteApplied(_ operation: String, originalNames: [String: String]) {
        guard let index = rows.lastIndex(where: {
            $0.operationID == operation && $0.actor == "Assistant" && $0.action == "Applied"
        }) else { return }
        rows[index].proposalTargets = originalNames
    }
    func reset() { rows.removeAll() }
}

/// All inspector hosting controllers remain alive and attached. A tab changes only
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
        tabs.controlSize = .small
        tabs.segmentDistribution = .fillProportionally
        tabs.setAccessibilityLabel("Inspector tabs")
        for (index, tab) in MapInspectorTab.allCases.enumerated() {
            if tab == .assistant { tabs.setToolTip("Open the assistant transcript and draft", forSegment: index) }
            if tab == .brief { tabs.setToolTip("Review this conversation’s map brief", forSegment: index) }
        }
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
        install(.brief, root: InspectorBriefView(document: document) { [weak self] in
            self?.select(.assistant)
            self?.onSelect?(.assistant)
        })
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
                if let selected, document.state.layers.contains(where: { $0.id == selected }) {
                    Button("Inspect Data and Sources") {
                        document.inspectStudioSource(selected)
                    }.padding(12)
                }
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
                    StudioHeading(layer.name, isTarget: true)
                    LabeledContent("Kind", value: layer.kind.capitalized)
                    Divider()
                    StudioHeading("Source and lineage")
                    if layer.source == nil {
                        if let attribution = layer.attribution, !attribution.isEmpty {
                            Text(attribution).textSelection(.enabled)
                        } else {
                            Text("No catalog attribution recorded.").foregroundStyle(.secondary)
                        }
                    }
                    LayerSourceSection(document: document, selectedLayerID: layer.id).id(layer.id)
                    if layer.kind == "vector" || layer.kind == "raster" {
                        StudioLayerRecipe(document: document, layer: layer).id(layer.id)
                    }
                    TerrainRecipeLineageView(document: document, layer: layer).id(layer.id)
                    if layer.source?.datasetId == CatalogLookoutInventory.datasetID {
                        CatalogLookoutInventorySection(engine: document.engine, layerID: layer.id)
                            .id(layer.id)
                    }
                    TerrainSummaryView(state: document.state, document: document)
                    Divider()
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
                        Divider()
                        if let columns = document.state.schemas.columns[layer.id] {
                            StudioHeading("Fields (\(columns.count))")
                            if columns.isEmpty { Text("No fields available.").foregroundStyle(.secondary) }
                            ForEach(columns, id: \.name) { column in
                                LabeledContent(column.name, value: column.dataType).font(.callout)
                            }
                        } else {
                            ProgressView("Reading fields…").controlSize(.small)
                        }
                    }
                } else { Text("Select a layer to inspect its data.").foregroundStyle(.secondary) }
            }.padding(12).frame(maxWidth: .infinity, alignment: .leading)
        }
        .modifier(StudioPanel())
        .onChange(of: document.state.selectedLayerID, initial: true) { _, id in
            if let id { document.state.schemas.load(id, engine: document.engine) }
        }
        .onChange(of: document.state.schemas.generation) {
            if let id = document.state.selectedLayerID { document.state.schemas.load(id, engine: document.engine) }
        }
    }
}

@MainActor
extension MapDocument {
    /// Source navigation never discards an unfinished editor or jumps
    /// to an identically named layer from a different document.
    func inspectStudioSource(_ id: String) {
        guard let host = windowForSheet?.windowController as? MapWindowController,
              host.inspector?.document === self, state.layers.contains(where: { $0.id == id }) else { return }
        if state.selectedLayerIDs != [id], !host.canChangeStudioPresentation() { return }
        host.showInspector(tab: .data)
        guard host.studio.mode == .workbench, !host.isCatalogVisible, !host.isProcessingVisible,
              !host.isLayoutVisible, host.inspector?.selectedTab == .data else { return }
        state.selectedLayerIDs = [id]
    }
}

private struct InspectorHistoryView: View {
    let model: MapHistoryPresentation
    let document: MapDocument
    @State private var earlier: MapHistoryEntry?

    var body: some View {
        ScrollView {
            LazyVStack(alignment: .leading, spacing: 12) {
                StudioHeading("Document History", isTarget: true)
                Text("This open session · Up to \(MapHistoryPresentation.capacity) changes")
                    .font(.callout).foregroundStyle(.secondary)
                if model.rows.isEmpty {
                    Text("No changes recorded in this session.").foregroundStyle(.secondary)
                }
                ForEach(model.rows.reversed()) { row in
                    Divider()
                    VStack(alignment: .leading, spacing: 5) {
                        HStack {
                            Text(row.actor).fontWeight(.medium)
                            Text(row.action).foregroundStyle(.secondary)
                            Spacer()
                            Text("Rev. \(row.revision)").monospacedDigit().foregroundStyle(.secondary)
                        }.font(.caption)
                        Text(row.label).font(.body.weight(.medium))
                            .fixedSize(horizontal: false, vertical: true)
                        if row.targets.isEmpty { Text(row.scope).foregroundStyle(.secondary) }
                        ForEach(row.targets) { target in
                            if document.state.layers.contains(where: { $0.id == target.id }) {
                                let name = target.name
                                Button {
                                    document.inspectStudioSource(target.id)
                                } label: { Label(name, systemImage: "square.3.layers.3d") }
                                    .buttonStyle(.link)
                                    .accessibilityLabel("Inspect data for \(name)")
                            } else {
                                Text("\(target.name) · Layer unavailable").foregroundStyle(.secondary)
                            }
                            if !target.versionKnown {
                                Text("Source at this revision unavailable").font(.caption).foregroundStyle(.secondary)
                            } else if let source = target.source {
                                Text(source).font(.caption).foregroundStyle(.secondary)
                            }
                        }
                        if let operation = row.operationID {
                            let proposal = document.proposalModel
                            if row.proposalTargets != nil {
                                Button("Review applied changes", systemImage: "list.bullet.rectangle") {
                                    if proposal.hasAppliedCard, proposal.record?.operationID == operation {
                                        proposal.showCard()
                                    } else {
                                        earlier = row
                                    }
                                }.controlSize(.small)
                            }
                            Text(operation).font(.caption.monospaced()).foregroundStyle(.secondary)
                                .textSelection(.enabled)
                        }
                    }.accessibilityElement(children: .contain)
                }
            }.padding(12).frame(maxWidth: .infinity, alignment: .leading)
        }
        .modifier(StudioPanel())
        .sheet(item: $earlier) { entry in
            EarlierProposalSheet(entry: entry, document: document)
        }
    }
}

/// The brief is a view of this document's active planning record. Opening
/// this tab never loads another conversation or invokes a model.
private struct InspectorBriefView: View {
    let document: MapDocument
    let openAssistant: () -> Void

    var body: some View {
        let model = document.chatModel
        ScrollView {
            VStack(alignment: .leading, spacing: 12) {
                if let brief = model.mapBrief {
                    AgentMapBriefView(model: model, brief: brief, revision: document.state.revision, document: document)
                        .id(brief.conversationID)
                        .id(brief.originalEventID)
                } else if !model.supportsMapBrief {
                    StudioHeading("Map Brief", isTarget: true)
                    Text("Map planning isn’t available for this conversation.").foregroundStyle(.secondary)
                } else if model.busy || model.loadingHistory {
                    ProgressView(model.loadingHistory ? "Opening conversation…" : model.activity).controlSize(.small)
                } else {
                    StudioHeading("Map Brief", isTarget: true)
                    Text("No active brief for this conversation.")
                    Text("Describe who the map is for and what it should show. Choose Map brief in the assistant to plan without editing the map.")
                        .foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                }
                if let issue = model.unavailable, model.mapBrief != nil {
                    Label(issue, systemImage: "exclamationmark.triangle").font(.callout)
                } else if model.stage == .failed {
                    Label("The last request failed. Open Chat for details.", systemImage: "exclamationmark.triangle")
                        .font(.callout)
                }
                Divider()
                Button(action: openAssistant) {
                    Label("Open Assistant", systemImage: "text.bubble")
                }
                .help("Open this document’s conversation and draft")
            }.padding(12).frame(maxWidth: .infinity, alignment: .leading)
        }.modifier(StudioPanel())
    }
}
