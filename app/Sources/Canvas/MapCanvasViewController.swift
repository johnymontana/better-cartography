// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import MetalKit
import SwiftUI

/// Owns the canvas view, the viewport (pan/zoom) and the canvas renderer.
/// Gestures move `extent` and ask for a frame; the engine draws the moving
/// extent from its cached scene (live frames). When the view decides the
/// gesture is over, the extent is committed to the project as one undo step
/// and the next frame (a settled one) asks the engine's render thread for a
/// scene built for it, drawing the cached one meanwhile; the renderer redraws
/// when the new scene is ready.
final class MapCanvasViewController: NSViewController {
    private let document: MapDocument
    private weak var permissionSurface: AgentPermissionHostingView?
    let assistantOverlay: AgentCanvasOverlayHostingView?
    var beforeComposerFocusMove: (() -> Void)?
    private let renderer: MapCanvasRenderer
    private var canvas: MapCanvasView?
    private var observing = false
    weak var table: AttributeTableModel?
    let inspection = CanvasInspection()
    let board = BoardPresentation()
    private var lastCanvasSize: CGSize = .zero
    private var labelEditor: CanvasLabelEditor?
    private(set) lazy var anchorEditor = RepresentationAnchorEditor(document: document, followsCanvasFrames: true)
    private var anchorBar: NSView?
    private(set) var anchorsMode = false
    private var settledAnchorSurface: RepresentationAnchorSurface?
    var onLabelsModeChanged: ((Bool) -> Void)?
    private(set) var labelsMode = false

    /// The extent on screen. During a gesture it runs ahead of the engine's
    /// view; `commitExtent` pushes it.
    private(set) var extent: ViewExtent {
        didSet {
            inspection.suspend()
            renderer.extent = extent
            redraw()
        }
    }

    /// The engine's view as this controller last saw it. When a refresh
    /// brings a different one, the view changed behind the canvas (undo,
    /// Zoom to Fit, reading a file) and the canvas shows it.
    private var committedExtent: ViewExtent
    private var placePopover: NSPopover?

    /// A gesture has moved `extent` and not committed it yet; its frames are
    /// drawn live, from the cached scene.
    private var gestureActive = false {
        didSet {
            renderer.live = gestureActive
            if gestureActive { labelEditor?.suspend(); anchorEditor.retire() }
        }
    }

    init(document: MapDocument, assistantOverlay: AgentCanvasOverlayHostingView? = nil) {
        self.document = document
        self.assistantOverlay = assistantOverlay ?? AgentCanvasOverlayHostingView(
            rootView: AgentCanvasOverlay(document: document, presentation: AgentComposerPresentation()))
        self.extent = document.state.extent
        self.committedExtent = document.state.extent
        self.renderer = MapCanvasRenderer(
            engine: document.engine, queue: CanvasGPU.queue, extent: document.state.extent)
        super.init(nibName: nil, bundle: nil)
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError("not used") }

    /// The strip lives outside the fitted map. A narrow table split cannot
    /// hide a selected feature behind it or pan the map through its controls.
    func makeSurface() -> NSViewController {
        let surface = NSViewController()
        surface.view = NSView(frame: NSRect(x: 0, y: 0, width: 900, height: 628))
        surface.addChild(self)
        loadViewIfNeeded()
        let map = self.view
        map.translatesAutoresizingMaskIntoConstraints = false
        surface.view.addSubview(map)
        anchorEditor.tableSelection = { [weak self] in self?.selected }
        board.drawOnPage = { [weak self] in
            guard let owner = self?.studioWindow, owner.allowsCanvasTool, owner.canChangeStudioPresentation() else { return }
            owner.showLayout()
            if owner.isLayoutVisible { owner.layoutWorkspace?.model.chooseTool(.pen) }
        }
        board.viewScale = { [weak self] scale in self?.zoomToDrawing(scale) }
        let header = NSHostingView(rootView: BoardContext(board: board, document: document, inspection: inspection, anchors: anchorEditor))
        header.sizingOptions = []
        header.translatesAutoresizingMaskIntoConstraints = false
        header.setAccessibilityIdentifier("board-context")
        header.isHidden = true
        surface.view.addSubview(header)
        let height = header.heightAnchor.constraint(equalToConstant: 0)
        board.header = header
        board.headerHeight = height
        board.focus = { [weak self] in
            guard let self, board.active else { return }
            view.window?.makeFirstResponder(view)
        }
        board.locate = { [weak self] in self?.studioWindow?.zoomToSelection(nil) }
        board.choose = { [weak self] tool in self?.chooseBoardTool(tool) }
        let light = NSHostingView(rootView: StudioLightPanel(document: document, board: board))
        light.sizingOptions = []
        light.translatesAutoresizingMaskIntoConstraints = false
        light.isHidden = true
        light.setAccessibilityIdentifier("relief-light")
        surface.view.addSubview(light)
        let lightWidth = light.widthAnchor.constraint(equalToConstant: 0)
        board.lightWidth = lightWidth
        board.lightHost = light
        board.showLight = { [weak self] layer in self?.showRelief(layer) }
        let hud = NSHostingView(rootView: CanvasStatusBar(document: document, model: inspection, board: board,
            zoom: { [weak self] step in
                if step == 0 { self?.zoomToFit(nil) }
                else if step < 0 { self?.zoomOut(nil) }
                else { self?.zoomIn(nil) }
            }, locate: { [weak self] in self?.zoomToSelection() }, retry: { [weak self] in self?.redraw() }))
        hud.sizingOptions = []
        hud.translatesAutoresizingMaskIntoConstraints = false
        hud.setAccessibilityIdentifier("map-status")
        surface.view.addSubview(hud)
        NSLayoutConstraint.activate([
            header.topAnchor.constraint(equalTo: surface.view.topAnchor),
            header.leadingAnchor.constraint(equalTo: surface.view.leadingAnchor),
            header.trailingAnchor.constraint(equalTo: surface.view.trailingAnchor),
            height,
            map.topAnchor.constraint(equalTo: header.bottomAnchor),
            map.leadingAnchor.constraint(equalTo: surface.view.leadingAnchor),
            map.trailingAnchor.constraint(equalTo: light.leadingAnchor),
            light.topAnchor.constraint(equalTo: map.topAnchor),
            light.bottomAnchor.constraint(equalTo: map.bottomAnchor),
            light.trailingAnchor.constraint(equalTo: surface.view.trailingAnchor),
            lightWidth,
            map.bottomAnchor.constraint(equalTo: hud.topAnchor),
            hud.leadingAnchor.constraint(equalTo: surface.view.leadingAnchor),
            hud.trailingAnchor.constraint(equalTo: surface.view.trailingAnchor),
            hud.bottomAnchor.constraint(equalTo: surface.view.bottomAnchor),
            hud.heightAnchor.constraint(equalToConstant: CanvasStatusBar.height),
        ])
        return surface
    }

    override func loadView() {
        let v = MapCanvasView(frame: NSRect(x: 0, y: 0, width: 900, height: 600), device: CanvasGPU.device)
        v.delegate = renderer
        v.permitsInput = { [weak self] in self?.allowsInput == true }
        let permitsDrop = { [weak self] in
            guard let self else { return false }
            return studioWindow?.allowsCanvasTool == true && studioWindow?.studio.mode == .workbench
        }
        v.permitsFileDrop = permitsDrop
        v.onDropFiles = { [weak self] files in
            guard let self, permitsDrop() else { return false }
            return document.receiveLocalInput(files, inspect: true)
        }
        v.onCancelLabelGesture = { [weak self] in self?.cancelCanvasGesture() == true }
        v.onProposalEscape = { [weak self] in
            guard let self else { return false }
            // A mounted canvas shares its actual window's shell/editor Escape
            // priority. Only a standalone canvas uses the card-only fallback.
            let chat = document.chatModel
            let permissionVisible = chat.protectionQuestion != nil && chat.isPermissionQuestionVisible
            if let window = view.window, let owner = window.windowController as? MapWindowController {
                guard owner.canvas === self else { return false }
                guard window.attachedSheet != nil || owner.overlay != nil || permissionVisible
                        || document.proposalModel.isCardVisible else { return false }
                owner.cancelOperation(nil); return true
            }
            // Escape hides the permission question first; it never answers it (D2, #508).
            if permissionVisible {
                chat.hidePermissionQuestion(); return true
            }
            guard document.proposalModel.hasCard, document.proposalModel.isCardVisible else { return false }
            document.proposalModel.hideCard(); return true
        }
        let marquee = CanvasMarquee(frame: v.bounds)
        marquee.autoresizingMask = [.width, .height]
        v.addSubview(marquee)
        inspection.overlay = marquee
        marquee.didChange = { [weak self] in self?.placeBoardTools() }
        v.onPointer = { [weak self] point in self?.inspection.pointer = point }
        v.onInspect = { [weak self] point in self?.inspect(point) }
        v.onBackingChanged = { [weak self] in
            self?.inspection.pointer = nil
            self?.suspendFrame()
        }
        let overlay = LabelOverlayView(frame: v.bounds)
        overlay.autoresizingMask = [.width, .height]
        overlay.onBounds = { [weak self] bounds in
            self?.board.labelBounds = bounds
            self?.placeBoardTools()
        }
        v.addSubview(overlay)
        let nodes = MapRepresentationOverlayHost(rootView: MapRepresentationDrawing(editor:anchorEditor))
        nodes.frame = v.bounds; nodes.autoresizingMask = [.width, .height]
        v.addSubview(nodes)
        let bar = NSHostingView(rootView:RepresentationAnchorBar(editor:anchorEditor))
        bar.translatesAutoresizingMaskIntoConstraints = false
        v.addSubview(bar)
        NSLayoutConstraint.activate([bar.leadingAnchor.constraint(equalTo:v.leadingAnchor,constant:10),
                                     bar.topAnchor.constraint(equalTo:v.topAnchor,constant:10),
                                     bar.widthAnchor.constraint(lessThanOrEqualTo:v.widthAnchor,constant:-20)])
        bar.isHidden = true; anchorBar = bar
        v.onAnchorDown = { [weak self] p in
            guard let self, !gestureActive, allowsInput,
                  let surface = anchorSurface, settledAnchorSurface == surface else { return }
            anchorEditor.activate(surface); anchorEditor.down(p)
        }
        v.onAnchorDrag = { [weak self] p in
            guard let self, allowsInput else { _ = self?.anchorEditor.cancel(); return }
            anchorEditor.drag(to: p)
        }
        v.onAnchorUp = { [weak self] p in
            guard let self, allowsInput else { _ = self?.anchorEditor.cancel(); return }
            anchorEditor.up(at: p)
        }
        v.onAnchorEscape = { [weak self] in self?.anchorEditor.cancel() == true }
        v.onChooseAnchors = { [weak self] in
            guard let self, self.acceptsToolKey else { return }
            self.setAnchorsMode()
        }
        v.onChoosePan = { [weak self] in
            guard let self, self.acceptsToolKey else { return }
            self.setLabelsMode(false)
        }
        let resourceStatus = CanvasResourceStatusView()
        v.addSubview(resourceStatus)
        NSLayoutConstraint.activate([
            resourceStatus.centerXAnchor.constraint(equalTo: v.centerXAnchor),
            resourceStatus.bottomAnchor.constraint(equalTo: v.bottomAnchor, constant: -12),
            resourceStatus.leadingAnchor.constraint(greaterThanOrEqualTo: v.leadingAnchor, constant: 12),
            resourceStatus.trailingAnchor.constraint(lessThanOrEqualTo: v.trailingAnchor, constant: -12),
            resourceStatus.widthAnchor.constraint(lessThanOrEqualToConstant: 600),
        ])
        resourceStatus.onRetry = { [weak v] in v?.needsDisplay = true }
        renderer.onResourceStatus = { [weak resourceStatus] in resourceStatus?.update($0) }
        let editor = CanvasLabelEditor(document: document, overlay: overlay, panel: board.labels)
        editor.registration = { [weak self] in
            self?.settledLabelFrame
        }
        let palette = LabelPaletteHost(rootView: LabelActions(panel: board.labels))
        palette.sizingOptions = []
        palette.setAccessibilityIdentifier("label-actions")
        palette.isHidden = true
        v.addSubview(palette, positioned: .below, relativeTo: resourceStatus)
        board.labels.host = palette
        board.labels.inspectClass = { [weak self] item in
            guard let self, let owner = studioWindow, owner.canvas === self, owner.allowsCanvasTool,
                  board.labels.subject == item, owner.inspector?.hasPendingEdits != true,
                  let frame = registration, frame == inspection.frame,
                  let rule = item.label.rule.flatMap(Int.init(exactly:)),
                  let symbol = item.label.symbol.flatMap(Int.init(exactly:)) else { return }
            owner.showInspector(tab: .style)
            guard owner.studio.mode == .workbench, owner.inspector?.presentedTabs.contains(.style) == true,
                  document.state.revision == frame.revision,
                  document.engine.documentLifecycleControl().incarnationId() == frame.incarnation else { return }
            let target = SelectedLabel(layerID: item.label.layerId, featureID: item.label.featureId)
            document.state.selectedLayerIDs = [target.layerID]
            document.state.labelPlacement = nil
            document.state.selectedLabel = target
            document.state.labelClassRequest = LabelClassRequest(target: target, rule: rule, symbol: symbol,
                incarnation: frame.incarnation, revision: frame.revision)
        }
        v.setAccessibilityElement(true)
        v.setAccessibilityRole(.group)
        v.setAccessibilityLabel("Map canvas")
        v.onFindLabel = { [weak self, weak editor] in
            guard self?.acceptsToolKey == true else { return }
            editor?.findLabel()
        }
        v.onLabelKey = { [weak editor] code, step in
            guard let editor, !editor.hasActiveGesture else { return false }
            if code == 30 || code == 33 { return editor.cycle(forward: code == 30) }
            guard editor.panel.subject != nil else { return false }
            switch code {
            case 123: editor.nudge(-step, 0)
            case 124: editor.nudge(step, 0)
            case 125: editor.nudge(0, step)
            case 126: editor.nudge(0, -step)
            case 36, 76: editor.editNumbers()
            default: return false
            }
            return true
        }
        labelEditor = editor
        editor.permitsInput = { [weak self] in self?.allowsInput == true }
        v.onLabelMouseDown = { [weak self, weak editor] point, clicks in
            guard self?.allowsInput == true else { editor?.cancelDrag(); return }
            editor?.mouseDown(at: point, clickCount: clicks)
        }
        v.onLabelMouseDragged = { [weak self, weak editor] point, shift in
            guard self?.allowsInput == true else { editor?.cancelDrag(); return }
            editor?.mouseDragged(to: point, shift: shift)
        }
        v.onLabelMouseUp = { [weak self, weak editor] point, shift in
            guard self?.allowsInput == true else { editor?.cancelDrag(); return }
            editor?.mouseUp(at: point, shift: shift)
        }
        v.labelContextMenu = { [weak self, weak editor] point in
            guard self?.allowsInput == true else { return nil }
            return editor?.contextMenu(at: point)
        }
        v.onClearLabelSelection = { [weak editor] in editor?.clearSelection() }
        v.onToggleLabels = { [weak self] in
            guard let self, self.acceptsToolKey else { return }
            self.toggleLabels(nil)
        }
        renderer.onUnsettledFrame = { [weak self] in self?.suspendFrame() }
        renderer.onFailure = { [weak self] reason in
            if self?.inspection.failure != reason { self?.inspection.failure = reason }
        }
        renderer.redrawWhenScenesAreReady(in: v)
        renderer.onSceneReady = { [weak self] in self?.document.state.schemas.sceneDidLoad() }
        renderer.onTerrainStatus = { [weak self] status in
            self?.document.state.updateTerrainRenderStatus(status)
        }
        // The style editor shows the warnings of the scene on screen.
        renderer.onSettledFrame = { [weak self] in
            guard let self else { return }
            document.state.updateRenderWarnings(document.engine.lastRenderWarnings())
            if document.engine.lastFrameWasStale() || registration == nil {
                suspendFrame()
            } else {
                settleInspection()
                labelEditor?.refresh()
                settledAnchorSurface = anchorSurface
                if anchorsMode, let surface = settledAnchorSurface { anchorEditor.settleCanvasFrame(surface) }
            }
        }
        v.onPan = { [weak self] dx, dy in self?.pan(dx: dx, dy: dy) }
        v.onMagnify = { [weak self] delta, point in self?.magnify(by: delta, at: point) }
        v.onGestureEnd = { [weak self] in
            guard let self, gestureActive else { return }
            if allowsInput { commitExtent() } else { cancelCanvasGesture() }
        }
        let rail = BoardRailHost(rootView: BoardTools(board: board, document: document, vertical: true))
        rail.sizingOptions = []
        rail.setAccessibilityIdentifier("board-rail")
        rail.isHidden = true
        v.addSubview(rail, positioned: .below, relativeTo: resourceStatus)
        board.rail = rail
        if let assistantOverlay {
            assistantOverlay.frame = v.bounds
            assistantOverlay.autoresizingMask = [.width, .height]
            assistantOverlay.beforeFocusMove = { [weak self] in self?.beforeComposerFocusMove?() }
            v.addSubview(assistantOverlay, positioned: .below, relativeTo: resourceStatus)
        }
        // The #508 permission card sits at the top right, above the composer
        // and proposal card and below resource recovery.
        let permissionOverlay = AgentPermissionHostingView(
            rootView: AgentPermissionOverlay(document: document, chat: document.chatModel))
        permissionSurface = permissionOverlay
        permissionOverlay.frame = v.bounds
        permissionOverlay.autoresizingMask = [.width, .height]
        v.addSubview(permissionOverlay, positioned: .below, relativeTo: resourceStatus)
        canvas = v
        view = v
        observeProposalState()
    }

    /// Reuse the original view and native editor when the window returns
    /// to the map. Recovery and permission prompts keep their front order.
    func restoreMapAssistant() {
        guard let assistantOverlay, let permissionSurface, assistantOverlay.superview !== view else { return }
        assistantOverlay.removeFromSuperview()
        assistantOverlay.frame = view.bounds
        view.addSubview(assistantOverlay, positioned: .below, relativeTo: permissionSurface)
    }

    override func viewDidAppear() {
        super.viewDidAppear()
        // AppKit calls this again whenever the window comes back (after a
        // miniaturize, a tab switch); observe once.
        if !observing {
            observing = true
            observeState()
            observeSelection()
        }
        // The engine is the source of truth: the document may have read a
        // file between init and now.
        syncWithEngine()
        #if DEBUG || CANVAS_METRICS
        startBenchmarkIfRequested()
        #endif
    }

    override func viewWillDisappear() {
        super.viewWillDisappear()
        canvas?.finishPendingGesture()
        suspendFrame()
        anchorEditor.retire()
    }

    override func viewDidLayout() {
        super.viewDidLayout()
        if anchorsMode, let surface = anchorSurface { anchorEditor.activate(surface) }
        // The map scale, which the layer list checks scale ranges at,
        // depends on the canvas size.
        guard lastCanvasSize != view.bounds.size else { return }
        lastCanvasSize = view.bounds.size
        placeBoardTools()
        inspection.pointer = nil
        suspendFrame()
        document.state.setCanvasSize(view.bounds.size, engine: document.engine)
        redraw()
    }

    private var matchesDrawable: Bool {
        guard let canvas, let window = canvas.window else { return false }
        let pixels = canvas.drawableSize
        let size = canvas.bounds.size
        return abs(pixels.width - size.width * window.backingScaleFactor) <= 1 &&
            abs(pixels.height - size.height * window.backingScaleFactor) <= 1
    }

    /// Match the same settled frame that the Labels tool is allowed to pick.
    var settledLabelFrame: CanvasRegistration? {
        guard let frame = inspection.frame, frame == registration else { return nil }
        return frame
    }

    private var registration: CanvasRegistration? {
        guard let canvas, let window = canvas.window, !gestureActive, matchesDrawable,
              document.state.extent == extent, canvas.bounds.width > 0, canvas.bounds.height > 0 else { return nil }
        let history = document.engine.documentLifecycleControl()
        guard !history.isClosed(), Int(clamping: document.engine.revision()) == document.state.revision else { return nil }
        return CanvasRegistration(incarnation: history.incarnationId(), revision: document.state.revision,
            generation: document.state.refreshGeneration, size: canvas.bounds.size, backing: window.backingScaleFactor, extent: extent)
    }

    private func suspendFrame() {
        if inspection.frame != nil { inspection.suspend() }
        labelEditor?.suspend()
        settledAnchorSurface = nil
        anchorEditor.suspendCanvasFrame()
    }

    private var selected: CanvasSelection? { CanvasSelection.current(document.state, table: table) }

    private func observeSelection() {
        withObservationTracking { _ = selected; _ = document.state.selectedLabel; _ = document.state.labelPlacement } onChange: { [weak self] in
            Task { @MainActor in
                guard let self else { return }
                if let ready = self.inspection.frame, ready == self.registration { self.settleInspection() }
                else { self.inspection.suspend() }
                self.labelEditor?.syncTarget()
                self.observeSelection()
            }
        }
    }

    private func settleInspection() {
        guard let frame = registration else { inspection.suspend(); return }
        let selection = selected
        inspection.settle(frame, selected: selection, engine: document.engine) { [weak self] in
            self?.registration == frame && self?.selected == selection
        }
    }

    var canZoomToSelection: Bool {
        inspection.canZoom && inspection.selection == selected && inspection.frame == registration
    }

    func zoomToSelection() {
        guard canZoomToSelection, allowsInput, studioWindow?.allowsViewportCommand != false else { return }
        selected?.zoom(in: document)
    }

    func inspect(_ point: CGPoint) {
        guard allowsInput, let frame = registration, inspection.frame == frame else { return }
        let layers = LayerNode.tree(document.state.layers).flatMap(\.flattened).filter {
            $0.layer.kind == "vector" && $0.layer.visible && $0.hiddenParent == nil && document.state.hiddenByScale[$0.id] == nil
        }.map(\.layer)
        inspection.inspect(point, engine: document.engine, visible: layers) { [weak self] in
            self?.registration == frame && self?.allowsInput == true
        }
    }

    var hasActiveCanvasGesture: Bool { gestureActive || hasActiveLabelGesture || board.light?.gestureActive == true }
    var hasActiveLabelGesture: Bool { labelEditor?.hasActiveGesture == true || anchorEditor.hasDrag }
    @discardableResult func cancelCanvasGesture() -> Bool {
        if board.light?.interruptGesture() == true { return true }
        if gestureActive {
            canvas?.cancelPendingGesture()
            gestureActive = false
            extent = committedExtent
            redraw()
            return true
        }
        return cancelLabelGesture()
    }

    func cancelLabelGesture() -> Bool {
        if anchorEditor.hasDrag { return anchorEditor.cancel() }
        guard labelEditor?.hasActiveGesture == true else { return false }
        labelEditor?.cancelDrag(); return true
    }

    /// Follow the engine after every refresh of the document state.
    private func observeState() {
        withObservationTracking {
            _ = document.state.refreshGeneration
        } onChange: { [weak self] in
            Task { @MainActor in
                guard let self else { return }
                self.syncWithEngine()
                self.observeState()
            }
        }
    }

    /// Comparison has its own immutable viewport. Retire a pre-existing live
    /// gesture without committing it, including forwarded momentum callbacks.
    private func resetComparisonViewport() {
        gestureActive = false
        anchorEditor.retire()
        labelEditor?.suspend()
        let current = document.engine.viewExtent()
        committedExtent = current
        extent = current
        canvas?.finishPendingGesture()
    }

    private func observeProposalState() {
        withObservationTracking {
            _ = document.proposalModel.hasComparison
        } onChange: { [weak self] in
            Task { @MainActor in
                guard let self else { return }
                self.resetComparisonViewport()
                self.observeProposalState()
            }
        }
    }

    /// Show the engine's view if it changed behind the canvas; otherwise keep
    /// the on-screen extent, which runs ahead of it during a gesture, and
    /// redraw for whatever else changed (a layer, a style).
    private func syncWithEngine() {
        document.proposalModel.refreshBinding()
        inspection.suspend()
        settledAnchorSurface = nil
        renderer.clearSupersededResourceStatus()
        anchorEditor.suspendCanvasFrame()
        labelEditor?.suspend()
        let engineExtent = document.engine.viewExtent()
        if engineExtent != committedExtent {
            committedExtent = engineExtent
            extent = engineExtent
        } else {
            redraw()
        }
    }

    /// Ask for a frame; AppKit coalesces requests to one per display refresh.
    private func redraw() {
        canvas?.needsDisplay = true
    }

    private var anchorSurface: RepresentationAnchorSurface? {
        guard let size = canvas?.bounds.size, size.width >= 1, size.height >= 1 else { return nil }
        return .map(width:Int(size.width.rounded()),height:Int(size.height.rounded()))
    }

    func setAnchorsMode() {
        guard !document.proposalModel.hasComparison else { return }
        setLabelsMode(false)
        anchorsMode = true; canvas?.anchorsMode = true; anchorBar?.isHidden = board.active
        if let surface = anchorSurface { anchorEditor.activate(surface) }
        canvas?.toolTip = "Edit the drawn feature only. Click its line and drag a square. Escape cancels a drag."
        board.tool = .anchors
        placeBoardTools()
        onLabelsModeChanged?(false)
    }

    private var studioWindow: MapWindowController? { viewIfLoaded?.window?.windowController as? MapWindowController }
    private var allowsInput: Bool {
        if let owner = studioWindow { return owner.canvas === self && owner.allowsCanvasInput }
        return !document.proposalModel.hasComparison && !document.engine.documentLifecycleControl().isClosed()
    }

    private var acceptsToolKey: Bool {
        guard let owner = studioWindow else { return true }
        return owner.canvas === self && owner.allowsCanvasTool && !(owner.window?.firstResponder is NSText)
    }
    @IBAction func toggleLabels(_ sender: Any?) {
        if let owner = studioWindow, !owner.allowsCanvasTool { return }
        setLabelsMode(!labelsMode)
    }

    func setLabelsMode(_ enabled: Bool) {
        guard !document.proposalModel.hasComparison else { return }
        loadViewIfNeeded()
        canvas?.finishPendingGesture()
        if gestureActive { commitExtent() }
        anchorsMode = false; canvas?.anchorsMode = false; anchorBar?.isHidden = true; anchorEditor.retire()
        labelsMode = enabled
        canvas?.labelsMode = enabled
        canvas?.setAccessibilityHelp(enabled
            ? "F finds a label. Use left and right brackets to cycle, Return to edit or arrow keys to nudge."
            : "L chooses Labels, A edits drawing anchors, H returns to Pan.")
        labelEditor?.enabled = enabled
        canvas?.toolTip = enabled
            ? "Click a label or use [ and ] to select. Return edits placement. Drag to move; drag its handle to rotate (Shift snaps 15°). Double-click to edit text. Restore hidden labels with Reset All Labels in the layer menu. L switches to Pan; Escape clears selection."
            : "Drag or scroll to pan. Pinch to zoom. Option-click to inspect an imported feature. L edits labels."
        board.tool = enabled ? .labels : .pan
        placeBoardTools()
        onLabelsModeChanged?(enabled)
        redraw()
    }

    private func showRelief(_ layer: String?) {
        if let layer {
            guard board.light == nil, board.active, let owner = studioWindow, owner.canvas === self,
                  owner.allowsCanvasTool, document.state.layers.contains(where: { $0.kind == "terrain" && $0.id == layer })
            else { return }
            chooseBoardTool(.pan)
            let model = TerrainEditorController(document: document, layerID: layer)
            model.prepareLight()
            board.light = model
            board.lightHost?.isHidden = false
            board.lightWidth?.constant = 332
        } else if let model = board.light {
            if model.draft.isDirty {
                studioWindow?.refuse("terrain")
                return
            }
            model.shutdown()
            board.light = nil
            board.lightHost?.isHidden = true
            board.lightWidth?.constant = 0
            board.focus()
        }
    }

    func showBoard(_ active: Bool) {
        guard board.active != active else { return }
        if !active {
            showRelief(nil)
            guard board.light == nil else { return }
        }
        board.active = active
        board.headerHeight?.constant = active ? 42 : 0
        board.header?.isHidden = !active
        anchorBar?.isHidden = active || !anchorsMode
        placeBoardTools()
    }

    private func placeBoardTools() {
        guard let canvas else { return }
        board.update(canvas.bounds.size, selection: inspection.overlay?.selection, probe: inspection.overlay?.probe)
    }

    private func chooseBoardTool(_ tool: BoardTool) {
        guard board.active, let owner = studioWindow, owner.canvas === self, owner.allowsCanvasTool else { return }
        if board.tool != tool {
            switch tool {
            case .pan: owner.choosePan(nil)
            case .labels: setLabelsMode(true)
            case .anchors: owner.chooseAnchors(nil)
            }
        }
        board.focus()
    }

    // MARK: - Viewport

    /// The extent as the engine draws it: grown to the view's aspect ratio
    /// (`fitViewExtent`). Gestures are measured against this, so the map
    /// follows the fingers whatever the stored extent's aspect.
    private var shownExtent: ViewExtent {
        fitViewExtent(extent: extent, width: Double(view.bounds.width), height: Double(view.bounds.height))
    }

    private func unitsPerPoint(_ shown: ViewExtent) -> Double {
        (shown.maxX - shown.minX) / Double(max(view.bounds.width, 1))
    }

    private func pan(dx: CGFloat, dy: CGFloat) {
        guard allowsInput else { cancelCanvasGesture(); return }
        let shown = shownExtent
        let s = unitsPerPoint(shown)
        gestureActive = true
        extent = ViewExtent(
            minX: shown.minX - Double(dx) * s, minY: shown.minY + Double(dy) * s,
            maxX: shown.maxX - Double(dx) * s, maxY: shown.maxY + Double(dy) * s)
    }

    private func magnify(by delta: CGFloat, at point: CGPoint) {
        guard allowsInput, delta.isFinite, delta > -1 else { cancelCanvasGesture(); return }
        gestureActive = true
        zoom(factor: 1.0 / (1.0 + Double(delta)), at: point)
    }

    /// Scale the shown extent by `factor` around `point` (points from the top
    /// left), which stays under the cursor.
    private func zoom(factor: Double, at point: CGPoint) {
        guard !document.proposalModel.hasComparison else { resetComparisonViewport(); return }
        let shown = shownExtent
        let s = unitsPerPoint(shown)
        let ax = shown.minX + Double(point.x) * s
        let ay = shown.maxY - Double(point.y) * s
        extent = ViewExtent(
            minX: ax - (ax - shown.minX) * factor, minY: ay - (ay - shown.minY) * factor,
            maxX: ax + (shown.maxX - ax) * factor, maxY: ay + (shown.maxY - ay) * factor)
    }

    /// Push the on-screen extent into the project as one undo step; the next
    /// frame asks for the scene of it, which the render thread builds.
    private func commitExtent(actionName: String = "Change View") {
        gestureActive = false
        guard !document.proposalModel.hasComparison else { resetComparisonViewport(); return }
        if extent != committedExtent {
            do {
                let admission = try document.beginNativeEngineEdit()
                defer { admission.finish() }
                try document.engine.setViewExtent(extent: extent)
                committedExtent = document.engine.viewExtent()
                // The engine records the view change; mirror it so Edit › Undo
                // stays in step with the engine's history.
                document.registerEngineUndo(actionName: actionName)
                document.changed()
                #if DEBUG || CANVAS_METRICS
                benchmarkCommits += 1
                #endif
            } catch {
                extent = committedExtent
                document.presentError(error)
            }
        }
        redraw()
        #if DEBUG || CANVAS_METRICS
        renderer.frameStats.flush(label: "gesture")
        #endif
    }

    @IBAction func zoomToFit(_ sender: Any?) {
        if studioWindow?.routeProofZoom(0) == true { return }
        if let owner = studioWindow, !owner.allowsViewportCommand || owner.isLayoutVisible { return }
        guard !document.proposalModel.hasComparison else { resetComparisonViewport(); return }
        do {
            let admission = try document.beginNativeEngineEdit()
            defer { admission.finish() }
            if try document.engine.zoomToAll() {
                document.registerEngineUndo(actionName: "Zoom to Fit")
            }
            document.changed()
        } catch {
            document.presentError(error)
        }
    }

    /// Go to Place (#56): the place search over the top of the canvas. A
    /// chosen place is framed as one Undo step ("Go to “Jackson, WY”").
    func presentPlaceSearch() {
        placePopover?.close()
        let popover = NSPopover()
        popover.behavior = .transient
        popover.contentViewController = PlaceSearchPopover.controller { [weak self, weak popover] candidate in
            popover?.close()
            self?.goTo(candidate)
        }
        placePopover = popover
        let anchor = NSRect(x: view.bounds.midX - 1, y: view.bounds.maxY - 8, width: 2, height: 2)
        popover.show(relativeTo: anchor, of: view, preferredEdge: .minY)
    }

    private func goTo(_ candidate: PlaceCandidate) {
        gestureActive = false
        do { try document.goToPlace(candidate, canvasSize: view.bounds.size) }
        catch { document.presentError(error) }
    }

    /// Fit a saved denominator using the current renderer scale, including
    /// geographic units, with the same view history as Zoom In and Out.
    @discardableResult
    func zoomToDrawing(_ target: Double) -> Bool {
        let current = document.state.scaleDenominator
        guard allowsInput, let owner = studioWindow, owner.allowsViewportCommand,
              board.active, inspection.frame != nil, !anchorEditor.hasDrag,
              current.isFinite, current > 0, (1...1e10).contains(target) else { return false }
        zoom(factor: target / current, at: CGPoint(x: view.bounds.midX, y: view.bounds.midY))
        commitExtent(actionName: "View Scale Drawing")
        return true
    }

    @IBAction func zoomIn(_ sender: Any?) {
        if studioWindow?.routeProofZoom(1) == true { return }
        if let owner = studioWindow, !owner.allowsViewportCommand || owner.isLayoutVisible { return }
        zoom(factor: 0.5, at: CGPoint(x: view.bounds.midX, y: view.bounds.midY))
        commitExtent(actionName: "Zoom In")
    }

    @IBAction func zoomOut(_ sender: Any?) {
        if studioWindow?.routeProofZoom(-1) == true { return }
        if let owner = studioWindow, !owner.allowsViewportCommand || owner.isLayoutVisible { return }
        zoom(factor: 2.0, at: CGPoint(x: view.bounds.midX, y: view.bounds.midY))
        commitExtent(actionName: "Zoom Out")
    }

    // MARK: - Frame-time benchmark (debug or opt-in metrics builds)

    #if DEBUG || CANVAS_METRICS
    private var benchmarkStarted = false
    private var benchmarkFrame = 0
    /// View commits since the benchmark started.
    private var benchmarkCommits = 0

    /// With `-CanvasBenchmark YES` on the command line, replay a scripted
    /// trackpad pan with momentum, a pinch and a burst of mouse-wheel ticks,
    /// one step per display refresh, and log the frame times of each gesture
    /// and the number of view commits (see `CanvasFrameStats`). Scrolls go
    /// through `MapCanvasView.handleScroll(_:overMap:)` as synthesized events with
    /// real phases, so the deferred commits and the rebuilds after them are
    /// measured too. Runs once per canvas, on its first appearance.
    private func startBenchmarkIfRequested() {
        guard UserDefaults.standard.bool(forKey: "CanvasBenchmark"), !benchmarkStarted,
              let canvas
        else { return }
        benchmarkStarted = true
        canvas.displayLink(target: self, selector: #selector(benchmarkStep(_:))).add(to: .main, forMode: .common)
    }

    @objc private func benchmarkStep(_ link: CADisplayLink) {
        guard let canvas else {
            link.invalidate()
            return
        }
        let steps = 120
        let center = CGPoint(x: view.bounds.midX, y: view.bounds.midY)
        let step = benchmarkFrame
        benchmarkFrame += 1
        switch step {
        case 0:
            renderer.frameStats.flush(label: "before benchmark")
            benchmarkCommits = 0
        case 1...steps:
            // Fingers down, moving, lifted ...
            let phase: CGScrollPhase = step == 1 ? .began : step == steps ? .ended : .changed
            Self.scroll(canvas, dx: -6, dy: 2, phase: phase)
        case (steps + 1)...(2 * steps):
            // ... then momentum carries the pan on: one commit, when it stops.
            let momentum: CGMomentumScrollPhase =
                step == steps + 1 ? .begin : step == 2 * steps ? .end : .continuous
            Self.scroll(canvas, dx: -3, dy: 1, momentum: momentum)
        case (2 * steps + 1)...(4 * steps):
            // A pinch. AppKit cannot synthesize magnify events, so this calls
            // the handlers the view calls.
            magnify(by: 0.004, at: center)
            if step == 4 * steps { commitExtent() }
        case (4 * steps + 1)...(5 * steps):
            // A mouse wheel: a tick every fourth frame, no phases; one commit
            // once it rests.
            if step % 4 == 0 { Self.scroll(canvas, dx: 0, dy: -8) }
        case (5 * steps + 1)...(6 * steps):
            break  // Let the wheel's commit and its rebuild happen.
        default:
            link.invalidate()
            renderer.frameStats.flush(label: "after the last commit")
            renderer.frameStats.note(
                "benchmark: \(benchmarkCommits) view commits for 3 gestures (pan with momentum, pinch, wheel)")
            NSLog("canvas benchmark done, see \(CanvasFrameStats.path)")
        }
    }

    /// Deliver a synthesized trackpad (with a phase) or mouse-wheel (no phase)
    /// scroll event to the canvas.
    private static func scroll(
        _ canvas: MapCanvasView, dx: Int32, dy: Int32, phase: CGScrollPhase? = nil,
        momentum: CGMomentumScrollPhase = .none
    ) {
        guard let cg = CGEvent(
            scrollWheelEvent2Source: nil, units: .pixel, wheelCount: 2, wheel1: dy, wheel2: dx, wheel3: 0)
        else { return }
        if let phase {
            cg.setIntegerValueField(.scrollWheelEventScrollPhase, value: Int64(phase.rawValue))
        }
        cg.setIntegerValueField(.scrollWheelEventMomentumPhase, value: Int64(momentum.rawValue))
        guard let event = NSEvent(cgEvent: cg) else { return }
        canvas.handleScroll(event, overMap: true)
    }
    #endif
}

extension MapCanvasViewController: NSMenuItemValidation {
    func validateMenuItem(_ item: NSMenuItem) -> Bool {
        studioWindow?.validateCanvasCommand(item) ?? true
    }
}
