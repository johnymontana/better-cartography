// Better Cartography — proprietary, see app/LICENSE.
import AppKit

extension MapWindowController {
    var isProcessingVisible: Bool { catalogWorkspace?.mapCenter?.workspace == .processing }

    @IBAction func toggleProcessing(_ sender: Any?) {
        if isProcessingVisible { showMap() } else { showProcessing() }
    }

    func showProcessing(_ recipe: TerrainWorkspaceRecipe? = nil, sourceID: String? = nil) {
        guard let workspace = processingWorkspace else { return }
        if let editor = workspace.editor, !editor.flush() { refuse("terrain"); return }
        if layersContext?.hasPendingFields == true { refuse("Layers"); return }
        if inspector?.hasPendingEdits == true { refuse("inspector"); return }
        if isLayoutVisible, !leaveLayout() { return }
        if isCatalogVisible { showMap() }
        clearRefusal()
        if !isProcessingVisible {
            preparePanelFocusMove()
            catalogWorkspace?.sidebar?.show(.processing)
            catalogWorkspace?.mapCenter?.show(.processing)
            inspector?.setWorkspaceOverride(workspace.results)
            presentCatalogInspector()
            composerPresentation.hide()
        }
        workspace.select(recipe ?? workspace.recipe, sourceID: sourceID)
        workspace.active = true
    }

    @discardableResult func leaveProcessing() -> Bool {
        guard isProcessingVisible else { return true }
        if processingWorkspace?.editor?.flush() == false { refuse("terrain"); return false }
        if inspector?.hasPendingEdits == true { refuse("inspector"); return false }
        clearRefusal()
        preparePanelFocusMove()
        processingWorkspace?.retire()
        catalogWorkspace?.sidebar?.show(.map)
        catalogWorkspace?.mapCenter?.show(.map)
        inspector?.setWorkspaceOverride(nil)
        dismissCatalogInspector()
        return true
    }

    @objc func stopProcessingOnClose(_ notification: Notification) {
        processingWorkspace?.geographic.invalidate()
        processingWorkspace?.geometry.retire()
        processingWorkspace?.extract.retire()
        processingWorkspace?.surface.stop()
        processingWorkspace?.classRequest.cancel()
    }
}
