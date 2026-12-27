// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import SwiftUI

/// A bounded snapshot of the settled canvas scene. IDs are strings so
/// feature keys never have to round-trip through floating-point JSON.
struct CanvasLabelReport: Decodable {
    struct Decision: Decodable, Identifiable, Equatable {
        let id: String
        let layerId: String
        let featureId: Int64
        let text: String
        let rule: Int
        let symbol: Int
        let state: String
        let reason: String
        let overridden: Bool
        let placed: Int
        let candidates: Int
        let otherLabel: String?
        let obstacle: Int?
        let obstacleLayer: String?

        var title: String {
            let name = text.isEmpty ? "No name" : text
            return "\(name) · \(state) · #\(featureId)"
        }

        var explanation: String {
            let detail: String
            switch reason {
            case "automatic": detail = "Placed automatically"
            case "manual_position": detail = "Fixed by hand"
            case "hidden_by_editor": detail = "Hidden by hand"
            case "duplicate_name": detail = "Another feature has this name"
            case "outside_viewport": detail = "Cut by the map boundary"
            case "shield_limit": detail = "Use one shorter line or reduce the shield text size"
            case "cannot_measure": detail = "Text could not be measured"
            case "no_candidate": detail = "No candidate fits the feature"
            case "label_collision": detail = "Candidate overlaps a label"
            case "obstacle": detail = "Candidate overlaps a map obstacle"
            default: detail = "No free position found"
            }
            if let otherLabel { return "\(detail) · \(otherLabel)" }
            if let obstacle { return "\(detail) #\(obstacle) \(obstacleLayer ?? "")" }
            return detail
        }
    }

    let decisions: [Decision]
    let truncated: Bool
    let evidenceLimited: Bool

    static func decode(_ json: String) throws -> Self {
        let decoder = JSONDecoder()
        decoder.keyDecodingStrategy = .convertFromSnakeCase
        return try decoder.decode(Self.self, from: Data(json.utf8))
    }
}

@MainActor
struct LabelReview {
    let revision: UInt64
    let report: CanvasLabelReport

    static func capture(_ engine: Engine) throws -> Self {
        let revision = engine.revision()
        let report = try CanvasLabelReport.decode(engine.canvasLabelDiagnostics())
        guard revision == engine.revision() else { throw ReviewError.changed }
        return Self(revision: revision, report: report)
    }

    enum ReviewError: LocalizedError {
        case changed
        var errorDescription: String? { "The map changed. Refresh label placement." }
    }

    enum Action { case select, zoom, reset }

    /// Recheck after the document drains pending edits, before touching an
    /// override. A reset always targets this one feature through normal undo.
    @discardableResult
    func perform(_ action: Action, row: CanvasLabelReport.Decision, document: MapDocument,
                 onError: @escaping (Error) -> Void) -> Bool {
        let state = document.state
        guard report.decisions.contains(row), revision == document.engine.revision(),
              state.layers.contains(where: { $0.id == row.layerId }) else {
            onError(ReviewError.changed)
            return false
        }
        switch action {
        case .select:
            state.selectedLayerIDs = [row.layerId]
            state.selectedFeatureLayerID = row.layerId
            state.selectedFeatureIDs = [row.featureId]
            state.selectedLabel = SelectedLabel(layerID: row.layerId, featureID: row.featureId)
            return true
        case .zoom:
            return document.performEngineEdit("Zoom to Label Feature", onError: onError) { engine in
                guard engine.revision() == revision else { throw ReviewError.changed }
                return try engine.zoomToFeatures(layerId: row.layerId, featureIds: [row.featureId])
            }
        case .reset:
            guard row.overridden, !state.isLocked(row.layerId), !document.isLocked else { return false }
            return document.performEngineEdit("Reset Label", onError: onError) { engine in
                guard engine.revision() == revision else { throw ReviewError.changed }
                return try engine.clearLabelOverride(layerId: row.layerId, featureId: row.featureId)
            }
        }
    }
}

/// Explicitly refreshed so opening the inspector never forces a render or
/// re-runs a query. Native controls support keyboard navigation and activation.
struct LabelDiagnosticsView: View {
    let document: MapDocument
    let layerID: String
    @State private var review: LabelReview?
    @State private var selected = ""
    @State private var message: String?

    var body: some View {
        DisclosureGroup("Label placement") {
            VStack(alignment: .leading, spacing: 6) {
                Button("Refresh labels", action: refresh)
                if let message { Text(message).font(.caption) }
                if let review {
                    let rows = review.report.decisions.filter { $0.layerId == layerID }
                    if rows.isEmpty {
                        Text("No labels from this layer in the report.").foregroundStyle(.secondary)
                    } else {
                        Picker("Feature", selection: $selected) {
                            ForEach(rows) { row in Text(row.title).tag(row.id) }
                        }
                        if let row = rows.first(where: { $0.id == selected }) {
                            Text("Rule \(row.rule + 1) · Symbol \(row.symbol + 1) · Drawn \(row.placed)")
                                .font(.caption).foregroundStyle(.secondary)
                            Text(row.explanation).font(.caption).textSelection(.enabled)
                            HStack {
                                actionButton("Select", .select, row, review)
                                actionButton("Zoom", .zoom, row, review)
                                actionButton("Reset", .reset, row, review)
                                    .disabled(!row.overridden || document.state.isLocked(layerID) || document.isLocked)
                                    .help("Remove this feature’s manual label edits across label classes")
                            }
                        }
                    }
                    if review.report.truncated || review.report.evidenceLimited {
                        Text("Partial report. Zoom closer and refresh for more detail.").font(.caption)
                    }
                }
            }.controlSize(.small)
        }
        .onChange(of: document.state.revision) {
            if review != nil {
                review = nil
                message = LabelReview.ReviewError.changed.localizedDescription
            }
        }
    }

    private func refresh() {
        do {
            let next = try LabelReview.capture(document.engine)
            selected = next.report.decisions.first(where: { $0.layerId == layerID })?.id ?? ""
            review = next
            message = nil
        } catch {
            review = nil
            message = error.localizedDescription
        }
    }

    private func actionButton(_ title: String, _ action: LabelReview.Action,
                              _ row: CanvasLabelReport.Decision, _ review: LabelReview) -> some View {
        Button(title) {
            review.perform(action, row: row, document: document) { error in
                message = error.localizedDescription
            }
        }
    }
}
