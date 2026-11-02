// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import UniformTypeIdentifiers
import SwiftUI

/// The canvas's collapsible bottom pane. Each selected vector layer owns
/// its paging/filter state for as long as it remains selected.
struct AttributeTableView: View {
    let document: MapDocument
    @State private var model: AttributeTableModel
    @State private var calculator: CalculatorRequest?
    @State private var deletingColumn: String?
    @State private var joining: JoinRequest?
    @State private var representation: RepresentationSelection?
    @State private var lookout: RepresentationSelection?

    init(document: MapDocument) {
        self.document = document
        _model = State(initialValue: AttributeTableModel(reader: .init(engine: document.engine)))
    }

    private var layer: LayerSummary? {
        document.state.layers.first { $0.id == document.state.selectedLayerID && $0.kind == "vector" }
    }
    private var locked: Bool { layer.map { document.state.isLocked($0.id) } ?? true }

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
        .onChange(of: layer?.id, initial: true) { _, id in model.show(layerID: id) }
        .onChange(of: document.state.refreshGeneration) { _, _ in model.reload() }
        .onChange(of: model.sortOrder) { _, _ in model.reload() }
        .onChange(of: model.filterText) { _, _ in model.validateFilter() }
        // The engine's host context follows the table's selection (#323).
        .onChange(of: model.selection, initial: true) { _, _ in mirrorSelection() }
        .onChange(of: model.layerID) { _, _ in mirrorSelection() }
        // A tile layer's host selection follows what its reads confirm.
        .onChange(of: model.hostSelection) { _, _ in mirrorSelection() }
        .onDisappear {
            model.cancel()
            document.state.selectedFeatureLayerID = nil
            document.state.selectedFeatureIDs = []
        }
        .onAppear {
            if model.layerID != nil { model.reload() }
            mirrorSelection()
        }
        .sheet(item: $calculator) { request in
            FieldCalculatorSheet(document: document, layerID: request.layerID, column: request.column)
        }
        .sheet(item: $lookout) { selection in
            LookoutDetailSheet(document: document, selection: selection)
        }
        .sheet(item: $representation) { target in
            RepresentationGeometrySheet(document: document, selection: target)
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
    private var editsDisabled: Bool { locked || model.isTileLayer }
    private func editHelp(_ action: String) -> String {
        model.isTileLayer ? Self.tileReadOnlyHelp : locked ? "The layer is locked" : action
    }

    private func toolbar(layer: LayerSummary) -> some View {
        HStack {
            Label(layer.name, systemImage: "tablecells").font(.headline).lineLimit(1)
            if locked { Image(systemName: "lock.fill").help("The layer is locked") }
            Spacer()
            Button("Record Details…") {
                guard model.layerID == layer.id, let rowid = model.hostSelection.first,
                      let scope = model.rows.first(where: { $0.id == rowid })?.readScope else { return }
                lookout = RepresentationSelection(layerID: layer.id, layerName: layer.name, rowid: rowid,
                    revision: scope.revision, history: scope.history)
            }.disabled(model.isTileLayer || model.hostSelection.count != 1)
                .help("Inspect source-attributed lookout evidence for the selected point on an editable geographic layer")
            Button("Join Table…") { chooseJoinFile(layerID: layer.id) }.disabled(editsDisabled)
                .help(editHelp("Copy columns from a table file by a key"))
            Button("Add Column…") { calculator = CalculatorRequest(layerID: layer.id) }
                .disabled(editsDisabled)
                .help(editHelp("Add a column calculated with SQL"))
            // Also accessible from a header's context menu. Keeping this
            // menu makes column operations discoverable to keyboard users.
            Menu("Columns") {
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
                guard model.layerID == layer.id, let row = model.hostSelection.first,
                      let scope = model.rows.first(where: { $0.id == row })?.readScope else { return }
                representation = RepresentationSelection(layerID: layer.id, layerName: layer.name, rowid: row,
                    revision: scope.revision, history: scope.history)
            }
            .disabled(model.isTileLayer || model.hostSelection.count != 1)
            .help("Inspect and edit the source-linked nodes of one selected row")
            Button("Zoom to Selection", systemImage: "arrow.up.left.and.arrow.down.right") {
                zoomToSelection(layerID: layer.id)
            }
            .disabled(model.hostSelection.isEmpty)
        }
        .controlSize(.small)
        .padding(.horizontal, 10).padding(.vertical, 6)
    }

    /// Frame the selected rows, as one Undo step. A tile layer's rows are
    /// framed through their snapshot: only features still current are.
    private func zoomToSelection(layerID: String) {
        if let snapshot = model.tileScope?.snapshotId {
            let ids = model.hostSelection.sorted()
            document.performEngineEdit("Zoom to Selection") {
                try TileSelectionInfo.decode(
                    $0.zoomToTileFeatures(layerId: layerID, snapshotId: snapshot, featureIds: ids)).zoomed
            }
            return
        }
        document.performEngineEdit("Zoom to Selection") {
            try $0.zoomToFeatures(layerId: layerID, featureIds: model.selection.sorted())
        }
    }

    /// Copies the selected rows into the document state, which pushes them
    /// to the engine as host context. A tile layer's are (layer, fid) pairs
    /// of its current snapshot only.
    private func mirrorSelection() {
        let selection = model.layerID == nil ? [] : model.hostSelection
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
            if let error = model.filterError {
                Text(error).font(.caption).foregroundStyle(.red).lineLimit(2).help(error)
                    .textSelection(.enabled).accessibilityLabel("Filter error: \(error)")
            } else if model.filterText.trimmingCharacters(in: .whitespacesAndNewlines) != (model.appliedFilter ?? "") {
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
            Text(model.countText)
            if model.isTileLayer { Text("(not the whole source)").foregroundStyle(.secondary) }
            if !model.selection.isEmpty { Text("· \(model.selection.count) selected") }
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
