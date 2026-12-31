// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoAgent
import CartoEngine
import SwiftUI

/// A one-file export. The reviewed bounds, dimensions and exact destination
/// constrain the ordinary tool run. Approval still happens on that request.
@MainActor @Observable
final class AgentImageReview {
    struct Draft: Equatable, Sendable {
        var mode: ExportExtentMode
        var bounds: ViewExtent
        var width, height, dpi: Int
        var physical: Bool
    }
    struct Prepared: Sendable {
        let draft: Draft
        let source: ViewExtent
        let fit: ViewExtent
        let canvas: CGSize
        let terrain: [String]
        let pixelsWide, pixelsHigh: UInt32
    }

    let request: GuidedMapExport
    let conversation: UUID
    let format: ExportFormat
    var draft: Draft {
        didSet { if draft != oldValue { prepared = nil; message = nil } }
    }
    private(set) var busy = false
    private(set) var prepared: Prepared?
    private(set) var submitted = false
    private(set) var jobID: String?
    private(set) var message: String?
    private(set) var warnings: [String] = []

    init?(_ request: GuidedMapExport, conversation: UUID) {
        guard let format = ExportFormat(rawValue: request.format) else { return nil }
        self.format = format
        self.request = request
        self.conversation = conversation
        let mode: ExportExtentMode = switch request.area { case .view: .view; case .all: .all; case .custom: .custom }
        draft = Draft(mode: mode, bounds: .init(minX: 0, minY: 0, maxX: 0, maxY: 0),
                      width: request.size?.width ?? 0, height: request.size?.height ?? 0, dpi: request.dpi ?? 144,
                      physical: request.size?.physical ?? false)
    }

    var units: String { draft.physical ? "mm" : (format == .svg ? "points" : "pixels") }

    /// Verify inputs even when the export path is implemented by a
    /// different renderer from the canvas. Never retry without terrain.
    nonisolated static func inspect(_ draft: Draft, canvas: CGSize, engine: Engine,
                                    terrain: Bool, format: ExportFormat) throws -> Prepared {
        guard draft.width > 0, draft.height > 0, draft.dpi > 0,
              draft.width <= Int(UInt32.max), draft.height <= Int(UInt32.max) else {
            throw EngineError.Failed(message: "Enter positive dimensions and DPI within the image limits.")
        }
        if format == .jpeg, !draft.physical, max(draft.width, draft.height) > ExportOptions.jpegMaxSide {
            throw EngineError.Failed(message: "JPEG sides must be at most 65,535 pixels.")
        }
        let layers = engine.listLayers().filter { $0.kind == "terrain" }
        guard terrain == !layers.isEmpty else { throw EngineError.Failed(message: "Terrain changed. Ask for a new export.") }
        let visible = layers.filter(\.visible)
        for layer in visible {
            let summary = try engine.terrainSummary(layerId: layer.id)
            guard summary.diagnostics.isEmpty, summary.sourceCount > 0,
                  try engine.verifyTerrainSources(layerId: layer.id, control: TerrainOperationControl()).ready else {
                throw EngineError.Failed(message: "Check missing or stale sources in \(layer.name) before export.")
            }
        }
        let source: ViewExtent
        switch draft.mode {
        case .view:
            guard canvas.width > 0, canvas.height > 0 else { throw EngineError.Failed(message: "Open the map canvas first.") }
            source = fitViewExtent(extent: engine.viewExtent(), width: canvas.width, height: canvas.height)
        case .all:
            guard let data = try engine.dataExtent() else { throw EngineError.Failed(message: "No data bounds are available.") }
            source = data
        case .custom: source = draft.bounds
        }
        if let problem = ExportOptions.problem(of: source) { throw EngineError.Failed(message: problem) }
        let width = Double(draft.width), height = Double(draft.height)
        let size: ExportSize
        if draft.physical || format == .svg {
            let factor = draft.physical ? 1.0 : 25.4 / 72
            size = .page(widthMm: width * factor, heightMm: height * factor, dpi: Double(draft.dpi))
        } else {
            size = .pixels(width: UInt32(draft.width), height: UInt32(draft.height), dpi: Double(draft.dpi))
        }
        let layout = try mapExportLayout(size: size, extent: source)
        if format == .jpeg, max(layout.width, layout.height) > UInt32(ExportOptions.jpegMaxSide) {
            throw EngineError.Failed(message: "Reduce the physical size or DPI for JPEG.")
        }
        return Prepared(draft: draft, source: source, fit: layout.extent,
                        canvas: canvas, terrain: visible.map(\.name), pixelsWide: layout.width, pixelsHigh: layout.height)
    }

    func prepare(document: MapDocument, chat: AgentChatModel) async {
        guard !submitted, !busy, chat.canReviewImage(self), document.activeChat === chat else { return }
        busy = true
        defer { busy = false }
        prepared = nil
        message = nil
        do {
            try document.flushPendingDocumentEdits()
            let engine = document.engine, canvas = document.state.canvasSize, snapshot = draft
            let terrain = request.terrain, format = self.format
            let checked = try await Task.detached {
                try Self.inspect(snapshot, canvas: canvas, engine: engine, terrain: terrain, format: format)
            }.value
            guard snapshot == draft, engine.revision() == request.revision, chat.canReviewImage(self),
                  document.activeChat === chat, canvas == document.state.canvasSize else {
                message = "Map or settings changed. Check the export again."
                return
            }
            prepared = checked
        } catch { message = tableErrorMessage(error) }
    }

    func chooseDestination(document: MapDocument, chat: AgentChatModel) {
        guard !submitted, !busy, prepared != nil, chat.canReviewImage(self),
              document.activeChat === chat, let window = document.windowForSheet else { return }
        let panel = NSSavePanel()
        panel.title = "Choose \(format.title) destination"
        panel.allowedContentTypes = [format.contentType]
        panel.nameFieldStringValue = "Map." + format.fileExtension
        panel.beginSheetModal(for: window) { [weak self, weak document, weak chat] response in
            guard let self, let document, let chat else { return }
            self.destination(response == .OK ? panel.url : nil, document: document, chat: chat)
        }
    }

    func arguments(_ url: URL) -> JSONValue? {
        guard let prepared, prepared.draft == draft, url.isFileURL,
              url.pathExtension.lowercased() == format.fileExtension else { return nil }
        var args: [String: JSONValue] = ["path": .string(url.path), "dpi": .integer(Int64(draft.dpi))]
        if format == .svg { args["size_attribute_unit"] = .string(draft.physical ? "mm" : "pt") }
        else { args["format"] = .string(format.rawValue) }
        if draft.physical || (format == .svg && request.terrain) {
            let factor = draft.physical ? 1.0 : 25.4 / 72
            args["page_width"] = .number(Double(draft.width) * factor)
            args["page_height"] = .number(Double(draft.height) * factor)
        } else {
            args["width"] = .integer(Int64(draft.width))
            args["height"] = .integer(Int64(draft.height))
        }
        // A raw stored view can be narrower than the visible canvas.
        // Freeze the actual visible bounds, then widen to the output aspect.
        if draft.mode == .all { args["extent_mode"] = .string("all_layers") }
        else {
            let b = prepared.source
            args["extent_mode"] = .string("custom")
            args["extent"] = .object(["min_x": .number(b.minX), "min_y": .number(b.minY),
                                      "max_x": .number(b.maxX), "max_y": .number(b.maxY)])
        }
        return .object(args)
    }

    func destination(_ url: URL?, document: MapDocument, chat: AgentChatModel) {
        guard !submitted, !busy, chat.canReviewImage(self), document.activeChat === chat else { return }
        guard let url else { message = "Save cancelled. No file was requested."; return }
        do { try document.flushPendingDocumentEdits() } catch { message = tableErrorMessage(error); return }
        let canvas = document.state.canvasSize
        let visible = fitViewExtent(extent: document.engine.viewExtent(), width: canvas.width, height: canvas.height)
        guard prepared?.canvas == canvas, draft.mode != .view || prepared?.source == visible,
              document.engine.revision() == request.revision,
              let args = arguments(url) else {
            prepared = nil
            message = "Check the map, settings and file extension again."
            return
        }
        let operation = format == .svg ? "export.svg.run" : "export.raster.run"
        submitted = true
        message = "Waiting for the reviewed file request."
        chat.startImage(self, operation: operation, arguments: args)
    }

    func settle(_ summary: AgentRunSummary, run: UUID, approved: OperationKey?, step: WorkflowRunStep) {
        guard let approved else {
            message = "No export was approved."
            return
        }
        guard approved.runID == run,
              let call = summary.toolCompletions.last(where: { $0.key == approved }),
              call.expectedRevision == request.revision,
              step.admits(call.operationID, arguments: call.arguments.jsonText, revision: request.revision),
              case .success(let revision, let result, _) = call.outcome, revision == request.revision,
              result["commit_state"] == .string("committed"), let file = call.arguments["path"],
              result["files"] == .array([file]), let job = result["job"], let id = job["id"]?.stringValue,
              job["idempotency_key"] == .string(approved.description), job["operation_id"] == .string(call.operationID),
              job["state"] == .string("completed"), result["job_id"] == .string(id) else {
            message = "Publication unconfirmed. Check Jobs and the destination. No automatic retry."
            return
        }
        if format.isRaster, let prepared,
           result["width"] != .integer(Int64(prepared.pixelsWide)) || result["height"] != .integer(Int64(prepared.pixelsHigh)) {
            message = "The file was published but the dimensions could not be confirmed. Inspect job \(id)."
            return
        }
        jobID = id
        warnings = result["warnings"]?.arrayValue?.map { $0.stringValue ?? $0.jsonText } ?? []
        message = "Saved \(format.title) · job \(id)"
    }
}

struct AgentImageReviewView: View {
    @Bindable var review: AgentImageReview
    let document: MapDocument
    let chat: AgentChatModel

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            Label("Export map · " + review.format.title, systemImage: "photo").font(.headline)
            if !review.submitted {
                if UInt64(clamping: document.state.revision) != review.request.revision {
                    Text("The map changed. Ask for a fresh export.")
                } else {
                    choices.disabled(review.busy || !chat.canReviewImage(review))
                }
            }
            if let message = review.message { Text(message).textSelection(.enabled) }
            ForEach(review.warnings, id: \.self) { Text($0).foregroundStyle(.orange) }
        }.font(.caption)
    }

    @ViewBuilder private var choices: some View {
        Picker("Area", selection: $review.draft.mode) {
            ForEach(ExportExtentMode.allCases, id: \.self) { Text($0.title).tag($0) }
        }
        if review.draft.mode == .custom {
            Text("Bounds in " + document.state.crs)
            HStack {
                TextField("Min X", value: $review.draft.bounds.minX, format: .number)
                TextField("Max X", value: $review.draft.bounds.maxX, format: .number)
            }
            HStack {
                TextField("Min Y", value: $review.draft.bounds.minY, format: .number)
                TextField("Max Y", value: $review.draft.bounds.maxY, format: .number)
            }
        }
        Picker("Units", selection: $review.draft.physical) {
            Text(review.format == .svg ? "SVG points" : "Pixels").tag(false)
            Text("Millimetres").tag(true)
        }
        HStack {
            TextField("Width", value: $review.draft.width, format: .number.grouping(.never))
            Text("×")
            TextField("Height", value: $review.draft.height, format: .number.grouping(.never))
            Text(review.units)
        }
        HStack {
            Text("DPI")
            TextField("DPI", value: $review.draft.dpi, format: .number.grouping(.never))
        }
        Text("Entire map, one file. Widen the bounds to fit without cropping. No layout page.")
        if review.busy { ProgressView().controlSize(.small) }
        else if let checked = review.prepared {
            let b = checked.fit
            if review.format.isRaster { Text("Image · \(checked.pixelsWide) × \(checked.pixelsHigh) pixels") }
            else if review.request.terrain { Text("Physical SVG with relief sampled at \(review.draft.dpi) dpi.") }
            Text("Output bounds · \(b.minX.formatted()), \(b.minY.formatted()) to \(b.maxX.formatted()), \(b.maxY.formatted())")
            Text(checked.terrain.isEmpty ? "No visible relief." : "Final relief · " + checked.terrain.joined(separator: ", "))
            Button("Choose destination…") { review.chooseDestination(document: document, chat: chat) }
        } else {
            Button("Check output and terrain") { Task { await review.prepare(document: document, chat: chat) } }
        }
    }
}
