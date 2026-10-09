// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Observation

/// Observable mirror of the parts of the engine's project the UI shows.
/// Refreshed by `MapDocument` after every change; SwiftUI views observe it.
@MainActor
@Observable
final class DocumentState {
    /// The layer tree as the engine lists it: depth first in drawing order,
    /// each group followed by its children (`LayerSummary.parentId`).
    var layers: [LayerSummary] = []
    var extent = ViewExtent(minX: -20_037_508, minY: -20_037_508, maxX: 20_037_508, maxY: 20_037_508)
    /// Map CRS as the engine reports it, e.g. `EPSG:3857`.
    var crs = "EPSG:3857"
    var revision = 0
    /// The layers selected in the sidebar.
    var selectedLayerIDs: Set<String> = []

    /// The one selected layer, which the inspectors edit; `nil` when none or
    /// several are selected.
    var selectedLayerID: String? {
        selectedLayerIDs.count == 1 ? selectedLayerIDs.first : nil
    }

    func refresh(from engine: Engine) {
        layers = engine.listLayers()
        let ids = Set(layers.map(\.id))
        if !selectedLayerIDs.isSubset(of: ids) {
            selectedLayerIDs.formIntersection(ids)
        }
        extent = engine.viewExtent()
        crs = engine.crs()
        revision += 1
    }

    /// Whether the engine refuses edits to the layer other than showing,
    /// hiding and unlocking it: it, or a group it is in, is locked. Used to
    /// disable controls; the engine enforces it.
    func isLocked(_ id: String) -> Bool {
        var next: String? = id
        while let current = next, let layer = layers.first(where: { $0.id == current }) {
            if layer.locked { return true }
            next = layer.parentId
        }
        return false
    }
}
