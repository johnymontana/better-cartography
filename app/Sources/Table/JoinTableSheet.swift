// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import SwiftUI

struct JoinTableSheet: View {
    let document: MapDocument
    let layerID: String
    let file: URL?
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

    @State private var savedTables: [SavedJoinTable] = []
    @State private var selectedTableID = ""
    @State private var review: TableJoinReview?
    @State private var reviewedJoin: ReviewedAttributeJoin?
    @State private var control: TerrainOperationControl?
    @State private var generation = UUID()
    @State private var history: DocumentLifecycleControl?

    private var savedTable: SavedJoinTable? { savedTables.first { $0.id == selectedTableID } }
    private var sourceName: String { file?.lastPathComponent ?? savedTable?.label ?? "Imported Table" }

    private var columnsToJoin: [String] {
        fileColumns.map(\.name).filter { $0 != fileKey && selectedColumns.contains($0) }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            Text("Join “\(sourceName)”").font(.title2)
            if let summary {
                Label("Table joined", systemImage: "checkmark.circle.fill").foregroundStyle(.green)
                Text("\(summary.matched) matched layer rows\n\(summary.unmatchedLayerRows) unmatched layer rows\n\(summary.unmatchedOtherRows) unmatched file rows")
                if summary.unconvertibleKeys > 0 {
                    Text("\(summary.unconvertibleKeys) file keys could not be converted to the layer key’s type.")
                        .foregroundStyle(.orange)
                }
                Text("Unmatched layer rows have NULL values. Undo removes the joined columns.")
                    .font(.caption).foregroundStyle(.secondary)
            } else if loading {
                ProgressView("Reading table columns…")
            } else {
                Form {
                    if file == nil {
                        if savedTables.isEmpty {
                            Text("Add an attribute table using Import Local Data, then choose it here.")
                        } else {
                            Picker("Imported table", selection: $selectedTableID) {
                                ForEach(savedTables) { Text($0.label).tag($0.id) }
                            }
                        }
                    }
                    Picker("Layer key", selection: $layerKey) {
                        ForEach(layerColumns, id: \.name) { Text("\($0.name) · \($0.dataType)").tag($0.name) }
                    }
                    Picker("Source key", selection: $fileKey) {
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
                if let review {
                    let audit = review.audit
                    GroupBox("Match review") {
                        VStack(alignment: .leading, spacing: 4) {
                            Text("\(audit.matched_layer_rows) matched · \(audit.unmatched_layer_rows) unmatched layer rows · \(audit.unmatched_source_rows) unmatched source rows")
                            Text("\(audit.cardinality.replacingOccurrences(of: "_", with: " ")) · duplicate keys: \(audit.duplicate_layer_keys) layer, \(audit.duplicate_source_keys) source")
                            Text("Null keys: \(audit.null_layer_keys) layer, \(audit.null_source_keys) source · \(audit.unconvertible_source_keys) unconvertible")
                            if !audit.duplicate_source_examples.isEmpty {
                                Text("Conflicting source keys: " + audit.duplicate_source_examples.joined(separator: ", "))
                                    .foregroundStyle(.orange)
                            }
                            Text("Fields to add: " + review.columns.compactMap { $0.count == 3 ? "\($0[0]) → \($0[1]) (\($0[2]))" : nil }.joined(separator: ", "))
                        }.frame(maxWidth: .infinity, alignment: .leading).textSelection(.enabled)
                    }.font(.caption)
                }
            }
            if let error { Text(error).foregroundStyle(.red).textSelection(.enabled) }
            HStack {
                Spacer()
                if summary != nil {
                    Button("Done") { dismiss() }.keyboardShortcut(.defaultAction)
                } else {
                    Button("Cancel", role: .cancel) { dismiss() }.keyboardShortcut(.cancelAction)
                    if control != nil {
                        Button("Stop Preview") { invalidate() }
                    } else {
                        Button("Preview Matches") { preview() }
                            .disabled(loading || layerKey.isEmpty || fileKey.isEmpty || columnsToJoin.isEmpty)
                    }
                    Button("Join Table") { join() }.keyboardShortcut(.defaultAction)
                        .disabled(review == nil || review?.audit.duplicate_source_keys != 0 || document.state.isLocked(layerID))
                }
            }
        }
        .padding(20).frame(width: 540)
        .onChange(of: selectedTableID) { configureColumns(savedTable?.columns ?? []) }
        .onChange(of: layerKey) { invalidate() }
        .onChange(of: fileKey) { invalidate() }
        .onChange(of: prefix) { invalidate() }
        .onChange(of: selectedColumns) { invalidate() }
        .onChange(of: document.state.revision) { invalidate() }
        .onDisappear { invalidate() }
        .task {
            let engine = document.engine
            history = engine.documentLifecycleControl()
            do {
                let (layer, columns, records) = try await Task.detached {
                    (try engine.describeLayer(layerId: layerID), try file.map { try engine.tableColumns(path: $0.path) },
                     file == nil ? try engine.localIntakeRecords() : "[]")
                }.value
                guard !Task.isCancelled else { return }
                layerColumns = layer.columns.filter { $0.name != layer.geometryColumn }
                savedTables = try SavedJoinTable.decode(records)
                selectedTableID = savedTables.first?.id ?? ""
                configureColumns(columns ?? savedTable?.columns ?? [])
            } catch { self.error = tableErrorMessage(error) }
            loading = false
        }
    }

    private func configureColumns(_ columns: [ColumnInfo]) {
        invalidate()
        fileColumns = columns
        let common = layerColumns.first { column in columns.contains { $0.name.caseInsensitiveCompare(column.name) == .orderedSame } }
        layerKey = common?.name ?? layerColumns.first?.name ?? ""
        fileKey = columns.first { $0.name.caseInsensitiveCompare(layerKey) == .orderedSame }?.name ?? columns.first?.name ?? ""
        selectedColumns = Set(columns.map(\.name))
    }

    private func invalidate() {
        generation = UUID()
        control?.cancel()
        control = nil
        review = nil
        reviewedJoin = nil
    }

    private func preview() {
        invalidate()
        error = nil
        let current = generation
        let engine = document.engine
        do {
            let source: [String: Any]
            if let file { source = ["kind": "file", "path": file.path] }
            else if let table = savedTable { source = ["kind": "intake", "intake_id": table.intakeID, "output": table.output] }
            else { throw IntakeUIError("Choose an imported table.") }
            var request: [String: Any] = ["revision": engine.revision(), "layer": layerID, "source": source,
                                          "key": layerKey, "other_key": fileKey, "columns": columnsToJoin]
            let trimmed = prefix.trimmingCharacters(in: .whitespacesAndNewlines)
            if !trimmed.isEmpty { request["prefix"] = trimmed }
            let json = String(decoding: try JSONSerialization.data(withJSONObject: request), as: UTF8.self)
            let cancellation = try TerrainOperationControl()
            control = cancellation
            Task {
                do {
                    let reviewed = try await Task.detached {
                        try engine.reviewAttributeJoin(requestJson: json, control: cancellation)
                    }.value
                    guard current == generation else { return }
                    review = try JSONDecoder().decode(TableJoinReview.self, from: Data(reviewed.reportJson().utf8))
                    reviewedJoin = reviewed
                } catch {
                    guard current == generation else { return }
                    self.error = tableErrorMessage(error)
                }
                control = nil
            }
        } catch { self.error = tableErrorMessage(error) }
    }

    private func join() {
        guard let review, let reviewedJoin else { return }
        document.performScopedEngineEdit("Join “\(sourceName)”", changesSchema: true, expectedHistory: history,
                                         onError: { self.error = tableErrorMessage($0) }) { engine, admission in
            summary = try engine.joinReviewedNative(admission: admission, reviewed: reviewedJoin, digest: review.preview_digest)
            error = nil
            return true
        }
        invalidate()
    }
}
