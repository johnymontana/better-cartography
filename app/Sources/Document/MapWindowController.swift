// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoAgent
import Observation
import SwiftUI

/// Actual targeted controller state after a supported synchronous native action.
/// No requested selector or model-supplied state can construct this receipt.
enum NativeViewReceipt {
    case labelsTool(active: Bool)
    case layersSidebar(visible: Bool)
    case attributeTable(visible: Bool)

    var result: JSONValue {
        switch self {
        case .labelsTool(let active): .object(["view": .string("labels_tool"), "active": .bool(active)])
        case .layersSidebar(let visible): .object(["view": .string("layers_sidebar"), "visible": .bool(visible)])
        case .attributeTable(let visible): .object(["view": .string("attribute_table"), "visible": .bool(visible)])
        }
    }

    var summary: String {
        switch self {
        case .labelsTool(let active): active ? "The target map's Labels Tool is active" : "The target map's Labels Tool is inactive"
        case .layersSidebar(let visible): visible ? "The target map's Layers sidebar is visible" : "The target map's Layers sidebar is hidden"
        case .attributeTable(let visible): visible ? "The target map's attribute table is visible" : "The target map's attribute table is hidden"
        }
    }
}

/// The document-targeted AppKit shell. Panel roots stay alive while docked,
/// overlaid or parked; presentation never accepts a document edit.
@MainActor
final class MapWindowController: NSWindowController, NSMenuItemValidation {
    private(set) var canvas: MapCanvasViewController?
    let studio = StudioPresentation()
    private var toolControl: NSSegmentedControl?
    private var activityHost: AgentActivityToolbarHost?
    let composerPresentation = AgentComposerPresentation()
    private weak var composerPreviousResponder: NSResponder?
    private static let canvasTools = NSToolbarItem.Identifier("CanvasTools")
    private static let assistantToolbar = NSToolbarItem.Identifier("ShowAssistant")
    private static let inspectorToolbar = NSToolbarItem.Identifier("Inspector")
    private static let layersToolbar = NSToolbarItem.Identifier("Layers")
    private var attributeTable: NSSplitViewItem?
    private var layersSidebar: NSSplitViewItem?
    private var inspectorItem: NSSplitViewItem?
    private var center: NSSplitViewController?
    private var layersHost: NSViewController?
    private var layersDock: NSViewController?
    private var inspectorDock: NSViewController?
    private var shell: MapShellContainer?
    private(set) var layersContext: InspectorPresentationContext?
    private(set) var inspector: MapInspectorController?
    var catalogWorkspace: CatalogWorkspaceController?
    var processingWorkspace: TerrainWorkspaceController?
    /// The Layout workspace (#841); offered while LayoutWorkspacePreference allows.
    var layoutWorkspace: LayoutWorkspaceController?
    private var preferencesStore = MapShellPreferencesStore(defaults: .standard)
    private(set) var shellPreferences = MapShellPreferences()
    private(set) var overlay: MapShellOverlay?
    private(set) var layoutState = MapShellLayout.State(inspectorDocked: false, sidebarDocked: false)
    private(set) var transitionRefusal: String?
    private var applyingLayout = false
    private var previousSize = NSSize.zero
    #if DEBUG
    private var nativeMeasurementWritten = false
    private var nativeMeasurementScheduled = false
    #endif

    convenience init(document: MapDocument, preferences: UserDefaults = .standard, initialRenameID: String? = nil) {
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 1280, height: 800),
            styleMask: [.titled, .closable, .miniaturizable, .resizable], backing: .buffered, defer: false)
        window.minSize = NSSize(width: MapShellLayout.minimumWindowWidth, height: MapShellLayout.minimumWindowHeight)
        window.toolbarStyle = .unified
        self.init(window: window)
        preferencesStore = MapShellPreferencesStore(defaults: preferences)
        shellPreferences = preferencesStore.load()
        shouldCascadeWindows = true
        // Isolated hostless tests use an injected defaults suite, and must not
        // overwrite the owner's saved native window frame.
        let savesFrame = preferences === UserDefaults.standard
        windowFrameAutosaveName = savesFrame ? "MapWindow" : ""
        let shell = MapShellContainer(); shell.loadViewIfNeeded(); self.shell = shell
        let layersContext = InspectorPresentationContext(document: document)
        self.layersContext = layersContext
        let catalogWorkspace = CatalogWorkspaceController(document: document); self.catalogWorkspace = catalogWorkspace
        let layoutWorkspace = LayoutWorkspaceController(document: document, defaults: preferences); self.layoutWorkspace = layoutWorkspace
        let processing = TerrainWorkspaceController(document: document)
        processingWorkspace = processing
        processing.onChoose = { [weak self] recipe, id in self?.showProcessing(recipe, sourceID: id) }
        processing.onClose = { [weak self] in
            guard let self, isProcessingVisible else { return }
            returnFromStudioTask()
            if !isProcessingVisible { processingWorkspace?.retire() }
        }
        let layers = MapSidebarController(layerList: NSHostingController(rootView: LayerListView(state: document.state, document: document, initialRenameID: initialRenameID)
            .environment(\.inspectorPresentationContext, layersContext)), catalog: catalogWorkspace.collections,
            layout: layoutWorkspace.pages, layoutAvailable: LayoutWorkspacePreference.isEnabled(preferences), processing: processing.sidebar)
        layers.onChoose = { [weak self] workspace in
            switch workspace {
            case .catalog: self?.showCatalog()
            case .processing: self?.showProcessing()
            case .layout: self?.showLayout()
            case .map: self?.showMap()
            }
        }
        catalogWorkspace.sidebar = layers
        shell.addChild(layers); self.layersHost = layers
        layersContext.dismissFocus = { [weak window] in if let window { window.makeFirstResponder(window) } }
        let layersDock = NSViewController(); layersDock.view = NSView(); self.layersDock = layersDock
        let sidebar = NSSplitViewItem(sidebarWithViewController: layersDock)
        sidebar.minimumThickness = 220; sidebar.maximumThickness = 380; sidebar.canCollapse = true
        shell.split.addSplitViewItem(sidebar); layersSidebar = sidebar
        let canvas = MapCanvasViewController(document: document, composerPresentation: composerPresentation); self.canvas = canvas
        canvas.beforeComposerFocusMove = { [weak self] in self?.preparePanelFocusMove() }
        composerPresentation.onGoToPlace = { [weak self] in self?.goToPlace(nil) }
        composerPresentation.onOpenCatalog = { [weak self] query in self?.showCatalog(query: query) ?? false }
        composerPresentation.onOpenCatalogPlan = { [weak self] plan in self?.openCatalogPlan(plan) ?? false }
        let center = NSSplitViewController(); center.splitView.isVertical = false; self.center = center
        let canvasItem = NSSplitViewItem(viewController: canvas); canvasItem.minimumThickness = 160
        center.addSplitViewItem(canvasItem)
        let table = NSSplitViewItem(viewController: NSHostingController(rootView: AttributeTableView(document: document)))
        table.minimumThickness = 160; table.canCollapse = true; table.isCollapsed = true
        center.addSplitViewItem(table); attributeTable = table
        let mapCenter = MapCenterController(map: center, catalog: catalogWorkspace.center, layout: layoutWorkspace.center, processing: processing.center)
        catalogWorkspace.mapCenter = mapCenter
        let content = NSSplitViewItem(viewController: mapCenter); content.minimumThickness = 160
        shell.split.addSplitViewItem(content)
        let inspector = MapInspectorController(document: document, tab: shellPreferences.tab)
        shell.addChild(inspector); inspector.loadViewIfNeeded(); self.inspector = inspector
        let inspectorDock = NSViewController(); inspectorDock.view = NSView(); self.inspectorDock = inspectorDock
        let trailing = NSSplitViewItem(inspectorWithViewController: inspectorDock)
        trailing.minimumThickness = 300; trailing.maximumThickness = 480; trailing.canCollapse = true
        shell.split.addSplitViewItem(trailing); inspectorItem = trailing
        shell.split.canCollapsePanel = { [weak self] pane in
            guard let self else { return true }
            if let view = self.layersDock?.view, view === pane || view.isDescendant(of: pane) {
                return self.layersContext?.hasPendingFields != true
            }
            if let view = self.inspectorDock?.view, view === pane || view.isDescendant(of: pane) {
                return self.inspector?.hasPendingEdits != true
            }
            return true
        }
        window.contentViewController = shell
        canvas.onLabelsModeChanged = { [weak self] enabled in self?.toolControl?.selectedSegment = self?.canvas?.anchorsMode == true ? 2 : (enabled ? 1 : 0) }
        inspector.onSelect = { [weak self] tab in self?.shellPreferences.tab = tab; self?.savePreferences() }
        inspector.onShowAttributes = { [weak self] in self?.showAttributeTable() }
        shell.onLayout = { [weak self] in
            self?.applyShellLayout()
            #if DEBUG
            self?.scheduleRequestedNativeMeasurement()
            #endif
        }
        shell.onCloseOverlay = { [weak self] in self?.dismissOverlay() }
        shell.onBeforeCloseOverlay = { [weak self] in self?.preparePanelFocusMove() }
        #if DEBUG
        NotificationCenter.default.addObserver(self, selector: #selector(measurementWindowBecameMain(_:)), name: NSWindow.didBecomeMainNotification, object: window)
        #endif
        NotificationCenter.default.addObserver(self, selector: #selector(stopProcessingOnClose(_:)), name: NSWindow.willCloseNotification, object: window)
        NotificationCenter.default.addObserver(self, selector: #selector(windowResized(_:)), name: NSWindow.didResizeNotification, object: window)
        NotificationCenter.default.addObserver(self, selector: #selector(layoutPreferenceDidChange(_:)), name: LayoutWorkspacePreference.didChange, object: nil)
        NotificationCenter.default.addObserver(self, selector: #selector(dividerMoved(_:)), name: NSSplitView.didResizeSubviewsNotification, object: shell.split.splitView)
        NotificationCenter.default.addObserver(self, selector: #selector(dividerMoved(_:)), name: NSSplitView.didResizeSubviewsNotification, object: center.splitView)
        let toolbar = NSToolbar(identifier: "MapToolbar")
        toolbar.delegate = self; toolbar.displayMode = .iconOnly; toolbar.allowsUserCustomization = false
        toolbar.centeredItemIdentifiers = [Self.studioToolbar]
        window.toolbar = toolbar
        if !savesFrame || !window.setFrameUsingName("MapWindow") {
            window.setFrame(NSRect(origin: window.frame.origin, size: NSSize(width: 1280, height: 800)), display: false)
            window.center()
        }
        applyShellLayout()
        observePendingPanels()
    }

    private func observePendingPanels() {
        withObservationTracking {
            _ = inspector?.hasPendingEdits
            _ = layersContext?.hasPendingFields
            _ = layersContext?.document?.state.refreshGeneration
        } onChange: { [weak self] in
            Task { @MainActor [weak self] in
                self?.layersContext?.refreshBinding(); self?.inspector?.refreshDocumentBinding()
                self?.applyShellLayout(); self?.observePendingPanels()
            }
        }
    }
    private func savePreferences() { preferencesStore.save(shellPreferences) }
    /// For the workspaces' own inspector presentation (MapWindowController+Layout).
    func setOverlay(_ value: MapShellOverlay?) { overlay = value }
    @objc private func layoutPreferenceDidChange(_ notification: Notification) {
        layoutPreferenceChanged(enabled: LayoutWorkspacePreference.isEnabled(preferencesStore.defaults))
    }
    func refuse(_ panel: String) {
        transitionRefusal = "Keep the unfinished \(panel) edit open. Correct it and press Return, or save after correcting it."
        shell?.showRefusal(transitionRefusal)
    }
    func clearRefusal() { transitionRefusal = nil; shell?.showRefusal(nil) }
    func preparePanelFocusMove() {
        // Either panel may hold the focused unaccepted field; resigning it
        // under both guards keeps its draft pending instead of committing it.
        guard let layersContext else { inspector?.prepareFocusMove(); return }
        layersContext.withoutImplicitCommit {
            inspector?.prepareFocusMove()
            if let window { window.makeFirstResponder(window) }
        }
    }

    /// Called from native resize and observed draft registration, using OUTER width.
    func applyShellLayout() {
        guard !applyingLayout, let window, let shell, let inspector, let layersHost,
              let layersDock, let inspectorDock, let sidebar = layersSidebar, let trailing = inspectorItem else { return }
        applyingLayout = true; defer { applyingLayout = false }
        // The catalog's acquisition plan is the inspector: shown while the
        // catalog is, without touching the saved request (#52).
        studio.updateToolbar(width: window.frame.width, task: isCatalogVisible || isProcessingVisible)
        let showsDocks = studio.mode == .workbench
        let state = MapShellLayout.resolve(windowWidth: window.frame.width,
            inspectorRequested: showsDocks && (catalogInspectorRequest ?? layoutInspectorRequest ?? shellPreferences.inspectorRequested),
            sidebarRequested: showsDocks && shellPreferences.sidebarRequested,
            pendingInspectorEdit: inspector.hasPendingEdits, pendingSidebarEdit: layersContext?.hasPendingFields == true)
        let size = shell.view.bounds.size
        let reposition = state != layoutState || previousSize != size
        shellPreferences = shellPreferences.bounded(contentSize: size)
        if inspector.hasPendingEdits && overlay == .layers { overlay = nil }
        if (overlay == .inspector && (state.inspectorDocked || window.frame.width >= MapShellLayout.inspectorCollapseWidth))
            || (overlay == .layers && (state.sidebarDocked || window.frame.width >= MapShellLayout.sidebarCollapseWidth)) { overlay = nil }
        let inspectorContainer = state.inspectorDocked ? inspectorDock.view : (overlay == .inspector ? shell.overlayBody : shell.parking)
        let layersContainer = state.sidebarDocked ? layersDock.view : (overlay == .layers ? shell.overlayBody : shell.parking)
        let reparenting = inspector.view.superview !== inspectorContainer || layersHost.view.superview !== layersContainer
        let editingResponder = reparenting ? window.firstResponder as? NSView : nil
        if inspector.view.superview !== inspectorContainer { inspector.prepareFocusMove() }
        if layersHost.view.superview !== layersContainer {
            layersContext?.withoutImplicitCommit {
                if let responder = window.firstResponder as? NSView, responder.isDescendant(of: layersHost.view) {
                    window.makeFirstResponder(window)
                }
            }
        }
        // AppKit divider gestures use these flags too; a toolbar guard alone
        // cannot protect an editor from native split-item collapse admission.
        sidebar.canCollapse = layersContext?.hasPendingFields != true
        trailing.canCollapse = !inspector.hasPendingEdits
        sidebar.isCollapsed = !state.sidebarDocked
        trailing.isCollapsed = !state.inspectorDocked
        layoutState = state; previousSize = size
        mount(layersHost.view, in: layersContainer)
        mount(inspector.view, in: inspectorContainer)
        // The catalog hides the layer list in place: hidden, it is not presented.
        layersContext?.isPresented = (state.sidebarDocked || overlay == .layers) && !isCatalogVisible && !isLayoutVisible && !isProcessingVisible
        inspector.setPresented(state.inspectorDocked || overlay == .inspector)
        shell.showOverlay(overlay, width: overlay == .layers ? shellPreferences.sidebarWidth : shellPreferences.inspectorWidth)
        if reposition {
            shell.split.view.layoutSubtreeIfNeeded()
            let total = shell.split.splitView.bounds.width
            let dividers = shell.split.splitView.dividerThickness * 2
            let sidebarWidth = state.inspectorDocked
                ? min(shellPreferences.sidebarWidth, max(220, total - dividers - 160 - 300)) : shellPreferences.sidebarWidth
            let inspectorWidth = state.sidebarDocked
                ? min(shellPreferences.inspectorWidth, max(300, total - dividers - 160 - sidebarWidth)) : shellPreferences.inspectorWidth
            if state.sidebarDocked { shell.split.splitView.setPosition(sidebarWidth, ofDividerAt: 0) }
            if state.inspectorDocked { shell.split.splitView.setPosition(total - inspectorWidth, ofDividerAt: 1) }
        }
        // Resigning under the presentation guard prevents implicit commits,
        // but the first keystroke must keep typing into this exact editor after
        // overlay-to-dock reparenting. A hidden/retired editor is never restored.
        if let editingResponder, editingResponder.window === window,
           !editingResponder.isHiddenOrHasHiddenAncestor {
            window.makeFirstResponder(editingResponder)
        }
    }
    private func mount(_ panel: NSView, in container: NSView) {
        if panel.superview !== container { panel.removeFromSuperview(); container.addSubview(panel) }
        panel.frame = container.bounds; panel.autoresizingMask = [.width, .height]
    }
    @objc private func windowResized(_ notification: Notification) { applyShellLayout() }
    @objc private func dividerMoved(_ notification: Notification) {
        guard !applyingLayout, studio.mode == .workbench, !studio.switching else { return }
        if layoutState.sidebarDocked, let width = layersDock?.view.bounds.width, width >= 220 { shellPreferences.sidebarWidth = width }
        if layoutState.inspectorDocked, let width = inspectorDock?.view.bounds.width, width >= 300 { shellPreferences.inspectorWidth = width }
        if let table = attributeTable, !table.isCollapsed { shellPreferences.tableHeight = table.viewController.view.bounds.height }
        savePreferences()
    }

    /// Focus modes temporarily park the existing table. Its height and the
    /// user's Workbench intent belong to this window, even across a task.
    func parkStudioTable(_ parked: Bool) {
        if parked {
            studio.restoreTable = attributeTable?.isCollapsed == false
            attributeTable?.isCollapsed = true
        } else if studio.restoreTable {
            showAttributeTable()
        }
    }

    func updateStudioTools() {
        updateAddDataItem()
        toolControl?.isEnabled = studio.mode != .proof && !isLayoutVisible && !isCatalogVisible && !isProcessingVisible
        studio.updateToolbar(width: window?.frame.width ?? 0, task: isCatalogVisible || isProcessingVisible)
    }

    // MARK: Document-targeted presentation
    func showInspector(tab: MapInspectorTab) {
        guard switchStudio(to: .workbench) else { return }
        // View › Style/Data/History/Assistant name a map tab: leave the
        // catalog first so the choice is visible.
        showMap()
        // Leaving the layout is refused while a page field is unfinished.
        guard !isLayoutVisible, !isProcessingVisible else { return }
        clearRefusal(); shellPreferences.tab = tab; shellPreferences.inspectorRequested = true
        inspector?.select(tab)
        if window?.frame.width ?? 0 < MapShellLayout.inspectorCollapseWidth,
           inspector?.hasPendingEdits != true { overlay = .inspector }
        applyShellLayout(); savePreferences()
    }
    @IBAction func showAssistant(_ sender: Any?) { showInspector(tab: .assistant) }
    /// While the catalog is shown, the inspector request it overrides.
    var catalogInspectorRequest: Bool? { (isCatalogVisible || isProcessingVisible) ? catalogWorkspace?.inspectorRequest : nil }
    /// The catalog's acquisition plan is the inspector, so showing the
    /// catalog reveals it: docked when the window is wide enough, otherwise
    /// as the compact overlay. Nothing is saved in MapShellPreferences.
    func presentCatalogInspector() {
        guard let catalogWorkspace else { return }
        catalogWorkspace.inspectorRequest = true
        catalogWorkspace.openedInspectorOverlay = false
        if overlay == nil, window?.frame.width ?? 0 < MapShellLayout.inspectorCollapseWidth,
           inspector?.hasPendingEdits != true {
            overlay = .inspector; catalogWorkspace.openedInspectorOverlay = true
        }
        applyShellLayout()
    }
    /// Back on the map: the saved inspector request applies again and an
    /// overlay the catalog opened closes.
    func dismissCatalogInspector() {
        guard let catalogWorkspace else { return }
        catalogWorkspace.inspectorRequest = nil
        if catalogWorkspace.openedInspectorOverlay, overlay == .inspector, inspector?.hasPendingEdits != true { overlay = nil }
        catalogWorkspace.openedInspectorOverlay = false
        applyShellLayout()
    }
    @IBAction func toggleAgentChat(_ sender: Any?) { showAssistant(sender) }
    @IBAction func toggleInspector(_ sender: Any?) {
        if studio.mode != .workbench {
            guard switchStudio(to: .workbench) else { return }
            if layoutState.inspectorDocked || overlay == .inspector { return }
        }
        if inspector?.hasPendingEdits == true { refuse("inspector"); return }
        clearRefusal()
        if window?.frame.width ?? 0 < MapShellLayout.inspectorCollapseWidth {
            overlay = overlay == .inspector ? nil : .inspector
            catalogWorkspace?.openedInspectorOverlay = false
            layoutWorkspace?.openedInspectorOverlay = false
        } else if let request = catalogInspectorRequest {
            catalogWorkspace?.inspectorRequest = !request; applyShellLayout(); return
        } else if let request = layoutInspectorRequest {
            layoutWorkspace?.inspectorRequest = !request; applyShellLayout(); return
        } else { shellPreferences.inspectorRequested.toggle() }
        applyShellLayout(); savePreferences()
    }
    @IBAction func toggleLayersSidebar(_ sender: Any?) {
        if studio.mode != .workbench {
            guard switchStudio(to: .workbench) else { return }
            if isLayersVisible { return }
        }
        if layersContext?.hasPendingFields == true { refuse("Layers"); return }
        if inspector?.hasPendingEdits == true, window?.frame.width ?? 0 < MapShellLayout.inspectorCollapseWidth {
            refuse("inspector"); return
        }
        clearRefusal()
        if window?.frame.width ?? 0 < MapShellLayout.sidebarCollapseWidth { overlay = overlay == .layers ? nil : .layers }
        else { shellPreferences.sidebarRequested.toggle() }
        applyShellLayout(); savePreferences()
    }
    func dismissOverlay() {
        if overlay == .inspector, inspector?.hasPendingEdits == true { refuse("inspector"); return }
        if overlay == .layers, layersContext?.hasPendingFields == true { refuse("Layers"); return }
        inspector?.prepareFocusMove()
        layersContext?.withoutImplicitCommit { if let window { window.makeFirstResponder(window) } }
        overlay = nil; clearRefusal(); applyShellLayout()
        window?.makeFirstResponder(canvas?.view)
    }
    override func cancelOperation(_ sender: Any?) {
        // Field composition/menu/drag gets first refusal via the responder
        // chain. This handler only hides presentation; it owns no cancellation.
        guard let window, window.attachedSheet == nil else { return }
        if let field = window.firstResponder as? AgentComposerTextView, field.hasMarkedText() { return }
        if canvas?.cancelLabelGesture() == true { return }
        // Initial visibility does not own Escape. Only this window's focused
        // composer can dismiss itself ahead of a compact shell overlay.
        if composerPresentation.isPresented,
           let field = window.firstResponder as? AgentComposerTextView,
           let composer = canvas?.assistantOverlay, field.isDescendant(of: composer) {
            composerPresentation.hide()
            preparePanelFocusMove()
            if let previous = composerPreviousResponder as? NSView,
               previous.window === window, !previous.isHiddenOrHasHiddenAncestor {
                window.makeFirstResponder(previous)
            } else { window.makeFirstResponder(canvas?.view) }
            return
        }
        // The permission question hides after a focused composer and before
        // a compact shell overlay and the proposal card; Escape never
        // answers it (D2, #508). The toolbar pill shows it again.
        if let chat = inspector?.document.chatModel, chat.protectionQuestion != nil, chat.isPermissionQuestionVisible {
            chat.hidePermissionQuestion(); return
        }
        if overlay != nil { dismissOverlay(); return }
        if inspector?.document.proposalModel.isCardVisible == true {
            inspector?.document.proposalModel.hideCard(); return
        }
    }

    @IBAction func askAssistant(_ sender: Any?) {
        guard studio.mode != .proof, let document = inspector?.document, window?.attachedSheet == nil,
              !document.engine.documentLifecycleControl().isClosed() else { return }
        if let responder = window?.firstResponder {
            let inComposer: Bool
            if let field = responder as? NSView, let overlay = canvas?.assistantOverlay {
                inComposer = field.isDescendant(of: overlay)
            } else { inComposer = false }
            if !inComposer { composerPreviousResponder = responder }
        }
        preparePanelFocusMove()
        composerPresentation.showAndFocus()
    }
    @IBAction func stopAssistant(_ sender: Any?) {
        guard let model = inspector?.document.chatModel, model.canStop else { return }
        model.stop()
    }
    /// Extra responder eligibility never substitutes for the proposal's own
    /// source/revision/admission checks or accepts pending text.
    var acceptsAssistantProposalShortcut: Bool {
        // The catalog hides the Assistant tab and its proposal card: ⌘↩ there
        // must never commit a proposal the user cannot see (#52).
        guard studio.mode != .proof, let window, window.attachedSheet == nil, !isCatalogVisible, !isLayoutVisible, !isProcessingVisible,
              inspector?.hasPendingEdits != true, layersContext?.hasPendingFields != true,
              canvas?.hasActiveLabelGesture != true else { return false }
        if window.firstResponder is NSText { return false }
        return true
    }
    @IBAction func applyAssistantProposal(_ sender: Any?) {
        guard acceptsAssistantProposalShortcut, let model = inspector?.document.proposalModel, model.canApply else { return }
        Task { await model.apply() }
    }
    @IBAction func toggleAssistantComparison(_ sender: Any?) {
        guard acceptsAssistantProposalShortcut, let model = inspector?.document.proposalModel,
              model.hasComparison, !model.isBusy else { return }
        model.showingAfter.toggle()
    }
    @IBAction func showStyle(_ sender: Any?) { showInspector(tab: .style) }
    @IBAction func showData(_ sender: Any?) { showInspector(tab: .data) }
    @IBAction func showHistory(_ sender: Any?) { showInspector(tab: .history) }
    @IBAction func toggleLabels(_ sender: Any?) { canvas?.toggleLabels(sender) }
    @objc private func chooseCanvasTool(_ sender: NSSegmentedControl) {
        if sender.selectedSegment == 2 { canvas?.setAnchorsMode() } else { canvas?.setLabelsMode(sender.selectedSegment == 1) }
    }
    @IBAction func toggleAttributeTable(_ sender: Any?) {
        if studio.mode != .workbench {
            guard switchStudio(to: .workbench) else { return }
            if attributeTable?.isCollapsed == false { return }
        }
        guard let attributeTable else { return }
        attributeTable.isCollapsed.toggle()
        if !attributeTable.isCollapsed { restoreTableHeight() }
    }
    private func showAttributeTable() { attributeTable?.isCollapsed = false; restoreTableHeight() }
    private func restoreTableHeight() {
        guard let center else { return }
        center.view.layoutSubtreeIfNeeded()
        center.splitView.setPosition(max(160, center.splitView.bounds.height - shellPreferences.tableHeight), ofDividerAt: 0)
    }
    #if DEBUG
    @objc private func measurementWindowBecameMain(_ notification: Notification) {
        guard UserDefaults.standard.bool(forKey: "ShellMeasure800"),
              UserDefaults.standard.string(forKey: "ShellMeasurementOutput") != nil,
              !nativeMeasurementWritten, let window else { return }
        if let document = inspector?.document,
           let layer = document.state.layers.first(where: { $0.name == "Lakes" && $0.kind == "vector" })
                ?? document.state.layers.first(where: { $0.kind == "vector" }) {
            document.state.selectedLayerIDs = [layer.id]
        }
        showAttributeTable()
        window.setFrame(NSRect(origin: window.frame.origin, size: NSSize(width: 800, height: 500)), display: true)
        scheduleRequestedNativeMeasurement()
    }
    private func scheduleRequestedNativeMeasurement() {
        guard !nativeMeasurementScheduled, !nativeMeasurementWritten,
              UserDefaults.standard.string(forKey: "ShellMeasurementOutput") != nil else { return }
        nativeMeasurementScheduled = true
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.4) { [weak self] in
            self?.nativeMeasurementScheduled = false
            self?.writeRequestedNativeMeasurement()
        }
    }
    /// Explicit developer launch arguments only. Values come from this visible
    /// AppKit window after layout, including toolbar control frames individually.
    private func writeRequestedNativeMeasurement() {
        guard !nativeMeasurementWritten, let output = UserDefaults.standard.string(forKey: "ShellMeasurementOutput"),
              let window, window.isVisible, window.windowNumber > 0,
              window.frame.size == NSSize(width: 800, height: 500), let shell else { return }
        shell.view.layoutSubtreeIfNeeded()
        func rectangle(_ value: NSRect) -> [String: Double] {
            ["x": value.origin.x, "y": value.origin.y, "width": value.width, "height": value.height]
        }
        func actualView(_ view: NSView?) -> [String: Any] {
            guard let view, view.window === window else { return ["attached": false] }
            return ["attached": true, "visible": !view.isHiddenOrHasHiddenAncestor,
                    "frameInWindow": rectangle(view.convert(view.bounds, to: nil))]
        }
        func tableView(in view: NSView) -> NSTableView? {
            if let table = view as? NSTableView { return table }
            for child in view.subviews { if let table = tableView(in: child) { return table } }
            return nil
        }
        let nativeTable = attributeTable.flatMap { tableView(in: $0.viewController.view) }
        guard nativeTable != nil, attributeTable?.isCollapsed == false else {
            scheduleRequestedNativeMeasurement(); return
        }
        let toolbarViews = window.toolbar?.items.compactMap { $0.view }.filter { $0.window === window } ?? []
        var ancestor = toolbarViews.first?.superview
        while let candidate = ancestor, !toolbarViews.allSatisfy({ $0.isDescendant(of: candidate) }) { ancestor = candidate.superview }
        let controls = window.toolbar?.items.compactMap { item -> [String: Any]? in
            guard let view = item.view, view.window === window else { return nil }
            return ["identifier": item.itemIdentifier.rawValue, "label": item.label,
                    "frameInWindow": rectangle(view.convert(view.bounds, to: nil))]
        } ?? []
        let receipt: [String: Any] = [
            "method": "Visible in-process AppKit NSWindow/NSView readback after layout; logical points",
            "sourceCommit": UserDefaults.standard.string(forKey: "ShellSourceCommit") ?? "unrecorded",
            "pid": Int(ProcessInfo.processInfo.processIdentifier), "windowNumber": window.windowNumber,
            "windowTitle": window.title, "documentID": inspector?.document.engine.documentId() ?? "unknown",
            "documentPath": inspector?.document.fileURL?.path ?? "unsaved",
            "executable": Bundle.main.executableURL?.path ?? "unknown",
            "build": Bundle.main.object(forInfoDictionaryKey: "CFBundleVersion") as? String ?? "unknown",
            "macOS": ProcessInfo.processInfo.operatingSystemVersionString,
            "outerFrameOnScreen": rectangle(window.frame), "contentLayoutRect": rectangle(window.contentLayoutRect),
            "contentBounds": rectangle(shell.view.bounds), "toolbarControls": controls,
            "toolbarControlsCommonAncestor": actualView(ancestor),
            "toolbarControlsCommonAncestorClass": ancestor.map { String(describing: Swift.type(of: $0)) } ?? "none",
            "nativeAttributeTable": actualView(nativeTable),
            "toolbarBandNote": "contentLayoutRect excludes the titlebar/toolbar band; individual controls above are measured, not an estimated toolbar union",
            "canvas": actualView(canvas?.view), "attributeTable": actualView(attributeTable?.viewController.view),
            "layers": actualView(layersHost?.view), "inspector": actualView(inspector?.view),
            "attributeTableCollapsed": attributeTable?.isCollapsed ?? true,
            "inspectorDocked": layoutState.inspectorDocked, "sidebarDocked": layoutState.sidebarDocked,
            "overlay": overlay.map { $0 == .layers ? "layers" : "inspector" } ?? "none",
        ]
        guard let data = try? JSONSerialization.data(withJSONObject: receipt, options: [.prettyPrinted, .sortedKeys]) else { return }
        do { try data.write(to: URL(fileURLWithPath: output), options: .atomic); nativeMeasurementWritten = true }
        catch { NSLog("Shell measurement write failed: %@", error.localizedDescription) }
    }
    #endif
    var isLayersVisible: Bool { layoutState.sidebarDocked || overlay == .layers }
    func performNativeViewAction(_ operationID: String) -> NativeViewReceipt? {
        guard studio.mode != .proof else { return nil }
        switch operationID {
        case "host.view.toggle_labels_tool":
            guard let canvas else { return nil }; canvas.toggleLabels(nil); return .labelsTool(active: canvas.labelsMode)
        case "host.view.toggle_layers_sidebar":
            guard layersSidebar != nil else { return nil }; toggleLayersSidebar(nil); return .layersSidebar(visible: isLayersVisible)
        case "host.view.toggle_attribute_table":
            guard let attributeTable else { return nil }; toggleAttributeTable(nil); return .attributeTable(visible: !attributeTable.isCollapsed)
        default: return nil
        }
    }
    // While the layout is shown, ⌘0, ⌘+ and ⌘− fit and zoom the page on the
    // pasteboard (#843): presentation only, no undo step.
    @IBAction func zoomToFit(_ sender: Any?) {
        if isLayoutVisible { layoutWorkspace?.model.fitPage() } else { canvas?.zoomToFit(sender) }
    }
    @IBAction func zoomIn(_ sender: Any?) {
        if isLayoutVisible { layoutWorkspace?.model.zoom(in: true) } else { canvas?.zoomIn(sender) }
    }
    @IBAction func zoomOut(_ sender: Any?) {
        if isLayoutVisible { layoutWorkspace?.model.zoom(in: false) } else { canvas?.zoomOut(sender) }
    }
    /// View › Go to Place… (⇧⌘G) and the composer's Go to Place… button
    /// (#56): find a place through Apple Maps and frame it, one Undo step.
    /// Only the typed name is sent; composer text never is.
    @IBAction func goToPlace(_ sender: Any?) {
        if isCatalogVisible || isLayoutVisible || isProcessingVisible { showMap() }
        // showMap refuses while a panel holds an unfinished field.
        guard !isCatalogVisible, !isLayoutVisible, !isProcessingVisible else { return }
        canvas?.presentPlaceSearch()
    }
    func validateMenuItem(_ item: NSMenuItem) -> Bool {
        if item.action == #selector(chooseStudioMode(_:)), let choice = StudioMode(rawValue: item.tag) {
            item.state = !isCatalogVisible && !isProcessingVisible && choice == studio.mode ? .on : .off
            return window?.attachedSheet == nil
        }
        if studio.mode == .proof, let action = item.action,
           ![ #selector(toggleLayout(_:)), #selector(toggleCatalog(_:)), #selector(toggleProcessing(_:)),
              #selector(toggleInspector(_:)), #selector(toggleLayersSidebar(_:)), #selector(stopAssistant(_:)),
              #selector(showAssistant(_:)), #selector(exportMap(_:)), #selector(exportPages(_:)) ].contains(action) {
            return false
        }
        if item.action == #selector(NSText.copy(_:)) { return clipboardModel?.canCopyArtwork == true }
        if item.action == #selector(NSText.cut(_:)) { return clipboardModel?.canCutArtwork == true }
        if item.action == #selector(NSText.paste(_:)) || item.action == #selector(pasteArtworkInPlace(_:)) {
            return clipboardModel?.canPasteArtwork == true
        }
        if item.action == #selector(exportPages(_:)) { return canExportPages }
        if item.action == #selector(exportMap(_:)) { return canExportMapOrPages }
        if item.action == #selector(askAssistant(_:)) { return !isCatalogVisible && !isLayoutVisible && !isProcessingVisible && window?.attachedSheet == nil && inspector?.document.engine.documentLifecycleControl().isClosed() == false }
        if item.action == #selector(stopAssistant(_:)) { return inspector?.document.chatModel.canStop == true }
        if item.action == #selector(applyAssistantProposal(_:)) { return acceptsAssistantProposalShortcut && inspector?.document.proposalModel.canApply == true }
        if item.action == #selector(toggleAssistantComparison(_:)) { return acceptsAssistantProposalShortcut && inspector?.document.proposalModel.hasComparison == true && inspector?.document.proposalModel.isBusy == false }
        if item.action == #selector(showSymbols(_:)) || item.action == #selector(showTextStyles(_:)) { return isLayoutAvailable && window?.attachedSheet == nil }
        if item.action == #selector(addLegend(_:)) { return canAddLegend }
        if item.action == #selector(addMapFrame(_:)) { return canAddMapFrame }
        if item.action == #selector(toggleLayoutSnapping(_:)) {
            item.state = layoutWorkspace?.model.snapping == true ? .on : .off
            return isLayoutVisible && layoutWorkspace?.model.selectedPage != nil
        }
        if item.action == #selector(groupLayoutItems(_:)) { return isLayoutVisible && layoutWorkspace?.model.canGroup == true }
        if item.action == #selector(ungroupLayoutItems(_:)) { return isLayoutVisible && layoutWorkspace?.model.canUngroup == true }
        if item.action == #selector(goToPlace(_:)) { return !isLayoutVisible && !isProcessingVisible }
        if item.action == #selector(insertFireFinder(_:)) { return canAddMapFrame }
        if item.action == #selector(transformAndAlignArtwork(_:)) {
            return canAddMapFrame && layoutWorkspace?.model.selection.isEmpty == false
        }
        if item.action == #selector(addLocatorFrame(_:)) { return canAddLocatorFrame }
        if item.action == #selector(editMapContents(_:)) { return canEditMapContents }
        if item.action == #selector(editArtworkEffects(_:)) { return isLayoutVisible && layoutWorkspace?.model.selection.items.count == 1 }
        if item.action == #selector(editLayerEffects(_:)) { return !isLayoutVisible && (document as? MapDocument)?.state.selectedLayerIDs.count == 1 }
        if item.action == #selector(placeImage(_:)) { return canPlaceImage }
        if item.action == #selector(importEditableSVG(_:)) { return isLayoutVisible && layoutWorkspace?.model.canImportSVG == true }
        if item.action == #selector(placeLinkedImage(_:)) { return canPlaceImage && (document as? MapDocument)?.isLocked == false }
        let tabs: [Selector: MapInspectorTab] = [#selector(showStyle(_:)): .style, #selector(showData(_:)): .data,
            #selector(showHistory(_:)): .history, #selector(showAssistant(_:)): .assistant]
        if let tab = item.action.flatMap({ tabs[$0] }) { item.state = inspector?.selectedTab == tab ? .on : .off }
        else if item.action == #selector(toggleInspector(_:)) { item.state = layoutState.inspectorDocked || overlay == .inspector ? .on : .off }
        else if item.action == #selector(toggleLayersSidebar(_:)) { item.state = isLayersVisible ? .on : .off }
        else if item.action == #selector(toggleAttributeTable(_:)) { item.state = attributeTable?.isCollapsed == false ? .on : .off }
        else if item.action == #selector(toggleProcessing(_:)) { item.state = isProcessingVisible ? .on : .off }
        else if item.action == #selector(toggleCatalog(_:)) { item.state = isCatalogVisible ? .on : .off }
        else if item.action == #selector(toggleLayout(_:)) {
            item.state = isLayoutVisible ? .on : .off
            return isLayoutAvailable
        }
        return true
    }
}

extension MapWindowController: NSToolbarDelegate {
    func toolbarAllowedItemIdentifiers(_ toolbar: NSToolbar) -> [NSToolbarItem.Identifier] {
        [Self.layersToolbar, Self.addDataToolbar, Self.canvasTools, .flexibleSpace, Self.studioToolbar,
         .flexibleSpace, Self.assistantToolbar, Self.inspectorToolbar]
    }
    func toolbarDefaultItemIdentifiers(_ toolbar: NSToolbar) -> [NSToolbarItem.Identifier] { toolbarAllowedItemIdentifiers(toolbar) }
    func toolbar(_ toolbar: NSToolbar, itemForItemIdentifier identifier: NSToolbarItem.Identifier,
                 willBeInsertedIntoToolbar flag: Bool) -> NSToolbarItem? {
        if identifier == Self.studioToolbar { return makeStudioToolbarItem() }
        if identifier == Self.addDataToolbar { return makeAddDataToolbarItem() }
        let item = NSToolbarItem(itemIdentifier: identifier)
        if identifier == Self.canvasTools {
            item.label = "Canvas Tool"
            item.visibilityPriority = .low
            let control = NSSegmentedControl(images: [("hand.raised", "Pan"), ("textformat", "Labels"), ("point.topleft.down.to.point.bottomright.curvepath", "Edit Anchors")].map {
                NSImage(systemSymbolName: $0.0, accessibilityDescription: $0.1) ?? NSImage()
            }, trackingMode: .selectOne,
                target: self, action: #selector(chooseCanvasTool(_:)))
            control.selectedSegment = canvas?.anchorsMode == true ? 2 : (canvas?.labelsMode == true ? 1 : 0)
            control.setToolTip("Pan the map. Press L on the canvas to switch tools.", forSegment: 0)
            control.setToolTip("Select, move, rotate and edit labels. Press L on the canvas to switch tools.", forSegment: 1)
            control.setToolTip("Inspect a feature and edit its drawn geometry. Press A on the canvas.", forSegment: 2)
            control.setAccessibilityLabel("Canvas tool"); item.view = control; toolControl = control; updateStudioTools()
        } else if identifier == Self.assistantToolbar {
            guard let document = inspector?.document else { return nil }
            item.label = "Show Assistant"; item.toolTip = "Show Assistant"
            item.visibilityPriority = .high
            if activityHost == nil {
                let host = AgentActivityToolbarHost(rootView: AgentActivityToolbarView(document: document, onShow: { [weak self, weak document] in
                    // The pill brings back a permission card Escape hid (#508).
                    document?.chatModel.showPermissionQuestion()
                    self?.preparePanelFocusMove()
                    self?.showAssistant(nil)
                }))
                host.bind(to: document)
                activityHost = host
            }
            item.view = activityHost
        } else {
            let title: String; let symbol: String; let action: Selector
            switch identifier {
            case Self.layersToolbar: title = "Layers"; symbol = "sidebar.left"; action = #selector(toggleLayersSidebar(_:))
            case Self.inspectorToolbar: title = "Inspector"; symbol = "sidebar.right"; action = #selector(toggleInspector(_:))
            default: return nil
            }
            item.label = title; item.toolTip = title
            let button = ShellPresentationButton(image: NSImage(systemSymbolName: symbol, accessibilityDescription: title) ?? NSImage(), target: self, action: action)
            button.beforeChange = { [weak self] in self?.preparePanelFocusMove() }
            button.bezelStyle = .texturedRounded; button.setAccessibilityLabel(title); button.toolTip = title
            item.view = button
        }
        return item
    }
}

@MainActor private final class ShellPresentationButton: NSButton {
    var beforeChange: (() -> Void)?
    override func mouseDown(with event: NSEvent) { beforeChange?(); super.mouseDown(with: event) }
}
