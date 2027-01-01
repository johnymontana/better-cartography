// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import SwiftUI
import UniformTypeIdentifiers

/// The layer tree in the sidebar: groups disclose their children; rows drag
/// onto other rows to reorder (upper or lower edge: before or after the row)
/// or into a group (the middle of a group row); the context menu groups,
/// ungroups, renames inline (also on double-click), locks, protects from
/// the assistant (#508), sets opacity and blend mode and deletes; Edit › Delete and the Delete key delete the
/// selection while the list has focus. Every edit is one engine call,
/// mirrored into the undo manager, after which the document refreshes
/// `state` and the canvas redraws from its revision.
struct LayerListView: View {
    @Bindable var state: DocumentState
    let document: MapDocument

    /// The layer whose name is being edited in place.
    @State private var renamingID: String?
    @State private var query = ""
    @State private var retainedMatch: String?
    @FocusState private var searching: Bool
    @State private var missing: [String: LayerSourceNotice] = [:]
    @State private var lostRename = false
    @State private var feedTime = Int64(Date.now.timeIntervalSince1970)
    @State private var clockRevision = 0
    @Environment(\.inspectorPresentationContext) private var presentation

    let showScenes: (() -> Void)?

    init(state: DocumentState, document: MapDocument, initialRenameID: String? = nil, showScenes: (() -> Void)? = nil) {
        self.state = state; self.document = document
        self.showScenes = showScenes
        _renamingID = State(initialValue: initialRenameID)
    }

    var body: some View {
        let schedule = LayerFeedSchedule(
            cutoffs: Set(state.layers.compactMap { $0.source?.feedExpiresAt }).sorted(),
            clockRevision: clockRevision)
        let filtering = !query.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
        let nodes = LayerNode.matching(LayerNode.tree(state.layers), query: query, keeping: renamingID ?? retainedMatch)
        let shown = LayerNode.actionableIDs(nodes)
        let rows = filtering ? nodes.flatMap(\.flattened).map { node in
            LayerNode(layer: node.layer, children: nil, inLockedGroup: node.inLockedGroup,
                      inProtectedGroup: node.inProtectedGroup, contextOnly: node.contextOnly, hiddenParent: node.hiddenParent)
        } : nodes
        List(rows, children: \.children, selection: $state.selectedLayerIDs) { node in
            row(node)
                .padding(.leading, filtering ? CGFloat(min(3, node.layer.depth)) * 10 : 0)
                .selectionDisabled(node.contextOnly)
                .disabled(node.contextOnly)
        }
        .onKeyPress(keys: [.upArrow, .downArrow]) { key in
            guard key.modifiers.intersection([.shift, .command, .control, .option]) == .option, !searching,
                  renamingID == nil, state.selectedLayerIDs.count == 1,
                  let id = state.selectedLayerID, shown.contains(id) else { return .ignored }
            move(id, offset: key.key == .upArrow ? -1 : 1)
            return .handled
        }
        // Edit › Delete and the Delete key, while the list has focus.
        .onDeleteCommand {
            guard renamingID == nil, !searching else { return }
            guard state.selectedLayerIDs.isSubset(of: shown),
                  !state.selectedLayerIDs.contains(where: { state.isLocked($0) }) else { return }
            document.deleteLayers(state.selectedLayerIDs)
        }
        .contextMenu(forSelectionType: String.self) { ids in
            if ids.isSubset(of: shown) {
                menu(for: ids).disabled(renamingID != nil)
            } else {
                Text("Clear the filter to edit this group")
            }
        } primaryAction: { ids in
            // Double-click renames.
            if renamingID == nil, ids.count == 1, let id = ids.first, shown.contains(id), !state.isLocked(id) {
                renamingID = id
            }
        }
        .overlay {
            if state.layers.isEmpty {
                ContentUnavailableView(
                    "No Layers", systemImage: "square.3.layers.3d",
                    description: Text("Drop a local file on the map to review it, or use File › Import Data… (⌘I)."))
            }
            if nodes.isEmpty && !state.layers.isEmpty {
                ContentUnavailableView.search(text: query)
            }
        }
        .safeAreaInset(edge: .top, spacing: 0) {
            HStack(spacing: 5) {
                Image(systemName: "magnifyingglass").foregroundStyle(.secondary).accessibilityHidden(true)
                TextField("Filter layers", text: $query)
                    .textFieldStyle(.plain).focused($searching).accessibilityLabel("Filter layers")
                    .onExitCommand { query = ""; searching = false }
                if filtering {
                    Button("Clear filter", systemImage: "xmark.circle.fill") { query = "" }
                        .labelStyle(.iconOnly).buttonStyle(.plain).foregroundStyle(.secondary)
                        .help("Clear layer filter")
                }
                Button("Inspect Local Data…", systemImage: "folder.badge.plus") { document.inspectLocalData(nil) }
                    .buttonStyle(.borderless).labelStyle(.iconOnly)
                    .help("Inspect a local file before importing")
            }
            .padding(.horizontal, 8).frame(height: 26)
            .background(.quaternary.opacity(0.5), in: RoundedRectangle(cornerRadius: 7))
            .padding(.horizontal, 10).padding(.vertical, 6)
            .disabled(renamingID != nil)
            .onChange(of: query) { retainedMatch = nil }
        }
        .onChange(of: state.layers.map(\.id)) { _, ids in
            if let id = renamingID, !ids.contains(id) {
                renamingID = nil
                lostRename = true
            }
            if let id = retainedMatch, !ids.contains(id) { retainedMatch = nil }
        }
        .task(id: "\(state.refreshGeneration)-\(document.studioActivity.recent.first(where: \.offline)?.id ?? "")") {
            let result = await Task.detached(priority: .utility) { [engine = document.engine] in
                LayerNode.missingSources(engine)
            }.value
            if !Task.isCancelled { missing = result }
        }
        // Layers added from the catalog (#57), under the tree.
        .safeAreaInset(edge: .bottom, spacing: 0) {
            VStack(spacing: 0) {
                if lostRename {
                    HStack {
                        Text("The layer being renamed was removed.").font(.caption)
                        Button("Dismiss", systemImage: "xmark") { lostRename = false }
                            .labelStyle(.iconOnly)
                    }.padding(8)
                }
                LayerSourcesList(state: state, document: document, visibleIDs: shown, asOf: feedTime)
                    .disabled(renamingID != nil)
                if let showScenes {
                    Divider()
                    Button("3D Scenes", systemImage: "cube", action: showScenes)
                        .buttonStyle(.borderless).disabled(renamingID != nil)
                        .frame(maxWidth: .infinity, alignment: .leading).padding(10)
                }
            }.background(.bar)
        }
        .onReceive(NotificationCenter.default.publisher(for: .NSSystemClockDidChange)) { _ in
            clockRevision &+= 1
        }
        .task(id: schedule) {
            await schedule.observe(update: { feedTime = $0 })
        }
        .modifier(StudioPanel())
        .navigationTitle("Layers")
        .id(presentation?.editorID)
        .onChange(of: presentation?.editorID) { _, _ in
            renamingID = nil; retainedMatch = nil; query = ""; lostRename = false
        }
    }

    private func row(_ node: LayerNode) -> some View {
        LayerRow(
            node: node, document: document, missing: missing[node.id], feedTime: feedTime,
            toggleProtection: { toggleProtection(node.id) },
            isSelected: state.selectedLayerIDs.contains(node.id),
            isRenaming: renamingID == node.id,
            outOfScale: outOfScaleHelp(node.id),
            toggleVisibility: { toggle(node.layer) },
            setLocked: { locked in
                document.performEngineEdit(locked ? "Lock Layer" : "Unlock Layer") { engine in
                    try engine.setLayerLocked(id: node.id, locked: locked)
                }
            },
            commitRename: { commitRename(node, $0) },
            drop: { [document] id, placement in
                document.dropLayer(id, on: node.id, placement: placement)
            })
    }

    private func toggleProtection(_ id: String) {
        guard renamingID == nil, let layer = state.layers.first(where: { $0.id == id }) else { return }
        let protect = !layer.assistantProtected
        document.performEngineEdit(protect ? "Protect Layer from Assistant" : "Allow Assistant Changes") { engine in
            try engine.setLayerAssistantProtected(id: id, protected: protect)
        }
    }

    private func move(_ id: String, offset: Int) {
        guard renamingID == nil, !state.isLocked(id),
              let target = LayerNode.neighbor(of: id, in: state.layers, offset: offset) else { return }
        document.dropLayer(id, on: target, placement: offset < 0 ? .before : .after)
    }

    // MARK: - Scale ranges

    /// For a layer the current view leaves out by scale range (its own or a
    /// group's), a help tag naming the range; `nil` when it is in range.
    private func outOfScaleHelp(_ id: String) -> String? {
        guard let causeID = state.hiddenByScale[id],
              let cause = state.layers.first(where: { $0.id == causeID })
        else { return nil }
        let range = Self.scaleRangeText(min: cause.minScale, max: cause.maxScale)
        let scale = state.scaleDenominator
        let now = scale.isFinite ? "; now 1 : \(Self.scaleText(scale))" : ""
        if causeID == id {
            return "Hidden at this scale (\(range)\(now))"
        }
        return "Hidden at this scale by the group “\(cause.name)” (\(range)\(now))"
    }

    /// `shown between 1 : 250,000 and 1 : 5,000,000`, or the one end there is.
    private static func scaleRangeText(min: Double?, max: Double?) -> String {
        switch (min, max) {
        case let (min?, max?):
            "shown between 1 : \(scaleText(min)) and 1 : \(scaleText(max))"
        case let (min?, nil):
            "shown zoomed out to 1 : \(scaleText(min)) or beyond"
        case let (nil, max?):
            "shown zoomed in to 1 : \(scaleText(max)) or closer"
        case (nil, nil):
            "no scale range"
        }
    }

    private static func scaleText(_ denominator: Double) -> String {
        denominator.formatted(.number.precision(.fractionLength(0)))
    }

    // MARK: - Context menu

    /// The menu for the right-clicked row, or for the selection when the
    /// click was on a selected row.
    @ViewBuilder
    private func menu(for ids: Set<String>) -> some View {
        // In drawing order, which grouping keeps.
        let targets = state.layers.filter { ids.contains($0.id) }
        let anyLocked = targets.contains { state.isLocked($0.id) }
        if targets.count == 1, let layer = targets.first {
            Button("Move Layer Up") { move(layer.id, offset: -1) }
                .keyboardShortcut(.upArrow, modifiers: .option)
                .disabled(anyLocked || LayerNode.neighbor(of: layer.id, in: state.layers, offset: -1) == nil)
            Button("Move Layer Down") { move(layer.id, offset: 1) }
                .keyboardShortcut(.downArrow, modifiers: .option)
                .disabled(anyLocked || LayerNode.neighbor(of: layer.id, in: state.layers, offset: 1) == nil)
            Button("Rename") { renamingID = layer.id }
                .disabled(anyLocked)
            if (layer.kind == "vector" || layer.kind == "raster"), LayoutWorkspacePreference.isEnabled() {
                Button("Freeze to Artwork…") { document.showFreezeArtwork(layer) }
                    .disabled(document.isLocked)
                    .help("Review an editable copy of this layer in a map frame")
            }
        }
        if !targets.isEmpty {
            if state.selectedLayerIDs == ids {
                Button("Ask About Selection…") {
                    guard state.selectedLayerIDs == ids else { return }
                    document.askInCurrentEditor()
                }
            }
            Button(targets.count > 1 ? "Group \(targets.count) Layers" : "Group") { group(targets) }
                .disabled(anyLocked)
        }
        if targets.count == 1, let layer = targets.first, layer.kind == "group" {
            Button("Ungroup") {
                document.performEngineEdit("Ungroup Layers") { engine in
                    try engine.ungroupLayer(id: layer.id)
                    return true
                }
            }
            .disabled(anyLocked)
        }
        if !targets.isEmpty {
            Divider()
            let lock = !targets.allSatisfy(\.locked)
            Button(lock ? "Lock" : "Unlock") {
                for layer in targets where layer.locked != lock {
                    document.performEngineEdit(lock ? "Lock Layer" : "Unlock Layer") { engine in
                        try engine.setLayerLocked(id: layer.id, locked: lock)
                    }
                }
            }
            // A permission, not an edit: available on locked layers too.
            let protect = !targets.allSatisfy(\.assistantProtected)
            Button(protect ? "Protect from Assistant" : "Allow Assistant Changes") {
                for layer in targets where layer.assistantProtected != protect {
                    document.performEngineEdit(protect ? "Protect Layer from Assistant" : "Allow Assistant Changes") { engine in
                        try engine.setLayerAssistantProtected(id: layer.id, protected: protect)
                    }
                }
            }
            .help(protect ? "The assistant asks before changing this layer; your own edits are unaffected"
                          : "Let the assistant change this layer without asking")
        }
        if targets.count == 1, let layer = targets.first {
            Menu("Opacity") {
                Picker("Opacity", selection: opacityBinding(layer)) {
                    ForEach([100, 75, 50, 25], id: \.self) { percent in
                        Text("\(percent) %").tag(Float(percent) / 100)
                    }
                }
                .pickerStyle(.inline)
                .labelsHidden()
            }
            .disabled(anyLocked)
            Menu("Blend Mode") {
                Picker("Blend Mode", selection: blendBinding(layer)) {
                    ForEach(BlendModes.all, id: \.self) { name in
                        Text(BlendModes.title(name)).tag(name)
                    }
                }
                .pickerStyle(.inline)
                .labelsHidden()
            }
            .disabled(anyLocked)
        }
        if targets.count == 1, let layer = targets.first, layer.kind == "vector",
           let overrides = try? document.engine.labelOverrides(layerId: layer.id), !overrides.isEmpty {
            Divider()
            Button("Reset All Labels…") { document.resetAllLabels(layerID: layer.id) }
                .disabled(anyLocked)
                .help("Restore automatic placement and text, including hidden labels")
        }
        if !targets.isEmpty {
            Divider()
            Button(targets.count > 1 ? "Delete \(targets.count) Layers" : "Delete") {
                document.deleteLayers(ids)
            }
            .disabled(anyLocked)
        }
    }

    private func opacityBinding(_ layer: LayerSummary) -> Binding<Float> {
        Binding(get: { layer.opacity }, set: { opacity in
            document.performEngineEdit("Change Opacity") { engine in
                try engine.setLayerOpacity(id: layer.id, opacity: opacity)
            }
        })
    }

    private func blendBinding(_ layer: LayerSummary) -> Binding<String> {
        Binding(get: { layer.blend }, set: { blend in
            document.performEngineEdit("Change Blend Mode") { engine in
                try engine.setLayerBlend(id: layer.id, blend: blend)
            }
        })
    }

    // MARK: - Edits

    private func toggle(_ layer: LayerSummary) {
        do {
            let admission = try document.beginNativeEngineEdit()
            defer { admission.finish() }
            try document.engine.setLayerVisibility(id: layer.id, visible: !layer.visible)
            document.registerEngineUndo(actionName: layer.visible ? "Hide Layer" : "Show Layer")
            document.changed()
        } catch {
            document.presentError(error)
        }
    }

    /// Group `layers` (in drawing order) and start renaming the new group.
    private func group(_ layers: [LayerSummary]) {
        var created: LayerSummary?
        document.performEngineEdit("Group Layers") { engine in
            created = try engine.groupLayers(ids: layers.map(\.id), name: "Group")
            return true
        }
        if let created {
            state.selectedLayerIDs = [created.id]
            renamingID = created.id
        }
    }

    /// End an inline rename: `name` is the edited text, `nil` to cancel.
    /// Explicit acceptance uses the existing rename command; shell dismissal retains it.
    private func commitRename(_ node: LayerNode, _ name: String?) -> Bool {
        guard renamingID == node.id else { return false }
        guard let name else { renamingID = nil; return true }
        guard !name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty,
              let current = state.layers.first(where: { $0.id == node.id }),
              !state.isLocked(node.id) else { return false }
        if current.name != name {
            guard document.performEngineEdit("Rename Layer", { engine in
                try engine.renameLayer(id: node.id, name: name)
            }) else { return false }
        }
        if !query.isEmpty { retainedMatch = node.id }
        renamingID = nil
        return true
    }
}

/// An offline archive gap does not mean the map cannot draw. Inspect only
/// absolute linked paths the engine lists, never contact service locations.
struct LayerSourceNotice: Sendable {
    let text: String
    let unavailable: Bool

    init?(_ row: CatalogLayerOfflineReadiness,
          readable: (String) -> Bool = { FileManager.default.isReadableFile(atPath: $0) }) {
        if row.linkedFiles.contains(where: { $0.hasPrefix("/") && !$0.hasPrefix("//") && !readable($0) }) {
            text = "Linked file missing or unreadable"
            unavailable = true
            return
        }
        let gaps: [CatalogOfflineGap]
        switch row.sourcePinning {
        case .partial(_, _, let values), .notPinned(_, _, let values): gaps = values
        default: return nil
        }
        guard let issue = gaps.first(where: { $0.code == "missing_in_package" }) else { return nil }
        text = "Offline copy · " + issue.reason
        unavailable = false
    }
}

/// One row of the sidebar tree, built from the engine's flat layer list.
struct LayerNode: Identifiable, Sendable {
    let layer: LayerSummary
    /// A group's children (empty for an empty group); `nil` for other
    /// layers, so they show no disclosure triangle.
    let children: [LayerNode]?
    /// A group this layer is in is locked, which locks the layer too.
    let inLockedGroup: Bool
    /// A group this layer is in is protected from the assistant, which
    /// protects the layer too (#508).
    var inProtectedGroup: Bool = false
    /// An ancestor included only to explain a hit cannot act on hidden children.
    var contextOnly = false
    var hiddenParent: String? = nil

    var id: String { layer.id }
    var isGroup: Bool { layer.kind == "group" }
    /// The engine refuses edits other than visibility and unlocking.
    var isLocked: Bool { layer.locked || inLockedGroup }
    /// The assistant asks before changing it; the user's edits are unaffected.
    var isAssistantProtected: Bool { layer.assistantProtected || inProtectedGroup }

    var flattened: [LayerNode] { [self] + (children ?? []).flatMap(\.flattened) }

    static func actionableIDs(_ nodes: [LayerNode]) -> Set<String> {
        Set(nodes.flatMap(\.flattened).filter { !$0.contextOnly }.map(\.id))
    }

    static func matching(_ nodes: [LayerNode], query: String, keeping: String? = nil) -> [LayerNode] {
        let term = query.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !term.isEmpty else { return nodes }
        return nodes.compactMap { node in
            if node.id == keeping { return node }
            let source = node.layer.source
            if [node.layer.name, source?.datasetId, source?.providerName, source?.providerId]
                .compactMap({ $0 }).contains(where: { $0.localizedStandardContains(term) }) { return node }
            let matches = matching(node.children ?? [], query: term, keeping: keeping)
            guard !matches.isEmpty else { return nil }
            return LayerNode(layer: node.layer, children: node.isGroup ? matches : nil,
                             inLockedGroup: node.inLockedGroup, inProtectedGroup: node.inProtectedGroup,
                             contextOnly: true, hiddenParent: node.hiddenParent)
        }
    }

    static func neighbor(of id: String, in layers: [LayerSummary], offset: Int) -> String? {
        guard offset == 1 || offset == -1, let layer = layers.first(where: { $0.id == id }),
              !layer.locked else { return nil }
        let siblings = layers.filter { $0.parentId == layer.parentId }
        guard let index = siblings.firstIndex(where: { $0.id == id }),
              siblings.indices.contains(index + offset) else { return nil }
        return siblings[index + offset].id
    }

    static func missingSources(_ engine: Engine) -> [String: LayerSourceNotice] {
        guard let text = try? engine.catalogOfflineReadiness(layerId: nil),
              let report = try? CatalogJSON.decode(CatalogOfflineReport.self, from: text) else { return [:] }
        var messages: [String: LayerSourceNotice] = [:]
        for row in report.layers { messages[row.layerId] = LayerSourceNotice(row) }
        return messages
    }

    /// The tree of `layers`, which the engine lists depth first with each
    /// layer's `parentId`, siblings in drawing order.
    static func tree(_ layers: [LayerSummary]) -> [LayerNode] {
        var children: [String?: [LayerSummary]] = [:]
        for layer in layers {
            children[layer.parentId, default: []].append(layer)
        }
        func build(_ parent: String?, locked: Bool, protected: Bool, hidden: String? = nil) -> [LayerNode] {
            (children[parent] ?? []).map { layer in
                LayerNode(
                    layer: layer,
                    children: layer.kind == "group"
                        ? build(layer.id, locked: locked || layer.locked,
                                protected: protected || layer.assistantProtected,
                                hidden: hidden ?? (layer.visible ? nil : layer.name))
                        : nil,
                    inLockedGroup: locked,
                    inProtectedGroup: protected, hiddenParent: hidden)
            }
        }
        return build(nil, locked: false, protected: false)
    }
}

/// Where a dragged layer goes relative to the row it is dropped on.
enum DropPlacement: Sendable {
    case before, into, after
}

private struct LayerRow: View {
    let node: LayerNode
    let document: MapDocument
    let missing: LayerSourceNotice?
    let feedTime: Int64
    let toggleProtection: () -> Void
    @State private var symbols: [SymbolLayerSpec] = []
    let isSelected: Bool
    let isRenaming: Bool
    /// The help tag of a row whose layer the current view leaves out by
    /// scale range, which dims it; `nil` when the layer is in range.
    let outOfScale: String?
    let toggleVisibility: () -> Void
    let setLocked: @MainActor @Sendable (Bool) -> Void
    /// The edited name, or `nil` when the rename was cancelled.
    let commitRename: (String?) -> Bool
    /// Move the layer with this id to where it was dropped on this row.
    let drop: @MainActor @Sendable (String, DropPlacement) -> Void

    @State private var rowHeight: CGFloat = 22
    @State private var dropPlacement: DropPlacement?

    private var layer: LayerSummary { node.layer }

    var body: some View {
        VStack(spacing: 2) {
            if isRenaming {
                CommitTextField(title: "Layer name", text: node.layer.name,
                                validate: { !$0.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty },
                                onDismiss: { _ = commitRename(nil) }) { name in
                    commitRename(name)
                }
            } else {
                let visibilityReason = outOfScale ?? (layer.visible ? node.hiddenParent.map { "Hidden by " + $0 } : "Hidden")
                let detail = node.contextOnly ? "Group · clear filter to edit" :
                    (missing?.unavailable == true ? missing?.text : nil) ?? visibilityReason ?? missing?.text
                let source = layer.source.map { LayerSourcesList.subtitle($0, at: feedTime) }
                CartoLayerRow(title: layer.name, subtitle: detail ?? source ?? layer.kind.capitalized,
                    systemImage: layer.kind == "terrain" ? "mountain.2" : "map",
                    isVisible: Binding(get: { layer.visible }, set: { _ in toggleVisibility() }),
                    isLocked: Binding(get: { node.isLocked }, set: { setLocked($0) }),
                    isSelected: isSelected, isMissing: missing?.unavailable == true, isGroup: node.isGroup, lockingEnabled: !node.inLockedGroup,
                    isAssistantProtected: node.isAssistantProtected, preview: symbols,
                    inheritedProtection: node.inProtectedGroup, toggleProtection: toggleProtection)
                    .modifier(OutOfScale(help: outOfScale))
            }
            if layer.opacity < 1 || layer.blend != "normal" || layer.minScale != nil || layer.maxScale != nil
                || layer.source != nil {
                HStack { Spacer(); badges }.font(.caption)
            }
        }
        .contentShape(Rectangle())
        .task(id: document.state.revision) {
            guard layer.kind == "vector" else { symbols = []; return }
            let result = await Task.detached(priority: .utility) { [engine = document.engine, id = layer.id] in
                try? engine.styleRules(layerId: id).rules.first?.layers
            }.value
            if !Task.isCancelled { symbols = result ?? [] }
        }
        .onGeometryChange(for: CGFloat.self) { $0.size.height } action: { rowHeight = $0 }
        .onDrag { NSItemProvider(object: layer.id as NSString) }
        .onDrop(of: [.plainText], delegate: LayerDropDelegate(
            isGroup: node.isGroup, rowHeight: rowHeight, placement: $dropPlacement, drop: drop))
        .overlay { dropIndicator }
    }

    /// Catalog source, opacity, blend mode, scale range and lock, where not
    /// the defaults.
    @ViewBuilder
    private var badges: some View {
        if let source = layer.source {
            Image(systemName: "arrow.down.circle")
                .foregroundStyle(.secondary)
                .help("Added from the catalog: \(source.datasetId) \(source.releaseId)")
                .accessibilityLabel("Added from the catalog: \(source.datasetId) \(source.releaseId)")
        }
        if layer.opacity < 1 {
            Text("\(Int((layer.opacity * 100).rounded())) %")
                .font(.caption)
                .monospacedDigit()
                .foregroundStyle(.secondary)
        }
        if layer.blend != "normal" {
            Image(systemName: "circle.lefthalf.filled")
                .foregroundStyle(.secondary)
                .help("Blend mode: \(BlendModes.title(layer.blend))")
        }
        if layer.minScale != nil || layer.maxScale != nil {
            Image(systemName: "magnifyingglass")
                .foregroundStyle(.secondary)
                .help("Drawn only within a scale range")
        }
        if node.isLocked {
            Image(systemName: "lock.fill")
                .foregroundStyle(layer.locked ? .secondary : .tertiary)
                .help(layer.locked ? "Locked" : "In a locked group")
        }
        Text(layer.kind)
            .font(.caption)
            .foregroundStyle(.tertiary)
    }

    @ViewBuilder
    private var dropIndicator: some View {
        switch dropPlacement {
        case .before:
            VStack { Rectangle().fill(.tint).frame(height: 2); Spacer() }
                .allowsHitTesting(false)
        case .after:
            VStack { Spacer(); Rectangle().fill(.tint).frame(height: 2) }
                .allowsHitTesting(false)
        case .into:
            RoundedRectangle(cornerRadius: 4).stroke(.tint, lineWidth: 2)
                .allowsHitTesting(false)
        case nil:
            EmptyView()
        }
    }
}

/// Dims a row's name and badges, and gives them the help tag naming the
/// range, while the current view leaves the layer out by scale range. The
/// eye is not dimmed: it shows only the user's visibility switch.
private struct OutOfScale: ViewModifier {
    let help: String?

    func body(content: Content) -> some View {
        if let help {
            content.opacity(0.45).help(help)
        } else {
            content
        }
    }
}

/// Tracks where over a row a layer is dragged, for the indicator, and on
/// drop reads the dragged layer's id from the drag and hands it on. Text
/// from elsewhere is ignored: `MapDocument.dropLayer` only moves ids of
/// layers in the document.
struct LayerDropDelegate: DropDelegate {
    let isGroup: Bool
    let rowHeight: CGFloat
    @Binding var placement: DropPlacement?
    let drop: @MainActor @Sendable (String, DropPlacement) -> Void

    /// Upper or lower edge: before or after the row; the middle of a group
    /// row: into the group.
    private func placement(at location: CGPoint) -> DropPlacement {
        let y = location.y / max(rowHeight, 1)
        if isGroup {
            return y < 0.25 ? .before : (y > 0.75 ? .after : .into)
        }
        return y < 0.5 ? .before : .after
    }

    func validateDrop(info: DropInfo) -> Bool {
        info.hasItemsConforming(to: [.plainText])
    }

    func dropEntered(info: DropInfo) {
        placement = placement(at: info.location)
    }

    func dropUpdated(info: DropInfo) -> DropProposal? {
        placement = placement(at: info.location)
        return DropProposal(operation: .move)
    }

    func dropExited(info: DropInfo) {
        placement = nil
    }

    func performDrop(info: DropInfo) -> Bool {
        let dropped = placement(at: info.location)
        placement = nil
        guard let provider = info.itemProviders(for: [.plainText]).first else { return false }
        let drop = self.drop
        _ = provider.loadObject(ofClass: NSString.self) { object, _ in
            guard let id = (object as? NSString).map(String.init) else { return }
            Task { @MainActor in drop(id, dropped) }
        }
        return true
    }
}

extension MapDocument {
    /// Delete the layers `ids` (a group with what is in it) as one undo
    /// step, “Delete Layer” or “Delete N Layers”, N counting the layers
    /// not inside another one being deleted. Nothing is deleted when any of
    /// them is locked or in a locked group; the engine says which.
    func deleteLayers(_ ids: Set<String>) {
        let layers = state.layers
        let parents = Dictionary(layers.map { ($0.id, $0.parentId) }, uniquingKeysWith: { a, _ in a })
        let targets = layers.map(\.id).filter(ids.contains)
        guard !targets.isEmpty else { return }
        let outermost = targets.filter { id in
            var parent = parents[id] ?? nil
            while let current = parent {
                if ids.contains(current) { return false }
                parent = parents[current] ?? nil
            }
            return true
        }
        let actionName = outermost.count == 1 ? "Delete Layer" : "Delete \(outermost.count) Layers"
        performEngineEdit(actionName) { engine in
            try engine.removeLayers(ids: targets) > 0
        }
    }

    /// Move the layer `id` to where it was dropped on the row of `targetID`,
    /// as one undo step. Ignores ids that are not layers of this document and
    /// drops onto the layer itself or into it; the engine refuses locked
    /// layers and destinations, with a message.
    func dropLayer(_ id: String, on targetID: String, placement: DropPlacement) {
        let layers = state.layers
        guard let dragged = layers.first(where: { $0.id == id }),
              let target = layers.first(where: { $0.id == targetID })
        else { return }
        // Not onto the layer itself, nor anywhere inside it.
        var ancestor: String? = target.id
        while let current = ancestor {
            if current == id { return }
            ancestor = layers.first(where: { $0.id == current })?.parentId
        }
        let parent: String?
        var index: Int
        switch placement {
        case .into:
            parent = target.id
            // The end, drawn last; the engine clamps.
            index = layers.count(where: { $0.parentId == target.id })
        case .before, .after:
            parent = target.parentId
            let siblings = layers.filter { $0.parentId == parent }.map(\.id)
            index = (siblings.firstIndex(of: target.id) ?? 0) + (placement == .after ? 1 : 0)
            // The engine's index counts the new siblings without the layer.
            if dragged.parentId == parent, let from = siblings.firstIndex(of: id), from < index {
                index -= 1
            }
        }
        performEngineEdit("Move Layer") { engine in
            try engine.moveLayer(id: id, parentId: parent, index: UInt32(max(index, 0)))
        }
    }
}
