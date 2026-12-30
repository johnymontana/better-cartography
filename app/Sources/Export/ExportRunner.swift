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
        case recovery(message: String, files: [URL], directory: URL?)
    }

    var formHeight: CGFloat = 480
    var options: ExportOptions {
        didSet { if options.format == oldValue.format { options.remember() } }
    }
    private(set) var phase: Phase = .editing(message: nil)

    /// Which extent is exported; the sheet starts at the current view.
    var extentMode: ExportExtentMode = .view {
        didSet { if extentMode == .all { loadAllLayersExtent() } }
    }
    /// The extent of `custom`, in map units; it starts as the view the
    /// canvas shows.
    var customExtent: ViewExtent
    /// The view, as the project stores it.
    private(set) var viewExtent: ViewExtent
    let mapCRS: String
    let mapRevision: UInt64
    /// Every layer's extent (`Engine.dataExtent`), or `nil` without data.
    private(set) var allLayersExtent: ViewExtent?
    private var allLayersLoading = false
    private var allLayersProblem: String?
    private var coordinateProblem: String?
    @ObservationIgnored private var openingContext: MapExportCoordinateContext?
    @ObservationIgnored private var allLayersContext: MapExportCoordinateContext?
    @ObservationIgnored private var boundsControl: MapExportControl?

    @ObservationIgnored private let engine: Engine
    @ObservationIgnored private let documentName: String
    @ObservationIgnored private let directory: URL?
    @ObservationIgnored private let canvasSize: CGSize
    @ObservationIgnored private var relay: ExportProgressRelay?
    @ObservationIgnored private var control: MapExportControl?
    @ObservationIgnored private var operationID: UUID?
    @ObservationIgnored private var isDismissed = false
    @ObservationIgnored private let preflight: @MainActor () throws -> Void
    private(set) var terrainLayers: [LayerSummary]
    /// Empty exports the entire map. A relief-only job deliberately omits map
    /// backdrop and group/layer opacity, as the shared engine contract defines.
    var terrainLayerID = ""
    var hasTerrain: Bool { !terrainLayers.isEmpty }
    var usesBoundedExport: Bool { hasTerrain || (options.format == .svg && options.svgPhysicalPage) }
    /// The sheet, which hosts the save panel and is dismissed by Done.
    @ObservationIgnored weak var host: NSViewController?

    init(engine: Engine, documentName: String, directory: URL?, canvasSize: CGSize,
         preflight: @escaping @MainActor () throws -> Void) {
        self.engine = engine
        mapRevision = engine.revision()
        mapCRS = engine.crs()
        self.documentName = documentName
        self.directory = directory
        self.canvasSize = canvasSize
        self.preflight = preflight
        terrainLayers = engine.listLayers().filter { $0.kind == "terrain" }
        options = ExportOptions.remembered(for: ExportOptions.lastFormat(), canvasSize: canvasSize)
        let view = engine.viewExtent()
        viewExtent = view
        allLayersExtent = nil
        customExtent = fitViewExtent(extent: view, width: Double(canvasSize.width), height: Double(canvasSize.height))
        do {
            let context = try engine.mapExportCoordinateContext()
            openingContext = context
            viewExtent = context.viewExtent()
            customExtent = fitViewExtent(extent: viewExtent, width: Double(canvasSize.width), height: Double(canvasSize.height))
        } catch { coordinateProblem = Self.message(of: error) }
        if hasTerrain { options.requirePhysicalSvg(canvasSize: canvasSize) }
    }

    // The sheet owns cancellation; a published engine job itself remains
    // independent of document close. Dropping the UI cannot keep work running.
    deinit {
        control?.cancel()
        boundsControl?.cancel()
        relay?.cancel()
    }

    /// The explicit coordinates shown by the sheet. Current View refreshes
    /// synchronously after preflight and is atomically validated at capture.
    var exportExtent: ViewExtent? {
        switch extentMode {
        case .view: viewExtent
        case .all: allLayersExtent
        case .custom: customExtent
        }
    }

    /// The page the export draws on: pixels for a raster, the canvas in
    /// points for SVG.
    var layout: MapExportLayout? {
        guard usesBoundedExport, let extent = exportExtent else { return nil }
        return try? mapExportLayout(size: options.engineSize, extent: extent)
    }

    var pageSize: (width: Int, height: Int) {
        options.format.isRaster || usesBoundedExport
            ? options.pixelSize
            : (Int(max(1, canvasSize.width.rounded())), Int(max(1, canvasSize.height.rounded())))
    }

    var scaleUnit: String {
        if options.format.isRaster { return "px" }
        return !usesBoundedExport && options.svgUnit == .px ? "CSS px" : "pt"
    }

    /// Nonphysical SVG preserves the viewBox dimensions in px or pt.
    /// Only mm converts the 72 pt/in drawing to a different numeric size.
    var canvasSVGSize: String {
        func dimension(_ value: Int) -> String {
            guard options.svgUnit == .mm else { return String(value) }
            return (Double(value) * 25.4 / 72).formatted(.number.precision(.fractionLength(0...3)))
        }
        return "\(dimension(pageSize.width)) × \(dimension(pageSize.height)) \(options.svgUnit.rawValue)"
    }

    var scopeSummary: String {
        if !terrainLayerID.isEmpty { return "Final color relief only. Other map layers and lettering are excluded." }
        return "Map artwork shows committed displacement within the output bounds. For source coordinates, use File → Export Geographic Data or Export GPX. For PDF, export a Layout page."
    }

    /// Map units per raster pixel, CSS pixel or drawing point.
    var unitsPerPageUnit: Double? {
        guard let extent = exportExtent else { return nil }
        if usesBoundedExport {
            guard let layout else { return nil }
            if options.format == .svg {
                return (layout.extent.maxX - layout.extent.minX) / layout.pageWidthPoints
            }
            return layout.pixelWidthMapUnits
        }
        let size = pageSize
        return ExportOptions.unitsPerPageUnit(extent: extent, width: size.width, height: size.height)
    }

    /// The fitted footprint includes the padding added to preserve aspect.
    var outputBounds: ViewExtent? {
        if usesBoundedExport { return layout?.extent }
        guard let box = exportExtent, unitsPerPageUnit != nil else { return nil }
        return fitViewExtent(extent: box, width: Double(pageSize.width), height: Double(pageSize.height))
    }

    var fidelity: String {
        if !terrainLayerID.isEmpty {
            switch options.format {
            case .svg: return options.linkImages ? "Relief is a linked image. Keep it beside the SVG." : "Relief is an embedded image."
            case .jpeg: return "Relief is flattened with lossy compression on an opaque background."
            default: return "Relief is exported as pixels without elevation values."
            }
        }
        switch options.format {
        case .svg:
            let text = options.outlineText ? "Text is converted to outlines." : "Editable text depends on matching fonts."
            let images = options.linkImages ? "Keep linked images beside the SVG." : "Raster content stays embedded as pixels."
            return text + " " + images
        case .png: return "Style and lettering become pixels. PNG keeps transparency when selected."
        case .tiff: return "Georeferenced pixels preserve placement. Features are flattened."
        case .jpeg: return "Lossy compression flattens lettering and artwork onto an opaque background."
        }
    }

    /// Why the options or the extent cannot be exported, or `nil`.
    var problem: String? {
        if let coordinateProblem { return coordinateProblem }
        if let problem = options.problem { return problem }
        if usesBoundedExport {
            do { _ = try mapExportLayout(size: options.engineSize, extent: exportExtent ?? viewExtent) }
            catch { return Self.message(of: error) }
        }
        if !terrainLayerID.isEmpty, !terrainLayers.contains(where: { $0.id == terrainLayerID }) {
            return "The selected terrain layer is no longer available."
        }
        switch extentMode {
        case .view: return nil
        case .all:
            if allLayersLoading { return "Measuring all layer bounds…" }
            if let allLayersProblem { return allLayersProblem }
            return allLayersExtent == nil ? "No layer has data to export." : nil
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
        if hasTerrain { options.requirePhysicalSvg(canvasSize: canvasSize) }
        options.remember()
    }

    /// Restore the defaults of the current format.
    func resetToDefaults() {
        options = ExportOptions.defaults(for: options.format, canvasSize: canvasSize)
        if hasTerrain { options.requirePhysicalSvg(canvasSize: canvasSize) }
    }

    /// Existing All-bounds queries can read rasters and SQL. They run only on
    /// this detached worker and return the proof together with the extent.
    private func loadAllLayersExtent() {
        guard !isDismissed, !allLayersLoading, allLayersContext == nil,
              allLayersProblem == nil, let openingContext else { return }
        let control: MapExportControl
        do { control = try MapExportControl() }
        catch { allLayersProblem = Self.message(of: error); return }
        boundsControl = control
        allLayersLoading = true
        let engine = self.engine
        Task.detached(priority: .userInitiated) { [weak self] in
            do {
                let bounds = try engine.mapExportAllLayersBounds(context: openingContext, control: control)
                await self?.receivedAllLayers(.success(bounds))
            } catch { await self?.receivedAllLayers(.failure(error)) }
        }
    }

    private func receivedAllLayers(_ result: Result<MapExportAllLayersBounds, Error>) {
        guard !isDismissed else { return }
        allLayersLoading = false
        boundsControl = nil
        switch result {
        case let .success(bounds):
            allLayersExtent = bounds.extent
            allLayersContext = bounds.context
        case let .failure(error): allLayersProblem = Self.message(of: error)
        }
    }

    /// Metadata only. Shared capture revalidates the returned proof under the
    /// same lock as durable capture, closing the background-mutation gap.
    func coordinatesForCapture() throws -> (context: MapExportCoordinateContext, mode: MapExportExtentMode, extent: ViewExtent) {
        let context: MapExportCoordinateContext
        if extentMode == .view {
            guard let openingContext else {
                throw EngineError.Failed(message: coordinateProblem ?? "The export document is unavailable; reopen Export")
            }
            context = try engine.refreshMapExportCoordinateContext(opening: openingContext)
            viewExtent = context.viewExtent()
        } else if extentMode == .all, let measured = allLayersContext {
            context = measured
        } else if extentMode == .custom, let openingContext {
            context = openingContext
        } else {
            throw EngineError.Failed(message: coordinateProblem ?? allLayersProblem ?? "Layer bounds are not ready; reopen Export to choose the extent")
        }
        let extent = try engine.validateMapExportExtent(context: context, mode: extentMode.engine, extent: exportExtent)
        return (context, extentMode.engine, extent)
    }

    // MARK: - Running

    /// Ask where to save, then run the export.
    func chooseDestinationAndExport() {
        guard !isDismissed, !isRunning, problem == nil else { return }
        do { try preflight() }
        catch { phase = .editing(message: Self.message(of: error)); return }
        let panel = NSSavePanel()
        panel.title = "Export \(options.format.title)"
        panel.allowedContentTypes = [options.format.contentType]
        panel.nameFieldStringValue = "\(documentName).\(options.format.fileExtension)"
        panel.canCreateDirectories = true
        if let directory { panel.directoryURL = directory }
        let completion: (NSApplication.ModalResponse) -> Void = { [weak self] response in
            self?.destinationChosen(response == .OK ? panel.url : nil)
        }
        if let window = host?.view.window {
            panel.beginSheetModal(for: window, completionHandler: completion)
        } else {
            completion(panel.runModal())
        }
    }

    /// A cancelled save panel leaves the sheet usable. A late completion from
    /// a dismissed sheet never begins another capture, even if AppKit retains
    /// its hosting controller through a closing animation.
    func destinationChosen(_ url: URL?) {
        guard !isDismissed, let url else { return }
        run(to: url)
    }

    func cancel() {
        control?.cancel()
        relay?.cancel()
    }

    /// Dismissal/parent close cancels this UI-owned job and ignores late work.
    func dismissed() {
        guard !isDismissed else { return }
        isDismissed = true
        boundsControl?.cancel()
        cancel()
        operationID = nil
    }

    /// Back to the options after a result.
    func exportAgain() {
        guard !isDismissed, !isRunning else { return }
        operationID = nil
        phase = .editing(message: nil)
    }

    func done() {
        dismissed()
        guard let host else { return }
        host.dismiss(nil)
    }

    // Committed edits (including undo) advance the revision. Bracket each
    // immutable snapshot with this check. A failed check precedes any write.
    nonisolated static func checkReview(_ engine: Engine, revision: UInt64) throws {
        do { try engine.checkRevision(expected: revision) }
        catch { throw EngineError.Failed(message: "The map changed. Please reopen Export to review the current revision.") }
    }

    func run(to url: URL) {
        guard !isDismissed, !isRunning else { return }
        do {
            // The save panel can stay open while another editor changes.
            // No await may separate this preflight from metadata capture.
            try preflight()
            try Self.checkReview(engine, revision: mapRevision)
            terrainLayers = engine.listLayers().filter { $0.kind == "terrain" }
            if hasTerrain { options.requirePhysicalSvg(canvasSize: canvasSize) }
            let reviewedExtent = exportExtent
            let coordinates = try coordinatesForCapture()
            guard reviewedExtent == exportExtent else {
                throw EngineError.Failed(message: "The view changed. Review the updated bounds before exporting.")
            }
            if let problem { phase = .editing(message: problem); return }
            if usesBoundedExport {
                try runMap(to: url, context: coordinates.context, mode: coordinates.mode, extent: coordinates.extent)
                return
            }
            let options = self.options
            options.remember()
            if options.format.isRaster {
                runRaster(options.rasterExportOptions(extent: coordinates.extent), to: url, context: coordinates.context, mode: coordinates.mode)
            } else {
                runSvg(options.svgExportOptions(extent: coordinates.extent), to: url, context: coordinates.context, mode: coordinates.mode)
            }
        } catch {
            phase = .editing(message: Self.message(of: error))
        }
    }

    private func runMap(to url: URL, context: MapExportCoordinateContext, mode: MapExportExtentMode, extent: ViewExtent) throws {
        options.remember()
        let control = try MapExportControl()
        let selected = terrainLayerID.isEmpty ? nil : terrainLayerID
        let capture: MapExportCapture
        if options.format.isRaster {
            capture = try engine.captureMapRasterExportWithContext(
                options: options.rasterExportOptions(extent: extent),
                terrainLayer: selected, control: control, context: context, mode: mode)
        } else {
            capture = try engine.captureMapSvgExportWithContext(
                size: options.engineSize, options: options.svgExportOptions(extent: extent),
                terrainLayer: selected, control: control, context: context, mode: mode)
        }
        try Self.checkReview(engine, revision: mapRevision)
        guard let (id, relay) = beginOperation(status: "Preparing Final relief and map…", control: control, describe: { done, total in
            done >= total ? "Finishing publication…" : "Exporting \(done) of \(total)"
        }) else { return }
        let engine = self.engine
        Task.detached(priority: .userInitiated) { [weak self] in
            do {
                let job = try engine.prepareCapturedMapExport(capture: capture)
                await self?.prepared(id: id)
                let result = try job.run(path: url.path, listener: relay)
                await self?.finishMap(ExportOutcome(result), id: id)
            } catch {
                // Preparation touches no output; do not replace its useful
                // diagnostic just because cancellation was requested later.
                await self?.finish(.failure(error), id: id)
            }
        }
    }

    func prepared(id: UUID) {
        guard operationID == id else { return }
        phase = .running(status: "Writing the export…", fraction: nil, cancellable: true)
    }

    func finishMap(_ outcome: ExportOutcome, id: UUID) {
        guard operationID == id else { return }
        operationID = nil
        relay = nil
        control = nil
        switch outcome {
        case let .committed(files, warnings): phase = .finished(files: files, warnings: warnings)
        case let .uncommitted(message): phase = .editing(message: message)
        case let .recovery(message, files, directory):
            phase = .recovery(message: message, files: files, directory: directory)
        }
    }

    private func runRaster(_ rasterOptions: RasterExportOptions, to url: URL, context: MapExportCoordinateContext, mode: MapExportExtentMode) {
        guard let (id, relay) = beginOperation(status: "Rendering…", describe: { done, total in
            let strip = min(done + 1, total)
            return done >= total ? "Finishing…" : "Writing strip \(strip) of \(total)"
        }) else { return }
        let engine = self.engine
        let revision = mapRevision
        Task.detached(priority: .userInitiated) { [weak self] in
            let outcome: Result<([URL], [String]), Error>
            do {
                // The scene is built under the engine's lock; the strips are
                // drawn without it, so the canvas keeps drawing meanwhile.
                let job = try engine.prepareRasterExportWithContext(options: rasterOptions, context: context, mode: mode)
                try Self.checkReview(engine, revision: revision)
                let warnings = engine.lastRenderWarnings()
                let result = try job.run(path: url.path, listener: relay)
                outcome = .success((result.files.map { URL(fileURLWithPath: $0) }, warnings))
            } catch {
                outcome = .failure(error)
            }
            await self?.finish(outcome, id: id)
        }
    }

    private func runSvg(_ svgOptions: SvgExportOptions, to url: URL, context: MapExportCoordinateContext, mode: MapExportExtentMode) {
        guard let (id, relay) = beginOperation(status: "Building the map…", describe: { done, total in
            // Steps: the document, each linked image, the file.
            if done >= total { return "Finishing…" }
            return done + 1 < total ? "Writing image \(done) of \(total - 2)" : "Writing the SVG…"
        }) else { return }
        let engine = self.engine
        let revision = mapRevision
        let width = UInt32(max(1, canvasSize.width.rounded()))
        let height = UInt32(max(1, canvasSize.height.rounded()))
        Task.detached(priority: .userInitiated) { [weak self] in
            let outcome: Result<([URL], [String]), Error>
            do {
                // As for a raster: the scene and its labels are built under
                // the engine's lock, the SVG is written without it.
                let job = try engine.prepareSvgExportWithContext(width: width, height: height, options: svgOptions, context: context, mode: mode)
                try Self.checkReview(engine, revision: revision)
                let warnings = engine.lastRenderWarnings()
                let result = try job.run(path: url.path, listener: relay)
                let files = [result.svg] + result.images
                outcome = .success((files.map { URL(fileURLWithPath: $0) }, warnings))
            } catch {
                outcome = .failure(error)
            }
            await self?.finish(outcome, id: id)
        }
    }

    /// One actor-owned delivery generation for every export route. Worker
    /// messages retain this ID so an old callback cannot mutate a later run.
    func beginOperation(
        status: String,
        control: MapExportControl? = nil,
        describe: @escaping @Sendable (UInt32, UInt32) -> String
    ) -> (UUID, ExportProgressRelay)? {
        guard !isDismissed, !isRunning else { return nil }
        let id = UUID()
        operationID = id
        self.control = control
        let relay = ExportProgressRelay { [weak self] done, total in
            let status = describe(done, total)
            Task { @MainActor in self?.showProgress(done: done, total: total, status: status, id: id) }
        }
        self.relay = relay
        phase = .running(status: status, fraction: nil, cancellable: true)
        return (id, relay)
    }

    // Actor-side worker delivery. Kept separate from task scheduling so
    // delayed message order can be verified without timing or native I/O.
    func showProgress(done: UInt32, total: UInt32, status: String, id: UUID) {
        guard operationID == id else { return }
        guard case let .running(_, _, cancellable) = phase, total > 0 else { return }
        phase = .running(status: status, fraction: Double(done) / Double(total), cancellable: cancellable)
    }

    func finish(_ outcome: Result<([URL], [String]), Error>, id: UUID) {
        guard operationID == id else { return }
        operationID = nil
        relay = nil
        control = nil
        switch outcome {
        case let .success((files, warnings)):
            phase = .finished(files: files, warnings: warnings)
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

    /// Polled while the resource coordinator (#325) holds the export queued, so
    /// Cancel ends a held export at once instead of after its release.
    func cancelRequested() -> Bool { isCancelled }
}
