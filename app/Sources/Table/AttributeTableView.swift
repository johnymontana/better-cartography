// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import UniformTypeIdentifiers
import SwiftUI

/// The canvas's collapsible bottom pane. Each selected vector layer owns
/// its paging/filter state for as long as it remains selected.
struct AttributeTableView: View {
    let document: MapDocument
    @Bindable var model: AttributeTableModel
    @State private var calculator: CalculatorRequest?
    @State private var deletingColumn: String?
    @State private var joining: JoinRequest?
    @State private var savedJoin: WorkbookMapping?
    @State private var joinReadError: String?
    @State private var detach: DetachJoin?
    @State private var representation: RepresentationSelection?

    private var layer: LayerSummary? {
        document.state.layers.first { $0.id == document.state.selectedLayerID && $0.kind == "vector" }
    }
    private var locked: Bool { layer.map { document.state.isLocked($0.id) } ?? true }

    private struct DetachJoin: Identifiable {
        let id = UUID()
        let layer: String
        let mapping: WorkbookMapping
        let owner: DocumentLifecycleControl
    }

    private struct JoinSource: Equatable {
        let layer: String?
        let revision: Int
    }

    private struct FeatureSelection: Equatable {
        let layer: String?
        let ids: Set<Int64>
    }

    private var documentSelection: FeatureSelection {
        .init(layer: document.state.selectedFeatureLayerID, ids: document.state.selectedFeatureIDs)
    }

    private var agreesWithDocument: Bool {
        documentSelection.layer == model.layerID && documentSelection.ids == model.selection
            && model.hostSelection == model.selection
    }

    private var summary: DocumentState.TableSummary? {
        guard let id = layer?.id, id == model.layerID else { return nil }
        let filtered = model.appliedFilter != nil
        var result = DocumentState.TableSummary(layerID: id, counts: model.scopeSummary, filtered: filtered,
                                                offPage: model.offPageCount)
        guard !model.isTileLayer, !model.loading, model.error == nil else { return result }
        result.sharedName = StrokeWidthEditor.sharedName(columns: model.columns, rows: model.rows,
                                                         total: model.total, filtered: filtered)
        let revision = document.state.revision
        if !model.selection.isEmpty, agreesWithDocument, model.hasCurrentRows(model.selection, revision: revision) {
            result.confirmedIDs = model.selection
            result.revision = revision
            result.incarnation = document.engine.documentLifecycleControl().incarnationId()
        }
        return result
    }

    var body: some View {
        Group {
            if let layer {
                VStack(spacing: 0) {
                    toolbar(layer: layer)
                    if let scope = model.tileScope {
                        TileTableBanner(scope: scope, newerTiles: model.newerTiles,
                                        offersRefresh: model.offersTileRefresh,
                                        refreshNote: model.refreshNote) { model.refreshTiles() }
                    }
                    filter
                    Divider()
                    table
                    Divider()
                    footer
                }
            } else {
                ContentUnavailableView("Attribute Table", systemImage: "tablecells",
                                       description: Text("Select one vector layer to see its attributes."))
            }
        }
        .onChange(of: layer?.id, initial: true) { _, id in
            model.show(layerID: id)
            if documentSelection.layer == id { followDocumentSelection() }
        }
        .onChange(of: documentSelection) { _, _ in followDocumentSelection() }
        .onChange(of: document.state.refreshGeneration) { _, _ in
            model.refresh(rowPreservingRevision: document.rowPreservingRevision)
        }
        .onChange(of: model.sortOrder) { _, _ in model.reload(keepingSelection: true) }
        .onChange(of: summary, initial: true) { _, value in document.state.tableSummary = value }
        .onChange(of: model.filterText) { _, _ in model.validateFilter() }
        // The engine's host context follows the table's selection (#323).
        .onChange(of: model.selection, initial: true) { _, _ in mirrorSelection() }
        .onChange(of: model.layerID) { _, _ in mirrorSelection() }
        // A tile layer's host selection follows what its reads confirm.
        .onChange(of: model.hostSelection) { _, _ in mirrorSelection() }
        .onDisappear {
            model.cancel()
            document.state.tableSummary = nil
            if document.state.selectedFeatureLayerID == model.layerID,
               document.state.selectedFeatureIDs == model.hostSelection {
                document.state.selectedFeatureLayerID = nil
                document.state.selectedFeatureIDs = []
            }
        }
        .onAppear {
            if model.layerID != nil { model.reload(keepingSelection: true) }
            document.state.tableSummary = summary
            if documentSelection.layer == model.layerID, !documentSelection.ids.isEmpty {
                followDocumentSelection()
            } else { mirrorSelection() }
        }
        .sheet(item: $calculator) { request in
            FieldCalculatorSheet(document: document, layerID: request.layerID, column: request.column)
        }
        .sheet(item: $representation) { target in
            RepresentationGeometrySheet(document: document, selection: target)
        }
        .task(id: JoinSource(layer: layer?.id, revision: document.state.revision)) {
            savedJoin = nil
            joinReadError = nil
            guard let id = layer?.id, !model.isTileLayer else { return }
            let engine = document.engine
            do {
                let mapping = try await Task.detached { try engine.workbookLink(layerId: id) }.value
                if !Task.isCancelled, id == layer?.id { savedJoin = mapping }
            } catch {
                if !Task.isCancelled { joinReadError = tableErrorMessage(error) }
            }
        }
        .sheet(item: $detach) { request in
            VStack(alignment: .leading, spacing: 12) {
                Text("Detach Join").font(.title2.weight(.semibold))
                Text("Stop refreshing from “\(request.mapping.fileName)” and keep the copied values in this map.")
                ScrollView {
                    Text(request.mapping.targets.joined(separator: ", ")).textSelection(.enabled)
                        .frame(maxWidth: .infinity, alignment: .leading)
                }.frame(maxHeight: 84)
                Text("Undo restores the saved mapping.").foregroundStyle(.secondary)
                HStack {
                    Spacer()
                    Button("Cancel") { detach = nil }.keyboardShortcut(.cancelAction)
                    Button("Detach Join") {
                        if document.performScopedEngineEdit("Detach Join", expectedHistory: request.owner, onError: {
                            joinReadError = tableErrorMessage($0)
                        }, { engine, admission in
                            try engine.detachWorkbookNative(admission: admission, saved: request.mapping.saved)
                            return true
                        }) { detach = nil }
                    }.disabled(locked || layer?.id != request.layer)
                }
                if let joinReadError { Text(joinReadError).foregroundStyle(.secondary) }
            }.padding(20).frame(width: 424)
        }
        .sheet(item: $joining) { request in
            JoinTableSheet(document: document, layerID: request.layerID, file: request.file)
        }
        .confirmationDialog("Delete Column “\(deletingColumn ?? "")”?", isPresented: Binding(
            get: { deletingColumn != nil }, set: { if !$0 { deletingColumn = nil } }
        ), titleVisibility: .visible) {
            Button("Delete Column", role: .destructive) {
                guard let layer, let name = deletingColumn else { return }
                document.performEngineEdit("Delete Column “\(name)”", changesSchema: true) {
                    try $0.dropColumn(layerId: layer.id, name: name)
                    return true
                }
                deletingColumn = nil
            }
        } message: {
            Text("Styles using this column may need updating. You can undo this change.")
        }
    }

    /// Why a cached tile layer's table cannot be changed (#273).
    private static let tileReadOnlyHelp =
        "Cached vector tiles are read-only: they are a shared, disposable copy of the tile source. Style SQL reads the same properties."

    /// Join, Add Column, Columns, Recalculate and Delete: off for a locked
    /// layer and for cached vector tiles, which are read-only.
    private let unlockHelp = "Unlock this layer or its parent group in Layers to edit the table."
    private var editsDisabled: Bool { locked || model.isTileLayer }
    private func editHelp(_ action: String) -> String {
        model.isTileLayer ? Self.tileReadOnlyHelp : locked ? unlockHelp : action
    }

    private func toolbar(layer: LayerSummary) -> some View {
        HStack {
            Label(layer.name, systemImage: "tablecells").font(.headline).lineLimit(1)
            if locked {
                Label("Locked", systemImage: "lock.fill").font(.caption)
                    .help(unlockHelp).accessibilityHint(unlockHelp)
            }
            Spacer()
            if !model.isTileLayer {
                Button("Refresh Rows", systemImage: "arrow.clockwise") { model.reload(keepingSelection: true) }
                    .labelStyle(.iconOnly).help("Refresh rows in this layer")
                    .disabled(model.loading || model.hasPendingFilter)
            }
            ViewThatFits(in: .horizontal) {
                HStack { tableActions(layer: layer) }.fixedSize()
                Menu("Table Actions") { tableActions(layer: layer) }
                    .fixedSize()
            }
            .layoutPriority(1)
        }
        .controlSize(.small)
        .padding(.horizontal, 10).padding(.vertical, 6)
    }

    @ViewBuilder
    private func tableActions(layer: LayerSummary) -> some View {
        Button("Join Table…") { chooseJoinFile(layerID: layer.id) }.disabled(editsDisabled)
            .help(editHelp("Copy columns from a table file by a key"))
        Button("Add Column…") { calculator = CalculatorRequest(layerID: layer.id) }
            .disabled(editsDisabled)
            .help(editHelp("Add a column calculated with SQL"))
        // Also accessible from a header's context menu. Keeping this
        // menu makes column operations discoverable to keyboard users.
        Menu("Columns") {
            if let savedJoin {
                Button("Detach Join…") {
                    detach = DetachJoin(layer: layer.id, mapping: savedJoin,
                                        owner: document.engine.documentLifecycleControl())
                }
                Divider()
            } else if let joinReadError {
                Text(joinReadError)
                Divider()
            }
            ForEach(model.columns, id: \.name) { column in
                Menu(column.name) {
                    Button("Recalculate…") {
                        calculator = CalculatorRequest(layerID: layer.id, column: column)
                    }
                    Button("Delete Column…", role: .destructive) { deletingColumn = column.name }
                }
            }
        }
        .disabled(editsDisabled || model.columns.isEmpty)
        .help(editHelp("Recalculate or delete a column"))
        Button("Edit Representation…") {
            guard agreesWithDocument, model.layerID == layer.id, model.hostSelection.count == 1, !model.hasPendingFilter,
                  model.error == nil, let row = model.hostSelection.first,
                  let scope = model.rows.first(where: { $0.id == row })?.readScope else { return }
            representation = RepresentationSelection(layerID: layer.id, layerName: layer.name, rowid: row,
                revision: scope.revision, history: scope.history)
        }
        .disabled(!agreesWithDocument || model.isTileLayer || model.hostSelection.count != 1 || model.offPageCount != 0 ||
                  model.hasPendingFilter || model.error != nil)
        .help("Inspect and edit the source-linked nodes of one selected row")
        Button("Zoom to Selection", systemImage: "arrow.up.left.and.arrow.down.right") {
            zoomToSelection(layerID: layer.id)
        }
        .disabled(CanvasSelection.fromTable(model, state: document.state) == nil ||
                  document.proposalModel.hasComparison || model.hasPendingFilter)
    }

    /// Frame the selected rows, as one Undo step. A tile layer's rows are
    /// framed through their snapshot: only features still current are.
    private func zoomToSelection(layerID: String) {
        guard model.layerID == layerID, !model.hasPendingFilter,
              let owner = document.windowForSheet?.windowController as? MapWindowController,
              owner.allowsViewportCommand, !owner.isLayoutVisible,
              let current = CanvasSelection.fromTable(model, state: document.state) else { return }
        current.zoom(in: document)
    }

    /// Label placement and the native host can choose another feature on
    /// this same layer. Only a read of this table can confer row authority.
    private func followDocumentSelection() {
        guard let id = model.layerID, id == layer?.id else { return }
        let incoming = documentSelection.layer == id ? documentSelection.ids : []
        // A temporarily withdrawn snapshot keeps the local selection until
        // Refresh can verify or explicitly drop those IDs.
        if incoming != model.hostSelection && incoming != model.selection {
            model.selection = incoming
        }
    }

    /// Copies the selected rows into the document state, which pushes them
    /// to the engine as host context. A tile layer's are (layer, fid) pairs
    /// of its current snapshot only.
    private func mirrorSelection() {
        let selection = model.layerID == self.layer?.id ? model.hostSelection : []
        // Do not erase a newer selection arriving while the first page
        // is pending. Reconcile as soon as its read scope is available.
        if !model.isTileLayer, model.loading, selection.isEmpty, !model.selection.isEmpty,
           model.selection == documentSelection.ids, model.layerID == documentSelection.layer { return }
        let layer = selection.isEmpty ? nil : model.layerID
        if document.state.selectedFeatureLayerID != layer { document.state.selectedFeatureLayerID = layer }
        if document.state.selectedFeatureIDs != selection { document.state.selectedFeatureIDs = selection }
    }

    private func chooseJoinFile(layerID: String) {
        guard let window = document.windowForSheet else { return }
        let panel = NSOpenPanel()
        panel.title = "Join Table"
        panel.prompt = "Choose Table"
        panel.allowedContentTypes = ["csv", "tsv", "txt", "parquet", "geoparquet", "gpkg", "dbf", "xlsx"]
            .compactMap { UTType(filenameExtension: $0) }
        panel.allowsMultipleSelection = false
        panel.beginSheetModal(for: window) { response in
            if response == .OK, let file = panel.url { joining = JoinRequest(layerID: layerID, file: file) }
        }
    }

    private var filter: some View {
        VStack(alignment: .leading, spacing: 3) {
            HStack(alignment: .top) {
                Text("Filter").padding(.top, 4)
                SQLTextView(text: $model.filterText, prompt: "SQL condition, then Return to apply",
                            accessibilityName: "Attribute table filter", columns: completionColumns,
                            helpers: [], onCommit: { model.validateFilter(apply: true) },
                            onCancel: { model.filterText = model.appliedFilter ?? "" },
                            commitOnFocusLoss: false)
                if !model.filterText.isEmpty || model.appliedFilter != nil {
                    Button("Clear", systemImage: "xmark.circle") {
                        model.clearFilter()
                    }
                    .labelStyle(.iconOnly).buttonStyle(.borderless).padding(.top, 4)
                }
            }
            if let note = model.selectionNotice {
                Label(note, systemImage: "info.circle").font(.caption).foregroundStyle(.secondary)
            }
            if let error = model.filterError {
                Text(error).font(.caption).foregroundStyle(.red).lineLimit(2).help(error)
                    .textSelection(.enabled).accessibilityLabel("Filter error: \(error)")
            } else if model.hasPendingFilter {
                Text("Press Return to apply the filter.").font(.caption).foregroundStyle(.secondary)
            }
        }
        .padding(.horizontal, 10).padding(.bottom, 6)
    }

    private var completionColumns: [SQLCompletion.Candidate] {
        if let scope = model.tileScope {
            // A tile filter sees fid, z, x, y, source_id and properties.
            return [("fid", "BIGINT"), ("z", "INTEGER"), ("x", "INTEGER"), ("y", "INTEGER"),
                    ("source_id", "UBIGINT")].map { .init(column: $0.0, type: $0.1) }
                + scope.columns.map { .init(jsonProperty: $0.key) }
        }
        return model.schemaColumns.map { .init(column: $0.name, type: $0.dataType) }
    }

    private var table: some View {
        NativeAttributeTable(columns: model.columns, rows: model.rows,
                             selection: $model.selection, sortOrder: $model.sortOrder,
                             locked: editsDisabled, unsortable: model.isTileLayer ? 2 : 0,
                             recalculate: { column in
            if let layer { calculator = CalculatorRequest(layerID: layer.id, column: column) }
        }, delete: { deletingColumn = $0.name }, loadMore: { model.loadNextPage() },
                             canLoadMore: model.hasMore && !model.loading && model.error == nil)
        .overlay {
            if model.rows.isEmpty && !model.loading && model.error == nil {
                Text(model.appliedFilter != nil ? "No rows match this filter."
                     : model.isTileLayer ? "No rows of this layer in its cached tiles." : "This layer has no rows.")
                    .foregroundStyle(.secondary)
            }
        }
    }

    private var footer: some View {
        HStack {
            Text(model.scopeSummary).monospacedDigit().help(model.countText)
                .lineLimit(2).layoutPriority(1)
                .accessibilityLabel("Table scope").accessibilityValue(model.scopeSummary)
            if !model.selection.isEmpty {
                if model.offPageCount > 0 && !model.loading {
                    Text("\(model.offPageCount) outside loaded rows")
                        .foregroundStyle(.secondary).help("A filter changes visible rows only. Clear Selection to remove all selected features.")
                }
                Button("Clear Selection", systemImage: "xmark.circle") { model.selection = [] }
                    .labelStyle(.iconOnly).buttonStyle(.plain).help("Clear selected features, including off-page rows")
            }
            if model.loading { ProgressView().controlSize(.mini) }
            if let error = model.error {
                Text(error).foregroundStyle(.red).lineLimit(1).help(error)
                Button("Retry") { model.retry() }
            }
            Spacer()
            if model.hasMore && !model.loading {
                Button("Load More") { model.loadNextPage() }
            }
        }
        .font(.caption).controlSize(.small)
        .padding(.horizontal, 10).padding(.vertical, 5)
    }
}

private struct CalculatorRequest: Identifiable {
    let id = UUID()
    let layerID: String
    var column: ColumnInfo?
}

private struct JoinRequest: Identifiable {
    let id = UUID()
    let layerID: String
    let file: URL
}
