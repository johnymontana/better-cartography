// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import CoreImage
import MetalKit
import SwiftUI
import os

/// What the Layout canvas draws: a page and how it sits on the pasteboard,
/// plus the generations of the artwork and any map it draws. The renderer
/// draws once per changed request or view size.
struct LayoutPageDrawRequest: Equatable {
    let page: LayoutPageSummary
    let pasteboard: LayoutPasteboard
    let generation: Int
    let mapGeneration: Int?
    var proof: Data?
    var plates: LayoutPlateDraw?
    var vision: StudioVision = .normal
    var terrainGeneration = 0

    var sceneKey: String {
        "\(page.id)#\(generation)#\(mapGeneration.map { String($0) } ?? "-")#\(terrainGeneration)"
    }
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
    private var proofContext: CIContext?
    /// What to draw; `nil` clears the view. Setting a different request asks
    /// for one frame.
    var request: LayoutPageDrawRequest? {
        didSet {
            if request != oldValue {
                retryingPlate = false
                presentedArtwork = false
                requestDisplay?()
            }
        }
    }
    /// Asks the view for a frame; set by the view.
    var requestDisplay: (() -> Void)?
    /// Review surfaces must distinguish missing artwork from an empty sheet.
    var onRenderFailure: ((String) -> Void)?
    /// Frames drawn so far (engine draws and clears), for tests and
    /// diagnostics.
    private(set) var framesDrawn = 0
    private var lastError: String?
    private var retryingPlate = false
    private(set) var presentedArtwork = false

    private static let log = Logger(subsystem: "com.bettercartography.app", category: "layout-canvas")

    init(engine: Engine, queue: (any MTLCommandQueue)? = CanvasGPU.queue) {
        self.engine = engine
        self.queue = queue
    }

    func mtkView(_ view: MTKView, drawableSizeWillChange size: CGSize) {
        view.needsDisplay = true
    }

    func draw(in view: MTKView) {
        guard view.bounds.width >= 1, view.bounds.height >= 1 else { return }
        presentedArtwork = false
        guard let queue, let drawable = view.currentDrawable else {
            onRenderFailure?("The Metal drawing surface is unavailable.")
            return
        }
        do {
            guard try renderArtwork(into: drawable.texture, viewSize: view.bounds.size) else {
                onRenderFailure?("The page could not be fitted to the preview.")
                clear(drawable, queue: queue)
                return
            }
            lastError = nil
            retryingPlate = false
        } catch {
            // Both proof panes can submit a large relief in the same frame.
            // Wait asynchronously for the preceding submission to release its
            // lease, then make one fresh attempt under the same budget.
            if let request, request.plates != nil, !retryingPlate,
               let fence = queue.makeCommandBuffer() {
                retryingPlate = true
                clear(drawable, queue: queue)
                fence.addCompletedHandler { [weak self] _ in
                    Task { @MainActor in
                        guard let self, self.retryingPlate, self.request == request else { return }
                        self.requestDisplay?()
                    }
                }
                fence.commit()
                return
            }
            // Nothing stale stays on the page: an undrawable page is blank,
            // and its failure is logged once.
            let message = String(describing: error)
            onRenderFailure?(message)
            if message != lastError {
                Self.log.error("page canvas render failed: \(message, privacy: .public)")
                lastError = message
            }
            clear(drawable, queue: queue)
            return
        }
        guard let commands = queue.makeCommandBuffer() else {
            onRenderFailure?("Metal could not present the page.")
            return
        }
        commands.present(drawable)
        commands.commit()
        framesDrawn += 1
        presentedArtwork = true
    }

    /// Draw the current request with the same page-to-view transform as its guides.
    func renderArtwork(into texture: any MTLTexture, viewSize: CGSize) throws -> Bool {
        guard let request, let queue, viewSize.width >= 1, viewSize.height >= 1,
              let geometry = request.pasteboard.geometry(request.page, in: viewSize) else { return false }
        let (zoom, offset) = geometry.artworkTransform(pixelsPerPoint: Double(texture.width) / Double(viewSize.width))
        // Render once into a private target for proofing. The unproofed
        // path retains the original direct-to-drawable render.
        let target: any MTLTexture
        if request.proof != nil || request.vision != .normal {
            let descriptor = MTLTextureDescriptor.texture2DDescriptor(pixelFormat: texture.pixelFormat,
                width: texture.width, height: texture.height, mipmapped: false)
            descriptor.storageMode = .private
            descriptor.usage = [.renderTarget, .shaderRead]
            guard let intermediate = texture.device.makeTexture(descriptor: descriptor) else {
                throw ProofFailure.renderTarget
            }
            target = intermediate
        } else {
            target = texture
        }
        if let plates = request.plates {
            try plates.canvas.renderIntoTexture(
                device: Self.handle(texture.device), queue: Self.handle(queue),
                texture: Self.handle(target), width: UInt32(texture.width), height: UInt32(texture.height),
                zoom: zoom, offsetX: Double(offset.x), offsetY: Double(offset.y))
        } else {
            try engine.renderPageIntoTexture(
                pageId: request.page.id, device: Self.handle(texture.device), queue: Self.handle(queue),
                texture: Self.handle(target), width: UInt32(texture.width), height: UInt32(texture.height),
                zoom: zoom, offsetX: Double(offset.x), offsetY: Double(offset.y))
        }
        if request.proof != nil || request.vision != .normal {
            let trim = CGRect(origin: offset, size: CGSize(width: request.page.width * zoom, height: request.page.height * zoom))
            try proof(target, into: texture, on: queue, trim: trim, cube: request.proof, vision: request.vision)
        }
        return true
    }

    private enum ProofFailure: Error { case renderTarget, composition }

    /// The engine draws encoded sRGB. Compose on paper before simulating
    /// the press, preserving transparency outside the page and leaving
    /// SwiftUI guides, text handles and inspector chrome untouched.
    private func proof(_ source: any MTLTexture, into destination: any MTLTexture,
                       on queue: any MTLCommandQueue, trim: CGRect, cube: Data?, vision: StudioVision) throws {
        // The lookup table consumes and produces encoded sRGB. Keep the
        // image, working space and Metal destination in that same space.
        guard let sRGB = CGColorSpace(name: CGColorSpace.sRGB),
              let image = CIImage(mtlTexture: source, options: [.colorSpace: sRGB]),
              let commands = queue.makeCommandBuffer() else {
            throw ProofFailure.composition
        }
        let context = proofContext ?? CIContext(mtlCommandQueue: queue, options: [
            .workingColorSpace: sRGB, .cacheIntermediates: false
        ])
        proofContext = context
        let paper = CIImage(color: .white).cropped(to: trim)
        var preview = image.composited(over: paper).cropped(to: image.extent)
        if let cube {
            guard cube.count == 33 * 33 * 33 * 16 else { throw ProofFailure.composition }
            preview = preview.applyingFilter("CIColorCube", parameters: ["inputCubeDimension": 33, "inputCubeData": cube])
        }
        // Core Image can choose different defaults for a drawable and
        // a readback texture. The first row here is always page top.
        let output = CIRenderDestination(mtlTexture: destination, commandBuffer: commands)
        output.isFlipped = false
        output.colorSpace = sRGB
        _ = try context.startTask(toRender: vision.apply(to: preview), to: output)
        commands.commit()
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
/// loop), forwarding trackpad scrolls and pinches to the pasteboard, and
/// the pointer and keys that select, move and resize page items (#849).
/// Points are in view points from the top left, y down, like the page.
final class LayoutPasteboardView: MTKView, NSMenuItemValidation {
    /// Scroll deltas in points (natural direction already applied).
    var onPan: ((CGFloat, CGFloat) -> Void)?
    /// Magnification delta, the anchor in points from the top left and the
    /// gesture's phase (#852: a pinch in contents mode is one step when it
    /// ends).
    var onMagnify: ((CGFloat, CGPoint, NSEvent.Phase) -> Void)?
    /// The active text editor retains focus when it cannot commit.
    var admitPointer: (() -> Bool)?
    /// A press, a drag and a release; the flag is Shift.
    var onMouseDown: ((CGPoint, Bool) -> Void)?
    /// A double-click; `true` when it isolated a group (#855) or entered
    /// crop mode on an image (#874).
    var onDoubleClick: ((CGPoint) -> Bool)?
    var onPointerModifiers: ((NSEvent.ModifierFlags) -> Void)?
    var onFinalDragPoint: ((CGPoint, Bool) -> Void)?
    var onMouseDragged: ((CGPoint, Bool) -> Void)?
    var onMouseUp: ((CGPoint) -> Void)?
    /// An arrow key's nudge in page points; `false` when nothing moved, so
    /// the key goes on up the responder chain.
    var onNudge: ((Double, Double) -> Bool)?
    /// Delete and Backspace; `false` when nothing was selected.
    var onDelete: (() -> Bool)?
    /// ⌘A within the page.
    var onSelectAll: (() -> Void)?
    /// Escape: drops a drag, else the selection; `false` when there was
    /// neither, so the window's own Escape handling runs.
    var onCancel: (() -> Bool)?
    /// The pointer moved with no button down (the pen's rubber band, #858);
    /// the flag is Shift.
    var onMouseMoved: ((CGPoint, Bool) -> Void)?
    /// V or P with no modifier: choose a tool (#858); `false` when the key
    /// chose none.
    var onTool: ((LayoutTool) -> Bool)?
    /// Return: finish the pen's path (#858), else edit the selected map
    /// frame's contents (#852); `false` when it did neither.
    var onReturn: (() -> Bool)?
    /// The crosshair over the canvas while the pen is chosen (#858).
    var crosshair = false {
        didSet { if crosshair != oldValue { window?.invalidateCursorRects(for: self) } }
    }
    private var tracking: NSTrackingArea?
    /// Files dropped at a view point (#874: placed images); `false` when
    /// none was placed.
    var onDropFiles: (([URL], CGPoint) -> Bool)?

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
        registerForDraggedTypes([.fileURL])
    }

    // MARK: Dropped images (#874)

    private func droppedImages(_ info: any NSDraggingInfo) -> [URL] {
        let urls = info.draggingPasteboard.readObjects(forClasses: [NSURL.self],
                                                       options: [.urlReadingFileURLsOnly: true]) as? [URL] ?? []
        return urls.filter(LayoutWorkspaceModel.isPlaceableImage)
    }

    override func draggingEntered(_ sender: any NSDraggingInfo) -> NSDragOperation {
        onDropFiles != nil && !droppedImages(sender).isEmpty ? .copy : []
    }

    override func draggingUpdated(_ sender: any NSDraggingInfo) -> NSDragOperation {
        draggingEntered(sender)
    }

    override func performDragOperation(_ sender: any NSDraggingInfo) -> Bool {
        let urls = droppedImages(sender)
        guard !urls.isEmpty else { return false }
        let point = convert(sender.draggingLocation, from: nil)
        return onDropFiles?(urls, CGPoint(x: point.x, y: bounds.height - point.y)) ?? false
    }

    @available(*, unavailable)
    required init(coder: NSCoder) { fatalError("not used") }

    override func scrollWheel(with event: NSEvent) {
        if event.scrollingDeltaX != 0 || event.scrollingDeltaY != 0 {
            onPan?(event.scrollingDeltaX, event.scrollingDeltaY)
        }
    }

    override func magnify(with event: NSEvent) {
        // A pinch's begin and end carry its phase even without a change.
        let edges: NSEvent.Phase = [.began, .ended, .cancelled]
        guard event.magnification != 0 || !event.phase.isDisjoint(with: edges) else { return }
        onMagnify?(event.magnification, viewPoint(event), event.phase)
    }

    // MARK: Selection (#849)

    override var acceptsFirstResponder: Bool { true }
    override var canBecomeKeyView: Bool { true }

    private func viewPoint(_ event: NSEvent) -> CGPoint {
        let point = convert(event.locationInWindow, from: nil)
        return CGPoint(x: point.x, y: bounds.height - point.y)
    }

    override func mouseDown(with event: NSEvent) {
        guard admitPointer?() != false else { return }
        onPointerModifiers?(event.modifierFlags)
        window?.makeFirstResponder(self)
        // A double-click isolates a group (#855) or crops an image (#874);
        // on anything else it is a press like any other.
        if event.clickCount == 2, onDoubleClick?(viewPoint(event)) == true { return }
        onMouseDown?(viewPoint(event), event.modifierFlags.contains(.shift))
    }

    override func mouseDragged(with event: NSEvent) {
        onPointerModifiers?(event.modifierFlags)
        onMouseDragged?(viewPoint(event), event.modifierFlags.contains(.shift))
    }

    override func flagsChanged(with event: NSEvent) {
        super.flagsChanged(with: event)
        onPointerModifiers?(event.modifierFlags)
        onFinalDragPoint?(viewPoint(event), event.modifierFlags.contains(.shift))
    }

    override func mouseUp(with event: NSEvent) {
        onPointerModifiers?(event.modifierFlags)
        onFinalDragPoint?(viewPoint(event), event.modifierFlags.contains(.shift))
        onMouseUp?(viewPoint(event))
    }

    // MARK: Pen (#858)

    override func updateTrackingAreas() {
        super.updateTrackingAreas()
        if let tracking { removeTrackingArea(tracking) }
        let area = NSTrackingArea(rect: .zero, options: [.mouseMoved, .activeInKeyWindow, .inVisibleRect],
                                  owner: self, userInfo: nil)
        addTrackingArea(area)
        tracking = area
    }

    override func mouseMoved(with event: NSEvent) {
        onPointerModifiers?(event.modifierFlags)
        // The cursor rect sets it on entry; this keeps it under the
        // overlays above the view.
        if crosshair { NSCursor.crosshair.set() }
        onMouseMoved?(viewPoint(event), event.modifierFlags.contains(.shift))
    }

    override func resetCursorRects() {
        if crosshair { addCursorRect(bounds, cursor: .crosshair) }
    }

    var onTerrainSpace: ((Bool) -> Bool)?

    override func keyUp(with event: NSEvent) {
        if event.keyCode == 49, onTerrainSpace?(false) == true { return }
        super.keyUp(with: event)
    }

    override func resignFirstResponder() -> Bool {
        _ = onTerrainSpace?(false)
        return super.resignFirstResponder()
    }

    override func keyDown(with event: NSEvent) {
        let modifiers = event.modifierFlags.intersection([.command, .control, .option])
        guard modifiers.isEmpty else { super.keyDown(with: event); return }
        let step = event.modifierFlags.contains(.shift) ? LayoutWorkspaceModel.largeNudgePt : 1
        let handled: Bool
        switch event.keyCode {
        case 49: handled = onTerrainSpace?(true) ?? false
        case 123: handled = onNudge?(-step, 0) ?? false
        case 124: handled = onNudge?(step, 0) ?? false
        case 125: handled = onNudge?(0, step) ?? false // down the page: y grows
        case 126: handled = onNudge?(0, -step) ?? false
        case 51, 117: handled = onDelete?() ?? false
        case 53: cancelOperation(nil); return
        case 36, 76: handled = onReturn?() ?? false
        default: handled = LayoutTool.forKey(event.charactersIgnoringModifiers).map { onTool?($0) ?? false } ?? false
        }
        if !handled { super.keyDown(with: event) }
    }

    /// Edit › Select All (⌘A) while the page has focus.
    override func selectAll(_ sender: Any?) { onSelectAll?() }

    /// Edit › Delete while the page has focus.
    @objc func delete(_ sender: Any?) { _ = onDelete?() }

    /// Whether Edit › Delete has something to delete; set by the canvas.
    var hasSelection: (() -> Bool)?

    func validateMenuItem(_ item: NSMenuItem) -> Bool {
        switch item.action {
        case #selector(delete(_:)): hasSelection?() ?? false
        case #selector(selectAll(_:)): onSelectAll != nil
        default: true
        }
    }

    override func cancelOperation(_ sender: Any?) {
        if onCancel?() == true { return }
        // Nothing of the page's to cancel: the window's Escape (dismissing
        // an overlay or a card) runs as it does elsewhere.
        window?.windowController?.cancelOperation(sender)
    }
}

/// The page's artwork between the paper and the guides of `LayoutPageCanvas`.
@MainActor
struct LayoutPageArtworkView: NSViewRepresentable {
    let model: LayoutWorkspaceModel
    let request: LayoutPageDrawRequest?
    /// The pen is chosen: a crosshair over the canvas (#858).
    var crosshair = false

    func makeCoordinator() -> LayoutPageRenderer { LayoutPageRenderer(engine: model.document.engine) }

    func makeNSView(context: Context) -> LayoutPasteboardView {
        let view = LayoutPasteboardView(frame: .zero, device: CanvasGPU.device)
        let renderer = context.coordinator
        view.delegate = renderer
        renderer.requestDisplay = { [weak view] in view?.needsDisplay = true }
        model.focusPageCanvas = { [weak view] in
            guard let view else { return }
            view.window?.makeFirstResponder(view)
        }
        view.onPan = { [weak model] dx, dy in
            guard let model, model.activeFrameAnchorEditor?.hasDrag != true else { return }
            model.pan(dx: Double(dx), dy: Double(dy))
        }
        // #852: over a frame in contents mode a pinch zooms its map.
        view.onMagnify = { [weak model] delta, point, phase in
            model?.canvasMagnify(by: Double(delta), at: point, phase: phase)
        }
        // The chosen tool's gesture: the pen's (#858) or a selection's (#849).
        view.admitPointer = { [weak model] in model?.finishTextEditing() != false }
        view.onPointerModifiers = { [weak model] modifiers in
            model?.controlSuppressesSnap = modifiers.contains(.control)
            model?.shapeFromCenter = modifiers.contains(.option)
        }
        view.onFinalDragPoint = { [weak model] point, shift in
            guard let model else { return }
            if model.guideDrag != nil { model.dragGuide(to: point) }
            else if model.shapeDrag != nil { model.dragShape(to: point, shift: shift) }
            else if model.activeFrameContents?.terrain != nil, case .pan = model.frameContents?.gesture {
                model.updateContentsPan(to: point)
            }
            else if model.drag?.isActive == true { model.updateDrag(to: point, constrained: shift) }
            else if model.penDraft?.press?.dragging == true { model.penDragged(to: point, shift: shift) }
        }
        view.onMouseDown = { [weak model] point, shift in model?.canvasMouseDown(at: point, shift: shift) }
        view.onDoubleClick = { [weak model] point in model?.canvasDoubleClick(at: point) ?? false }
        view.onMouseDragged = { [weak model] point, shift in model?.canvasMouseDragged(to: point, shift: shift) }
        view.onMouseUp = { [weak model] point in model?.canvasMouseUp(at: point) }
        view.onMouseMoved = { [weak model] point, shift in model?.penMoved(to: point, shift: shift) }
        view.onTool = { [weak model] tool in model?.chooseTool(tool) ?? false }
        view.onReturn = { [weak model] in model?.canvasReturn() ?? false }
        view.onTerrainSpace = { [weak model] down in
            guard let model, model.activeFrameContents?.terrain != nil else { return false }
            model.terrainSpace = down
            return true
        }
        // #874: drop images to place them.
        view.onDropFiles = { [weak model] urls, point in
            guard let model, model.frameAnchorEditor == nil else { return false }
            return model.dropImages(urls, atView: point)
        }
        // In contents mode (#852) an arrow pans the map, never the frame.
        view.onNudge = { [weak model] dx, dy in model?.canvasNudge(dx: dx, dy: dy) ?? false }
        view.onDelete = { [weak model] in model?.canvasDelete() ?? false }
        view.onSelectAll = { [weak model] in
            guard let model, model.frameAnchorEditor == nil else { return }
            model.selectAll()
        }
        view.onCancel = { [weak model] in model?.canvasEscape() ?? false }
        view.hasSelection = { [weak model] in model.map { $0.activeFrameContents == nil && !$0.selection.isEmpty } ?? false }
        renderer.request = request
        view.crosshair = crosshair
        return view
    }

    func updateNSView(_ view: LayoutPasteboardView, context: Context) {
        context.coordinator.request = request
        view.crosshair = crosshair
    }
}
