// Better Cartography — proprietary, see app/LICENSE.
#if !SPIKE_HOST_ONLY
import CartoEngine
#endif
import Foundation
import Observation

/// What the spike knows, for the overlay and for standard output. The
/// overlay shows exactly this state, so a screenshot says whether the engine
/// started, which document is open and whether the frame on screen is the
/// engine's.
@MainActor
@Observable
final class SpikeModel {
    let arguments: SpikeArguments

    private(set) var runtimeLine = "starting"
    private(set) var sampleLine = "not opened"
    private(set) var documentLine: String?
    private(set) var probeLine: String?
    private(set) var frameLine = "no frame yet"
    private(set) var extentLine: String?
    private(set) var terrainLines: [String] = []
    private(set) var warningLines: [String] = []
    /// The newest failure. A frame that draws afterwards does not clear it.
    private(set) var errorLine: String?
    private(set) var document: OpenedDocument?
    private(set) var extentRequest: ExtentRequest?
    /// Where the scripted steps (`--tour`, `--save-roundtrip`) are.
    private(set) var scriptLine: String?

    /// `SPIKE first-frame ok` or the first `SPIKE error` has been printed.
    private var verdictReached = false
    private var reportedErrors: Set<String> = []
    private var lastTerrainText = ""
    private var lastWarningText: String?
    private var watchdog: Task<Void, Never>?
    /// The canvas on screen, for the scripted steps.
    private weak var canvas: MapCanvas.Coordinator?
    /// Settled frames the engine reported as not stale, and live frames, so far.
    private var freshFrames = 0
    private var liveFrames = 0
    private var lastFresh: SpikeCanvasRenderer.Frame?

    /// How long the first settled, fresh frame may take before it is reported missing.
    private static let firstFrameTimeout = Duration.seconds(120)

    init(arguments: SpikeArguments) {
        self.arguments = arguments
    }

    var headline: String {
        "EngineSpike · \(engineLinkKind)" + (document.map { " · engine \($0.engineVersion)" } ?? "")
    }

    // MARK: - Start-up

    /// Initialise the engine's runtime (here, on the main thread, before any
    /// other engine call), then open the sample off the main thread.
    func start() {
        SpikeLog.line("launch link=\(engineLinkKind) sample=\(arguments.sample.rawValue) probe=\(arguments.probe)"
            + " extent=\(arguments.extent.map { $0.map { String($0) }.joined(separator: ",") } ?? "document")"
            + " bundled-samples=\(SamplePackage.bundled().map(\.rawValue).joined(separator: ","))")
        guard arguments.problems.isEmpty else {
            runtimeLine = "not started"
            fail("arguments: " + arguments.problems.joined(separator: "; "))
            return
        }
        let runtime = EngineBootstrap.run(skip: arguments.skipRuntimeInit)
        runtimeLine = runtime.summary
        SpikeLog.line("runtime \(runtime.summary)")
        if let failure = runtime.failure {
            // As on the Mac: a broken bundled runtime stops the launch.
            fail("runtime: \(failure)")
            return
        }
        sampleLine = "opening \(arguments.sample.packageName)"
        let sample = arguments.sample
        let probe = arguments.probe
        Task {
            let opening = Task.detached(priority: .userInitiated) { () -> Result<Opened, SamplePackage.Failure> in
                do {
                    let document = try OpenedDocument.open(sample)
                    return .success(Opened(document: document, probe: probe ? EngineProbe.run(document) : nil))
                } catch {
                    return .failure(SamplePackage.Failure(description: engineMessage(error)))
                }
            }
            switch await opening.value {
            case .success(let opened): adopt(opened)
            case .failure(let failure):
                sampleLine = "\(sample.packageName) did not open"
                fail("open \(sample.packageName): \(failure.description)")
            }
        }
    }

    private struct Opened: Sendable {
        let document: OpenedDocument
        let probe: [EngineProbe.Check]?
    }

    private func adopt(_ opened: Opened) {
        let document = opened.document
        let megabytes = String(format: "%.1f", Double(document.packageBytes) / 1_048_576)
        let name = document.packageURL?.lastPathComponent ?? document.sample.packageName
        sampleLine = document.packageURL == nil
            ? "no package opened: the engine's untitled document (--sample empty)"
            : "\(name) copied to Documents/Samples "
                + "(\(megabytes) MB, \(document.copyMilliseconds) ms), opened in \(document.openMilliseconds) ms"
        let kinds = Dictionary(grouping: document.layers, by: \.kind)
            .map { "\($0.value.count) \($0.key)" }.sorted().joined(separator: ", ")
        documentLine = "crs \(document.crs) · \(document.layers.count) layers" + (kinds.isEmpty ? "" : " (\(kinds))")
        SpikeLog.line("opened \(name) engine=\(document.engineVersion) crs=\(document.crs)"
            + " layers=\(document.layers.count) copy-ms=\(document.copyMilliseconds) open-ms=\(document.openMilliseconds)"
            + " view=\(document.home.text)")
        if let checks = opened.probe {
            for check in checks {
                SpikeLog.line("probe \(check.name) \(check.ok ? "ok" : "FAIL") \(check.detail)")
            }
            let failed = checks.filter { !$0.ok }.map(\.name)
            probeLine = "\(checks.count - failed.count)/\(checks.count) ok"
                + (failed.isEmpty ? "" : " · FAIL: " + failed.joined(separator: ", "))
            SpikeLog.line("probe summary \(checks.count - failed.count)/\(checks.count) ok")
        }
        // The canvas appears now and asks for its first frame.
        self.document = document
        watchdog = Task { [weak self] in
            try? await Task.sleep(for: Self.firstFrameTimeout)
            guard !Task.isCancelled, let self, !self.verdictReached else { return }
            self.fail("first frame: no settled, fresh frame after \(Self.firstFrameTimeout.components.seconds) s (\(self.frameLine))")
        }
    }

    // MARK: - Canvas

    /// Where the canvas starts: `--extent`, else the document's own view. A
    /// package read back by `--save-roundtrip` always starts at its own view.
    func firstExtent(of document: OpenedDocument) -> ViewExtent {
        if !document.reopened, let box = arguments.extent {
            return ViewExtent(minX: box[0], minY: box[1], maxX: box[2], maxY: box[3])
        }
        return document.home
    }

    func showing(_ extent: ViewExtent) {
        extentLine = extent.text
    }

    func attach(canvas: MapCanvas.Coordinator) {
        self.canvas = canvas
    }

    func showHome() {
        guard let document else { return }
        request(firstExtent(of: document))
    }

    /// The extent of the document's data, when the engine can tell it.
    var dataExtent: ViewExtent? {
        guard let document, case .success(let extent?) = document.dataExtent else { return nil }
        return extent
    }

    func showData() {
        if let dataExtent { request(dataExtent) }
    }

    private func request(_ extent: ViewExtent) {
        extentRequest = ExtentRequest(id: (extentRequest?.id ?? 0) + 1, extent: extent)
    }

    func drew(_ frame: SpikeCanvasRenderer.Frame) {
        let text = "#\(frame.number) \(frame.settled ? "settled" : "live")"
            + (frame.stale ? ", stale (scene not built yet)" : ", fresh")
            + String(format: " · %.1f ms · ", frame.milliseconds) + "\(frame.width)×\(frame.height) px"
        if text != frameLine { frameLine = text }
        if !frame.settled { liveFrames += 1 }
        guard frame.settled, !frame.stale else { return }
        freshFrames += 1
        lastFresh = frame
        if !verdictReached {
            // The line automated checks wait for: the engine drew the scene
            // it built for this extent and size, and the frame was presented.
            if engineLinkKind == "carto-ffi" {
                SpikeLog.line("first-frame ok \(SpikeClock.milliseconds())")
            } else {
                SpikeLog.line("\(engineLinkKind) first-frame \(SpikeClock.milliseconds()) "
                    + "(no engine linked: this is not a render proof)")
            }
            logMemory("first-frame")
            reachVerdict(ok: true)
        }
        let warnings = document?.engine.lastRenderWarnings() ?? []
        let joined = warnings.joined(separator: "; ")
        if joined != lastWarningText {
            lastWarningText = joined
            warningLines = warnings
            SpikeLog.line("render-warnings \(warnings.count)" + (warnings.isEmpty ? "" : ": \(joined)"))
        }
    }

    func sampled(_ summary: PixelSummary) {
        SpikeLog.line("frame-pixels \(summary.text)")
    }

    func renderFailed(_ text: String) {
        frameLine = "render refused (previous frame kept)"
        fail("render: \(text)")
    }

    func terrain(_ status: [TerrainRenderStatusSpec]) {
        let names = Dictionary((document?.layers ?? []).map { ($0.id, $0.name) }, uniquingKeysWith: { first, _ in first })
        let lines = status.map { row -> String in
            var text = "\(names[row.layerId] ?? row.layerId): \(row.stage) \(row.quality)"
            if let shown = row.displayedQuality { text += ", showing \(shown)" }
            text += " · cpu \(row.cpuNodes) metal \(row.metalNodes)"
            if !row.fallbackReasons.isEmpty { text += " · fallback: " + row.fallbackReasons.joined(separator: "; ") }
            if let diagnostic = row.diagnostic { text += " · \(diagnostic)" }
            return text
        }
        let joined = lines.joined(separator: " || ")
        guard joined != lastTerrainText else { return }
        lastTerrainText = joined
        terrainLines = lines
        for line in lines { SpikeLog.line("terrain \(line) @\(SpikeClock.milliseconds())ms") }
    }

    private func logMemory(_ label: String) {
        if let memory = ProcessMemory.read() { SpikeLog.line("memory \(label) \(memory.text)") }
    }

    // MARK: - Scripted steps

    /// `--tour` and `--save-roundtrip`, in that order, after the first frame.
    /// Ends with `SPIKE script done ok|FAIL`.
    private func runScript() {
        Task {
            var ok = true
            if arguments.tour { ok = await tour() }
            if ok, arguments.saveRoundTrip { ok = await saveRoundTrip() }
            logMemory("script-done")
            scriptLine = (scriptLine.map { $0 + " · " } ?? "") + (ok ? "script done" : "script FAILED")
            SpikeLog.line("script done \(ok ? "ok" : "FAIL")")
            finish(ok: ok)
        }
    }

    /// The next settled, fresh frame of `document` after the first `count`
    /// fresh frames, drawn at `extent` when one is given.
    private func freshFrame(
        after count: Int, of document: UUID, at extent: ViewExtent?, within timeout: Duration
    ) async -> SpikeCanvasRenderer.Frame? {
        let deadline = ContinuousClock.now + timeout
        while ContinuousClock.now < deadline {
            if freshFrames > count, let frame = lastFresh, frame.document == document,
               extent == nil || frame.extent == extent {
                return frame
            }
            try? await Task.sleep(for: .milliseconds(50))
        }
        return nil
    }

    /// How long a stop of the tour, or the reopened document, may take to
    /// draw. Relief is recomputed for every settled view, on the CPU here.
    private static let scriptFrameTimeout = Duration.seconds(300)

    /// Zoom in, pan, zoom back out. Each stop is reached through live frames
    /// and ends on a settled frame; the stop stays on screen for
    /// `--tour-hold` seconds so a screenshot can be taken.
    private func tour() async -> Bool {
        guard let document, let canvas else {
            fail("tour: no canvas")
            return false
        }
        let home = firstExtent(of: document)
        let width = home.maxX - home.minX
        let height = home.maxY - home.minY
        /// A box `share` of the first view's size, centred at fractions of it (y from the south).
        func box(_ x: Double, _ y: Double, share: Double) -> ViewExtent {
            let centreX = home.minX + width * x
            let centreY = home.minY + height * y
            return ViewExtent(minX: centreX - width * share / 2, minY: centreY - height * share / 2,
                              maxX: centreX + width * share / 2, maxY: centreY + height * share / 2)
        }
        let stops: [(name: String, extent: ViewExtent)] = [
            ("zoom-in", box(0.45, 0.60, share: 0.4)),
            ("pan", box(0.58, 0.28, share: 0.4)),
            ("zoom-out", home),
        ]
        // The first frame stays on screen as long as every stop does.
        scriptLine = "tour: first view"
        try? await Task.sleep(for: .seconds(arguments.tourHoldSeconds))
        for (index, stop) in stops.enumerated() {
            scriptLine = "tour \(index + 1)/\(stops.count) \(stop.name): moving"
            let freshBefore = freshFrames
            let liveBefore = liveFrames
            let started = ContinuousClock.now
            await canvas.animate(to: stop.extent, steps: 24, interval: .milliseconds(33))
            showing(stop.extent)
            guard let frame = await freshFrame(after: freshBefore, of: document.instance, at: stop.extent,
                                               within: Self.scriptFrameTimeout) else {
                fail("tour: no settled, fresh frame at stop \(index + 1) (\(stop.name)) "
                    + "after \(Self.scriptFrameTimeout.components.seconds) s (\(frameLine))")
                return false
            }
            let took = Int((ContinuousClock.now - started) / .milliseconds(1))
            scriptLine = "tour \(index + 1)/\(stops.count) \(stop.name): settled after \(took) ms"
            SpikeLog.line("tour stop \(index + 1)/\(stops.count) \(stop.name) extent=\(stop.extent.text)"
                + " live-frames=\(liveFrames - liveBefore) settled-fresh-after-ms=\(took)"
                + " frame=#\(frame.number) \(frame.width)x\(frame.height)"
                + (terrainLines.isEmpty ? "" : " terrain=[\(terrainLines.joined(separator: " || "))]"))
            logMemory("tour-stop-\(index + 1)")
            try? await Task.sleep(for: .seconds(arguments.tourHoldSeconds))
        }
        SpikeLog.line("tour done \(stops.count) stops")
        return true
    }

    /// Change the document, write it with the engine's package writer, read
    /// the written package back in a second engine, compare, then put the
    /// reopened document on the canvas and wait for the engine to draw it.
    private func saveRoundTrip() async -> Bool {
        guard let document else {
            fail("save-roundtrip: no document")
            return false
        }
        guard document.packageURL != nil else {
            fail("save-roundtrip: --sample empty has no package")
            return false
        }
        scriptLine = "save round trip: writing"
        // The view that is saved: a quarter of the first view, so the reopened
        // document visibly starts somewhere else than the sample does.
        let home = firstExtent(of: document)
        let view = ViewExtent(
            minX: home.minX + (home.maxX - home.minX) * 0.30, minY: home.minY + (home.maxY - home.minY) * 0.35,
            maxX: home.minX + (home.maxX - home.minX) * 0.80, maxY: home.minY + (home.maxY - home.minY) * 0.85)
        let outcome = await Task.detached(priority: .userInitiated) {
            SaveRoundTrip.run(document, view: view)
        }.value
        for line in outcome.lines { SpikeLog.line("save-roundtrip \(line)") }
        guard let reopened = outcome.reopened, outcome.failure == nil else {
            SpikeLog.line("save-roundtrip FAIL \(outcome.failure ?? "no reopened document")")
            fail("save-roundtrip: \(outcome.failure ?? "no reopened document")")
            return false
        }
        // Draw the package that was read back: the canvas is rebuilt for it.
        let freshBefore = freshFrames
        let started = ContinuousClock.now
        let name = reopened.packageURL?.lastPathComponent ?? "?"
        sampleLine = "\(name) written by this app, then reopened in \(reopened.openMilliseconds) ms"
        let kinds = Dictionary(grouping: reopened.layers, by: \.kind)
            .map { "\($0.value.count) \($0.key)" }.sorted().joined(separator: ", ")
        documentLine = "crs \(reopened.crs) · \(reopened.layers.count) layers (\(kinds))"
        scriptLine = "save round trip: drawing the reopened package"
        self.document = reopened
        guard let frame = await freshFrame(after: freshBefore, of: reopened.instance, at: nil,
                                           within: Self.scriptFrameTimeout) else {
            SpikeLog.line("save-roundtrip FAIL the reopened document drew no settled, fresh frame")
            fail("save-roundtrip: the reopened document drew no settled, fresh frame after "
                + "\(Self.scriptFrameTimeout.components.seconds) s (\(frameLine))")
            return false
        }
        let took = Int((ContinuousClock.now - started) / .milliseconds(1))
        scriptLine = "save round trip ok: \(name) drawn \(took) ms after reopening"
        SpikeLog.line("save-roundtrip ok \(name) identical to the written document;"
            + " reopened-frame-after-ms=\(took) frame=#\(frame.number) extent=\(frame.extent.text)")
        return true
    }

    // MARK: - Verdict

    private func fail(_ text: String) {
        errorLine = text
        // Each distinct failure once: a refused frame repeats on every redraw.
        if reportedErrors.insert(text).inserted {
            SpikeLog.line("error \(text)")
        }
        if !verdictReached { reachVerdict(ok: false) }
    }

    private func reachVerdict(ok: Bool) {
        verdictReached = true
        watchdog?.cancel()
        if ok, arguments.hasScript {
            runScript()
        } else {
            finish(ok: ok)
        }
    }

    /// `--exit-after`, counted from the verdict or from the end of the scripted steps.
    private func finish(ok: Bool) {
        guard let seconds = arguments.exitAfterSeconds else { return }
        Task {
            try? await Task.sleep(for: .seconds(seconds))
            SpikeLog.line("exit \(ok ? 0 : 1) after --exit-after \(seconds)")
            exit(ok ? 0 : 1)
        }
    }
}
