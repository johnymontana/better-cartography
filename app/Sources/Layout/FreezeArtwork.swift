// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import Observation
import SwiftUI

/// One sheet, one source layer and at most one applicable review. The
/// renderer owns the actual geometry and any staged image bytes.
@MainActor @Observable
final class FreezeArtworkModel {
    struct Frame: Identifiable {
        let id: String
        let page: String
        let title: String
    }

    struct Options: Equatable, Sendable {
        var frame: String
        var clip = true
        var hideOriginal = true
    }

    struct Report: Decodable, Sendable {
        let page: String
        let crs: String
        let scaleDenominator: Double
        let extent: [Double]
        let rotationDeg: Double
        let featureCount, excludedFeatures, clippedFeatures: UInt64
        let paths, labels, images: UInt64
        let losses, unavailable: [String]
        let snapshot: String
    }

    let name: String
    let frames: [Frame]
    let layerID: String
    var options: Options
    private(set) var report: Report?
    private(set) var preparing = false
    private(set) var errorMessage: String?
    private var reviewed: Options?
    private let layout: LayoutWorkspaceModel
    private let observed: SpecialistSelection
    var targetIsCurrent: Bool {
        observed.matches(layout, history: history, revision: revision)
    }

    private let history: DocumentLifecycleControl
    private let revision: UInt64
    @ObservationIgnored private var generation: UInt64 = 0
    @ObservationIgnored private var operation: FreezeOperation?
    @ObservationIgnored weak var host: NSViewController?
    @ObservationIgnored weak var controller: MapWindowController?

    init(layer: LayerSummary, layout: LayoutWorkspaceModel) throws {
        let engine = layout.document.engine
        let history = engine.documentLifecycleControl()
        let revision = engine.revision()
        var choices: [Frame] = []
        for page in layout.pages {
            let items = LayoutArtItem.decodeList(try engine.artList(pageId: page.id))
            for item in items where item.kind == .frame {
                choices.append(Frame(id: item.id, page: page.id, title: "\(page.name) · \(item.name)"))
            }
        }
        let selected = Set(layout.document.state.selectedArtIDs)
        let preferred = choices.first { selected.contains($0.id) }
            ?? choices.first { $0.page == layout.selectedPage?.id } ?? choices.first
        self.history = history
        self.revision = revision
        self.name = layer.name
        self.layerID = layer.id
        self.layout = layout
        self.observed = SpecialistSelection(layout)
        self.frames = choices
        self.options = Options(frame: preferred?.id ?? "")
    }

    var locked: Bool { layout.document.isLocked }

    var canApply: Bool {
        !locked && targetIsCurrent && reviewed == options && report?.unavailable.isEmpty == true && !preparing && errorMessage == nil
    }

    /// Capturing the handles and publishing the result are short operations
    /// on the document. All queries, layout and conversion run on a worker.
    func prepare() async {
        guard targetIsCurrent else { stop(); errorMessage = SpecialistSelection.stale; return }
        guard !options.frame.isEmpty, !Task.isCancelled else { return }
        let scope = options
        stop()
        let generation = self.generation
        preparing = true
        errorMessage = nil
        let engine = layout.document.engine
        do {
            let request: [String: Any] = [
                "frame": scope.frame, "layers": [layerID], "clip": scope.clip,
                "hide_original": scope.hideOriginal,
            ]
            let data = try JSONSerialization.data(withJSONObject: request)
            let work = try engine.artFreezeCapture(
                incarnation: history.incarnationId(), revision: revision,
                requestJson: String(decoding: data, as: UTF8.self))
            operation = work
            let json = try await withTaskCancellationHandler {
                try await Task.detached(priority: .userInitiated) { try work.prepare() }.value
            } onCancel: { work.cancel() }
            guard operation === work, scope == options, !Task.isCancelled else { return }
            guard targetIsCurrent, revision == engine.revision(),
                  history.incarnationId() == engine.documentLifecycleControl().incarnationId() else {
                stop()
                errorMessage = "The document changed. Close this sheet and prepare a new copy."
                return
            }
            let decoder = JSONDecoder()
            decoder.keyDecodingStrategy = .convertFromSnakeCase
            report = try decoder.decode(Report.self, from: Data(json.utf8))
            reviewed = scope
            preparing = false
        } catch {
            guard generation == self.generation, scope == options, !Task.isCancelled else { return }
            stop()
            fail(error)
        }
    }

    func stop() {
        generation &+= 1
        operation?.cancel()
        operation = nil
        reviewed = nil
        report = nil
        preparing = false
    }

    func cancel() {
        stop()
        host?.dismiss(nil)
    }

    private func fail(_ error: Error) {
        errorMessage = if case let EngineError.Failed(message) = error { message } else { error.localizedDescription }
    }

    @discardableResult
    func apply() -> Bool {
        guard targetIsCurrent else { stop(); errorMessage = SpecialistSelection.stale; return false }
        guard !locked else { errorMessage = SpecialistSelection.locked; return false }
        guard canApply, let operation, let report else { return false }
        let document = layout.document
        var group = ""
        let changed = document.performScopedEngineEdit("Freeze to Artwork", expectedHistory: history,
                                                        onError: { self.fail($0) }) { engine, admission in
            guard !document.isLocked else {
                throw EngineError.Failed(message: "Unlock this document before inserting artwork.")
            }
            group = try engine.artFreezeApply(admission: admission, operation: operation)
            return true
        }
        guard changed else { stop(); return false }
        stop()
        host?.dismiss(nil)
        controller?.showLayout()
        layout.select(report.page)
        layout.tool = .select
        let items = layout.pageItems
        var parent = items.first { $0.id == group }?.parentID
        layout.isolatedGroupID = parent
        while let id = parent {
            layout.expandedItemGroups.insert(id)
            parent = items.first { $0.id == id }?.parentID
        }
        layout.expandedItemGroups.insert(group)
        layout.setSelection([group])
        return true
    }
}

struct FreezeArtworkSheet: View {
    @Bindable var model: FreezeArtworkModel

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack(spacing: 12) {
                Image(systemName: "snowflake").font(.title2).foregroundStyle(.white)
                    .frame(width: 36, height: 36)
                    .background(.cyan.gradient, in: RoundedRectangle(cornerRadius: 9))
                    .accessibilityHidden(true)
                VStack(alignment: .leading, spacing: 3) {
                    Text("Freeze \(model.name) to Artwork").font(.headline).lineLimit(2)
                    Text("Create an editable group above one frame.").foregroundStyle(.secondary)
                }
            }
            .padding(20)
            if model.frames.isEmpty {
                ContentUnavailableView("Add a map frame first", systemImage: "map",
                                       description: Text("Open Layout and add a map frame to a page."))
            } else {
                Form {
                    Section("Scope") {
                        Picker("Target frame", selection: $model.options.frame) {
                            ForEach(model.frames) { frame in Text(frame.title).tag(frame.id) }
                        }
                        Toggle("Hide the original in this frame", isOn: $model.options.hideOriginal)
                        Toggle("Clip to frame", isOn: $model.options.clip)
                        Text("The new group is a snapshot. It will not follow map edits or scale changes. Other live frames stay unchanged.")
                            .font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                    }
                    if model.locked {
                        Label(SpecialistSelection.locked, systemImage: "lock")
                    } else if !model.targetIsCurrent {
                        Label(SpecialistSelection.stale, systemImage: "exclamationmark.triangle")
                    } else if model.preparing {
                        HStack(spacing: 10) {
                            ProgressView().controlSize(.small)
                            Text("Building final artwork from source data…")
                        }
                    } else if let message = model.errorMessage {
                        Label(message, systemImage: "exclamationmark.triangle")
                            .foregroundStyle(.red).fixedSize(horizontal: false, vertical: true)
                    } else if let report = model.report {
                        review(report)
                    }
                }
                .formStyle(.grouped)
                .task(id: model.options) {
                    if !model.canApply { await model.prepare() }
                }
            }
            Divider()
            HStack {
                Spacer()
                Button("Cancel") { model.cancel() }.keyboardShortcut(.cancelAction)
                if model.frames.isEmpty {
                    Button("Open Layout") { model.cancel(); model.controller?.showLayout() }
                        .keyboardShortcut(.defaultAction)
                } else {
                    Button("Apply") { model.apply() }
                        .keyboardShortcut(.defaultAction)
                        .disabled(!model.canApply)
                }
            }
            .padding(16)
        }
        .frame(width: 500, height: model.frames.isEmpty ? 310 : 595)
        .onDisappear { model.stop() }
    }

    @ViewBuilder private func review(_ report: FreezeArtworkModel.Report) -> some View {
        Section("Final quality") {
            LabeledContent("Map", value: "\(report.crs) · \(LayoutFrameRecord.scaleText(report.scaleDenominator))")
            LabeledContent("Features", value: "\(report.featureCount) included · \(report.excludedFeatures) excluded · \(report.clippedFeatures) clipped")
            LabeledContent("Artwork", value: "Paths \(report.paths) · Labels \(report.labels) · Images \(report.images)")
        }
        if !report.unavailable.isEmpty {
            Section("Cannot apply") {
                ForEach(report.unavailable.indices, id: \.self) { i in
                    Label(report.unavailable[i], systemImage: "exclamationmark.triangle")
                        .fixedSize(horizontal: false, vertical: true)
                }
            }
        }
        Section("What changes") {
            ForEach(report.losses.indices, id: \.self) { i in
                Text(report.losses[i]).fixedSize(horizontal: false, vertical: true)
            }
        }
        Section("Source") {
            LabeledContent("Layer", value: model.name)
            LabeledContent("Rotation", value: "\(report.rotationDeg.formatted())°")
            LabeledContent("Extent", value: report.extent.map { LayoutFrameRecord.formatCoordinate($0) }.joined(separator: ", "))
            LabeledContent("Snapshot", value: String(report.snapshot.prefix(16))).textSelection(.enabled)
        }
    }
}

extension MapDocument {
    func showFreezeArtwork(_ layer: LayerSummary) {
        guard let window = windowForSheet, let presenter = window.contentViewController,
              let controller = window.windowController as? MapWindowController,
              let layout = controller.layoutWorkspace?.model else { return }
        do {
            try flushPendingDocumentEdits()
            let model = try FreezeArtworkModel(layer: layer, layout: layout)
            let sheet = NSHostingController(rootView: FreezeArtworkSheet(model: model))
            sheet.sizingOptions = .preferredContentSize
            model.host = sheet
            model.controller = controller
            presenter.presentAsSheet(sheet)
        } catch { presentError(error) }
    }
}
