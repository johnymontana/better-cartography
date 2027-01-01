// Better Cartography — proprietary, see app/LICENSE.
#if !SPIKE_HOST_ONLY
import CartoEngine
#endif
import MetalKit
import SwiftUI

/// An extent the overlay's buttons ask the canvas to show.
struct ExtentRequest: Equatable {
    var id: Int
    var extent: ViewExtent
}

/// The map canvas: an `MTKView` the engine draws into, configured as the
/// Mac's `MapCanvasView` is (BGRA, readable by Skia, sRGB, redrawn only when
/// asked). A drag pans and a pinch zooms by moving the extent passed with
/// each frame.
struct MapCanvas: UIViewRepresentable {
    let document: OpenedDocument
    let model: SpikeModel
    let request: ExtentRequest?

    func makeCoordinator() -> Coordinator {
        Coordinator(document: document, model: model)
    }

    func makeUIView(context: Context) -> MTKView {
        context.coordinator.makeView()
    }

    func updateUIView(_ view: MTKView, context: Context) {
        context.coordinator.apply(request)
    }

    @MainActor
    final class Coordinator: NSObject, UIGestureRecognizerDelegate {
        private let renderer: SpikeCanvasRenderer
        private let model: SpikeModel
        private weak var view: MTKView?
        private var activeGestures = 0
        private var appliedRequest: Int?

        init(document: OpenedDocument, model: SpikeModel) {
            self.model = model
            renderer = SpikeCanvasRenderer(
                engine: document.engine, document: document.instance, queue: CanvasGPU.queue,
                extent: model.firstExtent(of: document))
            super.init()
            renderer.onFrame = { [weak model] frame in model?.drew(frame) }
            renderer.onFailure = { [weak model] text in model?.renderFailed(text) }
            renderer.onTerrainStatus = { [weak model] status in model?.terrain(status) }
            if model.arguments.probe {
                renderer.onPixels = { [weak model] summary in model?.sampled(summary) }
            }
        }

        func makeView() -> MTKView {
            let view = MTKView(frame: .zero, device: CanvasGPU.device)
            view.colorPixelFormat = .bgra8Unorm
            // Skia may read the render target back (blend modes, layers).
            view.framebufferOnly = false
            // The engine draws sRGB colours.
            (view.layer as? CAMetalLayer)?.colorspace = CGColorSpace(name: CGColorSpace.sRGB)
            // Redraw only when asked, from the main run loop.
            view.isPaused = true
            view.enableSetNeedsDisplay = true
            view.isOpaque = true
            view.isMultipleTouchEnabled = true
            view.delegate = renderer

            let pan = UIPanGestureRecognizer(target: self, action: #selector(pan(_:)))
            pan.maximumNumberOfTouches = 2
            pan.delegate = self
            view.addGestureRecognizer(pan)
            let pinch = UIPinchGestureRecognizer(target: self, action: #selector(pinch(_:)))
            pinch.delegate = self
            view.addGestureRecognizer(pinch)

            renderer.redrawWhenScenesAreReady(in: view)
            self.view = view
            model.showing(renderer.extent)
            model.attach(canvas: self)
            return view
        }

        // MARK: - Scripted movement (`--tour`)

        /// The extent on screen, grown to the view's aspect ratio.
        var shown: ViewExtent? {
            view.map { shownExtent(in: $0) }
        }

        /// Move to `target` the way a gesture does: live frames of the cached
        /// scene while the extent changes, then, when the movement ends, one
        /// settled frame that makes the engine build the scene of `target`.
        /// simctl cannot inject touches, so this stands in for the fingers;
        /// the recognisers' own arithmetic is not exercised by it.
        func animate(to target: ViewExtent, steps: Int, interval: Duration) async {
            guard let view, steps > 0 else { return }
            let start = shownExtent(in: view)
            begin()
            for step in 1...steps {
                let t = Double(step) / Double(steps)
                renderer.extent = step == steps ? target : ViewExtent(
                    minX: start.minX + (target.minX - start.minX) * t, minY: start.minY + (target.minY - start.minY) * t,
                    maxX: start.maxX + (target.maxX - start.maxX) * t, maxY: start.maxY + (target.maxY - start.maxY) * t)
                view.setNeedsDisplay()
                try? await Task.sleep(for: interval)
            }
            end()
        }

        /// Show the extent a button asked for, once.
        func apply(_ request: ExtentRequest?) {
            guard let request, request.id != appliedRequest else { return }
            appliedRequest = request.id
            renderer.extent = request.extent
            model.showing(renderer.extent)
            view?.setNeedsDisplay()
        }

        // MARK: - Gestures

        /// The extent as the engine draws it: grown to the view's aspect
        /// ratio. Gestures are measured against this, so the map follows the
        /// fingers whatever the extent's own aspect (as on the Mac).
        private func shownExtent(in view: MTKView) -> ViewExtent {
            fitViewExtent(extent: renderer.extent, width: Double(view.bounds.width), height: Double(view.bounds.height))
        }

        private func unitsPerPoint(_ shown: ViewExtent, in view: MTKView) -> Double {
            (shown.maxX - shown.minX) / Double(max(view.bounds.width, 1))
        }

        @objc private func pan(_ gesture: UIPanGestureRecognizer) {
            guard let view else { return }
            switch gesture.state {
            case .began:
                begin()
            case .changed:
                let moved = gesture.translation(in: view)
                gesture.setTranslation(.zero, in: view)
                let shown = shownExtent(in: view)
                let scale = unitsPerPoint(shown, in: view)
                // The map follows the finger: right moves the extent west,
                // down (y grows downwards in UIKit) moves it north.
                renderer.extent = ViewExtent(
                    minX: shown.minX - Double(moved.x) * scale, minY: shown.minY + Double(moved.y) * scale,
                    maxX: shown.maxX - Double(moved.x) * scale, maxY: shown.maxY + Double(moved.y) * scale)
                view.setNeedsDisplay()
            case .ended, .cancelled:
                end()
            default:
                break
            }
        }

        @objc private func pinch(_ gesture: UIPinchGestureRecognizer) {
            guard let view else { return }
            switch gesture.state {
            case .began:
                begin()
            case .changed:
                let spread = gesture.scale
                gesture.scale = 1
                guard spread.isFinite, spread > 0 else { return }
                // Scale the shown extent around the point between the
                // fingers (points from the top left), which stays put.
                let factor = 1 / Double(spread)
                let point = gesture.location(in: view)
                let shown = shownExtent(in: view)
                let scale = unitsPerPoint(shown, in: view)
                let anchorX = shown.minX + Double(point.x) * scale
                let anchorY = shown.maxY - Double(point.y) * scale
                renderer.extent = ViewExtent(
                    minX: anchorX - (anchorX - shown.minX) * factor, minY: anchorY - (anchorY - shown.minY) * factor,
                    maxX: anchorX + (shown.maxX - anchorX) * factor, maxY: anchorY + (shown.maxY - anchorY) * factor)
                view.setNeedsDisplay()
            case .ended, .cancelled:
                end()
            default:
                break
            }
        }

        private func begin() {
            activeGestures += 1
            renderer.live = true
        }

        /// When the last finger lifts, the next frame is settled: the engine
        /// builds the scene of the extent the gesture ended on.
        private func end() {
            activeGestures = max(0, activeGestures - 1)
            guard activeGestures == 0 else { return }
            renderer.live = false
            model.showing(renderer.extent)
            view?.setNeedsDisplay()
        }

        /// A two-finger drag and a pinch run together.
        func gestureRecognizer(
            _ gestureRecognizer: UIGestureRecognizer,
            shouldRecognizeSimultaneouslyWith other: UIGestureRecognizer
        ) -> Bool {
            true
        }
    }
}
