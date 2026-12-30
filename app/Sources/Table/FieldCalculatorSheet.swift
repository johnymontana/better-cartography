// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import SwiftUI

struct TableOperationScope: View {
    let document: MapDocument
    let layerID: String
    let rows: Int64?

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            let name = document.state.layers.first(where: { $0.id == layerID })?.name ?? "Missing layer"
            HStack {
                Label(name, systemImage: "square.3.layers.3d").lineLimit(1).truncationMode(.middle)
                Spacer()
                if let rows { Text("All \(rows) features").monospacedDigit().fontWeight(.semibold) }
            }
            if let table = document.state.tableSummary, table.layerID == layerID, table.filtered || !table.confirmedIDs.isEmpty {
                Text("Table · \(table.counts)").font(.callout).foregroundStyle(.secondary)
            }
            if document.state.isLocked(layerID) {
                Label("Unlock the layer or its group in Layers to edit attributes.", systemImage: "lock")
            } else {
                Text("Includes rows outside the filter and selection.").font(.callout).foregroundStyle(.secondary)
            }
        }.frame(maxWidth: .infinity, alignment: .leading)
    }
}

@MainActor @Observable
final class CalculationEditor {
    struct Draft: Equatable {
        var name = ""
        var dataType = "Auto"
        var expression = ""

        static func == (a: Self, b: Self) -> Bool {
            a.name.utf8.elementsEqual(b.name.utf8) && a.dataType == b.dataType &&
                a.expression.utf8.elementsEqual(b.expression.utf8)
        }
    }

    let document: MapDocument
    let layerID: String
    let column: ColumnInfo?
    private let revision: UInt64
    private let history: DocumentLifecycleControl
    var draft = Draft() {
        didSet {
            guard oldValue != draft else { return }
            result = nil
            issue = nil
        }
    }
    private(set) var checking = false
    var canReview: Bool {
        current && !checking && !draft.name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty &&
            !draft.expression.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }
    private(set) var schema: LayerSchema?
    private(set) var issue: String?
    private var result: (Draft, CalculationPreview)?

    init(document: MapDocument, layerID: String, column: ColumnInfo?) {
        self.document = document
        self.layerID = layerID
        self.column = column
        revision = document.engine.revision()
        history = document.engine.documentLifecycleControl()
        draft.name = column?.name ?? ""
    }

    var title: String { column == nil ? "Add Column" : "Recalculate Column" }
    var current: Bool {
        let state = document.state
        return state.selectedLayerID == layerID && !state.isLocked(layerID) && state.revision == revision &&
            !history.isClosed() && history.incarnationId() == document.engine.documentLifecycleControl().incarnationId()
    }
    var preview: CalculationPreview? {
        guard current, let result, result.0 == draft else { return nil }
        return result.1
    }

    func load() async {
        let engine = document.engine
        do { schema = try await Task.detached { [layerID] in try engine.describeLayer(layerId: layerID) }.value }
        catch { issue = tableErrorMessage(error) }
    }

    func review() async {
        guard canReview else { return }
        checking = true
        defer { checking = false }
        issue = nil
        result = nil
        let request = draft
        let name = column?.name ?? draft.name.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !name.isEmpty, !draft.expression.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { return }
        let engine = document.engine
        let existing = column != nil
        do {
            try Task.checkCancellation()
            guard current, draft == request else { return }
            let preview = try await Task.detached(priority: .userInitiated) { [layerID, revision] in
                try engine.reviewCalculation(layerId: layerID, revision: revision, name: name, recalculate: existing,
                    dataType: request.dataType == "Auto" ? nil : request.dataType, expression: request.expression)
            }.value
            guard !Task.isCancelled, request == draft else { return }
            result = (request, preview)
        } catch {
            guard !Task.isCancelled, request == draft else { return }
            issue = tableErrorMessage(error)
        }
    }

    func apply() -> Bool {
        guard let preview, preview.failed == 0 else { return false }
        let name = column?.name ?? draft.name.trimmingCharacters(in: .whitespacesAndNewlines)
        return document.performScopedEngineEdit("\(title) “\(name)”", changesSchema: true, expectedHistory: history,
            onError: { self.issue = tableErrorMessage($0); self.result = nil }) { engine, admission in
                try engine.applyCalculationNative(admission: admission, checked: preview.checked)
                return true
            }
    }
}

struct FieldCalculatorSheet: View {
    @State private var editor: CalculationEditor
    @State private var task: Task<Void, Never>?
    @Environment(\.dismiss) private var dismiss
    private let types = ["Auto", "DOUBLE", "BIGINT", "VARCHAR", "BOOLEAN"]
    private let helpers = ["ST_Area", "ST_Length", "ST_Perimeter", "round", "coalesce", "nullif"]

    init(document: MapDocument, layerID: String, column: ColumnInfo?) {
        self.init(editor: CalculationEditor(document: document, layerID: layerID, column: column))
    }

    init(editor: CalculationEditor) {
        _editor = State(initialValue: editor)
    }

    var body: some View {
        @Bindable var editor = editor
        VStack(alignment: .leading, spacing: 12) {
            Text(editor.title).font(.title2.weight(.semibold))
            TableOperationScope(document: editor.document, layerID: editor.layerID, rows: editor.schema?.rowCount)
            Divider()
            HStack {
                Text("Name")
                TextField("Name", text: $editor.draft.name).disabled(editor.column != nil)
                    .accessibilityIdentifier("field-calculator-name")
                if let column = editor.column {
                    LabeledContent("Type", value: column.dataType)
                } else {
                    Picker("Type", selection: $editor.draft.dataType) {
                        ForEach(types, id: \.self) { Text($0) }
                    }.frame(width: 176)
                }
            }
            VStack(alignment: .leading, spacing: 5) {
                Text("SQL expression").fontWeight(.medium)
                SQLTextView(text: $editor.draft.expression, prompt: "POP_EST / ST_Area(geom)",
                            accessibilityName: "Column expression",
                            columns: (editor.schema?.columns ?? []).map { .init(column: $0.name, type: $0.dataType) },
                            helpers: helpers.map { .init(helper: $0) },
                            onCommit: {}, onCancel: {}, commitOnFocusLoss: false)
                Text("Choose VARCHAR for identifiers with leading zeroes.").font(.callout).foregroundStyle(.secondary)
            }
            GroupBox {
                VStack(alignment: .leading, spacing: 4) {
                    if !editor.current {
                        Text("Check the layer, then reopen the calculator to review the current table.")
                    } else if let issue = editor.issue {
                        ScrollView { Text(issue).textSelection(.enabled).frame(maxWidth: .infinity, alignment: .leading) }
                    } else if let tally = editor.preview {
                        Text("\(tally.rows) rows  ·  \(tally.dataType)  ·  \(tally.nulls) NULL  ·  \(tally.failed) conversion failures")
                            .monospacedDigit().fontWeight(.medium)
                        if tally.failed > 0 {
                            Label("Choose a compatible type or correct the expression.", systemImage: "exclamationmark.triangle")
                        }
                    } else if editor.checking {
                        ProgressView("Checking all rows…").controlSize(.small)
                    } else {
                        Text(editor.canReview ? "Review the results before applying." : "Enter a name and expression to review the result.")
                            .foregroundStyle(.secondary)
                    }
                }.frame(maxWidth: .infinity, minHeight: 34, maxHeight: 56, alignment: .leading).padding(4)
            }
            HStack {
                Spacer()
                Button("Cancel", role: .cancel) { dismiss() }.keyboardShortcut(.cancelAction)
                if editor.preview != nil {
                    Button(editor.title) { if editor.apply() { dismiss() } }
                        .keyboardShortcut(.defaultAction).disabled(editor.preview?.failed != 0)
                } else {
                    Button("Review Calculation") { task = Task { await editor.review() } }
                        .keyboardShortcut(.defaultAction).disabled(!editor.canReview)
                }
            }
        }
        .padding(20).frame(width: 500)
        .task { await editor.load() }
        .onDisappear { task?.cancel() }
    }
}
