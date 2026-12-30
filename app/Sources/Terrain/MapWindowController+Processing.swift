// Better Cartography — proprietary, see app/LICENSE.
import AppKit

extension MapWindowController {
    var isProcessingVisible: Bool { catalogWorkspace?.mapCenter?.workspace == .processing }

    @IBAction func toggleProcessing(_ sender: Any?) {
        if isProcessingVisible { returnFromStudioTask() } else { showProcessing() }
    }

    func showProcessing(_ recipe: TerrainWorkspaceRecipe? = nil, sourceID: String? = nil) {
        presentProcessing(recipe, sourceID: sourceID, replacing: false)
    }

    private func presentProcessing(_ recipe: TerrainWorkspaceRecipe?, sourceID: String?, replacing: Bool) {
        guard let workspace = processingWorkspace else { return }
        if !replacing, let recipe, workspace.needsChoice(recipe, sourceID: sourceID) {
            guard let window, window.attachedSheet == nil else { return }
            let alert = NSAlert()
            alert.messageText = "Replace the current recipe?"
            alert.informativeText = "Opening \(recipe.rawValue) will stop the current request and discard its draft and private preview. Map layers stay unchanged."
            alert.addButton(withTitle: "Keep Current Recipe")
            alert.addButton(withTitle: "Discard and Open").hasDestructiveAction = true
            alert.beginSheetModal(for: window) { [weak self, weak workspace] response in
                guard response == .alertSecondButtonReturn, let self, let workspace,
                      self.processingWorkspace === workspace, !workspace.document.terrainRequests.isClosed else { return }
                self.presentProcessing(recipe, sourceID: sourceID, replacing: true)
            }
            return
        }
        guard isProcessingVisible || prepareStudioTask() else { return }
        defer { updateStudioTools() }
        // Only choose the initial editor. Returning from the map must
        // never replace a mounted draft or a private result.
        let vectorSelected = workspace.document.state.layers.contains {
            $0.kind == "vector" && $0.id == workspace.document.state.selectedLayerID
        }
        let recipe = recipe ?? (!workspace.mounted && vectorSelected ? .vectorTools : nil)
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
            presentCatalogInspector(openOverlay: !(recipe ?? workspace.recipe).usesVectorEditor)
            composerPresentation.hide()
        }
        workspace.present(recipe, sourceID: sourceID)
        if workspace.recipe.usesVectorEditor, overlay == .layers || catalogWorkspace?.openedInspectorOverlay == true {
            dismissOverlay()
        }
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
