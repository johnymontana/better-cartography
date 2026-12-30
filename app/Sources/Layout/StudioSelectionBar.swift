// Better Cartography — proprietary, see app/LICENSE.
import SwiftUI

/// The same page-space bounds drive the handles, the readout and numeric entry.
struct StudioArtworkScope {
    let items: [LayoutArtItem]
    let bounds: CGRect
    let unit: LayoutLengthUnit

    static func name(_ item: LayoutArtItem) -> String {
        item.name.isEmpty ? "Unnamed " + item.kind.noun : item.name
    }

    var names: [String] { items.map(Self.name) }

    var title: String {
        if items.count == 1, let name = names.first { return name }
        return "\(items.count) items"
    }

    var dimensions: String {
        "\(unit.format(bounds.width)) × \(unit.format(bounds.height)) \(unit.symbol)"
    }

    var position: String {
        "X \(unit.format(bounds.minX))  Y \(unit.format(bounds.minY)) \(unit.symbol)"
    }

    /// The engine skips motion-only patches for text following a path.
    /// Never present that partial result as a complete selection move.
    static func indirectRefusal(for items: [LayoutArtItem], on page: [LayoutArtItem]) -> String? {
        if let text = items.first(where: \.textFollowsPath) {
            return "\(name(text)) follows a path. Select the path instead of its text."
        }
        let groups = Set(items.filter { $0.kind == .group }.map(\.id))
        guard !groups.isEmpty else { return nil }
        let children = Dictionary(grouping: page, by: \.parentID)
        var queue = Array(groups)
        var visited = Set<String>()
        while let id = queue.popLast() {
            guard visited.insert(id).inserted else { continue }
            for member in children[id] ?? [] {
                if member.locked { return "Unlock \(name(member)) before moving its group." }
                if member.kind == .group { queue.append(member.id) }
            }
        }
        return nil
    }

    /// A direct selection of a child is fine, as is moving a group by itself.
    /// Do not describe a parent and child as two independently movable objects.
    static func refusal(for items: [LayoutArtItem], on page: [LayoutArtItem]) -> String? {
        if let reason = indirectRefusal(for: items, on: page) { return reason }
        let byID = Dictionary(page.map { ($0.id, $0) }, uniquingKeysWith: { first, _ in first })
        let selected = Set(items.map(\.id))
        for item in items {
            var current: LayoutArtItem? = item
            var seen: Set<String> = []
            while let node = current {
                guard seen.insert(node.id).inserted else { return "Check the group hierarchy before transforming." }
                if node.locked { return "Unlock \(name(node)) before transforming this selection." }
                if node.id != item.id && selected.contains(node.id) {
                    return "Select \(name(node)) or its contents separately."
                }
                current = node.parentID.flatMap { byID[$0] }
            }
        }
        return nil
    }
}

extension LayoutWorkspaceModel {
    var canOpenPrecision: Bool {
        canSwitchSheet && !document.isLocked && activeFrameContents == nil && crop == nil && artworkDialog == nil
    }

    var selectedArtworkScope: StudioArtworkScope? {
        let selected = selection
        guard let bounds = selected.bounds, selected.ids.count == selected.items.count else { return nil }
        return StudioArtworkScope(items: selected.items, bounds: drag?.preview ?? bounds, unit: unit)
    }

    @discardableResult
    func placeArtwork(_ dialog: LayoutArtworkDialog, edge: String, relativeTo: String, distribute: Bool) -> Bool {
        applyPrecisionEdit(["edge": edge, "to": relativeTo, "distribute": distribute], dialog: dialog, align: true,
                           name: distribute ? "Distribute Artwork" : "Align Artwork")
    }
}

struct StudioSelectionBar: View {
    @Bindable var model: LayoutWorkspaceModel
    let scope: StudioArtworkScope

    var body: some View {
        Button { model.presentArtworkDialog(forSelection: true) } label: {
            HStack(spacing: 6) {
                Image(systemName: "arrow.up.left.and.arrow.down.right")
                ViewThatFits(in: .horizontal) {
                    HStack(spacing: 10) {
                        Text(scope.title).fontWeight(.medium)
                        Text(scope.position).foregroundStyle(.secondary)
                        Text(scope.dimensions)
                    }.fixedSize()
                    Text(scope.title + " · " + scope.dimensions).fixedSize()
                    Text(scope.title).lineLimit(1).truncationMode(.middle)
                }
            }.monospacedDigit()
        }
        .disabled(!model.canOpenPrecision)
        .contextMenu {
            Button("Ask About Selection…") {
                guard model.selection.items.map(\.id) == scope.items.map(\.id) else { return }
                model.document.askInCurrentEditor()
            }
        }
        .accessibilityLabel("Transform and Align Selection")
        .accessibilityValue([scope.title, scope.position, scope.dimensions].joined(separator: ", "))
        .help(model.canOpenPrecision ? "Transform and Align Selection · \(scope.names.joined(separator: ", ")) · \(scope.position) · \(scope.dimensions)"
              : "Finish the active edit and unlock the document to transform artwork.")
    }
}
