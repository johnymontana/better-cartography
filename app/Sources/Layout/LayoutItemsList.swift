// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import SwiftUI

/// The sidebar's Items on This Page (#847; board 18, the list under Pages;
/// a tree since #855): the selected page's artwork, top of each stack
/// first, groups disclosing their children, each row with its kind's
/// symbol, a lock and an eye, and for a map frame its scale. Choosing a row
/// selects that item on the page (⌘ adds or removes it); a row drags onto
/// another to restack it or into a group; the context menu groups,
/// ungroups, locks, hides, renames and isolates. Every edit is one engine
/// call and one undo step (`LayoutWorkspaceModel+Groups`).
@MainActor
struct LayoutItemsSection: View {
    @Bindable var model: LayoutWorkspaceModel
    @State private var renamingID: String?

    var body: some View {
        let nodes = LayoutItemNode.tree(model.pageItems)
        Section("Items on This Page") {
            if let group = model.isolatedGroup {
                HStack {
                    Label("Isolated: \(group.name)", systemImage: "scope").font(.callout)
                    Spacer()
                    Button("Exit") { model.exitIsolation() }
                        .buttonStyle(.borderless)
                        .help("Leave the group (Escape on the page)")
                }
                .selectionDisabled()
            }
            if nodes.isEmpty {
                Text("No items").font(.callout).foregroundStyle(.secondary)
                    .selectionDisabled()
            }
            ForEach(nodes) { node in
                LayoutItemBranch(model: model, node: node, renamingID: $renamingID)
            }
        }
    }

    /// A frame's row names its scale, as board 19 shows it: "Map 1 · 1 : 25 000".
    static func title(_ item: LayoutArtItem, scale: Double?) -> String {
        let name = item.name.isEmpty ? "Unnamed item" : item.name
        guard let scale else { return name }
        return "\(name) · \(LayoutFrameRecord.scaleText(scale))"
    }

}

@MainActor
private struct LayoutItemBranch: View {
    @Bindable var model: LayoutWorkspaceModel
    let node: LayoutItemNode
    @Binding var renamingID: String?

    var body: some View {
        if let children = node.children {
            DisclosureGroup(isExpanded: Binding(get: { model.expandedItemGroups.contains(node.id) }, set: { open in
                if open { model.expandedItemGroups.insert(node.id) } else { model.expandedItemGroups.remove(node.id) }
            })) {
                ForEach(children) { child in LayoutItemBranch(model: model, node: child, renamingID: $renamingID) }
            } label: { row }
            .id(node.id)
        } else {
            row.id(node.id)
        }
    }

    private var row: some View {
        LayoutItemRow(model: model, node: node, isRenaming: renamingID == node.id, endRename: { renamingID = nil })
            .contextMenu { menu(node) }
            .selectionDisabled()
    }

    /// The row's item, or the selection when the row is part of it.
    private func targets(_ node: LayoutItemNode) -> [String] {
        let ids = model.selection.items.map(\.id)
        return ids.contains(node.id) ? ids : [node.id]
    }

    @ViewBuilder private func menu(_ node: LayoutItemNode) -> some View {
        let item = node.item
        Button("Transform and Align…") {
            guard model.canOpenPrecision else { return }
            model.selectItems(targets(node))
            model.presentArtworkDialog(forSelection: true)
        }
        .disabled(!model.canOpenPrecision)
        Button("Group") { model.group(targets(node)) }.disabled(!model.canOpenPrecision)
        if item.kind == .group {
            Button("Ungroup") {
                guard model.canOpenPrecision else { return }
                model.selectItems([item.id])
                model.ungroupSelection()
            }
            .disabled(!model.canOpenPrecision)
            Button("Isolate Group") { model.isolate(item.id) }
        }
        Divider()
        Button(item.locked ? "Unlock" : "Lock") { model.setLocked(item, !item.locked) }
            .disabled(node.inLockedGroup)
        Button(item.visible ? "Hide" : "Show") { model.setVisible(item, !item.visible) }
        Button("Rename…") { renamingID = item.id }
    }
}

/// One row of the items tree, built from the engine's depth-first list.
struct LayoutItemNode: Identifiable, Sendable {
    let item: LayoutArtItem
    /// A group's children, top of the stack first; `nil` for other items,
    /// so they show no disclosure triangle.
    let children: [LayoutItemNode]?
    /// A group this item is in is locked, which locks the item too.
    let inLockedGroup: Bool

    var id: String { item.id }
    var isLocked: Bool { item.locked || inLockedGroup }

    /// The tree of `items` (`Engine.art_list`: depth first, each with its
    /// `parent_id`, siblings bottom first), each level top first.
    static func tree(_ items: [LayoutArtItem]) -> [LayoutItemNode] {
        var children: [String?: [LayoutArtItem]] = [:]
        for item in items { children[item.parentID, default: []].append(item) }
        func build(_ parent: String?, locked: Bool) -> [LayoutItemNode] {
            (children[parent] ?? []).reversed().map { item in
                LayoutItemNode(item: item,
                               children: item.kind == .group ? build(item.id, locked: locked || item.locked) : nil,
                               inLockedGroup: locked)
            }
        }
        return build(nil, locked: false)
    }
}

@MainActor
private struct LayoutItemRow: View {
    @Bindable var model: LayoutWorkspaceModel
    let node: LayoutItemNode
    let isRenaming: Bool
    let endRename: () -> Void
    @State private var draft = ""
    @State private var rowHeight: CGFloat = 22
    @State private var dropPlacement: DropPlacement?

    private var item: LayoutArtItem { node.item }

    var body: some View {
        let selected = model.selection.items.contains { $0.id == item.id }
        let name = item.name.isEmpty ? "Unnamed item" : item.name
        HStack(spacing: 6) {
            Image(systemName: item.kind.symbol).frame(width: 18).accessibilityHidden(true)
            if isRenaming {
                TextField("Item name", text: $draft)
                    .onAppear { draft = item.name }
                    .onSubmit { model.rename(item, to: draft); endRename() }
                    .onExitCommand(perform: endRename)
            } else {
                Text(LayoutItemsSection.title(item, scale: scale))
                    .fontWeight(item.kind == .group ? .semibold : .regular)
                    .foregroundStyle(selected ? Color.accentColor : (item.visible ? .primary : .secondary))
            }
            Spacer(minLength: 4)
            Button { model.setLocked(item, !item.locked) } label: {
                Image(systemName: node.isLocked ? "lock.fill" : "lock.open").font(.caption)
            }
            .buttonStyle(.borderless)
            .disabled(node.inLockedGroup)
            .accessibilityLabel(item.locked ? "Unlock \(name)" : "Lock \(name)")
            .help(node.inLockedGroup ? "In a locked group" : (item.locked ? "Unlock item" : "Lock item"))
            Button { model.setVisible(item, !item.visible) } label: {
                Image(systemName: item.visible ? "eye" : "eye.slash")
            }
            .buttonStyle(.borderless)
            .accessibilityLabel(item.visible ? "Hide \(name)" : "Show \(name)")
            .help(item.visible ? "Hide item" : "Show item")
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .contentShape(Rectangle())
        .onTapGesture { choose() }
        .onGeometryChange(for: CGFloat.self) { $0.size.height } action: { rowHeight = $0 }
        .onDrag { NSItemProvider(object: item.id as NSString) }
        .onDrop(of: [.plainText], delegate: LayerDropDelegate(
            isGroup: item.kind == .group, rowHeight: rowHeight, placement: $dropPlacement,
            drop: { [model, id = item.id] dragged, placement in _ = model.dropItem(dragged, on: id, placement: placement) }))
        .overlay { dropIndicator }
        .accessibilityElement(children: .contain)
        .accessibilityLabel("\(name), \(item.kind.noun)")
        .accessibilityValue([item.visible ? "Visible" : "Hidden", node.isLocked ? "Locked" : "Unlocked"]
            .joined(separator: ", "))
        .accessibilityAddTraits(selected ? .isSelected : [])
        .accessibilityAction(named: "Select") { choose() }
    }

    private var scale: Double? {
        item.kind == .frame ? model.frameRecord(item.id)?.scaleDenominator : nil
    }

    @ViewBuilder private var dropIndicator: some View {
        switch dropPlacement {
        case .before: VStack { Rectangle().fill(.tint).frame(height: 2); Spacer() }.allowsHitTesting(false)
        case .after: VStack { Spacer(); Rectangle().fill(.tint).frame(height: 2) }.allowsHitTesting(false)
        case .into: RoundedRectangle(cornerRadius: 4).stroke(.tint, lineWidth: 2).allowsHitTesting(false)
        case nil: EmptyView()
        }
    }

    private func choose() {
        let extend = NSEvent.modifierFlags.contains(.command)
        var ids = model.selection.items.map(\.id)
        if extend {
            if let at = ids.firstIndex(of: item.id) { ids.remove(at: at) } else { ids.append(item.id) }
        } else {
            ids = [item.id]
        }
        model.selectItems(ids)
    }
}
