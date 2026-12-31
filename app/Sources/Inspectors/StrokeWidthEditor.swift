// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import SwiftUI

/// A sheet owns one pass in one document revision. A result can only be
/// submitted for the exact input that produced it, even during debounce.
@MainActor @Observable
final class StrokeWidthReview: Identifiable {
    enum Scope { case layer, name, selection }
    struct Input: Equatable {
        var scope = Scope.layer
        var width = ""
        var name = ""

        // Swift String equality normalizes Unicode. DuckDB compares the
        // stored spelling, so changing normalization must invalidate review.
        static func == (left: Self, right: Self) -> Bool {
            left.scope == right.scope && left.width == right.width && left.name.utf8.elementsEqual(right.name.utf8)
        }

        func target(confirmed: Set<Int64>) -> StrokeTarget? {
            switch scope {
            case .layer: .layer
            case .name: .byName(name: name)
            case .selection: confirmed.isEmpty ? nil : .selection(ids: confirmed.sorted())
            }
        }
    }

    /// Only keep intent and provenance. A parked edit owns no engine plan
    /// and no document. A new review has to resolve it against the live map.
    struct Draft: Identifiable {
        let id = UUID()
        let incarnation: String
        let layer: String
        let generation: Int
        var lostTarget = false
        let style: StyleRules
        let rule, pass: Int
        let input: Input
        let matched, total: Int64
        let expression: String

        static func hasSingleStroke(_ style: StyleRules, rule: Int) -> Bool {
            style.rules.indices.contains(rule) && style.rules[rule].layers.filter {
                if case .stroke = $0 { true } else { false }
            }.count == 1
        }

        // Restrict replay to the same unambiguous stroke. Only its ink
        // can change without making the saved width request a conflict.
        func width(in current: StyleRules) -> NumberValue? {
            guard style.rules.indices.contains(rule), current.rules.indices.contains(rule),
                  style.rules[rule].layers.indices.contains(pass), current.rules[rule].layers.indices.contains(pass),
                  case let .stroke(old) = style.rules[rule].layers[pass],
                  case var .stroke(now) = current.rules[rule].layers[pass],
                  Self.hasSingleStroke(current, rule: rule)
            else { return nil }
            var check = current
            now.color = old.color
            check.rules[rule].layers[pass] = .stroke(stroke: now)
            return check == style ? old.width : nil
        }

        @MainActor
        func unavailable(in state: DocumentState) -> String? {
            if lostTarget || !state.layers.contains(where: { $0.id == layer }) {
                return "The original layer was removed. Discard this draft and select a new target."
            }
            if generation != state.sourceGeneration {
                return "Source data changed. Discard this draft and check the intended features again."
            }
            return nil
        }

        @MainActor
        func resume(in document: MapDocument, current: StyleRules, name: String) -> StrokeWidthReview? {
            let owner = document.engine.documentLifecycleControl()
            guard !owner.isClosed(), owner.incarnationId() == incarnation,
                  let live = document.state.parkedWidth, live.id == id, live.unavailable(in: document.state) == nil,
                  document.state.selectedLayerID == layer,
                  !document.state.isLocked(layer), let width = width(in: current) else { return nil }
            let review = StrokeWidthReview(document: document, layerID: layer, layerName: name,
                                           style: current, rule: rule, pass: pass, width: width)
            review.input = input
            review.source = self
            return review
        }
    }

    private(set) var source: Draft?
    private var retired = false
    private let generation: Int

    var canPark: Bool {
        source == nil && input.scope == .name && !unchanged && preview != nil &&
        document.state.parkedWidth == nil && Draft.hasSingleStroke(style, rule: rule)
    }

    func park() -> Bool {
        guard canPark, let preview else { return false }
        document.state.parkedWidth = Draft(incarnation: history.incarnationId(), layer: layerID, generation: generation, style: style,
            rule: rule, pass: pass, input: input, matched: preview.matched, total: preview.total, expression: preview.expression)
        retired = true
        result = nil
        return true
    }

    private let document: MapDocument
    private let history: DocumentLifecycleControl
    private let revision: UInt64
    private let style: StyleRules
    private let layerID: String
    let layerName: String
    let rule: Int
    let pass: Int
    let selected: Set<Int64>
    let currentWidth: String
    let initialPoints: Double?
    var unchanged: Bool {
        guard let initialPoints else { return false }
        return Double(input.width.trimmingCharacters(in: .whitespacesAndNewlines)) == initialPoints
    }
    var input = Input()
    private var result: (Input, StrokeWidthPreview)?
    private var failure: (Input, String)?

    init(document: MapDocument, layerID: String, layerName: String, style: StyleRules,
         rule: Int, pass: Int, width: NumberValue) {
        self.document = document
        generation = document.state.sourceGeneration
        self.layerID = layerID
        self.layerName = layerName
        self.style = style
        self.rule = rule
        self.pass = pass
        history = document.engine.documentLifecycleControl()
        revision = document.engine.revision()
        selected = Self.confirmed(document, layerID)
        let summary = document.state.tableSummary
        initialPoints = width.constantValue
        if case .constant(let points) = width {
            currentWidth = "\(points) pt"
            input.width = String(points)
        } else {
            currentWidth = "Expression"
        }
        if summary?.layerID == layerID { input.name = summary?.sharedName ?? "" }
    }

    private static func confirmed(_ document: MapDocument, _ layerID: String) -> Set<Int64> {
        let state = document.state
        guard state.selectedFeatureLayerID == layerID, let table = state.tableSummary,
              table.layerID == layerID, table.confirmedIDs == state.selectedFeatureIDs,
              table.revision == state.revision, table.incarnation == document.engine.documentLifecycleControl().incarnationId()
        else { return [] }
        return table.confirmedIDs
    }

    private var changed: Bool {
        let state = document.state
        if retired || generation != state.sourceGeneration { return true }
        if history.isClosed() || history.incarnationId() != document.engine.documentLifecycleControl().incarnationId() { return true }
        if let source {
            guard let live = state.parkedWidth, live.id == source.id, live.unavailable(in: state) == nil,
                  source.input == input else { return true }
        }
        return state.selectedLayerID != layerID || state.isLocked(layerID) || state.revision != revision ||
            (input.scope == .selection && selected != Self.confirmed(document, layerID))
    }

    var preview: StrokeWidthPreview? {
        guard !changed, let result, result.0 == input, error == nil else { return nil }
        return result.1
    }

    var error: String? {
        if changed { return "The map or selection changed. Close this sheet and review the current stroke." }
        if let failure, failure.0 == input { return failure.1 }
        return nil
    }

    func check() async {
        let request = input
        result = nil
        failure = nil
        guard let target = request.target(confirmed: selected) else {
            failure = (request, "Select rows in the attribute table, then reopen Scope Width.")
            return
        }
        guard let points = Double(request.width.trimmingCharacters(in: .whitespacesAndNewlines)), points.isFinite else {
            failure = (request, "Enter a numeric width in points.")
            return
        }
        do {
            try await Task.sleep(for: .milliseconds(160))
            guard request == input, !changed else { return }
            let engine = document.engine
            let response = try await Task.detached(priority: .userInitiated) { [style, layerID, revision, history, rule, pass] in
                guard !history.isClosed(), engine.documentLifecycleControl().incarnationId() == history.incarnationId(),
                      try engine.styleRules(layerId: layerID) == style else { return nil as StrokeWidthPreview? }
                return try engine.planStrokeWidth(layerId: layerID, revision: revision, rule: UInt32(rule),
                                                  pass: UInt32(pass), target: target, width: points)
            }.value
            guard !Task.isCancelled, request == input else { return }
            if let response {
                if let source, response.matched != source.matched || response.total != source.total ||
                    !response.expression.utf8.elementsEqual(source.expression.utf8) {
                    failure = (request, "The features or expression changed. Discard this draft and review a new scope.")
                    return
                }
                result = (request, response)
            } else { failure = (request, "The rule changed. Reopen Scope Width to review it.") }
        } catch {
            guard !Task.isCancelled, request == input else { return }
            failure = (request, tableErrorMessage(error))
        }
    }

    func apply() -> Bool {
        guard let preview, !unchanged, document.engine.documentLifecycleControl().incarnationId() == history.incarnationId() else {
            failure = (input, "Review the current rule and selection again.")
            return false
        }
        let ok = document.performScopedEngineEdit("Change Scoped Stroke Width", expectedHistory: history,
            onError: { self.failure = (self.input, tableErrorMessage($0)) }) { engine, admission in
                try engine.applyStrokeWidthNative(admission: admission, reviewed: preview.reviewed)
            }
        if !ok && failure == nil { failure = (input, "The stroke is unchanged.") }
        if ok, let source, document.state.parkedWidth?.id == source.id { document.state.parkedWidth = nil }
        return ok
    }
}

struct StrokeWidthEditor: View {
    @Bindable var review: StrokeWidthReview
    let close: () -> Void
    @FocusState private var editingWidth: Bool

    /// Suggest a name only when the complete filtered result agrees.
    /// The session still counts exact matches over the whole layer.
    static func sharedName(columns: [ColumnInfo], rows: [AttributeRow], total: Int64, filtered: Bool) -> String? {
        guard filtered, total == rows.count, let first = rows.first,
              let index = columns.firstIndex(where: { $0.name.lowercased() == "name" }),
              first.cells.indices.contains(index), case let .text(name) = first.cells[index], !name.isEmpty,
              rows.allSatisfy({ row in
                  guard row.cells.indices.contains(index), case let .text(value) = row.cells[index] else { return false }
                  return name.utf8.elementsEqual(value.utf8)
              }) else { return nil }
        return name
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            VStack(alignment: .leading, spacing: 3) {
                Text("Stroke width").font(.title2.weight(.semibold))
                Text("\(review.layerName)   ·   Rule \(review.rule + 1)   ·   Pass \(review.pass + 1)   ·   \(review.currentWidth)")
                    .foregroundStyle(.secondary).lineLimit(1).truncationMode(.middle)
            }
            if let source = review.source {
                Label("Parked width · Review with the current ink", systemImage: "arrow.clockwise")
                Text("Exact name · \(source.input.name)").textSelection(.enabled)
            } else {
                Picker("Apply to", selection: $review.input.scope) {
                    Text("Whole Layer").tag(StrokeWidthReview.Scope.layer)
                    Text("By Name").tag(StrokeWidthReview.Scope.name)
                    Text("Selected (\(review.selected.count))").tag(StrokeWidthReview.Scope.selection)
                }.pickerStyle(.segmented).labelsHidden()
            }
            if review.source == nil && review.input.scope == .name {
                HStack {
                    Text("Exact name").frame(width: 78, alignment: .leading)
                    TextField("Exact name", text: $review.input.name).textFieldStyle(.roundedBorder)
                }
            }
            HStack {
                Text("New width").frame(width: 78, alignment: .leading)
                TextField("New width", text: $review.input.width).textFieldStyle(.roundedBorder)
                    .frame(width: 84).focused($editingWidth).disabled(review.source != nil)
                Text("pt").foregroundStyle(.secondary)
                Spacer()
                if let preview = review.preview {
                    Text("\(preview.matched) of \(preview.total) features").fontWeight(.semibold).monospacedDigit()
                }
            }
            GroupBox {
                VStack(alignment: .leading, spacing: 5) {
                    if let error = review.error {
                        Label("Review required", systemImage: "exclamationmark.triangle").fontWeight(.medium)
                        ScrollView { Text(error).textSelection(.enabled).frame(maxWidth: .infinity, alignment: .leading) }
                    } else if let preview = review.preview {
                        Text(preview.key).foregroundStyle(.secondary)
                        ScrollView {
                            Text(preview.expression).font(.system(.callout, design: .monospaced)).textSelection(.enabled)
                                .frame(maxWidth: .infinity, alignment: .leading)
                        }
                    } else {
                        Text("Checking features…").foregroundStyle(.secondary)
                    }
                }.frame(maxWidth: .infinity, minHeight: 72, maxHeight: 86, alignment: .topLeading).padding(4)
            }
            Text("Table filters only change which rows you see. For a custom condition, edit Width in SQL mode in Style.")
                .foregroundStyle(.secondary).font(.callout).fixedSize(horizontal: false, vertical: true)
            HStack {
                Spacer()
                if review.source == nil && review.input.scope == .name {
                    Button("Park Width") { if review.park() { close() } }
                        .disabled(!review.canPark)
                        .help("Keep one named width for a single stroke in this map until you close the document.")
                }
                Button("Cancel", action: close).keyboardShortcut(.cancelAction)
                Button("Apply Width") { if review.apply() { close() } }
                    .keyboardShortcut(.defaultAction).disabled(review.preview == nil || review.unchanged)
            }
        }
        .padding(20).frame(width: 462)
        .onAppear { editingWidth = review.source == nil }
        .task(id: review.input) { await review.check() }
    }
}
