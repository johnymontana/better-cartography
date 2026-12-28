// Better Cartography — proprietary, see app/LICENSE.
import CartoAgent
import CartoEngine
import SwiftUI

struct JoinTableSheet: View {
    let document: MapDocument
    let layerID: String
    let file: URL
    var approval: JoinTableApproval? = nil
    @Environment(\.dismiss) private var dismiss
    @State private var layerColumns: [ColumnInfo] = []
    @State private var fileColumns: [ColumnInfo] = []
    @State private var layerKey = ""
    @State private var fileKey = ""
    @State private var selectedColumns: Set<String> = []
    @State private var prefix = ""
    @State private var loading = true
    @State private var error: String?
    @State private var summary: JoinSummary?

    private var columnsToJoin: [String] {
        fileColumns.map(\.name).filter { $0 != fileKey && selectedColumns.contains($0) }
    }

    private var compatible: Bool {
        guard let approval else { return true }
        guard let field = fileColumns.first(where: { $0.name == fileKey }) else { return false }
        return AttributeJoin.compatible(layer: approval.review.type, file: field.dataType, key: fileKey, csv: approval.snapshot.text)
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            Text("Join “\(approval?.displayName ?? file.lastPathComponent)”").font(.title2)
            if let summary {
                Label("Table joined", systemImage: "checkmark.circle.fill").foregroundStyle(.green)
                Text("\(summary.matched) matched layer rows\n\(summary.unmatchedLayerRows) unmatched layer rows\n\(summary.unmatchedOtherRows) unmatched file rows")
                if summary.unconvertibleKeys > 0 || approval != nil {
                    Text("\(summary.unconvertibleKeys) file keys could not be converted to the layer key’s type.")
                        .foregroundStyle(.orange)
                }
                Text("Unmatched layer rows have NULL values. Undo removes the joined columns.")
                    .font(.caption).foregroundStyle(.secondary)
            } else if loading {
                ProgressView("Reading table columns…")
            } else {
                Form {
                    Picker("Layer key", selection: $layerKey) {
                        ForEach(layerColumns, id: \.name) { Text("\($0.name) · \($0.dataType)").tag($0.name) }
                    }
                    .disabled(approval != nil)
                    Picker("File key", selection: $fileKey) {
                        if approval != nil { Text("Choose a key").tag("") }
                        ForEach(fileColumns, id: \.name) { Text("\($0.name) · \($0.dataType)").tag($0.name) }
                    }
                    TextField("Prefix", text: $prefix, prompt: Text("Automatic for colliding names"))
                }
                Text("Columns to add").font(.headline)
                ScrollView {
                    VStack(alignment: .leading, spacing: 6) {
                        ForEach(fileColumns.filter { $0.name != fileKey }, id: \.name) { column in
                            Toggle("\(column.name) · \(column.dataType)", isOn: Binding(
                                get: { selectedColumns.contains(column.name) },
                                set: { if $0 { selectedColumns.insert(column.name) } else { selectedColumns.remove(column.name) } }
                            ))
                        }
                    }.frame(maxWidth: .infinity, alignment: .leading)
                }
                .frame(minHeight: 80, maxHeight: 180)
                Text(approval != nil
                     ? (compatible ? "Each file key must be unique. One row may match several features. Missing matches stay NULL."
                                   : "Choose a compatible file key. Keep text identifiers and leading zeros intact. Mixed, rounded or ambiguous values cannot be converted safely.")
                     : "Choose scalar attributes such as text, numbers or dates. File keys must be unique. Different key types are converted to the layer key’s type; the results report keys that cannot be converted.")
                    .font(.caption).foregroundStyle(.secondary)
            }
            if let error { Text(error).foregroundStyle(.red).textSelection(.enabled) }
            HStack {
                Spacer()
                if summary != nil {
                    Button("Done") { dismiss() }.keyboardShortcut(.defaultAction)
                } else {
                    Button("Cancel", role: .cancel) { dismiss() }.keyboardShortcut(.cancelAction)
                    Button("Join Table") { join() }.keyboardShortcut(.defaultAction)
                        .disabled(loading || layerKey.isEmpty || fileKey.isEmpty || columnsToJoin.isEmpty
                                  || !compatible || document.state.isLocked(layerID))
                }
            }
        }
        .padding(20).frame(width: 500)
        .task {
            let engine = document.engine
            let worker = Task.detached {
                (try engine.describeLayer(layerId: layerID), try engine.tableColumns(path: file.path))
            }
            let result = await withTaskCancellationHandler { await worker.result } onCancel: { worker.cancel() }
            guard !Task.isCancelled else { return }
            loading = false
            switch result {
            case let .success((layer, columns)):
                layerColumns = layer.columns.filter { $0.name != layer.geometryColumn }
                fileColumns = columns
                let common = layerColumns.first { column in columns.contains { $0.name.caseInsensitiveCompare(column.name) == .orderedSame } }
                layerKey = common?.name ?? layerColumns.first?.name ?? ""
                fileKey = columns.first { $0.name.caseInsensitiveCompare(layerKey) == .orderedSame }?.name ?? columns.first?.name ?? ""
                if let approval {
                    layerKey = approval.review.key
                    fileKey = columns.first { $0.name == layerKey }?.name ?? ""
                }
                selectedColumns = Set(columns.map(\.name))
            case let .failure(failure): error = tableErrorMessage(failure)
            }
        }
    }

    private func join() {
        let prefix = prefix.trimmingCharacters(in: .whitespacesAndNewlines)
        if let approval {
            error = nil
            summary = approval.apply(document, key: layerKey, fileKey: fileKey, columns: columnsToJoin,
                                     prefix: prefix.isEmpty ? nil : prefix) { error = tableErrorMessage($0) }
            if summary == nil && error == nil {
                error = "The selected layer, its keys or this request changed. Inspect the layer again."
            }
            return
        }
        document.performEngineEdit("Join “\(file.lastPathComponent)”", changesSchema: true,
                                   onError: { error = tableErrorMessage($0) }) { engine in
            summary = try engine.joinTable(layerId: layerID, path: file.path, key: layerKey, otherKey: fileKey,
                                           columns: columnsToJoin, prefix: prefix.isEmpty ? nil : prefix)
            error = nil
            return true
        }
    }
}
