// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import MetalKit

/// The map canvas: an `MTKView` the engine draws into with Skia's Metal
/// backend (see `MapCanvasRenderer`). It draws on demand, when something
/// sets `needsDisplay`, on the main thread; there is no render loop. It
/// forwards trackpad gestures to its controller, which owns the viewport,
/// and decides when a gesture has ended.
final class MapCanvasView: MTKView {
    override func viewDidUnhide() {
        super.viewDidUnhide()
        // Changes made in another workspace may have skipped a hidden draw.
        needsDisplay = true
    }

    /// Scroll deltas in points (natural direction already applied by AppKit).
    var onPan: ((CGFloat, CGFloat) -> Void)?
    var permitsFileDrop: (() -> Bool)?
    var onDropFiles: (([URL]) -> Bool)?

    override func draggingEntered(_ sender: any NSDraggingInfo) -> NSDragOperation {
        guard permitsFileDrop?() == true, onDropFiles != nil,
              sender.draggingSourceOperationMask.contains(.copy),
              !StudioLocalInput.files(on: sender.draggingPasteboard).isEmpty else { return [] }
        return .copy
    }

    override func performDragOperation(_ sender: any NSDraggingInfo) -> Bool {
        guard draggingEntered(sender) == .copy else { return false }
        return onDropFiles?(StudioLocalInput.files(on: sender.draggingPasteboard)) == true
    }

    var permitsInput: (() -> Bool)?
    /// Magnification delta and the anchor point in points from the top left.
    var onMagnify: ((CGFloat, CGPoint) -> Void)?
    /// A gesture is over: once per pinch, per trackpad scroll including its
    /// momentum, and per burst of mouse-wheel ticks.
    var onGestureEnd: (() -> Void)?
    var labelsMode = false {
        didSet { mousePanPoint = nil; window?.invalidateCursorRects(for: self) }
    }
    var anchorsMode = false {
        didSet { mousePanPoint = nil; window?.invalidateCursorRects(for:self) }
    }
    var onAnchorDown: ((CGPoint) -> Void)?
    var onAnchorDrag: ((CGPoint) -> Void)?
    var onAnchorUp: ((CGPoint) -> Void)?
    var onAnchorEscape: (() -> Bool)?
    var onChooseAnchors: (() -> Void)?
    var onChoosePan: (() -> Void)?
    var onFindLabel: (() -> Void)?
    var onLabelKey: ((UInt16, CGFloat) -> Bool)?
    var onLabelMouseDown: ((CGPoint, Int) -> Void)?
    var onLabelMouseDragged: ((CGPoint, Bool) -> Void)?
    var onLabelMouseUp: ((CGPoint, Bool) -> Void)?
    var labelContextMenu: ((CGPoint) -> NSMenu?)?
    var onToggleLabels: (() -> Void)?
    var onClearLabelSelection: (() -> Void)?
    private var mousePanPoint: CGPoint?
    var onPointer: ((CGPoint?) -> Void)?
    var onInspect: ((CGPoint) -> Void)?
    var onBackingChanged: (() -> Void)?
    private var hover: NSTrackingArea?

    override func updateTrackingAreas() {
        super.updateTrackingAreas()
        if let hover { removeTrackingArea(hover) }
        let area = NSTrackingArea(rect: .zero, options: [.inVisibleRect, .activeInKeyWindow, .mouseMoved, .mouseEnteredAndExited],
                                  owner: self, userInfo: nil)
        addTrackingArea(area)
        hover = area
    }

    private func isMap(_ event: NSEvent) -> Bool {
        guard let root = window?.contentView else { return true }
        let p = root.superview?.convert(event.locationInWindow, from: nil) ?? event.locationInWindow
        return root.hitTest(p) === self
    }

    override func mouseEntered(with event: NSEvent) { mouseMoved(with: event) }
    override func mouseExited(with event: NSEvent) { onPointer?(nil) }
    override func mouseMoved(with event: NSEvent) {
        onPointer?(isMap(event) ? canvasPoint(event) : nil)
    }

    override func viewDidChangeBackingProperties() {
        super.viewDidChangeBackingProperties()
        onBackingChanged?()
        needsDisplay = true
    }

    /// After the fingers lift, how long to wait for momentum scrolling to
    /// start before the scroll counts as ended. Momentum follows at once.
    private static let momentumWait = Duration.milliseconds(100)
    /// How long a mouse wheel, which reports no phases, must rest before its
    /// ticks count as one ended gesture.
    private static let wheelRest = Duration.milliseconds(250)

    /// A gesture end waiting for momentum or for the wheel to rest.
    private var pendingEnd: Task<Void, Never>?

    override init(frame frameRect: CGRect, device: (any MTLDevice)?) {
        super.init(frame: frameRect, device: device)
        registerForDraggedTypes([.fileURL])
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

    /// A click on the map takes focus from the sidebar, so keyboard input
    /// (and the controller's actions) go to the canvas.
    override func mouseDown(with event: NSEvent) {
        guard permitsInput?() != false else { return }
        window?.makeFirstResponder(self)
        if anchorsMode { onAnchorDown?(canvasPoint(event)); return }
        if labelsMode {
            if event.modifierFlags.contains(.control) { rightMouseDown(with: event); return }
            onLabelMouseDown?(canvasPoint(event), event.clickCount)
        } else {
            if event.modifierFlags.contains(.option) {
                onInspect?(canvasPoint(event))
                return
            }
            mousePanPoint = canvasPoint(event)
        }
    }

    override func mouseDragged(with event: NSEvent) {
        mouseMoved(with: event)
        let point = canvasPoint(event)
        if anchorsMode { onAnchorDrag?(point); return }
        if labelsMode {
            onLabelMouseDragged?(point, event.modifierFlags.contains(.shift))
        } else if let previous = mousePanPoint {
            onPan?(point.x - previous.x, point.y - previous.y)
            mousePanPoint = point
        }
    }

    override func mouseUp(with event: NSEvent) {
        mouseMoved(with: event)
        if anchorsMode { onAnchorUp?(canvasPoint(event)); return }
        if labelsMode {
            onLabelMouseUp?(canvasPoint(event), event.modifierFlags.contains(.shift))
        } else if mousePanPoint != nil {
            mousePanPoint = nil
            onGestureEnd?()
        }
    }

    override func rightMouseDown(with event: NSEvent) {
        guard permitsInput?() != false else { return }
        window?.makeFirstResponder(self)
        if labelsMode, let menu = labelContextMenu?(canvasPoint(event)) {
            NSMenu.popUpContextMenu(menu, with: event, for: self)
        } else { super.rightMouseDown(with: event) }
    }

    var onCancelLabelGesture: (() -> Bool)?
    var onProposalEscape: (() -> Bool)?
    override func keyDown(with event: NSEvent) {
        if event.keyCode == 53, onCancelLabelGesture?() == true { return }
        if labelsMode, event.modifierFlags.intersection([.command, .control, .option]).isEmpty,
           event.charactersIgnoringModifiers?.lowercased() == "f", let onFindLabel { onFindLabel(); return }
        if labelsMode, event.modifierFlags.intersection([.command, .control, .option]).isEmpty,
           onLabelKey?(event.keyCode, event.modifierFlags.contains(.shift) ? 10 : 1) == true { return }
        if event.keyCode == 53, anchorsMode, onAnchorEscape?() == true { return }
        if event.keyCode == 53, onProposalEscape?() == true { return }
        if event.modifierFlags.intersection([.command,.control,.option]).isEmpty,
           event.charactersIgnoringModifiers?.lowercased() == "h" { onChoosePan?(); return }
        if event.modifierFlags.intersection([.command,.control,.option]).isEmpty,
           event.charactersIgnoringModifiers?.lowercased() == "a" { onChooseAnchors?(); return }
        if event.modifierFlags.intersection([.command, .control, .option]).isEmpty,
           event.charactersIgnoringModifiers?.lowercased() == "l" {
            onToggleLabels?()
        } else if event.keyCode == 53 && labelsMode {
            onClearLabelSelection?()
        } else { super.keyDown(with: event) }
    }

    override func resetCursorRects() {
        addCursorRect(bounds, cursor: labelsMode || anchorsMode ? .crosshair : .openHand)
    }

    private func canvasPoint(_ event: NSEvent) -> CGPoint {
        let point = convert(event.locationInWindow, from: nil)
        return CGPoint(x: point.x, y: bounds.height - point.y)
    }

    func cancelViewportGesture() {
        cancelPendingGesture()
        _ = onCancelLabelGesture?()
    }

    override func scrollWheel(with event: NSEvent) {
        handleScroll(event, overMap: isMap(event))
    }

    /// Direct benchmark events have no window location. Their target is
    /// already the canvas, while AppKit events first pass the overlay test.
    func handleScroll(_ event: NSEvent, overMap: Bool) {
        guard event.phase != .cancelled, event.momentumPhase != .cancelled,
              permitsInput?() != false else { cancelViewportGesture(); return }
        // Scroll and pinch can bubble through an overlay's responder chain.
        guard overMap else {
            if event.phase == .ended || event.momentumPhase == .ended { endGesture() }
            return
        }
        if event.phase == .began || event.phase == .mayBegin || event.momentumPhase == .began {
            // Fingers are back on the trackpad, or momentum carries the
            // scroll on: the gesture continues.
            cancelPendingEnd()
        }
        if event.scrollingDeltaX != 0 || event.scrollingDeltaY != 0 {
            onPan?(event.scrollingDeltaX, event.scrollingDeltaY)
        }
        if event.momentumPhase == .ended {
            endGesture()
        } else if event.phase == .ended {
            // Fingers lifted; a flick continues as momentum events.
            endGesture(after: Self.momentumWait)
        } else if event.phase == [] && event.momentumPhase == [] {
            // A mouse wheel tick.
            endGesture(after: Self.wheelRest)
        }
    }

    override func magnify(with event: NSEvent) {
        guard event.phase != .cancelled, permitsInput?() != false else { cancelViewportGesture(); return }
        guard isMap(event) else {
            if event.phase == .ended { endGesture() }
            return
        }
        if event.phase == .began {
            cancelPendingEnd()
        }
        if event.magnification != 0 {
            // The view is not flipped (the Metal layer draws top-down
            // regardless); the viewport math measures y from the top.
            let point = convert(event.locationInWindow, from: nil)
            onMagnify?(event.magnification, CGPoint(x: point.x, y: bounds.height - point.y))
        }
        if event.phase == .ended {
            endGesture()
        }
    }

    /// End a gesture that is still waiting for momentum or a resting wheel
    /// now, e.g. before the view goes off screen.
    func finishPendingGesture() {
        guard pendingEnd != nil else { return }
        endGesture()
    }

    /// End the gesture now, or after `delay` unless another event continues
    /// it first.
    private func endGesture(after delay: Duration? = nil) {
        cancelPendingEnd()
        guard let delay else {
            onGestureEnd?()
            return
        }
        pendingEnd = Task { [weak self] in
            try? await Task.sleep(for: delay)
            guard !Task.isCancelled, let self else { return }
            self.pendingEnd = nil
            self.onGestureEnd?()
        }
    }

    func cancelPendingGesture() {
        mousePanPoint = nil
        cancelPendingEnd()
    }

    private func cancelPendingEnd() {
        pendingEnd?.cancel()
        pendingEnd = nil
    }
}
