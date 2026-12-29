// Better Cartography — proprietary, see app/LICENSE.
import AppKit

extension MapWindowController {
    var isProcessingVisible: Bool { catalogWorkspace?.mapCenter?.workspace == .processing }

    @IBAction func toggleProcessing(_ sender: Any?) {
        if isProcessingVisible { returnFromStudioTask() } else { showProcessing() }
    }

    func showProcessing(_ recipe: TerrainWorkspaceRecipe? = nil, sourceID: String? = nil) {
        guard let workspace = processingWorkspace, isProcessingVisible || prepareStudioTask() else { return }
        defer { updateStudioTools() }
        if isProcessingVisible, let editor = workspace.editor, !editor.flush() { refuse("terrain"); return }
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
        workspace.present(recipe, sourceID: sourceID)
    }

    @discardableResult func leaveProcessing() -> Bool {
        guard isProcessingVisible else { return true }
        if inspector?.document.terrainEdits.hasPendingEdits == true { refuse("terrain"); return false }
        if inspector?.hasPendingEdits == true { refuse("inspector"); return false }
        clearRefusal()
        preparePanelFocusMove()
        processingWorkspace?.hide()
        catalogWorkspace?.sidebar?.show(.map)
        catalogWorkspace?.mapCenter?.show(.map)
        inspector?.setWorkspaceOverride(nil)
        dismissCatalogInspector()
        return true
    }

    @objc func stopProcessingOnClose(_ notification: Notification) {
        processingWorkspace?.surface.stop()
        processingWorkspace?.retire()
    }
}
