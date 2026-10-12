// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import MetalKit

/// Owns the canvas view, the viewport (pan/zoom) and the canvas renderer.
/// Gestures move `extent` and ask for a frame; the engine draws the moving
/// extent from its cached scene (live frames). When the view decides the
/// gesture is over, the extent is committed to the project as one undo step
/// and the next frame (a settled one) asks the engine's render thread for a
/// scene built for it, drawing the cached one meanwhile; the renderer redraws
/// when the new scene is ready.
final class MapCanvasViewController: NSViewController {
    private let document: MapDocument
    private let renderer: MapCanvasRenderer
    private var canvas: MapCanvasView?
    private var observing = false
    private var labelEditor: CanvasLabelEditor?
    private var terrainBrush: CanvasTerrainBrush?
    private var brushCanvasSize = CGSize.zero
    var onTerrainBrushModeChanged: ((Bool) -> Void)?
    private(set) var terrainBrushMode = false
    var onLabelsModeChanged: ((Bool) -> Void)?
    private(set) var labelsMode = false

    /// The extent on screen. During a gesture it runs ahead of the engine's
    /// view; `commitExtent` pushes it.
    private var extent: ViewExtent {
        didSet {
            renderer.extent = extent
            redraw()
        }
    }

    /// The engine's view as this controller last saw it. When a refresh
    /// brings a different one, the view changed behind the canvas (undo,
    /// Zoom to Fit, reading a file) and the canvas shows it.
    private var committedExtent: ViewExtent

    /// A gesture has moved `extent` and not committed it yet; its frames are
    /// drawn live, from the cached scene.
    private var gestureActive = false {
        didSet {
            renderer.live = gestureActive
            if gestureActive { labelEditor?.suspend() }
        }
    }

    init(document: MapDocument) {
        self.document = document
        self.extent = document.state.extent
        self.committedExtent = document.state.extent
        self.renderer = MapCanvasRenderer(
            engine: document.engine, queue: CanvasGPU.queue, extent: document.state.extent)
        super.init(nibName: nil, bundle: nil)
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError("not used") }

    override func loadView() {
        let v = MapCanvasView(frame: NSRect(x: 0, y: 0, width: 900, height: 600), device: CanvasGPU.device)
        v.delegate = renderer
        let overlay = LabelOverlayView(frame: v.bounds)
        overlay.autoresizingMask = [.width, .height]
        v.addSubview(overlay)
        let editor = CanvasLabelEditor(document: document, overlay: overlay)
        labelEditor = editor
        v.onLabelMouseDown = { [weak editor] point, clicks in editor?.mouseDown(at: point, clickCount: clicks) }
        v.onLabelMouseDragged = { [weak editor] point, shift in editor?.mouseDragged(to: point, shift: shift) }
        v.onLabelMouseUp = { [weak editor] point, shift in editor?.mouseUp(at: point, shift: shift) }
        v.labelContextMenu = { [weak editor] point in editor?.contextMenu(at: point) }
        v.onClearLabelSelection = { [weak editor] in editor?.clearSelection() }
        let brush = CanvasTerrainBrush(model: document.terrainBrush)
        terrainBrush = brush
        v.onBrushMouseDown = { [weak self, weak brush] point in
            guard let self else { return }
            self.canvas?.finishPendingGesture()
            if self.gestureActive { self.commitExtent() }
            brush?.mouseDown(at: point, extent: self.extent, size: self.view.bounds.size)
        }
        v.onBrushMouseDragged = { [weak brush] point in brush?.mouseDragged(to: point) }
        v.onBrushMouseUp = { [weak brush] point in brush?.mouseUp(at: point) }
        v.onCancelBrush = { [weak brush] in brush?.cancel() }
        v.onToggleLabels = { [weak self] in self?.toggleLabels(nil) }
        renderer.onUnsettledFrame = { [weak editor] in editor?.suspend() }
        renderer.redrawWhenScenesAreReady(in: v)
        renderer.onSceneReady = { [weak self] in self?.document.state.schemas.sceneDidLoad() }
        renderer.onTerrainStatus = { [weak self] status in
            self?.document.state.updateTerrainRenderStatus(status)
        }
        // The style editor shows the warnings of the scene on screen.
        renderer.onSettledFrame = { [weak self] in
            guard let self else { return }
            document.state.updateRenderWarnings(document.engine.lastRenderWarnings())
            if document.engine.lastFrameWasStale() { labelEditor?.suspend() }
            else { labelEditor?.refresh() }
        }
        v.onPan = { [weak self] dx, dy in self?.pan(dx: dx, dy: dy) }
        v.onMagnify = { [weak self] delta, point in self?.magnify(by: delta, at: point) }
        v.onGestureEnd = { [weak self] in self?.commitExtent() }
        canvas = v
        view = v
    }

    override func viewDidAppear() {
        super.viewDidAppear()
        // AppKit calls this again whenever the window comes back (after a
        // miniaturize, a tab switch); observe once.
        if !observing {
            observing = true
            observeState()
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
        terrainBrush?.cancel()
        canvas?.finishPendingGesture()
    }

    override func viewDidLayout() {
        super.viewDidLayout()
        if brushCanvasSize != view.bounds.size {
            terrainBrush?.cancel()
            brushCanvasSize = view.bounds.size
        }
        // The map scale, which the layer list checks scale ranges at,
        // depends on the canvas size.
        document.state.setCanvasSize(view.bounds.size, engine: document.engine)
        redraw()
    }

    /// Follow the engine whenever the document state's revision changes.
    private func observeState() {
        withObservationTracking {
            _ = document.state.revision
        } onChange: { [weak self] in
            Task { @MainActor in
                guard let self else { return }
                self.syncWithEngine()
                self.observeState()
            }
        }
    }

    /// Show the engine's view if it changed behind the canvas; otherwise keep
    /// the on-screen extent, which runs ahead of it during a gesture, and
    /// redraw for whatever else changed (a layer, a style).
    private func syncWithEngine() {
        labelEditor?.suspend()
        let engineExtent = document.engine.viewExtent()
        if engineExtent != committedExtent {
            terrainBrush?.cancel()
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

    @IBAction func toggleLabels(_ sender: Any?) { setLabelsMode(!labelsMode) }

    func setLabelsMode(_ enabled: Bool) {
        if terrainBrushMode { document.terrainBrush.setArmed(false) }
        loadViewIfNeeded()
        canvas?.finishPendingGesture()
        if gestureActive { commitExtent() }
        labelsMode = enabled
        canvas?.labelsMode = enabled
        labelEditor?.enabled = enabled
        canvas?.toolTip = enabled
            ? "Click a label to select; drag to move; drag its handle to rotate (Shift snaps 15°). Double-click to edit text. Restore hidden labels with Reset All Labels in the layer menu. L switches to Pan; Escape clears selection."
            : "Drag to pan; scroll or pinch to zoom. Press L to edit labels."
        onLabelsModeChanged?(enabled)
        redraw()
    }

    func setTerrainBrushMode(_ enabled: Bool) {
        loadViewIfNeeded()
        canvas?.finishPendingGesture()
        if gestureActive { commitExtent() }
        if !enabled { terrainBrush?.cancel() }
        terrainBrushMode = enabled
        canvas?.terrainBrushMode = enabled
        if enabled {
            labelsMode = false
            canvas?.labelsMode = false
            labelEditor?.enabled = false
            onLabelsModeChanged?(false)
        }
        canvas?.toolTip = enabled
            ? "Paint the selected terrain artwork. Escape cancels the active stroke; scroll or pinch cancels the stroke and navigates."
            : "Drag to pan; scroll or pinch to zoom. Press L to edit labels."
        onTerrainBrushModeChanged?(enabled)
        redraw()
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
        terrainBrush?.cancel()
        let shown = shownExtent
        let s = unitsPerPoint(shown)
        gestureActive = true
        extent = ViewExtent(
            minX: shown.minX - Double(dx) * s, minY: shown.minY + Double(dy) * s,
            maxX: shown.maxX - Double(dx) * s, maxY: shown.maxY + Double(dy) * s)
    }

    private func magnify(by delta: CGFloat, at point: CGPoint) {
        gestureActive = true
        zoom(factor: 1.0 / (1.0 + Double(delta)), at: point)
    }

    /// Scale the shown extent by `factor` around `point` (points from the top
    /// left), which stays under the cursor.
    private func zoom(factor: Double, at point: CGPoint) {
        terrainBrush?.cancel()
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
        if extent != committedExtent {
            do {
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
                document.presentError(error)
            }
        }
        redraw()
        #if DEBUG || CANVAS_METRICS
        renderer.frameStats.flush(label: "gesture")
        #endif
    }

    @IBAction func zoomToFit(_ sender: Any?) {
        terrainBrush?.cancel()
        do {
            if try document.engine.zoomToAll() {
                document.registerEngineUndo(actionName: "Zoom to Fit")
            }
            document.changed()
        } catch {
            document.presentError(error)
        }
    }

    @IBAction func zoomIn(_ sender: Any?) {
        zoom(factor: 0.5, at: CGPoint(x: view.bounds.midX, y: view.bounds.midY))
        commitExtent(actionName: "Zoom In")
    }

    @IBAction func zoomOut(_ sender: Any?) {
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
    /// through `MapCanvasView.scrollWheel(with:)` as synthesized events with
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
        canvas.scrollWheel(with: event)
    }
    #endif
}
