// Better Cartography — proprietary, see app/LICENSE.
import AppKit

/// The map canvas. M0: shows a bitmap the engine rendered on the CPU and
/// forwards trackpad gestures. M0 item 3 replaces the bitmap with the engine
/// drawing straight into a Metal drawable through `MTKView`.
final class MapCanvasView: NSView {
    var image: NSImage? {
        didSet { needsDisplay = true }
    }

    /// Scroll deltas in points (natural direction already applied by AppKit).
    var onPan: ((CGFloat, CGFloat) -> Void)?
    /// Magnification delta and the anchor point in view coordinates.
    var onMagnify: ((CGFloat, CGPoint) -> Void)?
    var onGestureEnd: (() -> Void)?

    override var acceptsFirstResponder: Bool { true }
    override var isFlipped: Bool { true }
    override var isOpaque: Bool { true }

    override func draw(_ dirtyRect: NSRect) {
        NSColor(calibratedWhite: 0.96, alpha: 1).setFill()
        bounds.fill()
        image?.draw(in: bounds, from: .zero, operation: .sourceOver, fraction: 1, respectFlipped: true, hints: nil)
    }

    override func scrollWheel(with event: NSEvent) {
        onPan?(event.scrollingDeltaX, event.scrollingDeltaY)
        if event.phase == .ended || event.momentumPhase == .ended || (event.phase == [] && event.momentumPhase == []) {
            onGestureEnd?()
        }
    }

    override func magnify(with event: NSEvent) {
        onMagnify?(event.magnification, convert(event.locationInWindow, from: nil))
        if event.phase == .ended {
            onGestureEnd?()
        }
    }
}
