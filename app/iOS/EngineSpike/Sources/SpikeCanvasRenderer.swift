// Better Cartography — proprietary, see app/LICENSE.
#if !SPIKE_HOST_ONLY
import CartoEngine
#endif
import MetalKit

/// The Metal device and command queue the canvas uses for the whole run, so
/// the engine keeps one Skia GPU context (as `CanvasGPU` on the Mac).
@MainActor
enum CanvasGPU {
    static let device: (any MTLDevice)? = MTLCreateSystemDefaultDevice()
    static let queue: (any MTLCommandQueue)? = device?.makeCommandQueue()
}

/// Draws the document into the canvas, as `MapCanvasRenderer` does on the
/// Mac: on each `draw(in:)` (main thread) the engine renders `extent`
/// straight into the view's drawable with Skia's Metal backend and submits
/// that work to the shared queue; the drawable is then presented from a
/// command buffer on the same queue. Frames during a gesture or a resize are
/// live (the cached scene under a transform); the first frame at rest is
/// settled and asks the engine's render thread for the scene of that extent
/// and size. Until that scene is built the engine draws the previous one, or
/// the empty map before the first, and says so (`lastFrameWasStale`); the
/// scene observer then asks for another frame.
///
/// The extent is only ever an argument of the frame. The spike never calls
/// `setViewExtent`, so the document is not changed by looking at it.
@MainActor
final class SpikeCanvasRenderer: NSObject, MTKViewDelegate {
    struct Frame: Sendable {
        var number: Int
        var settled: Bool
        /// The engine drew an older scene, or the empty map, while the one it asked for is built.
        var stale: Bool
        var milliseconds: Double
        var width: Int
        var height: Int
        /// The extent this frame was asked to draw.
        var extent: ViewExtent
        /// The opening (`OpenedDocument.instance`) this frame belongs to.
        var document: UUID
    }

    /// The extent to draw. The gestures move it.
    var extent: ViewExtent
    /// A gesture is moving `extent`.
    var live = false
    var onFrame: ((Frame) -> Void)?
    /// The engine refused a frame; the previous one stays on screen.
    var onFailure: ((String) -> Void)?
    var onTerrainStatus: (([TerrainRenderStatusSpec]) -> Void)?
    /// Statistics of the next settled, fresh frame's pixels, then cleared.
    var onPixels: (@MainActor @Sendable (PixelSummary) -> Void)?

    private var resizing = false
    private var resizeSettle: Task<Void, Never>?
    private static let resizeSettleDelay = Duration.milliseconds(150)

    private let engine: Engine
    private let document: UUID
    private let queue: (any MTLCommandQueue)?
    private var frames = 0

    init(engine: Engine, document: UUID, queue: (any MTLCommandQueue)?, extent: ViewExtent) {
        self.engine = engine
        self.document = document
        self.queue = queue
        self.extent = extent
    }

    /// Redraw `view` whenever the engine's render thread has built a scene it asked for.
    func redrawWhenScenesAreReady(in view: MTKView) {
        engine.setSceneObserver(observer: SceneReadyRelay { [weak view] in
            Task { @MainActor in view?.setNeedsDisplay() }
        })
    }

    func mtkView(_ view: MTKView, drawableSizeWillChange size: CGSize) {
        // Draw the cached scene scaled into each new size (rotation, split
        // view); once the size has stayed put, one settled frame rebuilds it.
        resizing = true
        resizeSettle?.cancel()
        resizeSettle = Task { [weak self, weak view] in
            try? await Task.sleep(for: Self.resizeSettleDelay)
            guard !Task.isCancelled, let self else { return }
            self.resizing = false
            view?.setNeedsDisplay()
        }
        view.setNeedsDisplay()
    }

    func draw(in view: MTKView) {
        guard view.bounds.width >= 1, view.bounds.height >= 1 else { return }
        guard let device = view.device, let queue else {
            onFailure?("Metal is unavailable: no device or command queue")
            return
        }
        // No drawable before the view is on screen; the next display pass retries.
        guard let drawable = view.currentDrawable else { return }
        let texture = drawable.texture
        let settled = !(live || resizing)
        let drawn = extent
        let started = CACurrentMediaTime()
        do {
            try engine.renderIntoTexture(
                device: Self.handle(device), queue: Self.handle(queue), texture: Self.handle(texture),
                width: UInt32(texture.width), height: UInt32(texture.height),
                scale: Double(texture.width) / Double(view.bounds.width),
                extent: drawn, frame: settled ? .settled : .live)
        } catch {
            // Keep the previous frame on screen, as the Mac canvas does.
            onFailure?(engineMessage(error))
            return
        }
        let stale = engine.lastFrameWasStale()
        guard let commands = queue.makeCommandBuffer() else {
            onFailure?("could not make the presentation command buffer")
            return
        }
        if settled, !stale, let report = onPixels,
           let copy = PixelSummary.copyForReadback(texture, device: device, commands: commands) {
            onPixels = nil
            let copied = UncheckedSendable(copy)
            commands.addCompletedHandler { _ in
                let summary = PixelSummary(reading: copied.value)
                Task { @MainActor in report(summary) }
            }
        }
        commands.present(drawable)
        commands.commit()
        frames += 1
        onFrame?(Frame(number: frames, settled: settled, stale: stale,
                       milliseconds: (CACurrentMediaTime() - started) * 1000,
                       width: texture.width, height: texture.height, extent: drawn, document: document))
        if let status = try? engine.terrainRenderStatus() { onTerrainStatus?(status) }
    }

    /// An Objective-C object's address, as the engine takes it. The caller
    /// keeps the object alive for the call.
    private static func handle(_ object: AnyObject) -> UInt64 {
        UInt64(UInt(bitPattern: Unmanaged.passUnretained(object).toOpaque()))
    }
}

/// The engine's scene observer: called on its render thread when a scene is
/// built, it hands the news on through `onReady`. It holds nothing but that
/// closure, which holds the view weakly.
final class SceneReadyRelay: SceneObserver {
    private let onReady: @Sendable () -> Void

    init(onReady: @escaping @Sendable () -> Void) {
        self.onReady = onReady
    }

    func sceneReady() {
        onReady()
    }
}

/// What a frame's pixels hold, so an automated check can tell a drawn map
/// from a blank drawable without looking at a screenshot: 4,096 samples on a
/// 64 by 64 grid, how many distinct colours they have and how much of the
/// frame the commonest one covers.
struct PixelSummary: Sendable {
    var width = 0
    var height = 0
    var samples = 0
    var distinctColours = 0
    /// The commonest colour as `#rrggbb`.
    var dominant = "none"
    var dominantShare = 0.0

    /// Blit `texture` into a CPU-readable copy as part of `commands` (a
    /// drawable's own storage may not be readable).
    @MainActor
    static func copyForReadback(
        _ texture: any MTLTexture, device: any MTLDevice, commands: any MTLCommandBuffer
    ) -> (any MTLTexture)? {
        let descriptor = MTLTextureDescriptor.texture2DDescriptor(
            pixelFormat: texture.pixelFormat, width: texture.width, height: texture.height, mipmapped: false)
        descriptor.storageMode = .shared
        descriptor.usage = .shaderRead
        guard texture.pixelFormat == .bgra8Unorm,
              let copy = device.makeTexture(descriptor: descriptor),
              let blit = commands.makeBlitCommandEncoder()
        else { return nil }
        blit.copy(from: texture, sourceSlice: 0, sourceLevel: 0, sourceOrigin: MTLOrigin(x: 0, y: 0, z: 0),
                  sourceSize: MTLSize(width: texture.width, height: texture.height, depth: 1),
                  to: copy, destinationSlice: 0, destinationLevel: 0, destinationOrigin: MTLOrigin(x: 0, y: 0, z: 0))
        blit.endEncoding()
        return copy
    }

    /// Read a `.bgra8Unorm` texture whose commands have completed.
    init(reading texture: any MTLTexture) {
        width = texture.width
        height = texture.height
        guard width > 0, height > 0 else { return }
        var pixels = [UInt8](repeating: 0, count: width * height * 4)
        pixels.withUnsafeMutableBytes { buffer in
            guard let base = buffer.baseAddress else { return }
            texture.getBytes(base, bytesPerRow: width * 4,
                             from: MTLRegionMake2D(0, 0, width, height), mipmapLevel: 0)
        }
        var counts: [UInt32: Int] = [:]
        let grid = 64
        for row in 0..<grid {
            for column in 0..<grid {
                let x = min(width - 1, (column * 2 + 1) * width / (grid * 2))
                let y = min(height - 1, (row * 2 + 1) * height / (grid * 2))
                let at = (y * width + x) * 4
                // Bytes are B, G, R, A; key by 0xRRGGBB.
                let colour = UInt32(pixels[at + 2]) << 16 | UInt32(pixels[at + 1]) << 8 | UInt32(pixels[at])
                counts[colour, default: 0] += 1
            }
        }
        samples = grid * grid
        distinctColours = counts.count
        if let top = counts.max(by: { $0.value < $1.value }) {
            dominant = String(format: "#%06x", top.key)
            dominantShare = Double(top.value) / Double(samples)
        }
    }

    var text: String {
        "\(width)x\(height) samples=\(samples) distinct-colours=\(distinctColours) "
            + "dominant=\(dominant) \(Int((dominantShare * 100).rounded()))%"
    }
}

/// Carries a Metal object into a completion handler that runs on Metal's
/// own thread; the object is only read there, after its commands completed.
struct UncheckedSendable<Value>: @unchecked Sendable {
    let value: Value

    init(_ value: Value) {
        self.value = value
    }
}
