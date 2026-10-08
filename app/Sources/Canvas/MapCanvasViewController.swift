// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import MetalKit

/// Owns the canvas view, the viewport (pan/zoom) and the canvas renderer.
/// Gestures move `extent` and ask for a frame; the engine draws the moving
/// extent from its cached scene, and rebuilds the scene when the gesture ends
/// and the extent is committed to the project.
final class MapCanvasViewController: NSViewController {
    private let document: MapDocument
    private let renderer: MapCanvasRenderer
    private var canvas: MapCanvasView?

    /// The extent on screen. During a gesture it runs ahead of the engine's
    /// committed view; `commitExtent` pushes it.
    private var extent: ViewExtent {
        didSet {
            renderer.extent = extent
            redraw()
        }
    }

    init(document: MapDocument) {
        self.document = document
        self.extent = document.state.extent
        self.renderer = MapCanvasRenderer(
            engine: document.engine, queue: CanvasGPU.queue, extent: document.state.extent)
        super.init(nibName: nil, bundle: nil)
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError("not used") }

    override func loadView() {
        let v = MapCanvasView(frame: NSRect(x: 0, y: 0, width: 900, height: 600), device: CanvasGPU.device)
        v.delegate = renderer
        v.onPan = { [weak self] dx, dy in self?.pan(dx: dx, dy: dy) }
        v.onMagnify = { [weak self] delta, point in self?.magnify(by: delta, at: point) }
        v.onGestureEnd = { [weak self] in self?.commitExtent() }
        canvas = v
        view = v
    }

    override func viewDidAppear() {
        super.viewDidAppear()
        observeState()
        // The document may have refreshed its state (after reading a file)
        // between init and now; later refreshes arrive through observeState.
        extent = document.state.extent
        #if DEBUG
        startBenchmarkIfRequested()
        #endif
    }

    override func viewDidLayout() {
        super.viewDidLayout()
        redraw()
    }

    /// Redraw whenever the document state's revision changes.
    private func observeState() {
        withObservationTracking {
            _ = document.state.revision
        } onChange: { [weak self] in
            Task { @MainActor in
                guard let self else { return }
                self.extent = self.document.state.extent
                self.observeState()
            }
        }
    }

    /// Ask for a frame; AppKit coalesces requests to one per display refresh.
    private func redraw() {
        canvas?.needsDisplay = true
    }

    // MARK: - Viewport

    private var unitsPerPoint: Double {
        let width = max(view.bounds.width, 1)
        return (extent.maxX - extent.minX) / Double(width)
    }

    private func pan(dx: CGFloat, dy: CGFloat) {
        let s = unitsPerPoint
        extent = ViewExtent(
            minX: extent.minX - Double(dx) * s, minY: extent.minY + Double(dy) * s,
            maxX: extent.maxX - Double(dx) * s, maxY: extent.maxY + Double(dy) * s)
    }

    private func magnify(by delta: CGFloat, at point: CGPoint) {
        zoom(factor: 1.0 / (1.0 + Double(delta)), at: point)
    }

    private func zoom(factor: Double, at point: CGPoint) {
        let s = unitsPerPoint
        let ax = extent.minX + Double(point.x) * s
        let ay = extent.maxY - Double(point.y) * s
        extent = ViewExtent(
            minX: ax - (ax - extent.minX) * factor, minY: ay - (ay - extent.minY) * factor,
            maxX: ax + (extent.maxX - ax) * factor, maxY: ay + (extent.maxY - ay) * factor)
    }

    /// Push the on-screen extent into the project; the next frame rebuilds
    /// the scene for it.
    private func commitExtent() {
        do {
            try document.engine.setViewExtent(extent: extent)
            document.updateChangeCount(.changeDone)
        } catch {
            document.presentError(error)
        }
        redraw()
        #if DEBUG
        renderer.frameStats.flush(label: "gesture")
        #endif
    }

    @IBAction func zoomToFit(_ sender: Any?) {
        do {
            _ = try document.engine.zoomToAll()
            document.changed()
        } catch {
            document.presentError(error)
        }
    }

    @IBAction func zoomIn(_ sender: Any?) {
        zoom(factor: 0.5, at: CGPoint(x: view.bounds.midX, y: view.bounds.midY))
        commitExtent()
    }

    @IBAction func zoomOut(_ sender: Any?) {
        zoom(factor: 2.0, at: CGPoint(x: view.bounds.midX, y: view.bounds.midY))
        commitExtent()
    }

    // MARK: - Frame-time benchmark (debug builds)

    #if DEBUG
    private var benchmarkFrame = 0

    /// With `-CanvasBenchmark YES` on the command line, replay a scripted
    /// trackpad pan and pinch through the gesture handlers, one step per
    /// display refresh, and log the frame times (see `CanvasFrameStats`).
    private func startBenchmarkIfRequested() {
        guard UserDefaults.standard.bool(forKey: "CanvasBenchmark"), let canvas else { return }
        benchmarkFrame = 0
        canvas.displayLink(target: self, selector: #selector(benchmarkStep(_:))).add(to: .main, forMode: .common)
    }

    @objc private func benchmarkStep(_ link: CADisplayLink) {
        let steps = 240
        let center = CGPoint(x: view.bounds.midX, y: view.bounds.midY)
        switch benchmarkFrame {
        case 0:
            renderer.frameStats.flush(label: "before benchmark")
        case 1...steps:
            pan(dx: -3, dy: 1)
        case (steps + 1)...(2 * steps):
            magnify(by: 0.004, at: center)
        default:
            link.invalidate()
            commitExtent()
            NSLog("canvas benchmark done, see \(CanvasFrameStats.path)")
            return
        }
        benchmarkFrame += 1
    }
    #endif
}
