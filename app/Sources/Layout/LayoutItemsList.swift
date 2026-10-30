// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import SwiftUI

/// The sidebar's Items on This Page (#847; board 19, the list under Pages):
/// the selected page's artwork, top of the stack first, each with its
/// kind's symbol and, for a map frame, its scale. Choosing a row selects
/// that item on the page (the document's selection, which the canvas
/// overlay draws and the inspector follows); ⌘-choosing adds or removes it.
@MainActor
struct LayoutItemsSection: View {
    @Bindable var model: LayoutWorkspaceModel

    var body: some View {
        let items = Array(model.pageItems.reversed())
        let selected = Set(model.selection.items.map(\.id))
        Section("Items on This Page") {
            if items.isEmpty {
                Text("No items").font(.callout).foregroundStyle(.secondary)
                    .selectionDisabled()
            }
            ForEach(items, id: \.id) { item in
                Button {
                    choose(item)
                } label: {
                    Label(Self.title(item, scale: scale(of: item)), systemImage: item.kind.symbol)
                        .foregroundStyle(selected.contains(item.id) ? Color.accentColor : .primary)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .selectionDisabled()
                .accessibilityLabel("\(item.name.isEmpty ? "Unnamed item" : item.name), \(item.kind.noun)")
                .accessibilityAddTraits(selected.contains(item.id) ? .isSelected : [])
                .help(item.isSelectable ? "Select \(item.name) on the page" : "Hidden or locked: selected here only")
            }
        }
    }

    /// A frame's row names its scale, as board 19 shows it: "Map 1 · 1 : 25 000".
    static func title(_ item: LayoutArtItem, scale: Double?) -> String {
        let name = item.name.isEmpty ? "Unnamed item" : item.name
        guard let scale else { return name }
        return "\(name) · \(LayoutFrameRecord.scaleText(scale))"
    }

    private func scale(of item: LayoutArtItem) -> Double? {
        item.kind == .frame ? model.frameRecord(item.id)?.scaleDenominator : nil
    }

    private func choose(_ item: LayoutArtItem) {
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
