// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import SwiftUI

struct TerrainSummaryView: View {
    let state: DocumentState
    let document: MapDocument
    @State private var summary: TerrainSummarySpec?
    @State private var error: String?

    var body: some View {
        if let id = state.selectedLayerID,
           state.layers.contains(where: { $0.id == id && $0.kind == "terrain" }) {
            VStack(alignment: .leading, spacing: 8) {
                Divider()
                Text("Terrain").font(.headline)
                if let summary {
                    Text("\(summary.sourceCount) elevation source(s)")
                    if let resolution = summary.resolutionM { Text("\(resolution.formatted()) m cells") }
                    if let scale = summary.mapScaleDenominator { Text("Map scale 1 : \(scale.formatted())") }
                    if let status = state.terrainRenderStatus.first(where: { $0.layerId == id }) {
                        TerrainDiagnosticsView(messages: [TerrainRenderStatusText.summary(status)])
                            .foregroundStyle(.secondary)
                        if let diagnostic = status.diagnostic {
                            TerrainDiagnosticsView(messages: [diagnostic])
                                .foregroundStyle(.red)
                        }
                        TerrainDiagnosticsView(messages: status.fallbackReasons)
                            .foregroundStyle(.secondary)
                    }
                    TerrainDiagnosticsView(messages: summary.diagnostics)
                        .foregroundStyle(.secondary)
                }
                if let error {
                    TerrainDiagnosticsView(messages: [error])
                        .foregroundStyle(.red)
                }
                Button("Terrain Settings…") { document.showTerrainSettings(layerID: id) }
                Button("Generate Contours…") { document.showContourGeneration(layerID: id) }
                Button("Generate Class Polygons…") { document.showTerrainClassGeneration(layerID: id) }
                Divider()
                TerrainSourceSection(document: document, layerID: id)
            }
            .padding(12)
            .onChange(of: state.refreshGeneration, initial: true) {
                do { summary = try document.engine.terrainSummary(layerId: id); error = nil }
                catch { summary = nil; self.error = error.localizedDescription }
            }
            .id(id)
        }
    }
}
