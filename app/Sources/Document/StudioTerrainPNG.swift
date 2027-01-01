// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import SwiftUI
import UniformTypeIdentifiers

struct TerrainExportSettings: Equatable, Sendable {
    enum Format: String, Sendable {
        case png = "PNG", svg = "SVG"
        var pageFormat: PageExportFormat { self == .svg ? .svg : .png }
    }
    var format = Format.png
    var outlineText = false
    var background = TerrainPngBackground.white
    var finalOutput = false

    var intent: String { finalOutput ? "Final" : "Draft" }
    var paper: String { background == .white ? "White" : "Transparent" }
    var fileType: String { format.pageFormat.fileExtension }
    var typePolicy: String { outlineText ? "Outlines" : "Editable text" }
    var summary: String {
        switch format {
        case .png: "Trim only · Embedded sRGB · One raster image"
        case .svg: "Trim only · sRGB · Embedded terrain at 300 ppi"
        }
    }

    func matches(_ preset: PagePrintSettings) -> Bool {
        guard preset.format == fileType, !preset.bleed, preset.pdfx == nil else { return false }
        switch format {
        case .png: return preset.dpi == 300
        case .svg: return preset.dpi == nil && preset.svg_unit == "pt" && preset.pages.type == "selected"
        }
    }

    func filename(_ page: String) -> String {
        let name = page.components(separatedBy: CharacterSet(charactersIn: "/:").union(.newlines))
            .joined(separator: " ").trimmingCharacters(in: .whitespaces)
        return "\(name.isEmpty ? "Page" : name) · \(intent).\(fileType)"
    }
}

/// The displayed crop determines neither the export bounds nor the quality.
/// Keep only the reviewed dimensions and identity, never a cached proof object.
@MainActor @Observable
final class StudioTerrainExport {
    let page: LayoutPageSummary
    let size: TerrainProofUsage
    private let key: LayoutPageTerrain.Key
    private let owner: DocumentLifecycleControl
    private let sourceGeneration: Int
    @ObservationIgnored private weak var model: LayoutWorkspaceModel?
    @ObservationIgnored private weak var session: StudioProofSession?
    @ObservationIgnored private weak var preflight: StudioPreflight?
    @ObservationIgnored private weak var host: NSViewController?
    @ObservationIgnored private var control: TerrainOperationControl?
    @ObservationIgnored private var dismissed = false
    private var retired = false

    var settings = TerrainExportSettings() {
        didSet { if settings != oldValue { message = nil } }
    }
    private(set) var checking = false
    private(set) var writing = false
    private(set) var stopping = false
    private(set) var message: String?
    private(set) var saved: (url: URL, usage: TerrainProofUsage, beforeStop: Bool)?
    var busy: Bool { checking || writing }

    private init(model: LayoutWorkspaceModel, session: StudioProofSession, page: LayoutPageSummary,
                 key: LayoutPageTerrain.Key, usage: TerrainProofUsage) {
        self.model = model
        self.session = session
        self.page = page
        self.key = key
        size = usage
        owner = model.document.engine.documentLifecycleControl()
        sourceGeneration = model.document.state.sourceGeneration
    }

    @discardableResult
    static func present(in model: LayoutWorkspaceModel, session: StudioProofSession,
                        page: LayoutPageSummary) -> StudioTerrainExport? {
        let proof = session.terrainProof
        guard let window = model.studioPrintWindow, window.studio.review === session,
              window.canChangeStudioPresentation(), let presenter = window.window?.contentViewController,
              let key = proof.key, let usage = proof.usage, proof.displayed != nil,
              key.page == page.id, usage.revision == key.revision, usage.dpi == 300 else { return nil }
        let runner = StudioTerrainExport(model: model, session: session, page: page, key: key, usage: usage)
        if let pending = session.pendingTerrainExport, pending.key == key {
            runner.settings = pending.settings
        }
        session.pendingTerrainExport = nil
        runner.preflight = session.check
        runner.preflight?.delivering = true
        let sheet = NSHostingController(rootView: StudioTerrainExportSheet(runner: runner))
        sheet.sizingOptions = .preferredContentSize
        runner.host = sheet
        presenter.presentAsSheet(sheet)
        return runner
    }

    var unavailable: String? {
        guard !dismissed, let model, let session, let window = model.studioPrintWindow,
              window.studio.review === session, session.pageID == key.page,
              retired ? !session.terrainProof.open : (session.terrainProof.key == key && session.terrainProof.usage != nil),
              model.document.state.sourceGeneration == sourceGeneration,
              !owner.isClosed(), key.matches(model.document.engine) else {
            return "The page or its sources changed. Close this sheet and prepare the page again."
        }
        if window.inspector?.hasPendingEdits == true || model.document.terrainEdits.hasPendingEdits {
            return "Finish pending edits and prepare the page again."
        }
        let check = session.check
        if check?.observationFailure != nil || check?.review.owner.isClosed() == true {
            return "Refresh Preflight before exporting this page."
        }
        if model.document.printInspections.isReading || check?.review.loading == true
            || check?.acting == true || check?.observing == true {
            return "Wait for the print review to finish."
        }
        return nil
    }

    /// Pass the original report, including evidence hashes and accepted
    /// warnings, only while its revision, sources and page still match.
    private var pageReport: PagePrintReport? {
        guard let preflight, preflight === session?.check,
              let report = preflight.report, report.preflight.revision == key.revision,
              settings.matches(report.settings.preset), report.page_ids == [key.page] else { return nil }
        return report
    }

    private var currentReview: String? { settings.finalOutput && pageReport != nil ? preflight?.review.raw : nil }
    var needsReview: Bool { settings.finalOutput && currentReview == nil }

    func reviewPage() {
        guard !busy, saved == nil, unavailable == nil, let model, let session else { return }
        if pageReport == nil {
            let check = StudioPreflight(document: model.document)
            check.review.selected = nil
            check.choices = PageExportChoices(format: settings.format.pageFormat, pages: page.id, dpi: 300, svgUnit: .pt)
            session.check = check
        }
        session.pendingTerrainExport = (key, settings)
        session.check?.previewNotice = "Review warnings for this \(settings.format.rawValue) page. Choose Prepare 300 ppi, then Export Page… to return. Export checks the full page again before saving."
        session.showPreflight = true
        session.printReview = true
        session.terrainProof.close()
        done()
    }

    func chooseDestination() {
        guard !busy, saved == nil, unavailable == nil, !needsReview, let window = host?.view.window,
              window.attachedSheet == nil else { return }
        let options = settings
        let review = currentReview
        let panel = NSSavePanel()
        panel.title = "Export \(options.intent) \(options.format.rawValue)"
        let detail = options.format == .svg ? "\(page.dimensions(in: .inches)) · \(options.typePolicy)"
            : "\(size.width.formatted()) × \(size.height.formatted()) px"
        panel.message = "\(detail) · 300 ppi · sRGB · \(options.paper)"
        panel.allowedContentTypes = [options.format.pageFormat.contentType]
        panel.nameFieldStringValue = options.filename(page.name)
        panel.canCreateDirectories = true
        panel.directoryURL = model?.document.fileURL?.deletingLastPathComponent()
        panel.beginSheetModal(for: window) { [weak self] response in
            guard response == .OK, let url = panel.url else { return }
            // Only the panel may authorize replacing an existing file.
            // Never upgrade a create to a replace after source checks.
            let replace = FileManager.default.fileExists(atPath: url.path)
            self?.export(to: url, replacing: replace, confirming: options, review: review)
        }
    }

    @discardableResult
    func export(to url: URL, replacing: Bool, confirming options: TerrainExportSettings, review: String?) -> Task<Void, Never>? {
        guard !busy, saved == nil, !dismissed, let model else { return nil }
        guard unavailable == nil, !needsReview, options == settings, review == currentReview,
              url.isFileURL, url.pathExtension.lowercased() == options.fileType else {
            message = unavailable ?? "Review the settings and choose a .\(settings.fileType) file again."
            return nil
        }
        message = nil
        checking = true
        let access = StudioFileAccess(url)
        let document = model.document
        return Task { [weak self] in
            guard let self, !dismissed else { return }
            defer {
                checking = false
                writing = false
                stopping = false
                control = nil
                withExtendedLifetime(access) {}
            }
            do {
                try await document.linkedImages.refresh(force: true)
                guard !dismissed else { return }
                guard !stopping else { message = "Stopped before rendering. No file changed."; return }
                if let unavailable { message = unavailable; return }
                // One large spool at a time. Keep the sheet and its exact
                // admission through Stop and retry, even after closing detail.
                if !retired, let proof = session?.terrainProof {
                    retired = true
                    proof.close()
                    await proof.release?.value
                }
                guard !dismissed else { return }
                guard !stopping else { message = "Stopped before rendering. No file changed."; return }
                if let unavailable { message = unavailable; return }
                try document.flushPendingDocumentEdits()
                guard options == settings, unavailable == nil, !needsReview, review == currentReview else {
                    message = unavailable ?? "Review the settings again before exporting."
                    return
                }
                let operation = try TerrainOperationControl.forTerrainProof()
                control = operation
                writing = true
                checking = false
                let engine = document.engine
                let result = try await Task.detached(priority: .userInitiated) { [key, owner] in
                    switch options.format {
                    case .png:
                        return try engine.exportTerrainPng(pageId: key.page, owner: owner, expectedRevision: key.revision,
                                                           path: url.path, background: options.background,
                                                           finalOutput: options.finalOutput, replaceExisting: replacing,
                                                           reviewJson: review, control: operation)
                    case .svg:
                        return try engine.exportTerrainSvg(pageId: key.page, owner: owner, expectedRevision: key.revision,
                                                           path: url.path, background: options.background,
                                                           outlineText: options.outlineText, finalOutput: options.finalOutput,
                                                           replaceExisting: replacing, reviewJson: review, control: operation)
                    }
                }.value
                // Stop can arrive after the atomic publish. The engine's
                // successful result is authoritative even in that race.
                guard !dismissed else { return }
                saved = (url, result, stopping)
            } catch {
                guard !dismissed else { return }
                // Publication can succeed before the directory sync fails.
                // Keep the writer’s recovery advice intact in that case.
                message = ExportRunner.message(of: error)
            }
        }
    }

    func stop() {
        guard busy, !stopping else { return }
        stopping = true
        control?.cancel()
    }

    func close() {
        guard !dismissed else { return }
        dismissed = true
        preflight?.delivering = false
        stop()
    }

    func done() {
        guard !busy else { return }
        close()
        host?.dismiss(nil)
    }
}

private struct StudioTerrainExportSheet: View {
    @Bindable var runner: StudioTerrainExport

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            Label(runner.saved == nil ? "Export Page" : "\(runner.settings.intent) \(runner.settings.format.rawValue) saved",
                  systemImage: runner.saved == nil ? "photo" : "checkmark.circle")
                .font(.title2.weight(.semibold))
            VStack(alignment: .leading, spacing: 4) {
                Text(runner.page.name).font(.headline).lineLimit(2).truncationMode(.middle)
                Group {
                    if runner.settings.format == .png {
                        Text("\(runner.page.dimensions(in: .inches)) · \(runner.size.width) × \(runner.size.height) px · 300 ppi")
                    } else {
                        Text("\(runner.page.dimensions(in: .inches)) · \(runner.page.dimensions(in: .points))")
                    }
                }.monospacedDigit()
                Text(runner.settings.summary).foregroundStyle(.secondary)
            }
            Divider()
            if let saved = runner.saved {
                receipt(saved.url, usage: saved.usage, beforeStop: saved.beforeStop)
            } else if runner.busy {
                progress
            } else {
                settings
            }
        }
        .padding(20).frame(width: 494).controlSize(.regular)
        .onDisappear { runner.close() }
    }

    private var settings: some View {
        Group {
            Grid(alignment: .leading, horizontalSpacing: 18, verticalSpacing: 12) {
                GridRow {
                    Text("Format")
                    Picker("File format", selection: $runner.settings.format) {
                        Text("PNG").tag(TerrainExportSettings.Format.png)
                        Text("SVG").tag(TerrainExportSettings.Format.svg)
                    }
                }
                GridRow {
                    Text("Output")
                    Picker("Output", selection: $runner.settings.finalOutput) {
                        Text("Draft").tag(false)
                        Text("Final").tag(true)
                    }
                }
                GridRow {
                    Text("Background")
                    Picker("Background", selection: $runner.settings.background) {
                        Text("White").tag(TerrainPngBackground.white)
                        Text("Transparent").tag(TerrainPngBackground.transparent)
                    }
                }
                if runner.settings.format == .svg {
                    GridRow {
                        Text("Lettering")
                        Picker("SVG lettering", selection: $runner.settings.outlineText) {
                            Text("Editable text").tag(false)
                            Text("Outlines").tag(true)
                        }
                    }
                }
            }
            .pickerStyle(.segmented).labelsHidden()
            if runner.settings.finalOutput {
                Text(runner.needsReview
                     ? "Final requires a preflight for this page. Resolve blockers and accept each warning in Print Review."
                     : "This page has a current review. Export checks the full-resolution plate and all warning receipts again.")
                    .fixedSize(horizontal: false, vertical: true)
            } else {
                Text("The exported page has a visible DRAFT mark at the top left. Use it for review.")
                    .fixedSize(horizontal: false, vertical: true)
            }
            Group {
                if runner.settings.format == .svg {
                    VStack(alignment: .leading, spacing: 6) {
                        Text("Each frame embeds one terrain image. Supported routes and leaders stay as paths. Local effects may rasterize or vary by editor.")
                        Text(runner.settings.outlineText
                             ? "Outlines preserve glyph shapes and lose text editing. The original wording remains searchable."
                             : "Fonts are not embedded. Other editors may substitute missing fonts and shift editable text.")
                    }
                } else {
                    Text("Text and linework stay editable in the project.")
                }
            }
            .fixedSize(horizontal: false, vertical: true)
            Text("Export closes detail and renders the entire page again.").foregroundStyle(.secondary)
            if let message = runner.unavailable ?? runner.message {
                warnings([message])
            } else if !runner.size.warnings.isEmpty {
                warnings(runner.size.warnings)
            }
            HStack {
                if runner.settings.finalOutput || runner.settings.format == .svg {
                    Button("Review This Page…") { runner.reviewPage() }
                        .help("Inspect effects, source rights and other warnings in Preflight.")
                        .disabled(runner.unavailable != nil)
                }
                Spacer()
                Button("Cancel") { runner.done() }.keyboardShortcut(.cancelAction)
                Button("Export…") { runner.chooseDestination() }
                    .keyboardShortcut(.defaultAction).disabled(runner.unavailable != nil || runner.needsReview)
            }
        }
    }

    private var progress: some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack {
                ProgressView().controlSize(.small)
                Text(runner.stopping ? "Stopping and releasing temporary storage…" :
                     runner.checking ? "Checking linked sources…" : "Rendering and writing \(runner.settings.intent) \(runner.settings.format.rawValue)…")
            }
            Text("The previous file stays in place until the new file is complete.").foregroundStyle(.secondary)
            HStack {
                Spacer()
                Button("Stop") { runner.stop() }.disabled(runner.stopping).keyboardShortcut(.cancelAction)
            }
        }
    }

    private func receipt(_ url: URL, usage: TerrainProofUsage, beforeStop: Bool) -> some View {
        VStack(alignment: .leading, spacing: 12) {
            if beforeStop { Text("The file was saved before Stop took effect.") }
            Text(url.path).lineLimit(3).truncationMode(.middle).textSelection(.enabled)
            LabeledContent("Background", value: runner.settings.paper)
            if runner.settings.format == .svg {
                LabeledContent("Lettering", value: runner.settings.typePolicy)
            }
            let peak = (Double(usage.peakMemoryBytes) / 1_048_576).formatted(.number.precision(.fractionLength(1)))
            LabeledContent("Peak reserved", value: "\(peak) MiB")
                .help("Memory reserved for this export, including encoding. Other app memory is excluded.")
            if !usage.warnings.isEmpty { warnings(usage.warnings) }
            HStack {
                Button("Show in Finder") { NSWorkspace.shared.activateFileViewerSelecting([url]) }
                Spacer()
                Button("Done") { runner.done() }.keyboardShortcut(.defaultAction)
            }
        }
    }

    private func warnings(_ messages: [String]) -> some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 8) {
                ForEach(messages.indices, id: \.self) { index in
                    Label(messages[index], systemImage: "exclamationmark.triangle")
                        .textSelection(.enabled).fixedSize(horizontal: false, vertical: true)
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
        }.frame(height: 86)
    }
}
