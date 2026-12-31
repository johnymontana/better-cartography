// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import Observation
import UniformTypeIdentifiers

/// What Layout › Export… writes (#901): several pages into one PDF, or one
/// page as a PNG or an SVG.
enum PageExportFormat: String, CaseIterable, Sendable {
    case pdf, svg, png, tiff

    var title: String {
        switch self {
        case .pdf: "PDF"
        case .svg: "SVG"
        case .png: "PNG"
        case .tiff: "GeoTIFF"
        }
    }

    var fileExtension: String { rawValue }

    var contentType: UTType {
        switch self {
        case .pdf: .pdf
        case .svg: .svg
        case .png: .png
        case .tiff: .tiff
        }
    }
}

/// The unit of an exported SVG's width and height; its viewBox is in points
/// either way.
enum PageSvgUnit: String, CaseIterable, Sendable {
    case mm, pt

    var engine: SvgUnit {
        switch self {
        case .mm: .mm
        case .pt: .pt
        }
    }
}

/// The page export sheet's choices. The page range is text the engine
/// resolves (`Engine.resolvePageRange`); the app never parses it.
struct PageExportChoices: Equatable, Sendable {
    var pdfx = false
    var profile = "document_cmyk"
    var icc = ""
    var fonts = "embed"
    var format: PageExportFormat = .pdf
    var pages = "all"
    /// PNG output or localized PDF effects.
    var dpi = 300.0
    var includeBleed = false
    var worldFile = false
    var frameID: String?
    var isRaster: Bool { format == .png || format == .tiff }
    var isGeographic: Bool { isRaster && (format == .tiff || worldFile || frameID != nil) }
    /// SVG only.
    var svgUnit: PageSvgUnit = .mm
}

/// The reviewed PDF or proof export and its companion manifest.
private struct ReviewedPageExportResult: Decodable {
    struct Export: Decodable {
        struct Page: Decodable {
            struct Region: Decodable {
                let name: String?
                let path: String
                let dpi: Double
                let bounds_pt: [Double]
                let pixels: [UInt32]
            }
            let name: String
            let rasterized_regions: [Region]?
        }
        let file: String
        let warnings: [String]
        let pages: [Page]?
    }
    let export: Export
    let manifest: String

    var warnings: [String] {
        export.warnings + (export.pages ?? []).flatMap { page in
            (page.rasterized_regions ?? []).map { region in
                let box = region.bounds_pt.map { $0.formatted(.number.precision(.fractionLength(0...2))) }.joined(separator: ", ")
                return "\(page.name) · \(region.name ?? region.path) · \(region.dpi.formatted()) dpi · \(region.pixels.map(String.init).joined(separator: " × ")) pixels. Page region [\(box)] pt."
            }
        }
    }
}

struct LayoutRasterTarget: Decodable, Sendable, Identifiable {
    let page_id: String
    let page_name: String
    let frame_id: String
    let frame_name: String
    let visible: Bool
    var id: String { frame_id }
}

private struct FrameRasterBasis: Codable, Sendable {
    let document_id: String
    let revision: UInt64
    let instance: UInt64
}

private struct FrameRasterTargets: Decodable, Sendable {
    let basis: FrameRasterBasis
    let frames: [LayoutRasterTarget]
}

private struct FrameRasterRequest: Encodable {
    let basis: FrameRasterBasis
    let page_id: String
    let frame_id: String?
    let format: String
    let dpi: Double
    let world_file: Bool
    let include_bleed: Bool
}

private struct FrameRasterResult: Decodable {
    struct CRS: Decodable {
        let code: Int?
        let definition: String?
        var title: String { code.map { "EPSG:\($0)" } ?? definition ?? "Frame CRS" }
    }
    let frame_only: Bool
    let crs: CRS
    let footprint: [[Double]]
    var description: String {
        let scope = frame_only ? "Frame only, in its box axes" : "Complete page with one frame"
        let corners = footprint.map { point in point.map { $0.formatted(.number.precision(.fractionLength(0...6))) }.joined(separator: ", ") }.joined(separator: " · ")
        return "\(scope) · \(crs.title)\nOuter pixel corners, clockwise from top left: \(corners)"
    }
    let files: [String]
    let warnings: [String]
}

/// The page export sheet's state and its run (#901): the save panel, the
/// engine's prepare (under its lock: frames and terrain are compiled there)
/// and the job (without it) on a detached task, progress by the engine's
/// steps, Cancel between steps, and the result. As `ExportRunner`, every
/// worker callback carries its operation's id, so a late one from an older
/// run never changes a newer one.
@MainActor
@Observable
final class PageExportRunner {
    enum Phase {
        /// Choosing options; `message` is the outcome of the last run that
        /// did not finish (a refusal, an error or a cancel).
        case editing(message: String?)
        /// `fraction` is `nil` while the progress is unknown.
        case running(status: String, fraction: Double?, cancellable: Bool)
        case finished(files: [URL], warnings: [String])
    }

    enum DestinationAdmission: Equatable {
        case geographic(PagePrintKey)
        case reviewed(PagePrintKey, String)
    }

    /// The engine's maximum resolution for PNG pages and PDF effects.
    static let maximumDPI = 2400.0
    /// The engine's nominal sampling resolution of terrain in a PDF.
    static let pdfImageDPI = 300
    static let dpiPresets: [Double] = [150, 300, 600]
    nonisolated static let onePagePerFile = "PNG, GeoTIFF and SVG write one page per file. Choose PDF for several pages."
    static let cancelledMessage = "The export was cancelled; nothing was written and an existing file was preserved."

    private let studio: StudioPreflight?
    private let openingPrint: (PageExportChoices, String?)?
    private var localChoices = PageExportChoices()
    var choices: PageExportChoices {
        get { studio?.choices ?? localChoices }
        set {
            if let studio { studio.choices = newValue }
            else { localChoices = newValue }
        }
    }
    let review: PagePrintReview
    var activeFormat: PageExportFormat { review.chosen.flatMap { PageExportFormat(rawValue: $0.preset.format) } ?? choices.format }
    var usesGeographicExport: Bool { review.selected == nil && choices.isGeographic }
    var canExport: Bool { !isRunning && !checkingDestination && destinationAdmission != nil }
    var destinationAdmission: DestinationAdmission? {
        let key = review.current(choices)
        if usesGeographicExport {
            guard !loadingFrames, !review.owner.isClosed(), problem == nil, frameBasis != nil,
                  frameTargets.contains(where: { $0.visible && (choices.frameID == nil || $0.frame_id == choices.frameID) })
            else { return nil }
            return .geographic(key)
        }
        guard readyForReviewedExport, let raw = review.raw else { return nil }
        return .reviewed(key, raw)
    }
    var readyForReviewedExport: Bool {
        guard let shown = review.report, review.key == review.current(choices), !review.loading,
              !review.owner.isClosed(), shown.preflight.revision == review.current(choices).documentRevision else { return false }
        return shown.gate == nil
    }
    func editCopy(_ p: PagePrintSettings) {
        choices.format = PageExportFormat(rawValue: p.format) ?? .pdf
        choices.pages = p.pages.type == "all" ? "all" : p.pages.type == "first" ? "1" : (p.pages.page_ids ?? []).joined(separator: ",")
        choices.pdfx = p.pdfx == "x4"; choices.profile = p.profile?.type ?? "document_cmyk"; choices.icc = p.profile?.reference ?? ""
        choices.fonts = p.fonts ?? "embed"; choices.dpi = p.dpi ?? choices.dpi; choices.includeBleed = p.bleed
        choices.svgUnit = p.svg_unit.flatMap(PageSvgUnit.init(rawValue:)) ?? .mm
        choices.frameID = nil
        choices.worldFile = false
        review.selected = nil
    }
    private(set) var phase: Phase = .editing(message: nil)
    /// The document's page count when the sheet opened, for its subtitle.
    private(set) var frameTargets: [LayoutRasterTarget] = []
    private var frameBasis: FrameRasterBasis?
    private(set) var rasterFootprint: String?
    private(set) var pageCount: Int?
    private(set) var pageNames = [String: String]()
    private(set) var loadingFrames = true
    private(set) var frameProblem: String?
    let documentName: String
    var formHeight: CGFloat = 396
    let timing = PageExportTiming()

    @ObservationIgnored private let engine: Engine
    @ObservationIgnored private let directory: URL?
    @ObservationIgnored private let preflight: @MainActor () throws -> Void
    @ObservationIgnored private var relay: ExportProgressRelay?
    @ObservationIgnored private var operationID: UUID?
    /// Whether the current operation's prepare returned: a failure after it
    /// with Cancel requested is the cancel; one before it is a refusal.
    @ObservationIgnored private var operationPrepared = false
    private(set) var checkingDestination = false
    private(set) var cancellingCheck = false
    @ObservationIgnored private var isDismissed = false
    /// The sheet, which hosts the save panel and is dismissed by Done.
    @ObservationIgnored weak var host: NSViewController?

    init(engine: Engine, documentName: String, directory: URL?,
         studio: StudioPreflight? = nil, preflight: @escaping @MainActor () throws -> Void) {
        self.engine = engine
        self.studio = studio
        openingPrint = studio.map { ($0.choices, $0.review.selected) }
        studio?.delivering = true
        review = studio?.review ?? PagePrintReview(engine: engine)
        self.documentName = documentName
        self.directory = directory
        self.preflight = preflight
    }

    func loadGeometry() async {
        let engine = self.engine
        loadingFrames = true
        frameProblem = nil
        let inspections = review.document?.printInspections
        inspections?.begin()
        defer { inspections?.finish(); loadingFrames = false }
        let (pages, targets) = await Task.detached(priority: .userInitiated) {
            let list = LayoutPageSummary.decodeList(engine.pageList()).0
            let targets = Result {
                try JSONDecoder().decode(FrameRasterTargets.self, from: Data(engine.frameRasterTargets().utf8))
            }
            return (list, targets)
        }.value
        guard !Task.isCancelled, !isDismissed, !review.owner.isClosed() else { return }
        pageCount = pages.count
        pageNames = Dictionary(uniqueKeysWithValues: pages.map { ($0.id, "\($0.index + 1) · \($0.name)") })
        switch targets {
        case let .success(value):
            frameTargets = value.frames
            frameBasis = value.basis
        case let .failure(error):
            frameProblem = ExportRunner.message(of: error)
            frameTargets = []
            frameBasis = nil
        }
    }

    deinit { relay?.cancel() }

    /// Why the choices cannot be exported, or `nil`. The page range itself
    /// is the engine's to judge, when Export is chosen.
    var problem: String? {
        if !(choices.isGeographic && choices.frameID != nil), choices.pages.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            return "Name the pages to export: e.g. 1-2, 3,1 or all."
        }
        if choices.isRaster || choices.format == .pdf,
           !(choices.dpi.isFinite && choices.dpi > 0 && choices.dpi <= Self.maximumDPI) {
            return "The resolution must be more than 0 and at most \(Int(Self.maximumDPI)) dpi."
        }
        return nil
    }

    var isRunning: Bool {
        if case .running = phase { return true }
        return false
    }

    // MARK: - Running

    /// Check the pages, ask where to save, then run the export.
    func chooseDestinationAndExport() {
        guard !isDismissed, !isRunning, !checkingDestination, let admission = destinationAdmission else { return }
        let format = activeFormat
        let panel = NSSavePanel()
        panel.title = "Export \(format.title)"
        panel.allowedContentTypes = [format.contentType]
        panel.nameFieldStringValue = "\(documentName).\(format.fileExtension)"
        panel.canCreateDirectories = true
        if let directory { panel.directoryURL = directory }
        let completion: (NSApplication.ModalResponse) -> Void = { [weak self] response in
            let url = response == .OK ? panel.url : nil
            Task { await self?.destinationChosen(url, admission: admission) }
        }
        if let window = host?.view.window {
            panel.beginSheetModal(for: window, completionHandler: completion)
        } else {
            completion(panel.runModal())
        }
    }

    /// A cancelled save panel leaves the sheet usable; a late completion
    /// from a dismissed sheet starts nothing.
    func destinationChosen(_ url: URL?, admission: DestinationAdmission) async {
        guard !isDismissed, !isRunning, !checkingDestination, let url else { return }
        checkingDestination = true
        cancellingCheck = false
        defer { checkingDestination = false; cancellingCheck = false }
        do {
            if case .reviewed = admission, let document = review.document {
                try await document.linkedImages.refresh(force: true)
            }
            guard !isDismissed else { return }
            guard !cancellingCheck else {
                phase = .editing(message: Self.cancelledMessage)
                return
            }
            run(to: url, confirming: admission)
        } catch {
            guard !isDismissed else { return }
            phase = .editing(message: ExportRunner.message(of: error))
        }
    }

    /// The pages' ids after the preflight, or `nil` with the reason shown.
    private func validatedPages() -> [String]? {
        if let problem { phase = .editing(message: problem); return nil }
        let ids: [String]
        do {
            if choices.isGeographic, let id = choices.frameID {
                guard let frame = frameTargets.first(where: { $0.frame_id == id && $0.visible }) else {
                    phase = .editing(message: "Choose a visible map frame.")
                    return nil
                }
                ids = [frame.page_id]
            } else {
                ids = try engine.resolvePageRange(pages: choices.pages)
            }
        } catch {
            phase = .editing(message: ExportRunner.message(of: error))
            return nil
        }
        if ids.isEmpty {
            phase = .editing(message: "The document has no pages to export.")
            return nil
        }
        if choices.format != .pdf, ids.count > 1 {
            phase = .editing(message: Self.onePagePerFile)
            return nil
        }
        return ids
    }

    func run(to url: URL, confirming admission: DestinationAdmission? = nil) {
        guard !isDismissed, !isRunning else { return }
        let choices = self.choices
        let name = review.selected ?? ""
        let draft: String?
        let geographic: FrameRasterRequest?
        do {
            try preflight()
            // A delayed save panel must use the review that opened it, even
            // when the currently displayed report was cleared or replaced.
            if let admission, admission != destinationAdmission {
                phase = .editing(message: "The export review changed. Review it again before exporting.")
                return
            }
            if usesGeographicExport {
                guard let ids = validatedPages() else { return }
                guard let basis = frameBasis else {
                    throw EngineError.Failed(message: "The frame list is unavailable. Reopen Export.")
                }
                geographic = FrameRasterRequest(basis: basis, page_id: ids[0], frame_id: choices.frameID,
                    format: choices.format.rawValue, dpi: choices.dpi, world_file: choices.worldFile,
                    include_bleed: choices.frameID == nil && choices.includeBleed)
                draft = nil
            } else {
                geographic = nil
                if review.raw == nil, review.selected == nil, validatedPages() == nil { return }
                let wanted = review.current(choices)
                if let shown = review.report, let problem = shown.gate {
                    phase = .editing(message: problem); return
                }
                if review.raw != nil && review.key != wanted {
                    phase = .editing(message: "The export settings changed. Refresh preflight."); return
                }
                draft = review.raw == nil ? try review.draftJSON(choices) : review.reviewedDraft
            }
        } catch { phase = .editing(message: ExportRunner.message(of: error)); return }
        let reviewed = review.raw, owner = review.owner
        rasterFootprint = nil
        guard let (id, relay) = beginOperation(format: activeFormat) else { return }
        let engine = self.engine
        Task.detached(priority: .userInitiated) { [weak self] in
            let outcome: Result<([URL], [String]), Error>
            var footprint: String?
            do {
                if let geographic {
                    let json = String(decoding: try JSONEncoder().encode(geographic), as: UTF8.self)
                    let job = try engine.prepareFrameRaster(optionsJson: json)
                    await self?.prepared(id: id)
                    let result = try JSONDecoder().decode(FrameRasterResult.self,
                        from: Data(job.run(path: url.path, listener: relay).utf8))
                    footprint = result.description
                    outcome = .success((result.files.map { URL(fileURLWithPath: $0) },result.warnings))
                } else {
                    let job = try engine.prepareReviewedPrint(owner: owner, name: name, reviewJson: reviewed, draftJson: draft)
                    await self?.prepared(id: id)
                    let json = try job.run(path: url.path, listener: relay)
                    let result = try JSONDecoder().decode(ReviewedPageExportResult.self, from: Data(json.utf8))
                    outcome = .success(([result.export.file, result.manifest].map { URL(fileURLWithPath: $0) }, result.warnings))
                }
            } catch {
                outcome = .failure(error)
            }
            await self?.finish(outcome, id: id, footprint: footprint)
        }
    }

    /// The writer checks the relay between PDF effect tiles and before publication.
    func cancel() {
        if checkingDestination { cancellingCheck = true }
        relay?.cancel()
    }

    /// Dismissal cancels this sheet's job and ignores its late callbacks.
    func dismissed() {
        guard !isDismissed else { return }
        isDismissed = true
        // A world file or a frame belongs to the geographic export only.
        if usesGeographicExport, let openingPrint {
            choices = openingPrint.0
            review.selected = openingPrint.1
        }
        studio?.delivering = false
        cancel()
        operationID = nil
    }

    /// Back to the choices after a result.
    func exportAgain() {
        guard !isDismissed, !isRunning else { return }
        operationID = nil
        phase = .editing(message: nil)
    }

    func done() {
        dismissed()
        host?.dismiss(nil)
    }

    private func beginOperation(format: PageExportFormat) -> (UUID, ExportProgressRelay)? {
        guard !isDismissed, !isRunning else { return nil }
        let id = UUID()
        operationID = id
        operationPrepared = false
        let relay = ExportProgressRelay { [weak self] done, total in
            let status = PageExportRunner.status(format: format, done: done, total: total)
            Task { @MainActor in self?.showProgress(done: done, total: total, status: status, id: id) }
        }
        self.relay = relay
        phase = .running(status: "Preparing snapshot…", fraction: nil, cancellable: true)
        return (id, relay)
    }

    /// The engine compiled the pages and released its lock.
    func prepared(id: UUID) {
        guard operationID == id else { return }
        operationPrepared = true
        phase = .running(status: "Rendering pages…", fraction: nil, cancellable: true)
    }

    func showProgress(done: UInt32, total: UInt32, status: String, id: UUID) {
        guard operationID == id else { return }
        guard case let .running(_, _, cancellable) = phase, total > 0 else { return }
        phase = .running(status: status, fraction: Double(min(done, total)) / Double(total), cancellable: cancellable)
    }

    func finish(_ outcome: Result<([URL], [String]), Error>, id: UUID, footprint: String? = nil) {
        guard operationID == id else { return }
        let cancelled = operationPrepared && relay?.isCancelled == true
        operationID = nil
        relay = nil
        switch outcome {
        case let .success((files, warnings)):
            rasterFootprint = footprint
            phase = .finished(files: files, warnings: warnings)
        case let .failure(error):
            phase = .editing(message: cancelled ? Self.cancelledMessage : ExportRunner.message(of: error))
        }
    }

    /// The stage after the engine reported `done` of `total` steps: a PDF
    /// has two (the document built, the staged file written), a PNG one a
    /// strip, an SVG two (the document, the file). Before the first step the
    /// pages are being rendered; after the last the file is published.
    nonisolated static func status(format: PageExportFormat, done: UInt32, total: UInt32) -> String {
        if done >= total { return "Publishing…" }
        switch format {
        case .pdf: return done == 0 ? "Rendering pages…" : "Writing staged file…"
        case .png, .tiff: return "Writing strip \(min(done + 1, total)) of \(total)"
        case .svg: return done == 0 ? "Rendering pages…" : "Writing staged file…"
        }
    }
}
