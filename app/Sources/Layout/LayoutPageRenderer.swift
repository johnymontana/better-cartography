// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import MetalKit
import SwiftUI
import os

/// What the Layout canvas draws: a page and how it sits on the pasteboard,
/// plus the document's page generation (`DocumentState.pageGeneration`). A
/// frame is drawn only when this changes or the view's size does: there is
/// no render loop, and edits that leave the pages alone draw nothing.
struct LayoutPageDrawRequest: Equatable {
    let page: LayoutPageSummary
    let pasteboard: LayoutPasteboard
    let generation: Int
}

/// Draws a page's artwork into the Layout canvas's `MTKView` (#843): on each
/// `draw(in:)` (main thread) the engine compiles the page into the display
/// list a page export draws and renders it with the shared Skia Metal
/// renderer the map canvas uses (`Engine.render_page_into_texture`), under
/// the zoom and offset the page guides are drawn with
/// (`LayoutPageGeometry.artworkTransform`); the drawable is then presented
/// from a command buffer on the same queue, as `MapCanvasRenderer` does.
/// The texture is cleared to transparent: the paper under it and the guides
/// over it are the view's own chrome.
@MainActor
final class LayoutPageRenderer: NSObject, MTKViewDelegate {
    private let engine: Engine
    private let queue: (any MTLCommandQueue)?
    /// What to draw; `nil` clears the view. Setting a different request asks
    /// for one frame.
    var request: LayoutPageDrawRequest? {
        didSet { if request != oldValue { requestDisplay?() } }
    }
    /// Asks the view for a frame; set by the view.
    var requestDisplay: (() -> Void)?
    /// Frames drawn so far (engine draws and clears), for tests and
    /// diagnostics.
    private(set) var framesDrawn = 0
    private var lastError: String?

    private static let log = Logger(subsystem: "com.bettercartography.app", category: "layout-canvas")

    init(engine: Engine, queue: (any MTLCommandQueue)? = CanvasGPU.queue) {
        self.engine = engine
        self.queue = queue
    }

    func mtkView(_ view: MTKView, drawableSizeWillChange size: CGSize) {
        view.needsDisplay = true
    }

    func draw(in view: MTKView) {
        guard let queue, view.bounds.width >= 1, view.bounds.height >= 1, let drawable = view.currentDrawable
        else { return }
        let texture = drawable.texture
        guard let device = view.device, let request,
              let geometry = request.pasteboard.geometry(request.page, in: view.bounds.size)
        else { clear(drawable, queue: queue); return }
        let (zoom, offset) = geometry.artworkTransform(pixelsPerPoint: Double(texture.width) / Double(view.bounds.width))
        do {
            try engine.renderPageIntoTexture(
                pageId: request.page.id, device: Self.handle(device), queue: Self.handle(queue),
                texture: Self.handle(texture), width: UInt32(texture.width), height: UInt32(texture.height),
                zoom: zoom, offsetX: Double(offset.x), offsetY: Double(offset.y))
            lastError = nil
        } catch {
            // Nothing stale stays on the page: an undrawable page is blank,
            // and its failure is logged once.
            let message = String(describing: error)
            if message != lastError {
                Self.log.error("page canvas render failed: \(message, privacy: .public)")
                lastError = message
            }
            clear(drawable, queue: queue)
            return
        }
        guard let commands = queue.makeCommandBuffer() else { return }
        commands.present(drawable)
        commands.commit()
        framesDrawn += 1
    }

    /// Present a transparent frame.
    private func clear(_ drawable: any CAMetalDrawable, queue: any MTLCommandQueue) {
        let pass = MTLRenderPassDescriptor()
        pass.colorAttachments[0].texture = drawable.texture
        pass.colorAttachments[0].loadAction = .clear
        pass.colorAttachments[0].storeAction = .store
        pass.colorAttachments[0].clearColor = MTLClearColor(red: 0, green: 0, blue: 0, alpha: 0)
        guard let commands = queue.makeCommandBuffer(),
              let encoder = commands.makeRenderCommandEncoder(descriptor: pass) else { return }
        encoder.endEncoding()
        commands.present(drawable)
        commands.commit()
        framesDrawn += 1
    }

    /// An Objective-C object's address, as the engine takes it. The caller
    /// keeps the object alive for the call.
    static func handle(_ object: AnyObject) -> UInt64 {
        UInt64(UInt(bitPattern: Unmanaged.passUnretained(object).toOpaque()))
    }
}

/// The Layout canvas's Metal view: transparent, drawn on demand (no render
/// loop), forwarding trackpad scrolls and pinches to the pasteboard.
final class LayoutPasteboardView: MTKView {
    /// Scroll deltas in points (natural direction already applied).
    var onPan: ((CGFloat, CGFloat) -> Void)?
    /// Magnification delta and the anchor in points from the top left.
    var onMagnify: ((CGFloat, CGPoint) -> Void)?

    override init(frame frameRect: CGRect, device: (any MTLDevice)?) {
        super.init(frame: frameRect, device: device)
        colorPixelFormat = .bgra8Unorm
        // Skia may read the render target back (blend modes, layers).
        framebufferOnly = false
        colorspace = CGColorSpace(name: CGColorSpace.sRGB)
        isPaused = true
        enableSetNeedsDisplay = true
        // The paper shows through where no artwork is.
        layer?.isOpaque = false
        clearColor = MTLClearColor(red: 0, green: 0, blue: 0, alpha: 0)
        setAccessibilityElement(false)
    }

    @available(*, unavailable)
    required init(coder: NSCoder) { fatalError("not used") }

    override func scrollWheel(with event: NSEvent) {
        if event.scrollingDeltaX != 0 || event.scrollingDeltaY != 0 {
            onPan?(event.scrollingDeltaX, event.scrollingDeltaY)
        }
    }

    override func magnify(with event: NSEvent) {
        guard event.magnification != 0 else { return }
        let point = convert(event.locationInWindow, from: nil)
        onMagnify?(event.magnification, CGPoint(x: point.x, y: bounds.height - point.y))
    }
}

/// The page's artwork between the paper and the guides of `LayoutPageCanvas`.
@MainActor
struct LayoutPageArtworkView: NSViewRepresentable {
    let model: LayoutWorkspaceModel
    let request: LayoutPageDrawRequest?

    func makeCoordinator() -> LayoutPageRenderer { LayoutPageRenderer(engine: model.document.engine) }

    func makeNSView(context: Context) -> LayoutPasteboardView {
        let view = LayoutPasteboardView(frame: .zero, device: CanvasGPU.device)
        let renderer = context.coordinator
        view.delegate = renderer
        renderer.requestDisplay = { [weak view] in view?.needsDisplay = true }
        view.onPan = { [weak model] dx, dy in model?.pan(dx: Double(dx), dy: Double(dy)) }
        view.onMagnify = { [weak model] delta, point in model?.magnify(by: Double(delta), at: point) }
        renderer.request = request
        return view
    }

    func updateNSView(_ view: LayoutPasteboardView, context: Context) {
        context.coordinator.request = request
    }
}
