// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine

extension MapDocument {
    /// Available from the canvas and the layer list, so hidden labels can
    /// be restored even though their quads are no longer on the canvas.
    func resetAllLabels(layerID: String) {
        guard !state.isLocked(layerID), let layer = state.layers.first(where: { $0.id == layerID }) else { return }
        do {
            let count = try engine.labelOverrides(layerId: layerID).count
            guard count > 0 else { return }
            let reset = { [weak self] in
                self?.performEngineEdit("Reset All Labels") { try $0.clearLabelOverrides(layerId: layerID) }
            }
            guard count > 1, let window = windowForSheet else { _ = reset(); return }
            let alert = NSAlert()
            alert.messageText = "Reset All Labels in “\(layer.name)”?"
            alert.informativeText = "Restore automatic text and placement for \(count) labels, including hidden labels. You can undo this change."
            alert.addButton(withTitle: "Reset All Labels")
            alert.addButton(withTitle: "Cancel")
            alert.beginSheetModal(for: window) { response in
                if response == .alertFirstButtonReturn { _ = reset() }
            }
        } catch { presentError(error) }
    }
}
