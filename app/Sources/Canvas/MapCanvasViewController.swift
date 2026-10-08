// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine

/// Owns the canvas view, the viewport (pan/zoom) and preview rendering.
final class MapCanvasViewController: NSViewController {
    private let document: MapDocument
    private var extent: ViewExtent
    private var renderTask: Task<Void, Never>?
    private var lastRevision = -1

    private var canvas: MapCanvasView { view as! MapCanvasView }

    init(document: MapDocument) {
        self.document = document
        self.extent = document.state.extent
        super.init(nibName: nil, bundle: nil)
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError("not used") }

    override func loadView() {
        let v = MapCanvasView(frame: NSRect(x: 0, y: 0, width: 900, height: 600))
        v.onPan = { [weak self] dx, dy in self?.pan(dx: dx, dy: dy) }
        v.onMagnify = { [weak self] delta, point in self?.magnify(by: delta, at: point) }
        v.onGestureEnd = { [weak self] in self?.commitExtent() }
        view = v
    }

    override func viewDidAppear() {
        super.viewDidAppear()
        observeState()
        render()
    }

    override func viewDidLayout() {
        super.viewDidLayout()
        render()
    }

    /// Re-render whenever the document state's revision changes.
    private func observeState() {
        withObservationTracking {
            _ = document.state.revision
        } onChange: { [weak self] in
            Task { @MainActor in
                guard let self else { return }
                self.extent = self.document.state.extent
                self.render()
                self.observeState()
            }
        }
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
        renderThrottled()
    }

    private func magnify(by delta: CGFloat, at point: CGPoint) {
        zoom(factor: 1.0 / (1.0 + Double(delta)), at: point)
        renderThrottled()
    }

    private func zoom(factor: Double, at point: CGPoint) {
        let s = unitsPerPoint
        let ax = extent.minX + Double(point.x) * s
        let ay = extent.maxY - Double(point.y) * s
        extent = ViewExtent(
            minX: ax - (ax - extent.minX) * factor, minY: ay - (ay - extent.minY) * factor,
            maxX: ax + (extent.maxX - ax) * factor, maxY: ay + (extent.maxY - ay) * factor)
    }

    private func commitExtent() {
        do {
            try document.engine.setViewExtent(extent: extent)
            document.updateChangeCount(.changeDone)
        } catch {
            document.presentError(error)
        }
        render()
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

    // MARK: - Rendering (CPU preview until the Metal canvas lands)

    private var throttle: Task<Void, Never>?

    private func renderThrottled() {
        throttle?.cancel()
        throttle = Task { @MainActor [weak self] in
            try? await Task.sleep(for: .milliseconds(80))
            guard !Task.isCancelled else { return }
            self?.render(previewExtent: true)
        }
    }

    private func render(previewExtent: Bool = false) {
        let size = view.bounds.size
        guard size.width > 1, size.height > 1 else { return }
        let scale = view.window?.backingScaleFactor ?? 2
        let width = UInt32(size.width * scale)
        let height = UInt32(size.height * scale)
        let engine = document.engine
        let extent = self.extent
        renderTask?.cancel()
        renderTask = Task.detached(priority: .userInitiated) { [weak self] in
            // The interactive extent is pushed to the engine only when a gesture
            // ends; during the gesture we render the in-flight extent directly.
            if previewExtent {
                try? engine.setViewExtent(extent: extent)
            }
            guard let png = try? engine.renderPng(width: width, height: height),
                  let image = NSImage(data: png), !Task.isCancelled
            else { return }
            await MainActor.run { self?.canvas.image = image }
        }
    }
}
