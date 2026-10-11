// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import SwiftUI

struct FieldCalculatorSheet: View {
    let document: MapDocument
    let layerID: String
    /// An existing column means recalculate; its name and type stay fixed.
    let column: ColumnInfo?
    @Environment(\.dismiss) private var dismiss
    @State private var name = ""
    @State private var dataType = "Auto"
    @State private var expression = ""
    @State private var columns: [ColumnInfo] = []
    @State private var validatedExpression: String?
    @State private var error: String?
    @State private var checking = false

    private let types = ["Auto", "DOUBLE", "BIGINT", "VARCHAR", "BOOLEAN"]
    private let helpers = ["ST_Area", "ST_Length", "ST_Perimeter", "round", "coalesce"]
    private var locked: Bool { document.state.isLocked(layerID) }
    private var title: String { column == nil ? "Add Column" : "Recalculate Column" }

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            Text(title).font(.title2)
            Form {
                TextField("Name", text: $name).disabled(column != nil)
                    .accessibilityIdentifier("field-calculator-name")
                if let column {
                    LabeledContent("Type", value: column.dataType)
                } else {
                    Picker("Type", selection: $dataType) {
                        ForEach(types, id: \.self) { Text($0) }
                    }
                }
            }
            VStack(alignment: .leading, spacing: 5) {
                Text("SQL expression")
                SQLTextView(text: $expression, prompt: "POP_EST / ST_Area(geom)",
                            accessibilityName: "Column expression",
                            columns: columns.map { .init(column: $0.name, type: $0.dataType) },
                            helpers: helpers.map { .init(helper: $0) },
                            onCommit: {}, onCancel: {}, commitOnFocusLoss: false)
                if checking {
                    Text("Checking expression…").foregroundStyle(.secondary)
                } else if let error {
                    Text(error).foregroundStyle(.red).textSelection(.enabled)
                } else if validatedExpression == expression {
                    Label("Valid expression", systemImage: "checkmark.circle.fill").foregroundStyle(.green)
                }
                Text(column == nil && dataType == "Auto"
                     ? "Auto uses the expression’s result type when the column is added."
                     : "Results are converted to \(column?.dataType ?? dataType).")
                    .font(.caption).foregroundStyle(.secondary)
            }
            .font(.callout)
            Text("Calculates every feature in the layer, including rows outside the table filter.")
                .font(.caption).foregroundStyle(.secondary)
            HStack {
                Spacer()
                Button("Cancel", role: .cancel) { dismiss() }.keyboardShortcut(.cancelAction)
                Button(title) { save() }
                    .keyboardShortcut(.defaultAction)
                    .disabled(name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
                              || validatedExpression != expression || expression.isEmpty || locked || checking)
            }
        }
        .padding(20).frame(width: 500)
        .task {
            name = column?.name ?? ""
            let engine = document.engine
            columns = (try? await Task.detached { try engine.describeLayer(layerId: layerID).columns }.value) ?? []
        }
        .task(id: expression) {
            validatedExpression = nil
            error = nil
            guard !expression.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else {
                checking = false
                return
            }
            checking = true
            let sql = expression
            let engine = document.engine
            try? await Task.sleep(for: .milliseconds(300))
            guard !Task.isCancelled else { return }
            let worker = Task.detached { () -> String? in
                do { return try engine.checkColumnExpr(layerId: layerID, expr: sql) }
                catch { return tableErrorMessage(error) }
            }
            let message = await withTaskCancellationHandler { await worker.value } onCancel: { worker.cancel() }
            guard !Task.isCancelled else { return }
            checking = false
            error = message
            if message == nil { validatedExpression = sql }
        }
    }

    private func save() {
        guard !locked, validatedExpression == expression else { return }
        let name = name.trimmingCharacters(in: .whitespacesAndNewlines)
        let action = "\(title) “\(name)”"
        let changed = document.performEngineEdit(action, changesSchema: true, onError: { error = tableErrorMessage($0) }) {
            if column != nil {
                try $0.setColumn(layerId: layerID, name: name, expr: expression)
            } else {
                try $0.addColumn(layerId: layerID, name: name,
                                 dataType: dataType == "Auto" ? nil : dataType, expr: expression)
            }
            return true
        }
        if changed { dismiss() }
    }
}
