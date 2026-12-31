// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import MetalKit
import os

/// The Metal device and command queue every canvas shares, so the engine
/// keeps one Skia GPU context for the whole app.
@MainActor
enum CanvasGPU {
    static let device: (any MTLDevice)? = MTLCreateSystemDefaultDevice()
    static let queue: (any MTLCommandQueue)? = device?.makeCommandQueue()
}

/// Draws a document's map into its canvas. On each `draw(in:)` (main
/// thread) the engine renders `extent` straight into the view's drawable
/// with Skia's Metal backend and submits that work to the shared queue; the
/// drawable is then presented from a command buffer on the same queue, so it
/// goes on screen after the drawing. While a gesture or a resize is under
/// way, frames are live: the engine redraws its cached scene under a
/// transform (sharp vectors, no bitmap scaling). The first frame after the
/// view comes to rest is settled: it asks the engine's render thread for a
/// scene built for the final extent and size, and draws the cached one moved
/// into place meanwhile, so no frame waits for the database. When the scene
/// is ready the engine tells `SceneReadyRelay`, which asks for another frame.
@MainActor
final class MapCanvasRenderer: NSObject, MTKViewDelegate {
    /// The extent to draw. The controller moves it during gestures, ahead of
    /// the engine's committed view.
    var extent: ViewExtent
    /// A gesture is moving `extent`; set by the controller.
    var live = false
    /// Called after each settled frame is drawn, when the engine's
    /// `lastRenderWarnings` are those of the scene on screen.
    var onSettledFrame: (() -> Void)?
    var onFailure: ((String?) -> Void)?
    #if CARTO_MAC_UI_SMOKE
    // App-hosted tests read this window's own Metal texture before presentation.
    // AppKit's view snapshots alone can omit the drawable.
    var captureSettledTexture: (@MainActor (any MTLCommandQueue, any MTLTexture) -> Void)?
    /// Match a submitted frame with its actual Metal presentation time.
    var capturePresentation: (@MainActor @Sendable (CFTimeInterval, CFTimeInterval) -> Void)?
    #endif
    /// Clear selection geometry as soon as a live frame or resize starts.
    var onUnsettledFrame: (() -> Void)?
    /// A fresh scene may have fetched new vector-tile properties.
    var onSceneReady: (() -> Void)?
    /// Includes live frames: Preview is never presented as a Final result.
    var onTerrainStatus: (([TerrainRenderStatusSpec]) -> Void)?
    /// Host policy recovery text only, including vector previews with no terrain row.
    var onResourceStatus: ((NativeResourceRefusalReceipt?) -> Void)?

    /// The drawable size changed recently (live resize, sidebar animation).
    private var resizing = false
    private var resizeSettle: Task<Void, Never>?
    private var capacityWatch: Task<Void, Never>?
    private var resourceRecovery = CanvasResourceRecovery()
    /// How long the size must stay put before the scene is rebuilt for it.
    private static let resizeSettleDelay = Duration.milliseconds(150)

    private let engine: Engine
    private let queue: (any MTLCommandQueue)?
    private var lastError: String?
    #if CANVAS_METRICS
    private let qualification = TerrainQualificationRecorder()
    #endif

    private static let log = Logger(subsystem: "com.bettercartography.app", category: "canvas")
    private static let signposter = OSSignposter(logger: log)

    #if DEBUG || CANVAS_METRICS
    let frameStats = CanvasFrameStats()
    #endif

    init(engine: Engine, queue: (any MTLCommandQueue)?, extent: ViewExtent) {
        self.engine = engine
        self.queue = queue
        self.extent = extent
    }

    deinit { capacityWatch?.cancel() }

    /// Redraw `view` whenever the engine's render thread has built a scene
    /// it asked for (a settled frame drew the previous one meanwhile).
    func redrawWhenScenesAreReady(in view: MTKView) {
        engine.setSceneObserver(observer: SceneReadyRelay { [weak self, weak view] in
            Task { @MainActor in
                view?.needsDisplay = true
                self?.onSceneReady?()
            }
        })
        capacityWatch?.cancel()
        let capacityChanges = AgentResources.coordinator.nativeCapacityChanges
        capacityWatch = Task { [weak self, weak view] in
            for await _ in capacityChanges {
                guard !Task.isCancelled else { break }
                guard let self, let view else { continue }
                // Unblocked canvases do not cross FFI for every native scratch
                // release. A recorded failure still revalidates the receipt in
                // Rust before treating an external recovery as useful.
                let wasBlocked = self.resourceRecovery.refusal != nil
                if self.resourceRecovery.shouldRetry(
                    currentReceipt: { self.engine.lastNativeResourceRefusal() },
                    capacityEpoch: { AgentResources.coordinator.nativeCapacityEpoch(scopeId: $0) }
                ) { view.needsDisplay = true }
                if wasBlocked && self.resourceRecovery.refusal == nil { self.onResourceStatus?(nil) }
            }
        }
    }

    func clearSupersededResourceStatus() {
        if engine.lastNativeResourceRefusal() == nil {
            resourceRecovery.record(nil)
            onResourceStatus?(nil)
        }
    }

    func mtkView(_ view: MTKView, drawableSizeWillChange size: CGSize) {
        // Draw the cached scene scaled into each new size; once the size has
        // stayed put for a moment, draw one settled frame, which rebuilds it.
        resizing = true
        onUnsettledFrame?()
        resizeSettle?.cancel()
        resizeSettle = Task { [weak self, weak view] in
            try? await Task.sleep(for: Self.resizeSettleDelay)
            guard !Task.isCancelled, let self else { return }
            self.resizing = false
            view?.needsDisplay = true
        }
        view.needsDisplay = true
    }

    func draw(in view: MTKView) {
        // The map stays mounted behind Scenes. A document change can
        // invalidate it during a proof, when no map frame is visible.
        // Never compete for a drawable or terrain grant while hidden.
        guard !view.isHiddenOrHasHiddenAncestor else { return }
        guard view.bounds.width >= 1, view.bounds.height >= 1 else { onUnsettledFrame?(); return }
        guard let device = view.device, let queue, let drawable = view.currentDrawable else {
            onUnsettledFrame?()
            onFailure?("Map display unavailable. Retry Preview when the window is visible.")
            return
        }
        let texture = drawable.texture
        if live || resizing { onUnsettledFrame?() }
        let signpost = Self.signposter.beginInterval("frame")
        defer { Self.signposter.endInterval("frame", signpost) }
        #if DEBUG || CANVAS_METRICS
        let start = CACurrentMediaTime()
        #endif
        #if CANVAS_METRICS
        let qualificationBefore = CACurrentMediaTime()
        var qualificationReport: TerrainCanvasReportSpec?
        #endif
        do {
            #if CANVAS_METRICS
            if qualification.enabled {
                qualificationReport = try engine.renderIntoTextureWithReport(
                    device: Self.handle(device), queue: Self.handle(queue), texture: Self.handle(texture),
                    width: UInt32(texture.width), height: UInt32(texture.height),
                    scale: Double(texture.width) / Double(view.bounds.width),
                    extent: extent, frame: live || resizing ? .live : .settled)
            } else {
                try engine.renderIntoTexture(
                    device: Self.handle(device), queue: Self.handle(queue), texture: Self.handle(texture),
                    width: UInt32(texture.width), height: UInt32(texture.height),
                    scale: Double(texture.width) / Double(view.bounds.width),
                    extent: extent, frame: live || resizing ? .live : .settled)
            }
            #else
            try engine.renderIntoTexture(
                device: Self.handle(device), queue: Self.handle(queue), texture: Self.handle(texture),
                width: UInt32(texture.width), height: UInt32(texture.height),
                scale: Double(texture.width) / Double(view.bounds.width),
                extent: extent, frame: live || resizing ? .live : .settled)
            #endif
            lastError = nil
            resourceRecovery.record(nil)
            onResourceStatus?(nil)
        } catch {
            #if CANVAS_METRICS
            qualification.failed("engine_render")
            #endif
            let refusal = engine.lastNativeResourceRefusal()
            resourceRecovery.record(refusal)
            onResourceStatus?(refusal)
            onUnsettledFrame?()
            onFailure?(refusal == nil ? "Map rendering failed. The previous image may be out of date." : nil)
            // Keep the previous frame on screen; report each new failure once.
            let message = String(describing: error)
            if message != lastError {
                Self.log.error("canvas render failed: \(message, privacy: .public)")
                lastError = message
            }
            return
        }
        #if CANVAS_METRICS
        let qualificationAfter = CACurrentMediaTime()
        #endif
        guard let commands = queue.makeCommandBuffer() else {
            onUnsettledFrame?()
            onFailure?("Could not present the map. Retry Preview.")
            #if CANVAS_METRICS
            qualification.failed("presentation_command_buffer")
            #endif
            return
        }
        #if CANVAS_METRICS
        var qualificationFrame: UInt64?
        if let report = qualificationReport {
            qualificationFrame = qualification.willSubmit(report, before: qualificationBefore, after: qualificationAfter,
                visible: view.window?.isVisible == true && view.window?.occlusionState.contains(.visible) == true,
                isVisibleNow: { [weak view] in
                    view?.window?.isVisible == true && view?.window?.occlusionState.contains(.visible) == true
                }, drawable: drawable)
        }
        #endif
        #if CARTO_MAC_UI_SMOKE
        if !live && !resizing { captureSettledTexture?(queue, texture) }
        if let capturePresentation {
            let submitted = CACurrentMediaTime()
            drawable.addPresentedHandler { presented in
                let time = presented.presentedTime
                guard time > 0 else { return }
                Task { @MainActor in capturePresentation(submitted, time) }
            }
        }
        #endif
        #if DEBUG || CANVAS_METRICS
        // A fast frame may already have presented by the time commit returns.
        frameStats.observePresentation(drawable)
        #endif
        commands.present(drawable)
        commands.commit()
        onFailure?(nil)
        #if CANVAS_METRICS
        if qualificationReport != nil { qualification.didSubmit(qualificationFrame) }
        #endif
        if let status = try? engine.terrainRenderStatus() { onTerrainStatus?(status) }
        if !(live || resizing) { onSettledFrame?() }
        #if DEBUG || CANVAS_METRICS
        frameStats.record(milliseconds: (CACurrentMediaTime() - start) * 1000)
        #endif
    }

    /// An Objective-C object's address, as the engine takes it. The caller
    /// keeps the object alive for the call.
    private static func handle(_ object: AnyObject) -> UInt64 {
        UInt64(UInt(bitPattern: Unmanaged.passUnretained(object).toOpaque()))
    }
}

/// The engine's scene observer: called on its render thread when a scene is
/// built, it hands the news to the main actor through `onReady`. It holds
/// nothing but that closure, which holds the view weakly, so the engine
/// keeping its observer keeps no canvas alive.
final class SceneReadyRelay: SceneObserver {
    private let onReady: @Sendable () -> Void

    init(onReady: @escaping @Sendable () -> Void) {
        self.onReady = onReady
    }

    func sceneReady() {
        onReady()
    }
}

#if DEBUG || CANVAS_METRICS
/// Debug builds, or Release with CANVAS_METRICS: canvas frame times for
/// checking the 60 fps target without disabling Release optimizations.
/// Records how long each `draw(in:)` takes and the interval between frames
/// reaching the screen; `flush` logs a summary (subsystem
/// `com.bettercartography.app`, category `canvas`) and appends it to
/// `/tmp/BetterCartography-canvas.log`. The controller flushes at the end of
/// every gesture.
@MainActor
final class CanvasFrameStats {
    private var drawMs: [Double] = []
    private var presentIntervalsMs: [Double] = []
    private var longPresentGapsMs: [Double] = []
    private var lastPresented: CFTimeInterval = 0

    private static let log = Logger(subsystem: "com.bettercartography.app", category: "canvas")
    static let path = "/tmp/BetterCartography-canvas.log"

    func record(milliseconds: Double) { drawMs.append(milliseconds) }

    func observePresentation(_ drawable: any MTLDrawable) {
        drawable.addPresentedHandler { [weak self] presented in
            let time = presented.presentedTime
            Task { @MainActor in self?.presented(at: time) }
        }
    }

    private func presented(at time: CFTimeInterval) {
        guard time > 0 else { return }
        let previous = lastPresented
        guard time > previous else { return }
        lastPresented = time
        guard previous > 0 else { return }
        let interval = (time - previous) * 1000
        // Keep long gaps visible: they may be idle time between gestures,
        // but a hitch over 100 ms must not disappear from the diagnostics.
        if interval < 100 { presentIntervalsMs.append(interval) }
        else { longPresentGapsMs.append(interval) }
    }

    func flush(label: String) {
        guard !drawMs.isEmpty else { return }
        func summary(_ values: [Double]) -> String {
            guard !values.isEmpty else { return "n/a" }
            let sorted = values.sorted()
            let mean = sorted.reduce(0, +) / Double(sorted.count)
            let p95 = sorted[min(sorted.count - 1, Int(Double(sorted.count - 1) * 0.95 + 0.5))]
            return String(format: "mean %.2f p95 %.2f max %.2f", mean, p95, sorted.last ?? 0)
        }
        note("\(label): \(drawMs.count) frames; draw(in:) ms \(summary(drawMs)); "
            + "present interval ms \(summary(presentIntervalsMs)); "
            + "gaps >=100 ms (idle or hitch): \(longPresentGapsMs.count), \(summary(longPresentGapsMs))")
        drawMs.removeAll()
        presentIntervalsMs.removeAll()
        longPresentGapsMs.removeAll()
    }

    /// Log one line and append it, timestamped, to the log file.
    func note(_ text: String) {
        let line = "\(Date()) \(text)"
        Self.log.info("\(line, privacy: .public)")
        if let data = (line + "\n").data(using: .utf8) {
            if let file = FileHandle(forWritingAtPath: Self.path) {
                file.seekToEndOfFile()
                file.write(data)
                file.closeFile()
            } else {
                FileManager.default.createFile(atPath: Self.path, contents: data)
            }
        }
    }
}
#endif

/// Canvas presentation state, not resource policy. Keep native epoch/receipt
/// authority in the engine/coordinator and do no work for an unblocked canvas.
struct CanvasResourceRecovery {
    private(set) var refusal: NativeResourceRefusalReceipt?
    mutating func record(_ receipt: NativeResourceRefusalReceipt?) { refusal = receipt }
    mutating func shouldRetry(
        currentReceipt: () -> NativeResourceRefusalReceipt?,
        capacityEpoch: (UInt64) -> UInt64
    ) -> Bool {
        guard refusal != nil else { return false }
        guard let current = currentReceipt() else { refusal = nil; return false }
        refusal = current
        return capacityEpoch(current.scopeId) > current.capacityEpoch
    }
}
