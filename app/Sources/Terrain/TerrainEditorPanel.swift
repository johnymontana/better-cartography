// Better Cartography — proprietary, see app/LICENSE.
import AppKit

extension MapDocument {
    func showTerrainSettings(layerID: String) {
        (windowForSheet?.windowController as? MapWindowController)?.showProcessing(.settings, sourceID: layerID)
    }
}
