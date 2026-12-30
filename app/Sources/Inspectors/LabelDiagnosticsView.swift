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
            case "no_free_position": detail = "No free position found"
            default: detail = "Reason unavailable"
            }
            return detail
        }

        func detail(in report: CanvasLabelReport) -> String {
            if let otherLabel,
               let other = report.decisions.first(where: { $0.id == otherLabel }) {
                return "\(explanation) · \(other.text) #\(other.featureId)"
            }
            if let obstacle { return "\(explanation) #\(obstacle)" }
            return explanation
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
    var incarnation: String? = nil

    func valid(in engine: Engine) -> Bool {
        let owner = engine.documentLifecycleControl()
        return revision == engine.revision() && !owner.isClosed()
            && (incarnation == nil || incarnation == owner.incarnationId())
    }

    static func capture(_ engine: Engine) throws -> Self {
        let incarnation = engine.documentLifecycleControl().incarnationId()
        let revision = engine.revision()
        let report = try CanvasLabelReport.decode(engine.canvasLabelDiagnostics())
        let result = Self(revision: revision, report: report, incarnation: incarnation)
        guard result.valid(in: engine) else { throw ReviewError.changed }
        return result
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
        guard report.decisions.contains(row), valid(in: document.engine),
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
            state.labelPlacement = LabelPlacementTarget(row: row, engine: document.engine)
            return true
        case .zoom:
            return document.performEngineEdit("Zoom to Label Feature", onError: onError) { engine in
                guard valid(in: engine) else { throw ReviewError.changed }
                return try engine.zoomToFeatures(layerId: row.layerId, featureIds: [row.featureId])
            }
        case .reset:
            guard row.overridden, !state.isLocked(row.layerId), !document.isLocked else { return false }
            return document.performEngineEdit("Reset Label", onError: onError) { engine in
                guard valid(in: engine) else { throw ReviewError.changed }
                return try engine.clearLabelOverride(layerId: row.layerId, featureId: row.featureId)
            }
        }
    }
}

/// Rules have positions, but no persistent IDs. A property edit on
/// this exact symbol may survive. Never follow a shifted slot or infer
/// continuity from the feature text after a structural change.
struct LabelPlacementTarget: Equatable {
    let layer: String
    let feature: Int64
    let rule, symbol: Int
    let style: StyleRules?
    let incarnation: String

    init(row: CanvasLabelReport.Decision, engine: Engine) {
        layer = row.layerId
        feature = row.featureId
        rule = row.rule
        symbol = row.symbol
        style = try? engine.styleRules(layerId: layer)
        incarnation = engine.documentLifecycleControl().incarnationId()
    }

    func current(in engine: Engine) -> Bool {
        guard engine.documentLifecycleControl().incarnationId() == incarnation, let style,
              let latest = try? engine.styleRules(layerId: layer) else { return false }
        return Self.sameSlot(in: style, and: latest, rule: rule, symbol: symbol)
    }

    static func sameSlot(in old: StyleRules, and new: StyleRules, rule: Int, symbol: Int) -> Bool {
        guard old.rules.indices.contains(rule), new.rules.indices.contains(rule),
              old.rules[rule].layers.indices.contains(symbol), new.rules[rule].layers.indices.contains(symbol),
              case .label = old.rules[rule].layers[symbol], case .label = new.rules[rule].layers[symbol] else { return false }
        var previous = old
        previous.rules[rule].layers[symbol] = new.rules[rule].layers[symbol]
        return previous == new
    }
}

/// Keep a named feature/class across report order, zoom and temporary
/// omissions. The picker never grants the first diagnostic a selection.
@MainActor @Observable
final class PlacementSelection {
    private struct Key: Equatable {
        let target: SelectedLabel
        let rule, symbol: Int

        init(_ request: LabelClassRequest) {
            target = request.target
            rule = request.rule
            symbol = request.symbol
        }
        init(_ row: CanvasLabelReport.Decision) {
            target = SelectedLabel(layerID: row.layerId, featureID: row.featureId)
            rule = row.rule
            symbol = row.symbol
        }
    }
    private var requested: Key?
    private var previousStyle: StyleRules?
    private(set) var changedClass = false

    func checkStyle(_ next: StyleRules?) {
        defer { previousStyle = next }
        guard let requested, let previousStyle else { return }
        guard let next, LabelPlacementTarget.sameSlot(in: previousStyle, and: next,
            rule: requested.rule, symbol: requested.symbol) else {
            choose(nil)
            changedClass = true
            return
        }
    }
    private var lastTarget: SelectedLabel?
    private(set) var current: CanvasLabelReport.Decision?
    var missing: Bool { current == nil && requested != nil }

    func choose(_ row: CanvasLabelReport.Decision?) {
        changedClass = false
        requested = row.map(Key.init)
        current = row
    }

    func handoff(_ request: LabelClassRequest) {
        changedClass = false
        previousStyle = nil
        requested = Key(request)
        lastTarget = request.target
        current = nil
    }

    func reconcile(_ rows: [CanvasLabelReport.Decision], target: SelectedLabel?) {
        if lastTarget != target {
            lastTarget = target
            if let target, requested?.target != target {
                changedClass = false
                requested = nil
            }
        }
        guard !changedClass else { return }
        if let requested {
            current = rows.first { Key($0) == requested }
        } else if let target {
            let matches = rows.filter { $0.layerId == target.layerID && $0.featureId == target.featureID }
            choose(matches.count == 1 ? matches.first : nil)
        } else {
            current = nil
        }
    }
}

/// Review only a current canvas frame. Reacquire after the next settled
/// frame if the user asked to refresh while the map was rebuilding.
struct LabelDiagnosticsView: View {
    let document: MapDocument
    let layerID: String
    var inspect: ((CanvasLabelReport.Decision) -> Void)?
    var canChangeClass = true
    var request: LabelClassRequest?
    @State private var reviewedFrame: CanvasRegistration?
    @State private var review: LabelReview?
    @State private var selection = PlacementSelection()
    @State private var pending = false
    @State private var message: String?
    @State private var showPins = false
    @State private var expanded = false
    @Environment(\.inspectorPresentationContext) private var presentation

    private var canvas: MapCanvasViewController? {
        (document.windowForSheet?.windowController as? MapWindowController)?.canvas
    }
    private var frame: CanvasRegistration? { canvas?.inspection.frame }
    private var target: SelectedLabel? { document.state.selectedLabel }
    private var rows: [CanvasLabelReport.Decision] {
        review?.report.decisions.filter { $0.layerId == layerID } ?? []
    }
    private var choices: [CanvasLabelReport.Decision] {
        showPins ? rows.filter { $0.reason == "manual_position" } : rows
    }
    private var selectionID: Binding<String> {
        Binding(get: {
            guard let current = selection.current, choices.contains(current) else { return "" }
            return current.id
        }, set: { value in selection.choose(choices.first { $0.id == value }) })
    }

    var body: some View {
        DisclosureGroup("Label placement", isExpanded: $expanded) {
            VStack(alignment: .leading, spacing: 8) {
                HStack {
                    Button("Refresh labels", action: refresh)
                    if review != nil {
                        Toggle("Pins", isOn: $showPins).toggleStyle(.button)
                            .help("Show only names placed at manual positions in this report")
                    }
                }
                if let message { Text(message).foregroundStyle(.secondary) }
                if let review {
                    if rows.isEmpty {
                        Text("No labels for this layer in the report.")
                    } else if choices.isEmpty {
                        Text("No pinned placements in this report.")
                    } else {
                        Picker("Feature", selection: selectionID) {
                            Text("Choose a name").tag("")
                            ForEach(choices) { row in
                                Text("\(row.title) · \(row.rule + 1).\(row.symbol + 1)").tag(row.id)
                            }
                        }
                        if let row = selection.current, choices.contains(row) {
                            detail(row, review)
                        } else if selection.missing {
                            Text("This name and class are missing from the current report. Try zooming closer.")
                        } else if selection.changedClass {
                            Text("The class list changed. Choose the name and class again.")
                        }
                    }
                    if review.report.truncated || review.report.evidenceLimited {
                        Text("Partial report. Zoom closer and refresh for more detail.").foregroundStyle(.secondary)
                    }
                }
            }.font(.callout).padding(.vertical, 6)
        }
        .onChange(of: expanded) {
            if expanded { refresh() } else { pending = false }
        }
        .onChange(of: frame) {
            if frame != reviewedFrame {
                if review != nil { message = "Map changed. Refresh labels for the current view." }
                review = nil
            }
            if expanded && (pending || presentation?.isPresented != false) { refresh() }
        }
        .onChange(of: target, initial: true) {
            selection.reconcile(rows, target: target)
            if target?.layerID == layerID, inspect != nil {
                expanded = true
                refresh()
            }
        }
        .onChange(of: request, initial: true) {
            guard let request, request.target == target, request.revision == document.state.revision,
                  request.incarnation == document.engine.documentLifecycleControl().incarnationId() else { return }
            expanded = true
            showPins = false
            selection.handoff(request)
            refresh()
        }
        .onChange(of: document.state.revision) {
            if let current = review, current.revision != document.engine.revision() {
                review = nil
                message = "Map changed. Refresh labels for the current view."
                if expanded { refresh() }
            }
        }
    }

    @ViewBuilder private func detail(_ row: CanvasLabelReport.Decision, _ review: LabelReview) -> some View {
        Text(row.title).fontWeight(.medium).textSelection(.enabled).fixedSize(horizontal: false, vertical: true)
        Text("Rule \(row.rule + 1) · Symbol \(row.symbol + 1) · Drawn \(row.placed)")
            .foregroundStyle(.secondary)
        Text(row.detail(in: review.report)).textSelection(.enabled)
        if presentation?.hasPendingFields == true || !canChangeClass {
            Text("Finish or cancel the current edit to inspect another class.").font(.caption)
        }
        HStack {
            actionButton("Select", .select, row, review)
            actionButton("Zoom", .zoom, row, review)
            if let inspect {
                Button("Inspect Class") {
                    guard isCurrent(review) else { refresh(); return }
                    inspect(row)
                }
                    .disabled(!canChangeClass || presentation?.hasPendingFields == true)
            }
        }
        if row.overridden {
            actionButton("Reset Labels on This Feature", .reset, row, review)
                .disabled(document.state.isLocked(layerID) || document.isLocked)
            Text("Clears this feature’s overrides across all classes.").font(.caption)
        }
    }

    private func isCurrent(_ snapshot: LabelReview) -> Bool {
        guard let frame, frame == reviewedFrame, !document.engine.lastFrameWasStale(),
              snapshot.valid(in: document.engine) else { return false }
        return snapshot.incarnation == frame.incarnation
    }

    private func refresh() {
        guard let frame, frame.revision == document.state.revision,
              !document.engine.lastFrameWasStale() else {
            review = nil
            pending = true
            message = "Waiting for labels on the current map…"
            return
        }
        pending = false
        do {
            let next = try LabelReview.capture(document.engine)
            guard frame.incarnation == next.incarnation, frame.revision == next.revision else {
                throw LabelReview.ReviewError.changed
            }
            selection.checkStyle(try? document.engine.styleRules(layerId: layerID))
            reviewedFrame = frame
            review = next
            selection.reconcile(rows, target: target)
            message = nil
        } catch {
            review = nil
            message = "Placement unavailable. Wait for the map to finish drawing, then refresh."
        }
    }

    private func actionButton(_ title: String, _ action: LabelReview.Action,
                              _ row: CanvasLabelReport.Decision, _ review: LabelReview) -> some View {
        Button(title) {
            guard isCurrent(review), presentation?.hasPendingFields != true else { refresh(); return }
            review.perform(action, row: row, document: document) { error in
                message = error.localizedDescription
            }
        }.disabled(presentation?.hasPendingFields == true)
    }
}
