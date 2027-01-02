// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import SwiftUI

/// A presentation of the current editor, independent of the map/page choice.
enum StudioMode: Int, CaseIterable {
    case workbench, drawing, proof

    var title: String {
        switch self {
        case .workbench: "Workbench"
        case .drawing: "Drawing Board"
        case .proof: "Proof Room"
        }
    }
    var key: String { String(rawValue + 1) }
    var icon: String {
        switch self {
        case .workbench: "rectangle.split.3x1"
        case .drawing: "pencil.tip"
        case .proof: "doc.text.magnifyingglass"
        }
    }
}

@MainActor
final class StudioPresentation {
    let renderer = StudioMapRenderer()
    var review: StudioProofSession?
    var mode: StudioMode = .workbench
    var switching = false
    var restoreTable = false
    var restoreComposer = false
    var restoreOverlay: MapShellOverlay?
    var restoreLayout = false
    weak var restoreFocus: NSView?
    var taskOrigin: (workspace: MapWorkspace, mode: StudioMode)?
    weak var item: NSToolbarItem?
    let segments = NSSegmentedControl(labels: StudioMode.allCases.map(\.title), trackingMode: .selectOne,
                                       target: nil, action: nil)
    let popup = NSPopUpButton(frame: .zero, pullsDown: true)

    func updateToolbar(width: CGFloat, task: Bool, scene: Bool = false) {
        guard let item else { return }
        let compact = width < MapShellLayout.inspectorCollapseWidth
        let desired: NSView = compact ? popup : segments
        for choice in StudioMode.allCases where choice != .workbench {
            segments.setEnabled(!scene, forSegment: choice.rawValue)
            popup.menu?.item(withTag: choice.rawValue)?.isEnabled = !scene
        }
        segments.selectedSegment = task ? -1 : mode.rawValue
        let title = task ? "Studio" : mode.title
        if popup.title != title {
            popup.title = title
            popup.setAccessibilityValue(title)
            popup.invalidateIntrinsicContentSize()
        }
        if item.view !== desired { item.view = desired }
    }
}

extension MapWindowController {
    static let studioToolbar = NSToolbarItem.Identifier("StudioMode")

    func makeStudioToolbarItem() -> NSToolbarItem {
        let item = NSToolbarItem(itemIdentifier: Self.studioToolbar)
        item.label = "Studio"
        item.visibilityPriority = .user
        let control = studio.segments
        control.target = self
        control.action = #selector(chooseStudioMode(_:))
        control.setAccessibilityLabel("Studio mode")
        let popup = studio.popup
        popup.setAccessibilityLabel("Studio mode")
        popup.removeAllItems()
        popup.addItem(withTitle: "Studio")
        for mode in StudioMode.allCases {
            control.setToolTip("\(mode.title)  ⌘\(mode.key)", forSegment: mode.rawValue)
            let choice = NSMenuItem(title: mode.title, action: #selector(chooseStudioMode(_:)), keyEquivalent: "")
            choice.target = self
            choice.tag = mode.rawValue
            choice.image = NSImage(systemSymbolName: mode.icon, accessibilityDescription: nil)
            popup.menu?.addItem(choice)
        }
        studio.item = item
        updateStudioTools()
        return item
    }

    var isSceneVisible: Bool { catalogWorkspace?.mapCenter?.workspace == .scenes }
    var targetsScene: Bool {
        isSceneVisible || ((isCatalogVisible || isProcessingVisible) && studio.taskOrigin?.workspace == .scenes)
    }

    @IBAction func toggleScenes(_ sender: Any?) {
        if isSceneVisible { showMap() } else { showScenes() }
    }

    func showScenes() {
        guard !isSceneVisible, let sceneModel, let center = catalogWorkspace?.mapCenter,
              canChangeStudioPresentation() else { return }
        if isCatalogVisible || isProcessingVisible { showMap() }
        guard !isCatalogVisible, !isProcessingVisible, switchStudio(to: .workbench),
              !isLayoutVisible || leaveLayout() else { return }
        clearRefusal()
        preparePanelFocusMove()
        setOverlay(nil)
        composerPresentation.hide()
        center.show(.scenes)
        sceneModel.activate()
        applyShellLayout()
    }

    @IBAction func chooseStudioMode(_ sender: Any?) {
        let tag = (sender as? NSSegmentedControl)?.selectedSegment ?? (sender as? NSMenuItem)?.tag
        guard let tag, let choice = StudioMode(rawValue: tag) else { return }
        switchStudio(to: choice)
    }

    /// Dismissing a task must not submit a draft, finish a pointer edit or
    /// accept a partial IME composition as a side effect of resigning focus.
    func canChangeStudioPresentation(revealingTextInspector: Bool = false) -> Bool {
        guard let window, window.attachedSheet == nil, let document = inspector?.document,
              !document.engine.documentLifecycleControl().isClosed() else { return false }
        if (window.firstResponder as? NSTextView)?.hasMarkedText() == true { refuse("text"); return false }
        if layersContext?.hasPendingFields == true { refuse("Layers"); return false }
        if inspector?.hasPendingEdits == true { refuse(isLayoutVisible ? "Layout" : "inspector"); return false }
        if hasPendingTableFilter { refuse("table"); return false }
        if document.terrainEdits.hasPendingEdits { refuse("terrain"); return false }
        if canvas?.hasActiveCanvasGesture == true { refuse("canvas"); return false }
        if isLayoutVisible, let page = layoutWorkspace?.model,
           page.hasPreflightGesture || page.textDraft?.composing == true ||
           (!revealingTextInspector && (page.textDraft != nil || page.typographyDraftPending)) ||
           page.guideDrag != nil || page.activeFrameAnchorEditor?.hasDrag == true {
            refuse("Layout"); return false
        }
        return true
    }

    @discardableResult
    func switchStudio(to destination: StudioMode) -> Bool {
        defer { updateStudioTools() }
        let task = isCatalogVisible || isProcessingVisible
        // S01 supplies only a summary. Never let a scene shortcut reach
        // the parked map's Drawing Board or Proof Room.
        guard !targetsScene || destination == .workbench else { return false }
        if !task && studio.mode == destination { return true }
        guard canChangeStudioPresentation(), let model = layoutWorkspace?.model,
              let center = catalogWorkspace?.mapCenter else { return false }
        if task {
            let origin = studio.taskOrigin?.workspace
            showMap()
            guard !isCatalogVisible && !isProcessingVisible else { return false }
            if origin == .scenes {
                showScenes()
                return isSceneVisible
            }
            if origin == .layout && isLayoutAvailable { showLayout() }
        }
        clearRefusal()
        let old = studio.mode
        if old == .workbench && destination != .workbench {
            studio.restoreOverlay = overlay
            studio.restoreLayout = isLayoutVisible
            let focus = window?.firstResponder as? NSView
            // The window's field editor can be borrowed by another control.
            // Restore only the actual control or a retained view in our window.
            if let editor = focus as? NSTextView, editor.isFieldEditor {
                studio.restoreFocus = editor.delegate as? NSView
            } else {
                studio.restoreFocus = focus
            }
        }
        preparePanelFocusMove()
        studio.switching = true
        defer { studio.switching = false }
        let restoring = old != .workbench && destination == .workbench && studio.restoreLayout == isLayoutVisible
        setOverlay(restoring ? studio.restoreOverlay : nil)
        studio.mode = destination
        if old == .workbench && destination != .workbench {
            parkStudioTable(true)
            studio.restoreComposer = composerPresentation.isPresented
        }
        if destination != .workbench { composerPresentation.hide() }
        if old != .workbench && destination == .workbench {
            parkStudioTable(false)
            if !isLayoutVisible { composerPresentation.isPresented = studio.restoreComposer }
        }
        if destination == .proof {
            model.cancelArtworkExchange()
            let session = StudioProofSession(origin: old, pageID: isLayoutVisible ? model.selectedPage?.id : nil,
                frame: isLayoutVisible ? model.selectedFrameItem?.id : nil,
                layoutAvailable: isLayoutAvailable, mapSize: model.document.state.canvasSize)
            session.plates.hidden = model.document.proof.plates.hidden
            session.plates.overprint = model.document.proof.plates.overprint
            studio.review = session
            let proof = StudioReview(model: model, session: session, renderer: studio.renderer, close: { [weak self] in
                guard let self, studio.review === session else { return }
                switchStudio(to: session.origin)
            }, create: { [weak self] paper, landscape in
                guard let self, studio.review === session, isLayoutAvailable,
                      switchStudio(to: .workbench) else { return }
                showLayout()
                guard isLayoutVisible else { return }
                model.addPage(paper, landscape: landscape)
            })
            center.showReview(NSHostingController(rootView: proof))
        } else {
            studio.review?.terrainProof.close()
            studio.review = nil
            center.showReview(nil)
        }
        applyShellLayout()
        if restoring, let window, let prior = studio.restoreFocus, prior.window === window,
           !prior.isHiddenOrHasHiddenAncestor, window.makeFirstResponder(prior) {
            return true
        }
        if destination != .proof {
            if isLayoutVisible { model.focusPageCanvas?() }
            else if let view = canvas?.view, !view.isHiddenOrHasHiddenAncestor { window?.makeFirstResponder(view) }
        }
        return true
    }

    /// The task can replace another task. Keep the first editor as the return
    /// target until a deliberate choice of Map, Layout or a Studio mode.
    func prepareStudioTask() -> Bool {
        if isProcessingVisible || isCatalogVisible { return canChangeStudioPresentation() }
        guard let origin = catalogWorkspace?.mapCenter?.workspace else { return false }
        let mode = studio.mode
        guard canChangeStudioPresentation(), switchStudio(to: .workbench) else { return false }
        if isSceneVisible { showMap() }
        studio.taskOrigin = (origin, mode)
        return true
    }

    func returnFromStudioTask() {
        guard isCatalogVisible || isProcessingVisible else { return }
        switchStudio(to: studio.taskOrigin?.mode ?? .workbench)
    }
}
