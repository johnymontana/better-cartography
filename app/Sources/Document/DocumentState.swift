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
    var revision = 0

    func refresh(from engine: Engine) {
        layers = engine.listLayers()
        extent = engine.viewExtent()
        revision += 1
    }
}
