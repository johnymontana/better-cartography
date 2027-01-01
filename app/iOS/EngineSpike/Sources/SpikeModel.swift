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

    /// `SPIKE first-frame ok` or the first `SPIKE error` has been printed.
    private var verdictReached = false
    private var reportedErrors: Set<String> = []
    private var lastTerrainText = ""
    private var lastWarningText: String?
    private var watchdog: Task<Void, Never>?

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

    /// Where the canvas starts: `--extent`, else the document's own view.
    func firstExtent(of document: OpenedDocument) -> ViewExtent {
        if let box = arguments.extent {
            return ViewExtent(minX: box[0], minY: box[1], maxX: box[2], maxY: box[3])
        }
        return document.home
    }

    func showing(_ extent: ViewExtent) {
        extentLine = extent.text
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
        guard frame.settled, !frame.stale else { return }
        if !verdictReached {
            // The line automated checks wait for: the engine drew the scene
            // it built for this extent and size, and the frame was presented.
            if engineLinkKind == "carto-ffi" {
                SpikeLog.line("first-frame ok \(SpikeClock.milliseconds())")
            } else {
                SpikeLog.line("\(engineLinkKind) first-frame \(SpikeClock.milliseconds()) "
                    + "(no engine linked: this is not a render proof)")
            }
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
        for line in lines { SpikeLog.line("terrain \(line)") }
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
        guard let seconds = arguments.exitAfterSeconds else { return }
        Task {
            try? await Task.sleep(for: .seconds(seconds))
            SpikeLog.line("exit \(ok ? 0 : 1) after --exit-after \(seconds)")
            exit(ok ? 0 : 1)
        }
    }
}
