// Better Cartography — proprietary, see app/LICENSE.
import CartoAgent
import CartoEngine
import SwiftUI

struct JoinTableSheet: View {
    @Environment(\.dismiss) private var dismiss
    @State private var model: LocalIntakeModel
    @State private var schema: LayerSchema?
    @State private var saved: WorkbookMapping?
    @State private var read = false
    @State private var copying = false
    private let layerID: String
    private let approval: JoinTableApproval?
    @State private var revision: UInt64

    init(document: MapDocument, layerID: String, file: URL, approval: JoinTableApproval? = nil) {
        self.init(model: LocalIntakeModel(document: document, path: file, joinDestination: layerID),
                  layerID: layerID, approval: approval)
    }

    init(model: LocalIntakeModel, layerID: String, approval: JoinTableApproval? = nil) {
        self.approval = approval
        self.layerID = layerID
        _revision = State(initialValue: model.document.engine.revision())
        _model = State(initialValue: model)
    }

    private var current: Bool {
        let state = model.document.state
        return state.selectedLayerID == layerID && !state.isLocked(layerID) && state.revision == revision &&
            !model.owner.isClosed() && model.owner.incarnationId() == model.document.engine.documentLifecycleControl().incarnationId()
    }

    var body: some View {
        // An assistant review is bound to the inspected key and a temporary
        // CSV snapshot. Never save that path as a refreshable workbook mapping.
        if let approval {
            ReviewedCSVJoinSheet(document: model.document, approval: approval)
        } else if model.isTable && !copying {
            workbook
        } else {
            TableCopySheet(document: model.document, layerID: layerID, file: model.path, owner: model.owner, revision: revision)
        }
    }

    private var workbook: some View {
        @Bindable var model = model
        return VStack(alignment: .leading, spacing: 10) {
            HStack {
                Text("Join Table").font(.title2.weight(.semibold))
                Spacer()
                Button("One-Time Copy…") { copying = true }
                    .disabled(model.request.isLoading || model.joinResult != nil)
                    .help("Copy columns without changing the saved mapping. Uses automatic file type detection.")
            }
            TableOperationScope(document: model.document, layerID: layerID, rows: schema?.rowCount)
            Divider()
            Label(model.path.lastPathComponent, systemImage: "tablecells")
                .fontWeight(.medium).lineLimit(1).truncationMode(.middle).help(model.path.path)
            ScrollView {
                VStack(alignment: .leading, spacing: 10) {
                    if model.joinResult == nil, let report = model.report {
                        Text("Source · \(report.bytes) bytes · \(report.digest.prefix(12))")
                            .font(.callout).foregroundStyle(.secondary).textSelection(.enabled)
                    }
                    if let result = model.joinResult {
                        JoinDiagnostics(review: result.review).textSelection(.enabled)
                        Text("Refresh will use the saved mapping. Detach keeps the joined values.").foregroundStyle(.secondary)
                    } else if let saved {
                        Text("Refresh the mapping from “\(saved.fileName)” using this file.")
                        Text(saved.targets.joined(separator: ", ")).textSelection(.enabled)
                        Text("Choose One-Time Copy for another table. To replace the mapping, use Columns → Detach Join first.").foregroundStyle(.secondary)
                    } else {
                        TableReadControls(model: model)
                        if let report = model.report, let sheet = report.sheet, let schema {
                            Grid(alignment: .leading, verticalSpacing: 7) {
                                GridRow {
                                    Text("Layer key")
                                    Picker("Layer key", selection: $model.join.key) {
                                        Text("Choose…").tag("")
                                        ForEach(schema.columns.filter { $0.name != schema.geometryColumn }, id: \.name) { column in
                                            Text("\(column.name) · \(column.dataType)").tag(column.name)
                                        }
                                    }.labelsHidden()
                                }
                                GridRow {
                                    Text("File key")
                                    Picker("File key", selection: $model.join.otherKey) {
                                        Text("Choose…").tag("")
                                        ForEach(sheet.columns, id: \.name) { Text(verbatim: $0.name).tag($0.name) }
                                    }.labelsHidden()
                                }
                                GridRow {
                                    Text("Prefix")
                                    TextField("Prefix", text: $model.join.prefix)
                                }
                            }
                            ForEach(model.drafts) { draft in
                                IntakeLayerView(layer: draft.layer, draft: draft, mapping: nil, joining: true)
                            }
                            DisclosureGroup("Source samples") { TableSamples(preview: sheet) }
                        }
                    }
                }
                .frame(maxWidth: .infinity, alignment: .leading).padding(4)
                .disabled(model.request.isLoading)
            }
            if let message = model.message {
                ScrollView { Text(message).textSelection(.enabled).frame(maxWidth: .infinity, alignment: .leading) }
                    .frame(maxHeight: 54)
            }
            if !current { Text("The layer changed. Reopen Join Table to review the current data.") }
            HStack {
                if model.request.isLoading {
                    ProgressView().controlSize(.small)
                } else if model.joinResult != nil {
                    Button("Back to Fields") { model.message = nil; model.joinResult = nil }
                } else if saved == nil {
                    Button("Inspect Again") { model.inspect() }
                }
                Spacer()
                Button("Cancel") { model.request.cancel(); dismiss() }.keyboardShortcut(.cancelAction)
                if let result = model.joinResult {
                    Button(result.review.refresh ? "Refresh Join" : "Apply Join") { model.applyJoin() }
                        .disabled(!current || !result.review.diagnostics.allowed || model.request.isLoading)
                        .keyboardShortcut(.defaultAction)
                } else {
                    Button(saved == nil ? "Review Join…" : "Review Refresh…") { model.reviewJoin(refresh: saved != nil) }
                        .disabled(!read || !current || model.request.isLoading ||
                            (saved == nil && (model.report == nil || model.table != model.inspectedForm || model.join.key.isEmpty || model.join.otherKey.isEmpty)))
                        .keyboardShortcut(.defaultAction)
                }
            }
        }
        .padding(20).frame(width: 580, height: 420)
        .task {
            let engine = model.document.engine
            do {
                let (layer, mapping) = try await Task.detached { [layerID] in
                    (try engine.describeLayer(layerId: layerID), try engine.workbookLink(layerId: layerID))
                }.value
                guard !Task.isCancelled else { return }
                schema = layer
                saved = mapping
                read = true
                // Refresh uses the authoritative worksheet, range, delimiter
                // and encoding saved by the session, even for non-UTF8 files.
                guard mapping == nil else { return }
                await model.inspect().value
                if let sheet = model.report?.sheet, model.join.key.isEmpty,
                   let common = layer.columns.first(where: { c in sheet.columns.contains { $0.name == c.name } }) {
                    model.join.key = common.name
                    model.join.otherKey = common.name
                }
            } catch { model.message = tableErrorMessage(error) }
        }
        .onChange(of: model.joined) { _, joined in if joined { dismiss() } }
        .onDisappear { model.request.cancel() }
    }
}

private struct TableCopySheet: View {
    let document: MapDocument
    let layerID: String
    let file: URL
    let owner: DocumentLifecycleControl
    let revision: UInt64
    @Environment(\.dismiss) private var dismiss
    @State private var layerColumns: [ColumnInfo] = []
    @State private var fileColumns: [ColumnInfo] = []
    @State private var layerKey = ""
    @State private var fileKey = ""
    @State private var selectedColumns: Set<String> = []
    @State private var prefix = ""
    @State private var loading = true
    @State private var error: String?
    @State private var preview: TableCopyPreview?
    @State private var rows: Int64?
    @State private var request = MetadataRequest()

    private var current: Bool {
        document.state.selectedLayerID == layerID && !document.state.isLocked(layerID) &&
            document.state.revision == revision && !owner.isClosed() &&
            owner.incarnationId() == document.engine.documentLifecycleControl().incarnationId()
    }

    private var columnsToJoin: [String] {
        fileColumns.map(\.name).filter { $0 != fileKey && selectedColumns.contains($0) }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            Text("Copy Table Columns").font(.title2.weight(.semibold))
            TableOperationScope(document: document, layerID: layerID, rows: rows)
            Label(file.lastPathComponent, systemImage: "tablecells").lineLimit(1).truncationMode(.middle).help(file.path)
            ScrollView {
                VStack(alignment: .leading, spacing: 9) {
                    if let p = preview {
                        Text("\(layerKey) = \(fileKey)   ·   \(p.targets.joined(separator: ", "))").fontWeight(.medium)
                        Text("\(p.matched) matched · \(p.unmatchedLayer) unmatched on layer · \(p.unmatchedFile) unmatched in file")
                        Text("NULL keys · \(p.nullLayer) layer, \(p.nullFile) file")
                        Text("Duplicate groups · \(p.duplicateLayer) layer, \(p.duplicateFile) file")
                        Text("Key conversion failures · \(p.unconvertible)")
                        if p.duplicateFile > 0 || p.unconvertible > 0 {
                            Label("Correct the file or choose a unique, compatible key.", systemImage: "exclamationmark.triangle")
                        }
                        Text("Copies the reviewed snapshot once. Unmatched features receive NULL. Undo removes the new columns.")
                            .foregroundStyle(.secondary)
                    } else if loading {
                        ProgressView("Reading table columns…")
                    } else {
                        Form {
                            Picker("Layer key", selection: $layerKey) {
                                ForEach(layerColumns, id: \.name) { Text("\($0.name) · \($0.dataType)").tag($0.name) }
                            }
                            Picker("File key", selection: $fileKey) {
                                ForEach(fileColumns, id: \.name) { Text("\($0.name) · \($0.dataType)").tag($0.name) }
                            }
                            TextField("Prefix", text: $prefix, prompt: Text("Automatic for colliding names"))
                        }
                        Text("Columns to add").font(.headline)
                        Group {
                            VStack(alignment: .leading, spacing: 6) {
                                ForEach(fileColumns.filter { $0.name != fileKey }, id: \.name) { column in
                                    Toggle("\(column.name) · \(column.dataType)", isOn: Binding(
                                        get: { selectedColumns.contains(column.name) },
                                        set: { if $0 { selectedColumns.insert(column.name) } else { selectedColumns.remove(column.name) } }
                                    ))
                                }
                            }.frame(maxWidth: .infinity, alignment: .leading)
                        }

                        Text("Automatic types can change numeric identifiers. For text IDs, cancel and use the spreadsheet reader when available.")
                            .font(.callout).foregroundStyle(.secondary)
                    }
                }.frame(maxWidth: .infinity, alignment: .leading).disabled(request.isLoading)
            }
            if !current { Text("The layer changed. Review the current table again.") }
            if let error { ScrollView { Text(error).textSelection(.enabled) }.frame(maxHeight: 56) }
            HStack {
                if request.isLoading { ProgressView("Checking all rows…").controlSize(.small) }
                if preview != nil { Button("Back to Fields") { preview = nil; error = nil } }
                Spacer()
                Button("Cancel") { request.cancel(); dismiss() }.keyboardShortcut(.cancelAction)
                if let preview {
                    Button("Copy Columns") { apply(preview) }.keyboardShortcut(.defaultAction)
                        .disabled(!current || preview.duplicateFile != 0 || preview.unconvertible != 0)
                } else {
                    Button("Review Copy…") { review() }.keyboardShortcut(.defaultAction)
                        .disabled(loading || request.isLoading || !current || layerKey.isEmpty || fileKey.isEmpty || columnsToJoin.isEmpty)
                }
            }
        }
        .padding(20).frame(width: 540, height: 420)
        .onDisappear { request.cancel() }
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
                rows = layer.rowCount
                layerColumns = layer.columns.filter { $0.name != layer.geometryColumn }
                fileColumns = columns
                let common = layerColumns.first { column in columns.contains { $0.name.caseInsensitiveCompare(column.name) == .orderedSame } }
                layerKey = common?.name ?? layerColumns.first?.name ?? ""
                fileKey = columns.first { $0.name.caseInsensitiveCompare(layerKey) == .orderedSame }?.name ?? columns.first?.name ?? ""
                selectedColumns = Set(columns.map(\.name))
            case let .failure(failure): error = tableErrorMessage(failure)
            }
        }
    }

    private func review() {
        let engine = document.engine
        let prefix = prefix.trimmingCharacters(in: .whitespacesAndNewlines)
        let key = layerKey, other = fileKey, columns = columnsToJoin
        error = nil
        request.start(prepare: { [layerID, revision, file] in
            try engine.reviewTableCopy(layerId: layerID, revision: revision, path: file.path,
                key: key, otherKey: other, columns: columns, prefix: prefix.isEmpty ? nil : prefix)
        }, apply: { preview = $0 }, failure: { error = tableErrorMessage($0) })
    }

    private func apply(_ report: TableCopyPreview) {
        guard current else { return }
        let done = document.performScopedEngineEdit("Join “\(file.lastPathComponent)”", changesSchema: true,
            expectedHistory: owner, onError: { error = tableErrorMessage($0); preview = nil }) { engine, admission in
                try engine.publishTableCopyNative(admission: admission, prepared: report.prepared)
                return true
            }
        if done { dismiss() }
    }
}

/// This one-time join must go through JoinTableApproval, including the
/// final check of the assistant request, current layer and key representation.
private struct ReviewedCSVJoinSheet: View {
    let document: MapDocument
    let approval: JoinTableApproval
    @Environment(\.dismiss) private var dismiss
    @State private var fileColumns: [ColumnInfo] = []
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
        guard let field = fileColumns.first(where: { $0.name == fileKey }) else { return false }
        return AttributeJoin.compatible(layer: approval.review.type, file: field.dataType, key: fileKey, csv: approval.snapshot.text)
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            Text("Join “\(approval.displayName)”").font(.title2).lineLimit(1).truncationMode(.middle)
            TableOperationScope(document: document, layerID: approval.review.layer, rows: Int64(approval.review.rows))
            if let summary {
                Label("Table joined", systemImage: "checkmark.circle.fill").foregroundStyle(.green)
                Text("\(summary.matched) matched layer rows\n\(summary.unmatchedLayerRows) unmatched layer rows\n\(summary.unmatchedOtherRows) unmatched file rows")
                Text("\(summary.unconvertibleKeys) file keys could not be converted to the layer key’s type.")
                Text("Unmatched layer rows have NULL values. Undo removes the joined columns.")
                    .font(.caption).foregroundStyle(.secondary)
            } else if !approval.current(document) {
                Text("The layer or request changed. Inspect the layer again.")
            } else if loading {
                ProgressView("Reading table columns…")
            } else {
                Form {
                    LabeledContent("Layer key", value: "\(approval.review.key) · \(approval.review.type)")
                    Picker("File key", selection: $fileKey) {
                        Text("Choose a key").tag("")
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
                Text(compatible
                     ? "Each file key must be unique. One row may match several features. Missing matches stay NULL."
                     : "Choose a compatible file key. Keep text identifiers and leading zeros intact. Mixed, rounded or ambiguous values cannot be converted safely.")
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
                        .disabled(loading || fileKey.isEmpty || columnsToJoin.isEmpty || !compatible || !approval.current(document))
                }
            }
        }
        .padding(20).frame(width: 500)
        .task {
            let engine = document.engine
            let snapshot = approval.snapshot
            let worker = Task.detached { try engine.tableColumns(path: snapshot.url.path) }
            let result = await withTaskCancellationHandler { await worker.result } onCancel: { worker.cancel() }
            guard !Task.isCancelled else { return }
            loading = false
            switch result {
            case let .success(columns):
                fileColumns = columns
                fileKey = columns.first { $0.name == approval.review.key }?.name ?? ""
                selectedColumns = Set(columns.map(\.name))
            case let .failure(failure): error = tableErrorMessage(failure)
            }
        }
    }

    private func join() {
        let prefix = prefix.trimmingCharacters(in: .whitespacesAndNewlines)
        error = nil
        summary = approval.apply(document, key: approval.review.key, fileKey: fileKey, columns: columnsToJoin,
                                 prefix: prefix.isEmpty ? nil : prefix) { error = tableErrorMessage($0) }
        if summary == nil && error == nil {
            error = "The selected layer, its keys or this request changed. Inspect the layer again."
        }
    }
}
