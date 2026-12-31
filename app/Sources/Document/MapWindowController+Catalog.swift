// Better Cartography — proprietary, see app/LICENSE.
import AppKit

/// The Catalog workspace switch (#52, D4): View › Catalog (⇧⌘D), the Add
/// Data toolbar button and the sidebar's "Layers | Catalog" control. Switching
/// is presentation only: it never changes the document's layer selection,
/// is not saved in MapShellPreferences, and Escape never leaves the catalog
/// (D2).
extension MapWindowController {
    static let addDataToolbar = NSToolbarItem.Identifier("AddData")

    var isCatalogVisible: Bool { catalogWorkspace?.mapCenter?.workspace == .catalog }

    @IBAction func toggleCatalog(_ sender: Any?) {
        if isCatalogVisible { returnFromStudioTask() } else { showCatalog() }
    }

    func showCatalog() {
        guard let catalogWorkspace, !isCatalogVisible, prepareStudioTask() else { return }
        defer { updateStudioTools() }
        // From the layout (#841): leaving it is refused like any transition.
        if isLayoutVisible, !leaveLayout() { return }
        if isProcessingVisible, !leaveProcessing() { return }
        // The catalog hides the layer list and the inspector tabs: like every
        // other shell transition, it never hides an unfinished field.
        if layersContext?.hasPendingFields == true { refuse("Layers"); return }
        if inspector?.hasPendingEdits == true { refuse("inspector"); return }
        clearRefusal()
        preparePanelFocusMove()
        catalogWorkspace.activate()
        catalogWorkspace.sidebar?.show(.catalog)
        catalogWorkspace.mapCenter?.show(.catalog)
        inspector?.setWorkspaceOverride(catalogWorkspace.plan)
        presentCatalogInspector(openOverlay: false)
        composerPresentation.hide()
        updateAddDataItem()
    }

    /// "Find …"/"Add data …" from the ⌘K composer (#777): the catalog, with
    /// the query submitted as if typed in its search field. A refused switch
    /// (an unfinished field) leaves the query unsent and returns `false`, so
    /// the caller keeps its draft.
    @discardableResult func showCatalog(query: String) -> Bool {
        showCatalog()
        guard isCatalogVisible, let model = catalogWorkspace?.model else { return false }
        model.submitQuery(query)
        return true
    }

    /// Open in Catalog on the assistant's catalog plan card (#362): the
    /// catalog shown, then #777's `applyInterpretation` with the card's
    /// sentence, chips and area, and the first candidate selected, so the
    /// catalog makes its own plan. Not `showCatalog(query:)`: its interpreters
    /// would replace the proposal's chips. Starts no job: Add to Map does.
    /// `false` when the switch was refused.
    @discardableResult func openCatalogPlan(_ plan: CatalogPlanProposal) -> Bool {
        plan.openInCatalog({ [weak self] _ in
            guard let self else { return false }
            self.showCatalog()
            return self.isCatalogVisible
        }, model: { [weak self] in self?.catalogWorkspace?.model })
    }

    func showMap() {
        if studio.mode == .proof, !switchStudio(to: .workbench) { return }
        defer { updateStudioTools() }
        if isSceneVisible {
            guard canChangeStudioPresentation() else { return }
            preparePanelFocusMove()
            sceneModel?.deactivate()
            catalogWorkspace?.mapCenter?.show(.map)
            applyShellLayout()
            if let view = canvas?.view { window?.makeFirstResponder(view) }
            return
        }
        if isProcessingVisible {
            guard leaveProcessing() else { return }
            if let canvas = canvas?.view, canvas.window != nil { window?.makeFirstResponder(canvas) }
            return
        }
        if isLayoutVisible {
            guard leaveLayout() else { return }
            if let canvas = canvas?.view, canvas.window != nil { window?.makeFirstResponder(canvas) }
            return
        }
        guard isCatalogVisible else { return }
        preparePanelFocusMove()
        catalogWorkspace?.deactivate()
        catalogWorkspace?.sidebar?.show(.map)
        catalogWorkspace?.mapCenter?.show(.map)
        inspector?.setWorkspaceOverride(nil)
        dismissCatalogInspector()
        updateAddDataItem()
        if let canvas = canvas?.view, canvas.window != nil { window?.makeFirstResponder(canvas) }
    }

    func makeAddDataToolbarItem() -> NSToolbarItem {
        let item = NSToolbarItem(itemIdentifier: Self.addDataToolbar)
        let button = NSButton(image: NSImage(), target: self, action: #selector(addDataOrReturn(_:)))
        button.bezelStyle = .texturedRounded
        item.view = button
        catalogWorkspace?.addDataButton = button
        catalogWorkspace?.addDataItem = item
        updateAddDataItem()
        return item
    }

    @objc private func addDataOrReturn(_ sender: Any?) {
        if isCatalogVisible || isProcessingVisible { returnFromStudioTask() }
        else { showCatalog() }
    }

    func updateAddDataItem() {
        let visible = isCatalogVisible || isProcessingVisible
        let addDataItem = catalogWorkspace?.addDataItem, addDataButton = catalogWorkspace?.addDataButton
        let title: String
        if !visible { title = "Add Data" }
        else if studio.taskOrigin?.workspace == .scenes { title = "Show 3D Scenes" }
        else if studio.taskOrigin?.workspace == .layout && isLayoutAvailable { title = "Show Layout" }
        else { title = "Show Map" }
        let symbol = visible ? "chevron.backward" : "plus.rectangle.on.folder"
        addDataButton?.imagePosition = visible ? .imageLeading : .imageOnly
        addDataButton?.title = visible ? title : ""
        addDataItem?.label = title; addDataItem?.toolTip = visible ? title : "Add Data from the Catalog"
        addDataButton?.image = NSImage(systemSymbolName: symbol, accessibilityDescription: title)
        addDataButton?.setAccessibilityLabel(title); addDataButton?.toolTip = addDataItem?.toolTip
    }
}
