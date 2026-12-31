// Better Cartography — proprietary, see app/LICENSE.
import AppKit

/// The Layout workspace switch (#841, board 18): View › Layout (⇧⌘L) and the
/// sidebar's "Layers | Catalog | Layout" control, offered while
/// `LayoutWorkspacePreference` allows it (D-7). Switching is presentation
/// only: it never edits the document, is not saved in MapShellPreferences,
/// and never hides an unfinished field.
extension MapWindowController {
    var isLayoutVisible: Bool { catalogWorkspace?.mapCenter?.workspace == .layout }
    var isLayoutAvailable: Bool { catalogWorkspace?.sidebar?.layoutAvailable == true }

    @IBAction func toggleLayout(_ sender: Any?) {
        if isLayoutVisible { showMap() } else { showLayout() }
    }

    @IBAction func toggleLayoutSnapping(_ sender: Any?) {
        guard isLayoutVisible, let model = layoutWorkspace?.model else { return }
        model.snapping.toggle()
    }

    @IBAction func showTextStyles(_ sender: Any?) {
        showLayoutLibrary(symbols: false)
    }

    func showLayoutLibrary(symbols: Bool) {
        showLayout()
        guard studio.mode != .proof, isLayoutVisible, let layoutWorkspace else { return }
        if studio.mode == .drawing || overlay == .layers {
            if overlay != .inspector { toggleInspector(nil) }
            guard overlay == .inspector || layoutState.inspectorDocked else { return }
        } else {
            presentLayoutInspector()
        }
        layoutWorkspace.model.openLayoutLibrary(symbols: symbols)
    }

    func showLayout() {
        if studio.mode == .proof, !switchStudio(to: .workbench) { return }
        defer { updateStudioTools() }
        guard let layoutWorkspace, isLayoutAvailable, !isLayoutVisible else { return }
        if canvas?.board.light != nil, !canChangeStudioPresentation() { return }
        // The layout hides the layer list and the inspector tabs (or the
        // catalog's plan): it never hides an unfinished field.
        if layersContext?.hasPendingFields == true { refuse("Layers"); return }
        if inspector?.hasPendingEdits == true { refuse("inspector"); return }
        if isProcessingVisible, !leaveProcessing() { return }
        if isCatalogVisible || isSceneVisible { showMap() }
        guard !isCatalogVisible, !isSceneVisible else { return }
        clearRefusal()
        preparePanelFocusMove()
        layoutWorkspace.activate()
        catalogWorkspace?.sidebar?.show(.layout)
        catalogWorkspace?.mapCenter?.show(.layout)
        inspector?.setWorkspaceOverride(layoutWorkspace.inspector)
        if studio.mode == .drawing {
            layoutWorkspace.inspectorRequest = true
            setOverlay(nil)
            applyShellLayout()
        } else { presentLayoutInspector() }
        composerPresentation.hide()
    }

    /// Back on the map from the layout; `false`, and the layout still shown,
    /// while a page field holds an unfinished value.
    @discardableResult func leaveLayout() -> Bool {
        guard isLayoutVisible else { return true }
        if studio.mode == .proof, !switchStudio(to: .workbench) { return false }
        defer { updateStudioTools() }
        // A presentation command cannot accept text or discard a live gesture.
        guard canChangeStudioPresentation() else { return false }
        if studio.mode == .drawing { setOverlay(nil) }
        // The inspector's pending edits include the document's (the page
        // fields register there).
        if inspector?.hasPendingEdits == true { refuse("Layout"); return false }
        clearRefusal()
        preparePanelFocusMove()
        layoutWorkspace?.deactivate()
        catalogWorkspace?.sidebar?.show(.map)
        catalogWorkspace?.mapCenter?.show(.map)
        inspector?.setWorkspaceOverride(nil)
        dismissLayoutInspector()
        // A withdrawal refused while a field was unfinished takes effect now.
        if layoutWorkspace?.withdrawalPending == true {
            layoutWorkspace?.withdrawalPending = false
            catalogWorkspace?.sidebar?.setLayoutAvailable(false)
        }
        return true
    }

    /// While the layout is shown, the inspector request it overrides.
    var layoutInspectorRequest: Bool? { isLayoutVisible ? layoutWorkspace?.inspectorRequest : nil }

    /// The page inspector is the inspector, so showing the layout reveals it:
    /// docked when the window is wide enough, otherwise as the compact
    /// overlay. Nothing is saved in MapShellPreferences.
    func presentLayoutInspector() {
        guard let layoutWorkspace else { return }
        layoutWorkspace.inspectorRequest = true
        layoutWorkspace.openedInspectorOverlay = false
        if overlay == nil, window?.frame.width ?? 0 < MapShellLayout.inspectorCollapseWidth,
           inspector?.hasPendingEdits != true {
            setOverlay(.inspector); layoutWorkspace.openedInspectorOverlay = true
        }
        applyShellLayout()
    }

    func dismissLayoutInspector() {
        guard let layoutWorkspace else { return }
        layoutWorkspace.inspectorRequest = nil
        if layoutWorkspace.openedInspectorOverlay, overlay == .inspector, inspector?.hasPendingEdits != true {
            setOverlay(nil)
        }
        layoutWorkspace.openedInspectorOverlay = false
        applyShellLayout()
    }

    /// Settings › Show Layout workspace changed: offer or withdraw the tab.
    /// A window showing the layout leaves it first; with an unfinished field
    /// it stays, and the tab goes when the user next leaves the layout
    /// (unless the preference is turned back on before then).
    func layoutPreferenceChanged(enabled: Bool) {
        layoutWorkspace?.withdrawalPending = false
        if !enabled, isLayoutVisible, !leaveLayout() {
            layoutWorkspace?.withdrawalPending = true
            return
        }
        catalogWorkspace?.sidebar?.setLayoutAvailable(enabled)
        canvas?.board.layoutAvailable = isLayoutAvailable
        studio.review?.setLayoutAvailable(isLayoutAvailable)
        updateAddDataItem()
    }
}

/// Layout ▸ Add Map Frame (#847): a frame of the current map view on the
/// selected page, through `LayoutWorkspaceModel.addMapFrame`.
extension MapWindowController {
    /// Enabled while the Layout workspace shows a page.
    var canAddMapFrame: Bool { isLayoutVisible && layoutWorkspace?.model.selectedPage != nil }

    var canInsertTerrainFrame: Bool { isLayoutVisible && layoutWorkspace?.model.canInsertTerrain == true }

    @IBAction func insertTerrainFrame(_ sender: Any?) {
        guard canInsertTerrainFrame else { NSSound.beep(); return }
        layoutWorkspace?.model.chooseTerrainFrame()
    }

    @IBAction func requireTerrainFeatures(_ sender: Any?) {
        guard isLayoutVisible else { return }
        layoutWorkspace?.model.requireFeatures()
    }

    @IBAction func reviewTerrainRoutes(_ sender: Any?) {
        guard isLayoutVisible else { return }
        layoutWorkspace?.model.requireFeatures(.routes)
    }

    @IBAction func reviewTerrainLabels(_ sender: Any?) {
        guard isLayoutVisible else { return }
        layoutWorkspace?.model.reviewLettering()
    }

    var canAddLegend: Bool {
        guard canAddMapFrame, let model = layoutWorkspace?.model else { return false }
        return model.canAddFurniture && model.defaultFurnitureTarget != nil
    }

    @IBAction func addScaleBar(_ sender: Any?) {
        guard canAddLegend, let model = layoutWorkspace?.model else { NSSound.beep(); return }
        model.addFurniture(.scaleBar, to: model.defaultFurnitureTarget)
    }

    @IBAction func addNorthArrow(_ sender: Any?) {
        guard canAddLegend, let model = layoutWorkspace?.model else { NSSound.beep(); return }
        model.addFurniture(.northArrow, to: model.defaultFurnitureTarget)
    }

    @IBAction func addLegend(_ sender: Any?) {
        guard canAddLegend else { NSSound.beep(); return }
        layoutWorkspace?.model.addLegend()
    }

    @IBAction func addMapFrame(_ sender: Any?) {
        guard canAddMapFrame else { NSSound.beep(); return }
        layoutWorkspace?.model.addMapFrame()
    }
}

/// Layout ▸ Group (⌘G) and Ungroup (⇧⌘G) (#855), through
/// `LayoutWorkspaceModel.groupSelection` and `ungroupSelection`; enabled by
/// `validateMenuItem` for a selection that can be grouped or one group.
extension MapWindowController {
    @IBAction func groupLayoutItems(_ sender: Any?) {
        guard isLayoutVisible, layoutWorkspace?.model.groupSelection() == true else { NSSound.beep(); return }
    }

    @IBAction func ungroupLayoutItems(_ sender: Any?) {
        guard isLayoutVisible, layoutWorkspace?.model.ungroupSelection() == true else { NSSound.beep(); return }
    }
}

/// Layout ▸ Add Locator Frame (#859): a locator for the page's main (first)
/// map frame, through `LayoutWorkspaceModel.addLocatorFrame`.
extension MapWindowController {
    /// Enabled while the Layout workspace shows a page with a map frame.
    var canAddLocatorFrame: Bool { isLayoutVisible && layoutWorkspace?.model.canAddLocatorFrame == true }

    @IBAction func addLocatorFrame(_ sender: Any?) {
        guard canAddLocatorFrame else { NSSound.beep(); return }
        layoutWorkspace?.model.addLocatorFrame()
    }
}

/// Layout ▸ Edit Map Contents (#852): contents mode on the selected map
/// frame, or back to the frame, through
/// `LayoutWorkspaceModel.toggleFrameContents`.
extension MapWindowController {
    /// Enabled while the Layout workspace shows one selected unlocked frame
    /// or is in contents mode.
    var canEditMapContents: Bool { isLayoutVisible && layoutWorkspace?.model.canEditMapContents == true }

    @IBAction func editMapContents(_ sender: Any?) {
        guard canEditMapContents, layoutWorkspace?.model.toggleFrameContents() == true else { NSSound.beep(); return }
    }
}
