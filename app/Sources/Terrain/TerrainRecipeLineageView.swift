// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import SwiftUI

struct TerrainRecipeLineageView: View {
    let document: MapDocument
    let layer: LayerSummary
    @State private var vector: TerrainVectorLineage?
    @State private var surface: TerrainSurfaceOptions?
    @State private var error: String?

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            if let vector {
                Text("Generation recipe").font(.headline)
                LabeledContent("Operation", value: vector.contour ? "Contours" : "Terrain classes")
                LabeledContent("Elevation source", value: document.state.layers.first { $0.id == vector.sourceLayerId }?.name ?? vector.sourceLayerId)
                LabeledContent("Analysis grid", value: "\(vector.crs) · \(vector.resolutionM.formatted()) m")
                LabeledContent("Features", value: vector.featureCount.formatted())
                DisclosureGroup("Source and result fingerprints") {
                    Text(vector.fingerprint).textSelection(.enabled)
                    Text(vector.contentRevision).textSelection(.enabled)
                }
                Button("Open Recipe") {
                    controller?.showProcessing(vector.contour ? .contours : .classes, sourceID: layer.id)
                }
            } else if let surface {
                Text("Build Terrain Surface").font(.headline)
                LabeledContent("Elevation source", value: document.state.layers.first { $0.id == surface.sourceLayerId }?.name ?? surface.sourceLayerId)
                LabeledContent("Light", value: "\(surface.azimuthDeg.formatted())° azimuth · \(surface.altitudeDeg.formatted())° altitude")
                LabeledContent("Vertical exaggeration", value: surface.zFactor.formatted())
                LabeledContent("Fill small voids", value: surface.fillSmallVoids ? "Enabled" : "Disabled")
                LabeledContent("Contour interval", value: "\(surface.contourIntervalM.formatted()) m")
                Button("Open Recipe") { controller?.showProcessing(.surface, sourceID: layer.id) }
            }
            if let error { Text(error).foregroundStyle(.red).textSelection(.enabled) }
        }
        .onChange(of: document.state.refreshGeneration, initial: true) {
            do {
                error = nil
                vector = layer.kind == "vector" ? try document.engine.terrainVectorLineage(layerId: layer.id) : nil
                surface = layer.kind == "group" ? try document.engine.terrainSurfaceRecipe(layerId: layer.id) : nil
            } catch { self.error = CatalogText.message(error) }
        }
    }
    private var controller: MapWindowController? { document.windowForSheet?.windowController as? MapWindowController }
}
