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
    @objc private func retireStudioWindow(_ notification: Notification) {
        processingWorkspace?.surface.stop()
        processingWorkspace?.retire()
        guard let window = notification.object as? NSWindow, let shell else { return }
        // File → Close can remove the controller from its document before
        // NSDocument.close(). Release the hosts even if AppKit retains this
        // closed window, after it finishes responder and frame teardown.
        Task { @MainActor [weak window, weak shell] in
            guard let window, let shell, !window.isVisible, window.contentViewController === shell else { return }
            window.toolbar = nil
            window.contentViewController = nil
        }
    }

    private(set) var canvas: MapCanvasViewController?
    let studio = StudioPresentation()
    private(set) var sceneModel: StudioSceneModel?
    private var toolControl: NSSegmentedControl?
    private var hidingMapTools = false
    var activityHost: AgentActivityToolbarHost?
    let activityPopover = NSPopover()
    let composerPresentation = AgentComposerPresentation()
    private var assistantHost: AgentCanvasOverlayHostingView?
    private weak var composerPreviousResponder: NSView?
    private var composerSelection: [NSValue]?
    private static let canvasTools = NSToolbarItem.Identifier("CanvasTools")
    private static let assistantToolbar = NSToolbarItem.Identifier("ShowAssistant")
    private static let inspectorToolbar = NSToolbarItem.Identifier("Inspector")
    private static let layersToolbar = NSToolbarItem.Identifier("Layers")
    private var attributeTable: NSSplitViewItem?
    private weak var tableModel: AttributeTableModel?
    var hasPendingTableFilter: Bool { tableModel?.hasPendingFilter == true }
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
    private var previousTableVisible = false
    private var refusedComposition = false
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
        processing.onReview = { [weak self] in
            guard let self, self.isProcessingVisible, self.canPresentInspector() else { return }
            if self.overlay == .layers { self.dismissOverlay() }
            self.presentCatalogInspector()
            self.processingWorkspace?.reviewFocus &+= 1
        }
        processing.onClose = { [weak self] in
            guard let self, isProcessingVisible else { return }
            returnFromStudioTask()
            if !isProcessingVisible { processingWorkspace?.retire() }
        }
        let layers = MapSidebarController(layerList: NSHostingController(rootView: LayerListView(state: document.state, document: document, initialRenameID: initialRenameID,
            showScenes: { [weak self] in self?.showScenes() })
            .environment(\.inspectorPresentationContext, layersContext)), catalog: catalogWorkspace.collections,
            layout: layoutWorkspace.pages, layoutAvailable: LayoutWorkspacePreference.isEnabled(preferences), processing: processing.makeSidebar())
        layers.onChoose = { [weak self] workspace in
            switch workspace {
            case .catalog: self?.showCatalog()
            case .processing: self?.showProcessing()
            case .layout: self?.showLayout()
            case .map: self?.showMap()
            case .scenes: self?.showScenes()
            }
        }
        catalogWorkspace.sidebar = layers
        shell.addChild(layers); self.layersHost = layers
        layersContext.dismissFocus = { [weak self] in self?.dismissPanelField() }
        let layersDock = NSViewController(); layersDock.view = NSView(); self.layersDock = layersDock
        let sidebar = NSSplitViewItem(sidebarWithViewController: layersDock)
        sidebar.minimumThickness = 220; sidebar.maximumThickness = 380; sidebar.canCollapse = true
        shell.split.addSplitViewItem(sidebar); layersSidebar = sidebar
        let host = AgentCanvasOverlayHostingView(rootView: AgentCanvasOverlay(document: document, presentation: composerPresentation))
        assistantHost = host
        let canvas = MapCanvasViewController(document: document, assistantOverlay: host); self.canvas = canvas
        canvas.beforeComposerFocusMove = { [weak self] in self?.prepareComposerFocusMove() }
        composerPresentation.onAsk = { [weak self] in self?.askAssistant(nil) }
        composerPresentation.onGoToPlace = { [weak self] in self?.goToPlace(nil) }
        composerPresentation.onOpenCatalog = { [weak self] query in self?.showCatalog(query: query) ?? false }
        composerPresentation.onOpenDirectory = { [weak self] terms in
            guard let self, self.window?.attachedSheet == nil else { return false }
            self.showCatalog()
            guard self.isCatalogVisible, let model = self.catalogWorkspace?.model else { return false }
            model.openDirectory(terms: terms)
            return true
        }
        composerPresentation.onAddSource = { [weak self] url in
            guard let self, self.window?.attachedSheet == nil else { return false }
            self.showCatalog()
            guard self.isCatalogVisible, let model = self.catalogWorkspace?.model, !model.addingSource else { return false }
            model.sourceCandidate = url
            model.addingSource = true
            return true
        }
        composerPresentation.onOpenCatalogPlan = { [weak self] plan in self?.openCatalogPlan(plan) ?? false }
        let center = NSSplitViewController(); center.splitView.isVertical = false; self.center = center
        let canvasItem = NSSplitViewItem(viewController: canvas.makeSurface())
        canvasItem.minimumThickness = 160 + CanvasStatusBar.height
        center.addSplitViewItem(canvasItem)
        let model = AttributeTableModel(reader: .init(engine: document.engine))
        tableModel = model
        canvas.table = model
        let table = NSSplitViewItem(viewController: NSHostingController(rootView: AttributeTableView(document: document, model: model)))
        table.minimumThickness = 160; table.canCollapse = true; table.isCollapsed = true
        center.addSplitViewItem(table); attributeTable = table
        let scenes = StudioSceneModel(document: document)
        sceneModel = scenes
        let sceneHost = NSHostingController(rootView: StudioScenes(model: scenes,
            showMap: { [weak self] in self?.showMap() },
            importTerrain: { [weak self] in self?.showProcessing(.importDEM) }))
        let mapCenter = MapCenterController(map: center, catalog: catalogWorkspace.center,
            layout: layoutWorkspace.center, processing: processing.makeCenter(), scenes: sceneHost)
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
        composerPresentation.onRefresh = { [weak self] in self?.presentAsk(refresh: true) }
        composerPresentation.onDismiss = { [weak self] in
            guard let self, self.composerPresentation.isPresented, self.canMovePanel() else { return }
            self.dismissAsk()
        }
        composerPresentation.onInspect = { [weak self] in self?.inspectAskSubject() }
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
        #if DEBUG
        NotificationCenter.default.addObserver(self, selector: #selector(measurementWindowBecameMain(_:)), name: NSWindow.didBecomeMainNotification, object: window)
        #endif
        NotificationCenter.default.addObserver(self, selector: #selector(retireStudioWindow(_:)), name: NSWindow.willCloseNotification, object: window)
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
            _ = hasPendingTableFilter
            _ = inspector?.document.proposalModel.hasComparison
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
        refusedComposition = panel == "text"
        transitionRefusal = switch panel {
        case "stalePrint": "Reopen Preflight and recheck linked sources before exporting."
        case "checkingPrint": "Checking print settings. Open Export Pages when the check finishes."
        case "text": "Finish or cancel text composition before changing panels."
        case "table": "Finish the table filter first. Press Return to apply or Escape in the filter to revert."
        case "Layout" where layoutWorkspace?.model.textDraft != nil:
            "Choose Finish Editing or Discard Text Edit in Layout before switching."
        case "Layout", "canvas", "terrain": "Finish or cancel the \(panel) edit before switching."
        default: "Finish the \(panel) edit before switching. Correct the value and press Return."
        }
        shell?.showRefusal(transitionRefusal)
    }
    func clearRefusal() {
        refusedComposition = false
        transitionRefusal = nil
        shell?.showRefusal(nil)
    }

    private var composingField: NSTextView? {
        guard let editor = window?.firstResponder as? NSTextView, editor.hasMarkedText() else { return nil }
        return editor
    }

    private func canMovePanel() -> Bool {
        guard composingField == nil else { refuse("text"); return false }
        return true
    }
    /// Escape in a panel field ends editing. Leave the next Escape with
    /// the canvas, which routes it to the compact overlay before any card.
    func dismissPanelField() {
        guard let window else { return }
        if overlay != nil, let canvas = canvas?.view, canvas.window === window,
           !canvas.isHiddenOrHasHiddenAncestor, window.makeFirstResponder(canvas) { return }
        window.makeFirstResponder(window)
    }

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
        studio.updateToolbar(width: window.frame.width, task: isCatalogVisible || isProcessingVisible, scene: targetsScene)
        let showsDocks = studio.mode == .workbench && !isSceneVisible
        synchronizeBoard()
        // A completed control action can have a debounced style write.
        // Its visible overlay already protects that edit. Forcing it into
        // the dock mid-click removes the button and then hides the panel
        // when the command settles. Raw text still needs the retained dock.
        // A page name is a document draft registered by the sidebar.
        // It must never move to another container or force Inspector open.
        let pageField = focusedPageField
        let pageRename = pageField?.isDescendant(of: layersHost.view) == true
        let needsDock = overlay == .inspector || pageRename ? inspector.hasPendingFields : inspector.hasPendingEdits
        var state = MapShellLayout.resolve(windowWidth: window.frame.width,
            inspectorRequested: showsDocks && (catalogInspectorRequest ?? layoutInspectorRequest ?? shellPreferences.inspectorRequested),
            sidebarRequested: showsDocks && shellPreferences.sidebarRequested,
            pendingInspectorEdit: needsDock, pendingSidebarEdit: layersContext?.hasPendingFields == true)
        let size = shell.split.view.bounds.size
        let tableVisible = attributeTable?.isCollapsed == false
        let field = composingField
        let composingInspector = field?.isDescendant(of: inspector.view) == true ||
            pageField?.isDescendant(of: inspector.view) == true
        let composingSidebar = field?.isDescendant(of: layersHost.view) == true || pageRename
        // Losing first responder finalizes IME text. Leave that panel in its
        // current container until the composition ends, even at a threshold.
        if composingInspector || composingSidebar {
            state = .init(inspectorDocked: composingInspector ? layoutState.inspectorDocked : state.inspectorDocked,
                          sidebarDocked: composingSidebar ? layoutState.sidebarDocked : state.sidebarDocked)
        } else if field == nil && (refusedComposition || (transitionRefusal != nil && !inspector.hasPendingEdits
                                         && !hasPendingTableFilter
                                         && layersContext?.hasPendingFields != true
                                         && inspector.document.terrainEdits.hasPendingEdits == false
                                         && !isLayoutVisible && canvas?.hasActiveCanvasGesture != true)) {
            clearRefusal()
        }
        let reposition = state != layoutState || previousSize != size || previousTableVisible != tableVisible
        previousTableVisible = tableVisible
        if overlay == .layers && !composingSidebar
            && (inspector.hasPendingEdits || state.sidebarDocked || (!drawingPage && window.frame.width >= MapShellLayout.sidebarCollapseWidth)) {
            overlay = nil
        }
        if overlay == .inspector && !composingInspector
            && (state.inspectorDocked || (!drawingPage && window.frame.width >= MapShellLayout.inspectorCollapseWidth)) {
            overlay = nil
        }
        // Undoing the last character releases the forced dock. Keep the
        // focused field in an overlay so typing Redo cannot reach the map.
        if showsDocks, overlay == nil, let text = window.firstResponder as? NSTextView {
            if layoutState.inspectorDocked && !state.inspectorDocked && text.isDescendant(of: inspector.view)
                && window.frame.width < MapShellLayout.inspectorCollapseWidth {
                overlay = .inspector
            } else if layoutState.sidebarDocked && !state.sidebarDocked && text.isDescendant(of: layersHost.view)
                        && window.frame.width < MapShellLayout.sidebarCollapseWidth {
                overlay = .layers
            }
        }
        let inspectorContainer = state.inspectorDocked ? inspectorDock.view : (overlay == .inspector ? shell.overlayBody : shell.parking)
        let layersContainer = state.sidebarDocked ? layersDock.view : (overlay == .layers ? shell.overlayBody : shell.parking)
        let responder = window.firstResponder as? NSView
        let movingInspector = inspector.view.superview !== inspectorContainer
            && responder?.isDescendant(of: inspector.view) == true
        let movingLayers = layersHost.view.superview !== layersContainer
            && responder?.isDescendant(of: layersHost.view) == true
        let editingResponder = movingInspector || movingLayers ? responder : nil
        let selection = (editingResponder as? NSTextView)?.selectedRanges
        // Reparenting can also deliver onDisappear to an unfocused draft.
        // Suppress that implicit commit without resigning the opposite editor.
        if inspector.view.superview !== inspectorContainer { inspector.prepareFocusMove(resign: movingInspector) }
        if layersHost.view.superview !== layersContainer {
            layersContext?.withoutImplicitCommit { if movingLayers { window.makeFirstResponder(window) } }
        }
        // AppKit divider gestures use these flags too; a toolbar guard alone
        // cannot protect an editor from native split-item collapse admission.
        attributeTable?.canCollapse = !tableVisible || (!hasPendingTableFilter && field == nil)
        sidebar.canCollapse = !state.sidebarDocked || (!composingSidebar && layersContext?.hasPendingFields != true)
        trailing.canCollapse = !state.inspectorDocked || (!composingInspector && !inspector.hasPendingEdits)
        sidebar.isCollapsed = !state.sidebarDocked
        trailing.isCollapsed = !state.inspectorDocked
        layoutState = state; previousSize = size
        mountAssistantInEditor()
        mount(layersHost.view, in: layersContainer)
        mount(inspector.view, in: inspectorContainer)
        // The catalog hides the layer list in place: hidden, it is not presented.
        layersContext?.isPresented = (state.sidebarDocked || overlay == .layers) && !isCatalogVisible && !isLayoutVisible && !isProcessingVisible
        inspector.setPresented(state.inspectorDocked || overlay == .inspector)
        shell.showOverlay(overlay, width: overlay == .layers ? shellPreferences.sidebarWidth : shellPreferences.inspectorWidth,
                          pages: isLayoutVisible)
        if let item = window.toolbar?.items.first(where: { $0.itemIdentifier == Self.layersToolbar }) {
            let title = isLayoutVisible ? "Pages and Items" : "Layers"
            if item.label != title {
                item.label = title
                item.toolTip = title
                item.view?.setAccessibilityLabel(title)
                item.view?.toolTip = title
            }
        }
        if reposition {
            shell.split.view.layoutSubtreeIfNeeded()
            let total = shell.split.splitView.bounds.width
            let divider = shell.split.splitView.dividerThickness
            let fit = MapShellLayout.fitted(shellPreferences, in: size, state: state, divider: divider, table: tableVisible)
            // Lower the opposite divider first if its old size would constrain expansion.
            if state.inspectorDocked && inspectorDock.view.bounds.width > fit.inspectorWidth {
                shell.split.splitView.setPosition(total - fit.inspectorWidth - divider, ofDividerAt: 1)
            }
            if state.sidebarDocked { shell.split.splitView.setPosition(fit.sidebarWidth, ofDividerAt: 0) }
            if state.inspectorDocked { shell.split.splitView.setPosition(total - fit.inspectorWidth - divider, ofDividerAt: 1) }
            if tableVisible, let center {
                center.view.layoutSubtreeIfNeeded()
                center.splitView.setPosition(max(160, center.splitView.bounds.height - fit.tableHeight
                    - center.splitView.dividerThickness), ofDividerAt: 0)
            }
        }
        toolControl?.isEnabled = allowsCanvasTool
        // A window without an active field needs a responder for Escape.
        if overlay != nil, window.firstResponder === window, let canvas = canvas?.view,
           canvas.window === window, !canvas.isHiddenOrHasHiddenAncestor {
            window.makeFirstResponder(canvas)
        }
        // Resigning under the presentation guard prevents implicit commits,
        // but the first keystroke must keep typing into this exact editor after
        // overlay-to-dock reparenting. A hidden/retired editor is never restored.
        if let editingResponder, editingResponder.window === window,
           !editingResponder.isHiddenOrHasHiddenAncestor {
            if window.makeFirstResponder(editingResponder), let selection, let field = editingResponder as? NSTextView {
                field.selectedRanges = selection
            }
        }
        if reposition || movingInspector || movingLayers,
           let text = window.firstResponder as? NSTextView,
           text.isDescendant(of: inspector.view) || text.isDescendant(of: layersHost.view) {
            // The editor owns a scroll view of its own. Reveal that entire
            // control in the outer document after SwiftUI has laid it out.
            Task { @MainActor [weak text, weak window] in
                await Task.yield()
                guard let text, let window, text.window === window,
                      window.firstResponder === text, !text.isHiddenOrHasHiddenAncestor else { return }
                let control: NSView = text.enclosingScrollView ?? text
                if !control.visibleRect.contains(control.bounds) {
                    control.scrollToVisible(control.bounds.insetBy(dx: 0, dy: -28))
                }
            }
        }
    }
    private func mount(_ panel: NSView, in container: NSView) {
        if panel.superview !== container { panel.removeFromSuperview(); container.addSubview(panel) }
        panel.frame = container.bounds; panel.autoresizingMask = [.width, .height]
    }
    @objc private func windowResized(_ notification: Notification) { applyShellLayout() }
    @objc private func dividerMoved(_ notification: Notification) {
        // Window resizing and a user's divider drag both send this notification.
        // Only the latter changes intent, and only for that specific divider.
        guard !applyingLayout, studio.mode == .workbench, !studio.switching,
              let event = NSApp.currentEvent, event.window === window,
              event.type == .leftMouseDragged || event.type == .leftMouseUp,
              window?.inLiveResize == false, previousSize == shell?.split.view.bounds.size,
              let split = notification.object as? NSSplitView,
              let index = notification.userInfo?["NSSplitViewDividerIndex"] as? Int else { return }
        if split === center?.splitView, index == 0, let table = attributeTable, !table.isCollapsed {
            shellPreferences.tableHeight = table.viewController.view.bounds.height
        } else if split === shell?.split.splitView, index == 0, layoutState.sidebarDocked,
                  let width = layersDock?.view.bounds.width, width >= 220 {
            shellPreferences.sidebarWidth = width
        } else if split === shell?.split.splitView, index == 1, layoutState.inspectorDocked,
                  let width = inspectorDock?.view.bounds.width, width >= 300 {
            shellPreferences.inspectorWidth = width
        } else { return }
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

    private func synchronizeBoard() {
        let active = studio.mode == .drawing && !isLayoutVisible && !isProcessingVisible && !isCatalogVisible
        guard let canvas else { return }
        canvas.board.layoutAvailable = isLayoutAvailable
        if active != canvas.board.active { canvas.showBoard(active) }
        guard let toolbar = window?.toolbar else { return }
        for item in toolbar.items where [Self.layersToolbar, Self.inspectorToolbar].contains(item.itemIdentifier) {
            (item.view as? NSButton)?.isEnabled = !isSceneVisible
        }
        let hide = active || isLayoutVisible || isSceneVisible
        guard hide != hidingMapTools else { return }
        hidingMapTools = hide
        if hide {
            if let index = toolbar.items.firstIndex(where: { $0.itemIdentifier == Self.canvasTools }) {
                toolbar.removeItem(at: index)
            }
        } else if !toolbar.items.contains(where: { $0.itemIdentifier == Self.canvasTools }) {
            toolbar.insertItem(withItemIdentifier: Self.canvasTools, at: min(2, toolbar.items.count))
        }
    }

    func updateStudioTools() {
        synchronizeBoard()
        updateAddDataItem()
        toolControl?.isEnabled = allowsCanvasTool
        studio.updateToolbar(width: window?.frame.width ?? 0, task: isCatalogVisible || isProcessingVisible, scene: targetsScene)
    }

    // MARK: Document-targeted presentation
    private func canPresentInspector() -> Bool {
        guard canMovePanel() else { return false }
        if (window?.frame.width ?? 0) < MapShellLayout.inspectorCollapseWidth, overlay != .inspector {
            if hasPendingTableFilter { refuse("table"); return false }
        }
        return true
    }
    func showInspector(tab: MapInspectorTab) {
        guard !isSceneVisible, canPresentInspector() else { return }
        guard switchStudio(to: .workbench) else { return }
        // View › Style/Data/History/Assistant name a map tab: leave the
        // catalog first so the choice is visible.
        showMap()
        // Leaving the layout is refused while a page field is unfinished.
        guard !isLayoutVisible, !isProcessingVisible, !isSceneVisible else { return }
        clearRefusal(); shellPreferences.tab = tab; shellPreferences.inspectorRequested = true
        inspector?.select(tab)
        if window?.frame.width ?? 0 < MapShellLayout.inspectorCollapseWidth,
           inspector?.hasPendingEdits != true { overlay = .inspector }
        applyShellLayout(); savePreferences()
    }
    @IBAction func showAssistant(_ sender: Any?) { askAssistant(sender) }

    private var acceptsAsk: Bool {
        guard let window, window.attachedSheet == nil, studio.mode != .proof, !isSceneVisible,
              !isCatalogVisible, !isProcessingVisible, let document = inspector?.document,
              !document.engine.documentLifecycleControl().isClosed() else { return false }
        if isLayoutVisible {
            guard let page = layoutWorkspace?.model else { return false }
            return !page.hasPreflightGesture && page.guideDrag == nil &&
                page.activeFrameAnchorEditor?.hasDrag != true && page.textDraft?.composing != true
        }
        return canvas?.hasActiveCanvasGesture != true
    }

    /// An editor switch changes the host, never the chat model. Keep the
    /// composer in the editor beneath compact panels and out of Proof Room.
    private func mountAssistantInEditor() {
        guard let assistantHost, let canvas, let center = catalogWorkspace?.mapCenter else { return }
        let page = isLayoutVisible && studio.mode != .proof
        guard composerPresentation.isPage != page else { return }
        composerPresentation.hide()
        composerPresentation.isPage = page
        composerPreviousResponder = nil
        composerSelection = nil
        if page {
            // The NSHostingController for the page manages its own layer tree.
            // Use the window's editor container so layout cannot cover the field.
            let surface = center.view
            assistantHost.removeFromSuperview()
            assistantHost.frame = surface.bounds
            surface.addSubview(assistantHost)
        } else {
            canvas.restoreMapAssistant()
        }
    }

    private func inspectAskSubject() {
        guard acceptsAsk else { return }
        if isLayoutVisible {
            if let page = layoutWorkspace?.model, page.inspectorTab != .layout {
                guard page.textDraft == nil, page.selectInspectorTab(.layout) else { refuse("Layout"); return }
            }
            if !layoutState.inspectorDocked && overlay != .inspector { toggleInspector(nil) }
        } else if inspector?.document.state.selectedLayerIDs.isEmpty == true {
            if !isLayersVisible { toggleLayersSidebar(nil) }
        } else { showInspector(tab: .style) }
    }
    /// While the catalog is shown, the inspector request it overrides.
    var catalogInspectorRequest: Bool? { (isCatalogVisible || isProcessingVisible) ? catalogWorkspace?.inspectorRequest : nil }
    /// The catalog's acquisition plan is the inspector, so showing the
    /// catalog reveals it when docked. In a narrow window the explicit
    /// Plan action presents the overlay without obscuring search on entry.
    func presentCatalogInspector(openOverlay: Bool = true) {
        guard let catalogWorkspace else { return }
        catalogWorkspace.inspectorRequest = true
        catalogWorkspace.openedInspectorOverlay = false
        if openOverlay, overlay == nil, window?.frame.width ?? 0 < MapShellLayout.inspectorCollapseWidth,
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
    private var focusedPageField: NSView? {
        guard isLayoutVisible, let field = window?.firstResponder as? NSTextView,
              field.isFieldEditor else { return nil }
        return (field.delegate as? NSView) ?? field
    }

    private var drawingPage: Bool { studio.mode == .drawing && isLayoutVisible }

    /// The two panels in Drawing Board float over the page at every width.
    /// Neither should rewrite the saved Workbench dock requests.
    private func togglePagePanel(_ panel: MapShellOverlay) {
        if overlay == panel { dismissOverlay(); return }
        // Revealing formatting beside an active text range keeps the same
        // editor mounted. Replacing another panel still needs every guard.
        let revealType = panel == .inspector && overlay == nil && layoutWorkspace?.model.textDraft != nil
        guard canChangeStudioPresentation(revealingTextInspector: revealType) else { return }
        clearRefusal()
        preparePanelFocusMove()
        overlay = panel
        applyShellLayout()
    }

    @IBAction func toggleInspector(_ sender: Any?) {
        guard !isSceneVisible, canPresentInspector() else { return }
        if drawingPage { togglePagePanel(.inspector); return }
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
        guard !isSceneVisible, canMovePanel() else { return }
        if drawingPage { togglePagePanel(.layers); return }
        if studio.mode != .workbench {
            guard switchStudio(to: .workbench) else { return }
            if isLayersVisible { return }
        }
        if layersContext?.hasPendingFields == true { refuse("Layers"); return }
        if inspector?.hasPendingEdits == true, window?.frame.width ?? 0 < MapShellLayout.inspectorCollapseWidth {
            refuse("inspector"); return
        }
        clearRefusal()
        if window?.frame.width ?? 0 < MapShellLayout.sidebarCollapseWidth {
            if hasPendingTableFilter && overlay != .layers { refuse("table"); return }
            overlay = overlay == .layers ? nil : .layers
        }
        else { shellPreferences.sidebarRequested.toggle() }
        applyShellLayout(); savePreferences()
    }
    func dismissOverlay() {
        guard canMovePanel() else { return }
        if overlay == .inspector, inspector?.hasPendingEdits == true { refuse("inspector"); return }
        if overlay == .layers, layersContext?.hasPendingFields == true { refuse("Layers"); return }
        if overlay == .layers, isLayoutVisible, inspector?.document.pendingEdits.hasPendingEdits == true {
            refuse("Layout"); return
        }
        let ownsFocus = (window?.firstResponder as? NSView).map { responder in
            shell.map { responder.isDescendant(of: $0.overlayBody) } ?? false
        } ?? false
        if ownsFocus { preparePanelFocusMove() }
        overlay = nil; clearRefusal(); applyShellLayout()
        if ownsFocus || (isLayoutVisible && window?.firstResponder === window) {
            if isLayoutVisible { layoutWorkspace?.model.focusPageCanvas?() }
            else { window?.makeFirstResponder(canvas?.view) }
        }
    }
    override func cancelOperation(_ sender: Any?) {
        // Field composition/menu/drag gets first refusal via the responder
        // chain. This handler only hides presentation; it owns no cancellation.
        guard let window, window.attachedSheet == nil else { return }
        if composingField != nil { return }
        if studio.review?.cancelPan() == true { return }
        if canvas?.cancelCanvasGesture() == true { return }
        // Initial visibility does not own Escape. Only this window's focused
        // composer can dismiss itself ahead of a compact shell overlay.
        if composerPresentation.isPresented,
           let field = window.firstResponder as? AgentComposerTextView,
           let composer = assistantHost, field.isDescendant(of: composer) {
            dismissAsk()
            return
        }
        // The permission question hides after a focused composer and before
        // a compact shell overlay and the proposal card; Escape never
        // answers it (D2, #508). The toolbar pill shows it again.
        if let chat = inspector?.document.chatModel, chat.protectionQuestion != nil, chat.isPermissionQuestionVisible {
            chat.hidePermissionQuestion(); return
        }
        if overlay != nil { dismissOverlay(); return }
        if let proof = studio.review?.terrainProof, proof.open {
            proof.close()
            return
        }
        if let review = studio.review, review.printReview {
            review.endPrintReview()
            return
        }
        if let review = studio.review, review.comparing {
            review.comparing = false
            return
        }
        if inspector?.document.proposalModel.isCardVisible == true {
            inspector?.document.proposalModel.hideCard(); return
        }
    }

    private func dismissAsk() {
        guard let window else { return }
        composerPresentation.hide()
        preparePanelFocusMove()
        if let previous = composerPreviousResponder, previous.window === window,
           !previous.isHiddenOrHasHiddenAncestor, window.makeFirstResponder(previous) {
            if let text = window.firstResponder as? NSTextView, let selection = composerSelection,
               selection.allSatisfy({ NSMaxRange($0.rangeValue) <= text.string.utf16.count }) {
                text.selectedRanges = selection
            }
        } else if isLayoutVisible {
            layoutWorkspace?.model.focusPageCanvas?()
        } else { window.makeFirstResponder(canvas?.view) }
        composerPreviousResponder = nil
        composerSelection = nil
    }

    @IBAction func askAssistant(_ sender: Any?) { presentAsk(refresh: false) }

    private func presentAsk(refresh: Bool) {
        guard acceptsAsk, canMovePanel(), let document = inspector?.document else { return }
        mountAssistantInEditor()
        prepareComposerFocusMove()
        let layout = isLayoutVisible ? layoutWorkspace?.model : nil
        layout?.publishActivePage()
        if let layout, let item = layout.selection.items.first, let geometry = layout.pageGeometry {
            composerPresentation.alignLeading = geometry.viewRect(item.bounds).midX > layout.canvasSize.width / 2
        } else { composerPresentation.alignLeading = false }
        if refresh || document.chatModel.composer.isEmpty || composerPresentation.subject == nil {
            composerPresentation.subject = StudioAskSubject(document: document, layout: layout)
        }
        let alreadyOpen = composerPresentation.isPresented
        composerPresentation.showAndFocus()
        if alreadyOpen { composerPresentation.checkProfile(for: document.chatModel) }
    }

    /// Mouse-down reaches the overlay before Ask fires. The second call must
    /// not replace the remembered editor with the window that parked it.
    private func prepareComposerFocusMove() {
        guard canMovePanel(), let responder = window?.firstResponder as? NSView else { return }
        if let overlay = assistantHost, responder.isDescendant(of: overlay) { return }
        let text = responder as? NSTextView
        if let text, text.isFieldEditor {
            composerPreviousResponder = text.delegate as? NSView
        } else {
            composerPreviousResponder = responder
        }
        composerSelection = text?.selectedRanges
        preparePanelFocusMove()
    }
    private var runningRecipe: TerrainWorkspaceController? {
        guard isProcessingVisible, let workspace = processingWorkspace, workspace.running else { return nil }
        return workspace
    }

    @IBAction func stopAssistant(_ sender: Any?) {
        if sender is NSMenuItem, let runningRecipe { runningRecipe.stopRecipe(); return }
        guard let model = inspector?.document.chatModel, model.canStop else { return }
        model.stop()
    }
    /// Extra responder eligibility never substitutes for the proposal's own
    /// source/revision/admission checks or accepts pending text.
    var acceptsAssistantProposalShortcut: Bool {
        // The catalog hides the Assistant tab and its proposal card: ⌘↩ there
        // must never commit a proposal the user cannot see (#52).
        guard hasMapCommandTarget, let window, overlay == nil, !hasPendingTableFilter,
              inspector?.document.proposalModel.isCardVisible == true,
              inspector?.hasPendingEdits != true, layersContext?.hasPendingFields != true,
              canvas?.hasActiveCanvasGesture != true else { return false }
        if window.firstResponder is NSText { return false }
        return true
    }
    @IBAction func applyAssistantProposal(_ sender: Any?) {
        guard acceptsAssistantProposalShortcut, let model = inspector?.document.proposalModel,
              let review = model.review else { return }
        Task { [weak self] in
            guard let self, self.acceptsAssistantProposalShortcut,
                  self.inspector?.document.proposalModel === model, model.canApply else { return }
            await model.apply(review: review)
        }
    }
    @IBAction func toggleAssistantComparison(_ sender: Any?) {
        guard acceptsAssistantProposalShortcut, let model = inspector?.document.proposalModel,
              model.hasComparison, !model.isBusy else { return }
        model.showingAfter.toggle()
    }
    @IBAction func showStyle(_ sender: Any?) { showInspector(tab: .style) }
    @IBAction func showData(_ sender: Any?) { showInspector(tab: .data) }
    @IBAction func showHistory(_ sender: Any?) { showInspector(tab: .history) }
    @IBAction func toggleLabels(_ sender: Any?) {
        guard allowsCanvasTool else { return }
        canvas?.toggleLabels(sender)
    }
    @objc private func chooseCanvasTool(_ sender: NSSegmentedControl) {
        defer { sender.selectedSegment = canvas?.anchorsMode == true ? 2 : canvas?.labelsMode == true ? 1 : 0 }
        guard allowsCanvasTool else { return }
        if sender.selectedSegment == 2 { chooseAnchors(sender) } else { canvas?.setLabelsMode(sender.selectedSegment == 1) }
    }
    @IBAction func toggleAttributeTable(_ sender: Any?) {
        guard !isSceneVisible, canMovePanel() else { return }
        if studio.mode != .workbench {
            guard switchStudio(to: .workbench) else { return }
            if attributeTable?.isCollapsed == false { return }
        }
        guard let attributeTable else { return }
        if !attributeTable.isCollapsed && hasPendingTableFilter { refuse("table"); return }
        attributeTable.isCollapsed.toggle()
        applyShellLayout()
    }
    private func showAttributeTable() { attributeTable?.isCollapsed = false; applyShellLayout() }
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
        guard studio.mode != .proof, !isSceneVisible else { return nil }
        switch operationID {
        case "host.view.toggle_labels_tool":
            guard allowsCanvasTool, let canvas else { return nil }
            toggleLabels(nil)
            return .labelsTool(active: canvas.labelsMode)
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
        if routeProofZoom(0) { return }
        guard allowsViewportCommand else { return }
        if isLayoutVisible { layoutWorkspace?.model.fitPage() } else { canvas?.zoomToFit(sender) }
    }
    @IBAction func zoomIn(_ sender: Any?) {
        if routeProofZoom(1) { return }
        guard allowsViewportCommand else { return }
        if isLayoutVisible { layoutWorkspace?.model.zoom(in: true) } else { canvas?.zoomIn(sender) }
    }
    @IBAction func zoomOut(_ sender: Any?) {
        if routeProofZoom(-1) { return }
        guard allowsViewportCommand else { return }
        if isLayoutVisible { layoutWorkspace?.model.zoom(in: false) } else { canvas?.zoomOut(sender) }
    }
    /// View › Go to Place… (⇧⌘G) and the composer's Go to Place… button
    /// (#56): find a place through Apple Maps and frame it, one Undo step.
    /// Only the typed name is sent; composer text never is.
    @IBAction func goToPlace(_ sender: Any?) {
        guard !isSceneVisible else { return }
        if isCatalogVisible || isLayoutVisible || isProcessingVisible { showMap() }
        // showMap refuses while a panel holds an unfinished field.
        guard !isCatalogVisible, !isLayoutVisible, !isProcessingVisible else { return }
        canvas?.presentPlaceSearch()
    }
    func validateMenuItem(_ item: NSMenuItem) -> Bool {
        if item.action == #selector(showActivity(_:)) { return window?.attachedSheet == nil }
        if item.action == #selector(toggleScenes(_:)) {
            item.state = isSceneVisible ? .on : .off
            return window?.attachedSheet == nil
        }
        if let enabled = validateCanvasCommand(item) { return enabled }
        if item.action == #selector(chooseStudioMode(_:)), let choice = StudioMode(rawValue: item.tag) {
            item.state = !isCatalogVisible && !isProcessingVisible && choice == studio.mode ? .on : .off
            return window?.attachedSheet == nil && (!targetsScene || choice == .workbench)
        }
        if isSceneVisible, let action = item.action,
           ![#selector(toggleLayout(_:)), #selector(toggleCatalog(_:)), #selector(toggleProcessing(_:)),
             #selector(stopAssistant(_:)), Selector(("undo:")), Selector(("redo:"))].contains(action) {
            if action == #selector(exportMap(_:)) { item.title = "Export…" }
            item.state = .off
            return false
        }
        if studio.mode == .proof, let action = item.action,
           ![ #selector(toggleLayout(_:)), #selector(toggleCatalog(_:)), #selector(toggleProcessing(_:)),
              #selector(toggleInspector(_:)), #selector(toggleLayersSidebar(_:)), #selector(stopAssistant(_:)),
              #selector(showAssistant(_:)), #selector(exportMap(_:)), #selector(exportPages(_:)) ].contains(action) {
            return false
        }
        if item.action == #selector(MapDocument.copyAsSVG(_:)) {
            guard let window, window.attachedSheet == nil, !(window.firstResponder is NSTextView) else { return false }
            if isLayoutVisible { return clipboardModel?.canCopyArtwork == true }
            guard allowsCanvasTool else { return false }
            return (document as? MapDocument)?.validateMenuItem(item) ?? false
        }
        if item.action == #selector(NSText.copy(_:)) { return clipboardModel?.canCopyArtwork == true }
        if item.action == #selector(NSText.cut(_:)) { return clipboardModel?.canCutArtwork == true }
        if item.action == #selector(NSText.paste(_:)) || item.action == #selector(pasteArtworkInPlace(_:)) {
            return clipboardModel?.canPasteArtwork == true
        }
        if item.action == #selector(exportPages(_:)) { return canExportPages }
        if item.action == #selector(exportMap(_:)) {
            item.title = switch fileExportRoute {
            case .map: "Export Map…"
            case .pages: "Export Pages…"
            case .unavailable: "Export…"
            }
            return canExportMapOrPages
        }
        if item.action == #selector(askAssistant(_:)) || item.action == #selector(showAssistant(_:)) {
            return acceptsAsk
        }
        if item.action == #selector(stopAssistant(_:)) {
            item.title = runningRecipe == nil ? "Stop Assistant" : "Stop Recipe"
            return runningRecipe != nil || inspector?.document.chatModel.canStop == true
        }
        if item.action == #selector(applyAssistantProposal(_:)) { return acceptsAssistantProposalShortcut && inspector?.document.proposalModel.canApply == true }
        if item.action == #selector(toggleAssistantComparison(_:)) { return acceptsAssistantProposalShortcut && inspector?.document.proposalModel.hasComparison == true && inspector?.document.proposalModel.isBusy == false }
        if item.action == #selector(showSymbols(_:)) || item.action == #selector(showTextStyles(_:)) { return isLayoutAvailable && window?.attachedSheet == nil }
        if item.action == #selector(addLegend(_:)) || item.action == #selector(addScaleBar(_:))
            || item.action == #selector(addNorthArrow(_:)) { return canAddLegend }
        if item.action == #selector(addMapFrame(_:)) { return canAddMapFrame }
        if item.action == #selector(insertTerrainFrame(_:)) { return canInsertTerrainFrame }
        if item.action == #selector(reviewTerrainLabels(_:)) {
            return isLayoutVisible && layoutWorkspace?.model.canReviewLettering == true
        }
        if item.action == #selector(requireTerrainFeatures(_:)) || item.action == #selector(reviewTerrainRoutes(_:)) {
            return isLayoutVisible && layoutWorkspace?.model.canRequireFeatures == true
        }
        if item.action == #selector(toggleLayoutSnapping(_:)) {
            item.state = layoutWorkspace?.model.snapping == true ? .on : .off
            return isLayoutVisible && layoutWorkspace?.model.selectedPage != nil
        }
        if item.action == #selector(groupLayoutItems(_:)) { return isLayoutVisible && layoutWorkspace?.model.canGroup == true }
        if item.action == #selector(ungroupLayoutItems(_:)) { return isLayoutVisible && layoutWorkspace?.model.canUngroup == true }
        if item.action == #selector(goToPlace(_:)) { return !isLayoutVisible && !isProcessingVisible }
        if item.action == #selector(insertFireFinder(_:)) { return canAddMapFrame }
        if item.action == #selector(transformAndAlignArtwork(_:)) {
            return canAddMapFrame && layoutWorkspace?.model.canOpenPrecision == true
                && layoutWorkspace?.model.selection.isEmpty == false
        }
        if item.action == #selector(addLocatorFrame(_:)) { return canAddLocatorFrame }
        if item.action == #selector(editMapContents(_:)) {
            item.title = layoutWorkspace?.model.selectedTerrainItem == nil ? "Edit Map Contents" : "Edit Terrain Contents"
            return canEditMapContents
        }
        if item.action == #selector(editArtworkEffects(_:)) { return isLayoutVisible && layoutWorkspace?.model.selection.items.count == 1 }
        if item.action == #selector(editLayerEffects(_:)) { return !isLayoutVisible && (document as? MapDocument)?.state.selectedLayerIDs.count == 1 }
        if item.action == #selector(placeImage(_:)) { return canPlaceImage }
        if item.action == #selector(importEditableSVG(_:)) { return isLayoutVisible && layoutWorkspace?.model.canImportSVG == true }
        if item.action == #selector(placeLinkedImage(_:)) { return canPlaceImage && (document as? MapDocument)?.isLocked == false }
        let tabs: [Selector: MapInspectorTab] = [#selector(showStyle(_:)): .style, #selector(showData(_:)): .data,
            #selector(showHistory(_:)): .history]
        if let tab = item.action.flatMap({ tabs[$0] }) { item.state = inspector?.selectedTab == tab ? .on : .off }
        else if item.action == #selector(toggleInspector(_:)) { item.state = layoutState.inspectorDocked || overlay == .inspector ? .on : .off }
        else if item.action == #selector(toggleLayersSidebar(_:)) {
            item.title = isLayoutVisible ? "Toggle Pages and Items" : "Toggle Layers Sidebar"
            item.state = isLayersVisible ? .on : .off
        }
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
            control.setToolTip("Pan the map. Press H on the canvas.", forSegment: 0)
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
                    self?.showAssistant(nil)
                }, onActivity: { [weak self] in self?.showActivity(nil) }))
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
            let button = NSButton(image: NSImage(systemSymbolName: symbol, accessibilityDescription: title) ?? NSImage(), target: self, action: action)
            button.bezelStyle = .texturedRounded; button.setAccessibilityLabel(title); button.toolTip = title
            item.view = button
        }
        return item
    }
}
