// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Observation

/// Observable mirror of the parts of the engine's project the UI shows.
/// Refreshed by `MapDocument` after every change; SwiftUI views observe it.
@MainActor
@Observable
final class DocumentState {
    var layers: [LayerSummary] = []
    var extent = ViewExtent(minX: -20_037_508, minY: -20_037_508, maxX: 20_037_508, maxY: 20_037_508)
    /// Map CRS as the engine reports it, e.g. `EPSG:3857`.
    var crs = "EPSG:3857"
    var revision = 0
    /// The layer selected in the sidebar; the style inspector edits it.
    var selectedLayerID: String?

    func refresh(from engine: Engine) {
        layers = engine.listLayers()
        if let id = selectedLayerID, !layers.contains(where: { $0.id == id }) {
            selectedLayerID = nil
        }
        extent = engine.viewExtent()
        crs = engine.crs()
        revision += 1
    }
}
