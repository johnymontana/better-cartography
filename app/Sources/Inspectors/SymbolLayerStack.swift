// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import SwiftUI

/// The selected rule's symbol layers, drawn bottom to top and listed top
/// first. Rows drag to reorder; "+" adds a Fill, Stroke, Marker or Label
/// with the engine's defaults on top; "−" or Delete removes the selected one.
struct SymbolLayerStack: View {
    @Binding var layers: [SymbolLayerSpec]
    @Binding var selection: Int?
    /// A new symbol layer of a kind, from the engine.
    let newLayer: (SymbolLayerKind) -> SymbolLayerSpec?

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            HStack {
                StudioHeading("Symbol layers")
                Spacer()
                StudioOrderButtons(noun: "Pass", count: layers.count, selection: selection, move: move)
            }
            List(selection: $selection) {
                ForEach(Array(layers.indices.reversed()), id: \.self) { index in
                    HStack(spacing: 6) {
                        SymbolPreview(layers: [layers[index]])
                        Text(layers[index].title)
                        Spacer(minLength: 4)
                        if case let .stroke(stroke) = layers[index] {
                            if stroke.dash?.isEmpty == false {
                                Image(systemName: "line.dashed").accessibilityLabel("Dashed stroke")
                            }
                            Text(stroke.width.constantValue.map { SQLLiteral.number($0) + " pt" } ?? "ƒ")
                                .font(.caption.monospacedDigit()).foregroundStyle(.secondary)
                        }
                    }
                    .tag(index)
                    .contextMenu { orderActions(index) }
                    .accessibilityActions { orderActions(index) }
                }
                .onMove(perform: move)
                .onDelete { rows in
                    // List rows to stack indexes, the highest first.
                    let indexes = rows.map { layers.count - 1 - $0 }.sorted(by: >)
                    for index in indexes { remove(index) }
                }
            }
            .listStyle(.bordered(alternatesRowBackgrounds: false))
            .frame(height: StyleListMetrics.height(rows: layers.count))
            .overlay {
                if layers.isEmpty {
                    Text("No symbol layers: the rule draws nothing")
                        .font(.callout)
                        .foregroundStyle(.secondary)
                }
            }
            StyleListButtons(
                add: {
                    Menu {
                        ForEach(SymbolLayerKind.all, id: \.self) { kind in
                            Button(kind.title) { add(kind) }
                        }
                    } label: {
                        Image(systemName: "plus")
                    }
                    .menuIndicator(.hidden)
                    .fixedSize()
                    .help("Add a symbol layer on top")
                },
                remove: { if let index = selection { remove(index) } },
                canRemove: selection != nil,
                removeHelp: "Remove the selected symbol layer")
        }
    }

    private func add(_ kind: SymbolLayerKind) {
        guard let layer = newLayer(kind) else { return }
        layers.append(layer)
        selection = layers.count - 1
    }

    private func remove(_ index: Int) {
        guard layers.indices.contains(index) else { return }
        layers.remove(at: index)
        selection = layers.isEmpty ? nil : max(0, index - 1)
    }

    @ViewBuilder private func orderActions(_ index: Int) -> some View {
        let row = layers.count - 1 - index
        if row > 0 {
            Button("Move Forward") { move(from: IndexSet(integer: row), to: row - 1) }
        }
        if row + 1 < layers.count {
            Button("Move Backward") { move(from: IndexSet(integer: row), to: row + 2) }
        }
    }

    /// `offsets` and `destination` are list positions (the stack reversed);
    /// the selection follows a moved layer.
    private func move(from offsets: IndexSet, to destination: Int) {
        let count = layers.count
        guard offsets.allSatisfy(layers.indices.contains), (0...count).contains(destination) else { return }
        let selectedRow = selection.map { count - 1 - $0 }
        var order = Array(0..<count)
        order.move(fromOffsets: offsets, toOffset: destination)
        let shown = Array(layers.reversed())
        let moved = Array(order.map { shown[$0] }.reversed())
        guard moved != layers else { return }
        layers = moved
        if let row = selectedRow, let newRow = order.firstIndex(of: row) {
            selection = count - 1 - newRow
        }
    }
}

extension SymbolLayerKind {
    static let all: [SymbolLayerKind] = [.fill, .hatch, .pattern, .knockout, .stroke, .marker, .label]

    var title: String {
        switch self {
        case .knockout: "Knockout"
        case .fill: "Fill"
        case .hatch: "Hatch"
        case .pattern: "Pattern"
        case .stroke: "Stroke"
        case .marker: "Marker"
        case .label: "Label"
        }
    }
}

extension SymbolLayerSpec {
    var kind: SymbolLayerKind {
        switch self {
        case .knockout: .knockout
        case .fill: .fill
        case .hatch: .hatch
        case .pattern: .pattern
        case .stroke: .stroke
        // An SVG marker is a marker; the "+" menu does not add one yet.
        case .marker, .svgMarker: .marker
        case .label: .label
        }
    }

    var title: String {
        if case .svgMarker = self { "SVG Marker" } else { kind.title }
    }

    /// The colour a list row shows for the layer: a fill's, a stroke's, a
    /// marker's fill; `nil` for a label, which a swatch would misdescribe.
    var previewColor: ColorValue? {
        switch self {
        case let .fill(color, _): color
        case let .hatch(color, _, _, _, _, _): color
        case .pattern, .knockout: nil
        case let .stroke(stroke): stroke.color
        case let .marker(_, _, fill, _, _, _, _, _): fill
        case let .svgMarker(_, _, _, _, fill, _, _, _): fill
        case .label: nil
        }
    }
}

extension ColorValue {
    var constantValue: StyleColor? {
        if case let .constant(c) = self { c } else { nil }
    }
}

extension NumberValue {
    var constantValue: Double? {
        if case let .constant(v) = self { v } else { nil }
    }
}

extension TextValue {
    var constantValue: String? {
        if case let .constant(s) = self { s } else { nil }
    }
}
