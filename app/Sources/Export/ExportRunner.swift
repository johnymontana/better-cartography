// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import Observation
import Synchronization
import UniformTypeIdentifiers

/// The export sheet's state and its run: the save panel, the export on a
/// background task, progress and cancel, and the result. The engine and the
/// raster job are `Sendable` and run off the main actor; everything the
/// sheet shows is main-actor state.
@MainActor
@Observable
final class ExportRunner {
    enum Phase {
        /// Choosing options; `message` is the outcome of the last run that
        /// did not finish (an error, or a cancel), shown in the sheet.
        case editing(message: String?)
        /// `fraction` is `nil` while the progress is unknown (the scene is
        /// being built).
        case running(status: String, fraction: Double?, cancellable: Bool)
        case finished(files: [URL], warnings: [String])
    }

    var options: ExportOptions {
        didSet { if options.format == oldValue.format { options.remember() } }
    }
    private(set) var phase: Phase = .editing(message: nil)

    /// Which extent is exported; the sheet starts at the current view.
    var extentMode: ExportExtentMode = .view
    /// The extent of `custom`, in map units; it starts as the view the
    /// canvas shows.
    var customExtent: ViewExtent
    /// The view, as the project stores it.
    @ObservationIgnored let viewExtent: ViewExtent
    /// Every layer's extent (`Engine.dataExtent`), or `nil` without data.
    @ObservationIgnored let allLayersExtent: ViewExtent?

    @ObservationIgnored private let engine: Engine
    @ObservationIgnored private let documentName: String
    @ObservationIgnored private let directory: URL?
    @ObservationIgnored private let canvasSize: CGSize
    @ObservationIgnored private var relay: ExportProgressRelay?
    /// The sheet, which hosts the save panel and is dismissed by Done.
    @ObservationIgnored weak var host: NSViewController?

    init(engine: Engine, documentName: String, directory: URL?, canvasSize: CGSize) {
        self.engine = engine
        self.documentName = documentName
        self.directory = directory
        self.canvasSize = canvasSize
        options = ExportOptions.remembered(for: ExportOptions.lastFormat(), canvasSize: canvasSize)
        let view = engine.viewExtent()
        viewExtent = view
        allLayersExtent = (try? engine.dataExtent()) ?? nil
        customExtent = fitViewExtent(extent: view, width: Double(canvasSize.width), height: Double(canvasSize.height))
    }

    /// The extent to pass to the engine: `nil` for the current view.
    var exportExtent: ViewExtent? {
        switch extentMode {
        case .view: nil
        case .all: allLayersExtent
        case .custom: customExtent
        }
    }

    /// The page the export draws on: pixels for a raster, the canvas in
    /// points for SVG.
    var pageSize: (width: Int, height: Int) {
        options.format.isRaster
            ? options.pixelSize
            : (Int(max(1, canvasSize.width.rounded())), Int(max(1, canvasSize.height.rounded())))
    }

    /// Map units per pixel (or, for SVG, per point) of the export.
    var unitsPerPageUnit: Double? {
        let size = pageSize
        return ExportOptions.unitsPerPageUnit(extent: exportExtent ?? viewExtent, width: size.width, height: size.height)
    }

    /// Why the options or the extent cannot be exported, or `nil`.
    var problem: String? {
        if let problem = options.problem { return problem }
        switch extentMode {
        case .view: return nil
        case .all: return allLayersExtent == nil ? "No layer has data to export." : nil
        case .custom: return ExportOptions.problem(of: customExtent)
        }
    }

    var isRunning: Bool {
        if case .running = phase { return true }
        return false
    }

    /// Switch the format, bringing back the choices last used for it.
    func select(format: ExportFormat) {
        guard format != options.format else { return }
        options = ExportOptions.remembered(for: format, canvasSize: canvasSize)
        options.remember()
    }

    /// Restore the defaults of the current format.
    func resetToDefaults() {
        options = ExportOptions.defaults(for: options.format, canvasSize: canvasSize)
    }

    // MARK: - Running

    /// Ask where to save, then run the export.
    func chooseDestinationAndExport() {
        guard !isRunning, problem == nil else { return }
        let panel = NSSavePanel()
        panel.title = "Export \(options.format.title)"
        panel.allowedContentTypes = [options.format.contentType]
        panel.nameFieldStringValue = "\(documentName).\(options.format.fileExtension)"
        panel.canCreateDirectories = true
        if let directory { panel.directoryURL = directory }
        let completion: (NSApplication.ModalResponse) -> Void = { [weak self] response in
            guard response == .OK, let url = panel.url else { return }
            self?.run(to: url)
        }
        if let window = host?.view.window {
            panel.beginSheetModal(for: window, completionHandler: completion)
        } else {
            completion(panel.runModal())
        }
    }

    func cancel() {
        relay?.cancel()
    }

    /// Back to the options after a result.
    func exportAgain() {
        phase = .editing(message: nil)
    }

    func done() {
        guard let host else { return }
        host.dismiss(nil)
    }

    private func run(to url: URL) {
        let options = self.options
        options.remember()
        let extent = exportExtent
        if options.format.isRaster {
            runRaster(options.rasterExportOptions(extent: extent), to: url)
        } else {
            runSvg(options.svgExportOptions(extent: extent), to: url)
        }
    }

    private func runRaster(_ rasterOptions: RasterExportOptions, to url: URL) {
        let relay = makeRelay { done, total in
            let strip = min(done + 1, total)
            return done >= total ? "Finishing…" : "Writing strip \(strip) of \(total)"
        }
        phase = .running(status: "Rendering…", fraction: nil, cancellable: true)
        let engine = self.engine
        Task.detached(priority: .userInitiated) { [weak self] in
            let outcome: Result<([URL], [String]), Error>
            do {
                // The scene is built under the engine's lock; the strips are
                // drawn without it, so the canvas keeps drawing meanwhile.
                let job = try engine.prepareRasterExport(options: rasterOptions)
                let warnings = engine.lastRenderWarnings()
                let result = try job.run(path: url.path, listener: relay)
                outcome = .success((result.files.map { URL(fileURLWithPath: $0) }, warnings))
            } catch {
                outcome = .failure(error)
            }
            let cancelled = relay.isCancelled
            await self?.finish(outcome, cancelled: cancelled)
        }
    }

    private func runSvg(_ svgOptions: SvgExportOptions, to url: URL) {
        let relay = makeRelay { done, total in
            // Steps: the document, each linked image, the file.
            if done >= total { return "Finishing…" }
            return done + 1 < total ? "Writing image \(done) of \(total - 2)" : "Writing the SVG…"
        }
        phase = .running(status: "Building the map…", fraction: nil, cancellable: true)
        let engine = self.engine
        let width = UInt32(max(1, canvasSize.width.rounded()))
        let height = UInt32(max(1, canvasSize.height.rounded()))
        Task.detached(priority: .userInitiated) { [weak self] in
            let outcome: Result<([URL], [String]), Error>
            do {
                // As for a raster: the scene and its labels are built under
                // the engine's lock, the SVG is written without it.
                let job = try engine.prepareSvgExport(width: width, height: height, options: svgOptions)
                let warnings = engine.lastRenderWarnings()
                let result = try job.run(path: url.path, listener: relay)
                let files = [result.svg] + result.images
                outcome = .success((files.map { URL(fileURLWithPath: $0) }, warnings))
            } catch {
                outcome = .failure(error)
            }
            let cancelled = relay.isCancelled
            await self?.finish(outcome, cancelled: cancelled)
        }
    }

    /// A listener for the job about to run, which shows its progress with
    /// the status `describe` gives for `done` of `total` steps.
    private func makeRelay(
        _ describe: @escaping @Sendable (UInt32, UInt32) -> String
    ) -> ExportProgressRelay {
        let relay = ExportProgressRelay { [weak self] done, total in
            let status = describe(done, total)
            Task { @MainActor in self?.showProgress(done: done, total: total, status: status) }
        }
        self.relay = relay
        return relay
    }

    private func showProgress(done: UInt32, total: UInt32, status: String) {
        guard case let .running(_, _, cancellable) = phase, total > 0 else { return }
        phase = .running(status: status, fraction: Double(done) / Double(total), cancellable: cancellable)
    }

    private func finish(_ outcome: Result<([URL], [String]), Error>, cancelled: Bool) {
        relay = nil
        switch outcome {
        case let .success((files, warnings)):
            phase = .finished(files: files, warnings: warnings)
        case .failure where cancelled:
            phase = .editing(message: "The export was cancelled; nothing was written.")
        case let .failure(error):
            phase = .editing(message: Self.message(of: error))
        }
    }

    static func message(of error: Error) -> String {
        if case let EngineError.Failed(text) = error { return text }
        return error.localizedDescription
    }
}

/// The raster job's listener: hands each strip to the main actor through
/// `onProgress` and tells the job to stop once cancelled. Called on the
/// thread running the export.
final class ExportProgressRelay: ExportListener {
    private let cancelled = Atomic<Bool>(false)
    private let onProgress: @Sendable (UInt32, UInt32) -> Void

    init(onProgress: @escaping @Sendable (UInt32, UInt32) -> Void) {
        self.onProgress = onProgress
    }

    var isCancelled: Bool { cancelled.load(ordering: .acquiring) }

    func cancel() {
        cancelled.store(true, ordering: .releasing)
    }

    func progress(done: UInt32, total: UInt32) -> Bool {
        onProgress(done, total)
        return !isCancelled
    }
}
