// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import MetalKit

/// The map canvas: an `MTKView` the engine draws into with Skia's Metal
/// backend (see `MapCanvasRenderer`). It draws on demand, when something
/// sets `needsDisplay`, on the main thread; there is no render loop. It
/// forwards trackpad gestures to its controller, which owns the viewport.
final class MapCanvasView: MTKView {
    /// Scroll deltas in points (natural direction already applied by AppKit).
    var onPan: ((CGFloat, CGFloat) -> Void)?
    /// Magnification delta and the anchor point in points from the top left.
    var onMagnify: ((CGFloat, CGPoint) -> Void)?
    var onGestureEnd: (() -> Void)?

    override init(frame frameRect: CGRect, device: (any MTLDevice)?) {
        super.init(frame: frameRect, device: device)
        colorPixelFormat = .bgra8Unorm
        // Skia may read the render target back (blend modes, layers).
        framebufferOnly = false
        // The engine draws sRGB colours; let Core Animation match them to the
        // display, as it did for the PNG the canvas used to show.
        colorspace = CGColorSpace(name: CGColorSpace.sRGB)
        // Redraw only when asked, from the main run loop.
        isPaused = true
        enableSetNeedsDisplay = true
    }

    @available(*, unavailable)
    required init(coder: NSCoder) { fatalError("not used") }

    override var acceptsFirstResponder: Bool { true }

    override func scrollWheel(with event: NSEvent) {
        onPan?(event.scrollingDeltaX, event.scrollingDeltaY)
        if event.phase == .ended || event.momentumPhase == .ended || (event.phase == [] && event.momentumPhase == []) {
            onGestureEnd?()
        }
    }

    override func magnify(with event: NSEvent) {
        // The view is not flipped (the Metal layer draws top-down regardless);
        // the viewport math measures y from the top.
        let point = convert(event.locationInWindow, from: nil)
        onMagnify?(event.magnification, CGPoint(x: point.x, y: bounds.height - point.y))
        if event.phase == .ended {
            onGestureEnd?()
        }
    }
}
