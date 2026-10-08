// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import SwiftUI

struct LayerListView: View {
    @Bindable var state: DocumentState
    let document: MapDocument

    var body: some View {
        List(state.layers, id: \.id, selection: $state.selectedLayerID) { layer in
            HStack(spacing: 8) {
                Button {
                    toggle(layer)
                } label: {
                    Image(systemName: layer.visible ? "eye" : "eye.slash")
                        .foregroundStyle(layer.visible ? .primary : .tertiary)
                }
                .buttonStyle(.plain)
                Text(layer.name)
                    .foregroundStyle(layer.visible ? .primary : .secondary)
                Spacer()
                Text(layer.kind)
                    .font(.caption)
                    .foregroundStyle(.tertiary)
            }
            .padding(.leading, CGFloat(layer.depth) * 12)
        }
        .overlay {
            if state.layers.isEmpty {
                ContentUnavailableView(
                    "No Layers", systemImage: "square.3.layers.3d",
                    description: Text("Import data with File › Import Data… (⌘I)"))
            }
        }
        .navigationTitle("Layers")
    }

    private func toggle(_ layer: LayerSummary) {
        do {
            try document.engine.setLayerVisibility(id: layer.id, visible: !layer.visible)
            document.registerEngineUndo(actionName: layer.visible ? "Hide Layer" : "Show Layer")
            document.changed()
        } catch {
            document.presentError(error)
        }
    }
}
