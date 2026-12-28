// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoAgent
import CartoEngine
import SwiftUI

/// Native display choices are derived from current layers, never a CRS
/// string supplied by the model. A processing check has no Apply action.
@MainActor @Observable
final class AgentProjectionReview {
    struct Choice: Sendable {
        let target: String
        let detail: String
        let image: Data
    }

    let request: ProjectionAdvice
    private(set) var busy = false
    private(set) var choice: Choice?
    private(set) var message: String?
    private(set) var resultRevision: UInt64?

    init(_ request: ProjectionAdvice) { self.request = request }

    nonisolated static func localBounds(_ extent: ViewExtent, display: String) throws -> GeoBounds {
        guard [extent.minX, extent.minY, extent.maxX, extent.maxY].allSatisfy(\.isFinite),
              let geo = ProjectionGeometry.geoBounds(minX: extent.minX, minY: extent.minY,
                  maxX: extent.maxX, maxY: extent.maxY, crs: display),
              geo.east < 180, geo.west > -180, geo.north < 90, geo.south > -90,
              geo.east - geo.west < 150, geo.north - geo.south < 100 else {
            throw EngineError.Failed(message: "Verify the geographic footprint and any date-line crossing before choosing a regional projection.")
        }
        return geo
    }

    /// Check the resolved extent and scale of each frame, including frames
    /// with their own CRS. The thumbnail only shows the main map.
    nonisolated static func frames(_ engine: Engine) throws -> String {
        let items = try JSONDecoder().decode([LayoutArtItem].self, from: Data(engine.artList(pageId: nil).utf8))
        let frames = try items.filter { $0.kind == .frame }.map { item in
            guard let frame = try LayoutFrameRecord.decode(engine.artFrameGet(artId: item.id)),
                  frame.extent.count == 4, frame.extent.allSatisfy(\.isFinite),
                  frame.extent[0] < frame.extent[2], frame.extent[1] < frame.extent[3],
                  frame.scaleDenominator.isFinite, frame.scaleDenominator > 0, !frame.crs.isEmpty else {
                throw EngineError.Failed(message: "Check unresolved frame bounds in Layout before export.")
            }
            return frame.name
        }
        return frames.isEmpty ? "" : " Review \(frames.count) frames in Layout, including \(frames[0])."
    }

    nonisolated static func inspect(_ request: ProjectionAdvice, engine: Engine, analysis: Bool) throws -> (Choice?, String) {
        guard engine.crs() == request.display, let extent = try engine.dataExtent() else {
            throw EngineError.Failed(message: "Load data and inspect its source CRS and bounds first.")
        }
        let geo = try localBounds(extent, display: request.display)
        let layers = engine.listLayers().filter { $0.kind != "group" }
        guard !layers.isEmpty, layers.allSatisfy({ $0.kind == "vector" }) else {
            throw EngineError.Failed(message: "Check raster and terrain sources separately before changing this display.")
        }
        let sources = try Set(layers.map { try engine.describeLayer(layerId: $0.id).crs })
        guard sources.allSatisfy({ !$0.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty &&
                                  $0.lowercased() != "unknown" }) else {
            throw EngineError.Failed(message: "Confirm missing source CRS metadata with the data provider first.")
        }
        if let region = request.region {
            let entries = engine.searchCrs(query: region, limit: 10)
            guard entries.contains(where: { entry in
                guard !entry.deprecated, let area = entry.bounds,
                      entry.area?.localizedCaseInsensitiveContains(region) == true else { return false }
                return area.west <= geo.west && area.east >= geo.east && area.south <= geo.south && area.north >= geo.north
            }) else {
                throw EngineError.Failed(message: "The data fit could not be verified within the requested region. Check the layer coverage.")
            }
        }
        let area = MeasurementExtent(minX: geo.west, minY: geo.south, maxX: geo.east, maxY: geo.north)
        if analysis {
            guard sources.count == 1, let source = sources.first else {
                throw EngineError.Failed(message: "Select one source CRS in Measurements and check its full extent.")
            }
            let result = try engine.inspectProcessingCrs(sourceCrs: source, extentJson: CatalogJSON.encodeText(area), targetCrs: nil)
            let check = try CatalogJSON.decode(ProcessingCrsInfo.self, from: result)
            return (nil, "Checked \(check.targetCrs) from \(source) for this data fit. \(check.metresPerUnit) m per unit. " +
                    "Maximum sampled scale error \(check.maxSampledScaleError.formatted(.percent)), limit \(check.scaleErrorLimit.formatted(.percent)). Review in Measurements. No policy changed.")
        }
        let suggestions = try engine.suggestCrs()
        let params = ProjectionParameters(bounds: geo)
        let target = try params.projString(for: .laea).get()
        let preview = try engine.previewInCrs(crs: target, width: 320, height: 180)
        let alternative = suggestions.first.map { " Engine suggestion for comparison — \($0.name)." } ?? ""
        let latitude = "\(geo.south.formatted(.number.precision(.fractionLength(2))))° to \(geo.north.formatted(.number.precision(.fractionLength(2))))°"
        let longitude = "\(geo.west.formatted(.number.precision(.fractionLength(2))))° to \(geo.east.formatted(.number.precision(.fractionLength(2))))°"
        let detail = "Lambert azimuthal equal-area centred at \(params.centreLatitude)°, \(params.centreLongitude)°. " +
            "Preserves area ratios. Local shapes can stretch away from the centre." + alternative + (try frames(engine))
        return (Choice(target: target, detail: detail, image: preview),
                "Sources · " + sources.sorted().joined(separator: ", ") + "\nFit · \(longitude) longitude, \(latitude) latitude")
    }

    func check(document: MapDocument, chat: AgentChatModel, analysis: Bool) async {
        guard !busy, resultRevision == nil, chat.canReviewProjection(self),
              document.activeChat === chat, document.engine.revision() == request.revision else { return }
        busy = true
        defer { busy = false }
        choice = nil
        message = nil
        let engine = document.engine, request = self.request
        do {
            let (candidate, detail) = try await Task.detached {
                try Self.inspect(request, engine: engine, analysis: analysis)
            }.value
            guard chat.canReviewProjection(self), document.activeChat === chat, engine.revision() == request.revision else { return }
            if let candidate, NSImage(data: candidate.image) == nil {
                message = "Preview could not be decoded. No change was made."
                return
            }
            choice = candidate
            message = detail
        } catch { message = tableErrorMessage(error) }
    }

    func apply(document: MapDocument, chat: AgentChatModel) async {
        guard !busy, let choice, resultRevision == nil, chat.canReviewProjection(self),
              document.activeChat === chat, !document.isLocked else { return }
        busy = true
        defer { busy = false }
        self.choice = nil
        let changed = document.performEngineEdit("Change Projection", onError: { [weak self] in
            self?.message = tableErrorMessage($0)
        }) { engine in
            guard engine.revision() == self.request.revision, engine.crs() == self.request.display else {
                throw EngineError.Failed(message: "The map changed. Inspect it again.")
            }
            return try engine.setCrs(crs: choice.target)
        }
        guard changed else { return }
        let engine = document.engine
        resultRevision = engine.revision()
        do {
            let detail = try await Task.detached {
                guard engine.crs() == choice.target, let extent = try engine.dataExtent(),
                      extent.minX < extent.maxX, extent.minY < extent.maxY else {
                    throw EngineError.Failed(message: "Verify the new bounds.")
                }
                let width = ((extent.maxX - extent.minX) / 1000).rounded().formatted()
                let height = ((extent.maxY - extent.minY) / 1000).rounded().formatted()
                return "Display changed. Data fit \(width) × \(height) km." + (try Self.frames(engine))
            }.value
            message = detail
        } catch { message = "Display changed. Check the map before export. " + tableErrorMessage(error) }
    }
}

struct AgentProjectionReviewView: View {
    let review: AgentProjectionReview
    let chat: AgentChatModel
    let document: MapDocument
    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            Label("Display projection", systemImage: "globe").font(.headline)
            if (review.resultRevision ?? review.request.revision) != UInt64(clamping: document.state.revision) {
                Text("The map changed. Ask again to check its current bounds.")
            } else {
                if review.resultRevision == nil {
                    Text("Current display · " + review.request.display)
                    Text("A conformal grid keeps local angles and shapes. An azimuthal map can show bearings from its centre. What matters here?")
                    Button("Compare areas") { Task { await review.check(document: document, chat: chat, analysis: false) } }
                    Button("Check processing CRS") { Task { await review.check(document: document, chat: chat, analysis: true) } }
                }
                if review.busy { ProgressView().controlSize(.small) }
                if let message = review.message { Text(message).textSelection(.enabled) }
                if let choice = review.choice, let image = NSImage(data: choice.image) {
                    Image(nsImage: image).resizable().scaledToFit().frame(maxHeight: 150)
                        .accessibilityLabel("Projected map preview without labels")
                    Text(choice.detail)
                    Text("Refits the display. Source coordinates and measurements stay unchanged.")
                    Button("Apply equal-area display") { Task { await review.apply(document: document, chat: chat) } }
                        .disabled(document.isLocked)
                }
                ForEach(document.state.renderWarnings, id: \.self) { Text($0).foregroundStyle(.orange) }
            }
        }
        .font(.caption)
        .disabled(review.busy || !chat.canReviewProjection(review))
    }
}
