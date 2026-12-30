// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import SwiftUI

/// Rendering a display preview does not certify inputs for a spatial analysis.
struct MapTerrainReadiness: View {
    let state: DocumentState
    private var terrain: [LayerSummary] { state.layers.filter { $0.kind == "terrain" } }

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            Label("Current map relief", systemImage: "mountain.2").fontWeight(.medium)
            if terrain.isEmpty {
                Text("No terrain layer. Add elevation data before preparing relief.")
            } else {
                ForEach(terrain, id: \.id) { layer in
                    if let status = state.terrainRenderStatus.first(where: { $0.layerId == layer.id }) {
                        Text("\(layer.name) · \(TerrainRenderStatusText.summary(status))")
                        if let reason = status.diagnostic { Text(reason).textSelection(.enabled) }
                    } else {
                        Text("\(layer.name) · \(layer.visible ? "No render status yet" : "Hidden")")
                    }
                }
            }
        }.font(.callout).foregroundStyle(.secondary)
    }
}
