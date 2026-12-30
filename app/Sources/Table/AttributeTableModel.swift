// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import Observation

/// Engine reads behind the table. The closures keep cancellation and paging
/// testable without starting an engine or opening a document.
struct AttributeTableReader: Sendable {
    var page: @Sendable (String, TableQuery) throws -> TablePage
    var readScope: (@Sendable () -> AttributeReadScope)?
    var schema: @Sendable (String) throws -> LayerSchema
    var checkFilter: @Sendable (String, String) throws -> String?
    /// A vector tile layer's cached attributes (#273); its table is a shared,
    /// read-only cache, browsed through snapshots.
    var tiles: TileTableReader?

    init(engine: Engine) {
        readScope = { AttributeReadScope(history: engine.documentLifecycleControl(), revision: engine.revision()) }
        page = { try engine.queryTable(layerId: $0, query: $1) }
        schema = { try engine.describeLayer(layerId: $0) }
        checkFilter = { try engine.checkTableFilter(layerId: $0, filter: $1) }
        tiles = TileTableReader(engine: engine)
    }

    init(page: @escaping @Sendable (String, TableQuery) throws -> TablePage,
         schema: @escaping @Sendable (String) throws -> LayerSchema,
         checkFilter: @escaping @Sendable (String, String) throws -> String?,
         tiles: TileTableReader? = nil) {
        self.page = page
        self.schema = schema
        self.checkFilter = checkFilter
        self.tiles = tiles
    }
}

@MainActor
@Observable
final class AttributeTableModel {
    private(set) var layerID: String?
    private(set) var columns: [ColumnInfo] = []
    private(set) var schemaColumns: [ColumnInfo] = []
    private(set) var rows: [AttributeRow] = []
    private(set) var total: Int64 = 0
    private(set) var unfilteredTotal: Int64 = 0
    private(set) var loading = false
    private(set) var error: String?
    private(set) var filterError: String?
    private(set) var appliedFilter: String?
    /// The snapshot a vector tile layer's rows are read from (#273), kept
    /// for as long as the layer is shown: new tiles never reorder its rows.
    /// `nil` for an imported layer.
    private(set) var tileScope: TileTableScopeInfo?
    /// Tiles cached after `tileScope` was taken; Refresh shows them.
    private(set) var newerTiles: UInt32 = 0
    /// What the last Refresh did to the selection.
    private(set) var refreshNote: String?
    var filterText = ""
    var hasPendingFilter: Bool {
        filterText.trimmingCharacters(in: .whitespacesAndNewlines) != (appliedFilter ?? "")
    }
    var selection: Set<Int64> = []
    var sortOrder: [AttributeSort] = []

    @ObservationIgnored private let reader: AttributeTableReader
    @ObservationIgnored private var pageTask: Task<Void, Never>?
    @ObservationIgnored private var filterTask: Task<Void, Never>?
    @ObservationIgnored private var generation = 0
    /// The layer's schema says it is a tile cache; known after its first
    /// describe, so a tile layer never reaches the imported-table reads.
    @ObservationIgnored private var tileLayer = false
    /// Fids of `tileScope` that a read confirmed current: rows of a page
    /// the engine served (it verifies the snapshot around every read) and
    /// the selection a Refresh kept. Reset with the snapshot.
    private var confirmedTileRows: Set<Int64> = []
    /// The last read of `tileScope` succeeded; a refused (stale) read clears
    /// it until a Refresh, so no fid of a stale snapshot reaches the host.
    private var tileSnapshotHolds = false
    static let pageSize: UInt32 = 200

    init(reader: AttributeTableReader) { self.reader = reader }

    /// Whether the shown layer is a vector tile layer, read-only.
    var isTileLayer: Bool { tileScope != nil || tileLayer }
    var hasMore: Bool { Int64(rows.count) < total }
    var countText: String {
        if let scope = tileScope {
            let cached = "\(unfilteredTotal) rows in \(scope.tiles.cached) cached \(scope.tiles.cached == 1 ? "tile" : "tiles") at zoom \(scope.zoom)"
            return appliedFilter == nil ? cached : "\(cached) · \(total) match the filter"
        }
        return appliedFilter == nil ? "\(unfilteredTotal) rows"
            : "\(unfilteredTotal) rows · \(total) match the filter"
    }

    /// Whether the tile banner offers Refresh: newer tiles arrived, or a
    /// read of the snapshot failed. A snapshot whose tiles were evicted or
    /// fetched again is refused on every read, so a new snapshot is the
    /// only way back to rows.
    var offersTileRefresh: Bool { tileScope != nil && (newerTiles > 0 || error != nil) }

    /// The footer's Retry. A tile layer's read failed on its snapshot, which
    /// a stale snapshot does on every read, so it takes a new one (Refresh
    /// keeps the selected features that are unchanged); any other table
    /// reads the failed page again.
    func retry() {
        if tileScope != nil, reader.tiles != nil {
            refreshTiles()
        } else {
            loadNextPage()
        }
    }

    /// The selection the host context may see: for a tile layer only fids
    /// the last read of the snapshot confirmed current, and none once a read
    /// found the snapshot stale.
    var hostSelection: Set<Int64> {
        guard isTileLayer else { return selection }
        guard tileSnapshotHolds else { return [] }
        return selection.intersection(confirmedTileRows)
    }

    func show(layerID: String?) {
        guard self.layerID != layerID else { return }
        cancel()
        self.layerID = layerID
        filterText = ""
        appliedFilter = nil
        filterError = nil
        sortOrder = []
        schemaColumns = []
        columns = []
        tileScope = nil
        tileLayer = false
        confirmedTileRows = []
        tileSnapshotHolds = false
        newerTiles = 0
        refreshNote = nil
        reload()
    }

    /// Read the rows again from the first page. A tile layer keeps its
    /// snapshot, so its selection stays: the same fids are the same
    /// features until a read finds the snapshot stale (a pan commit
    /// reloads, and Refresh then still keeps the unchanged selection).
    func hasCurrentRows(_ ids: Set<Int64>, revision: Int) -> Bool {
        guard let current = reader.readScope?(), !current.history.isClosed(),
              Int(clamping: current.revision) == revision else { return false }
        var pending = ids
        for row in rows where pending.contains(row.id) {
            guard let scope = row.readScope, scope.revision == current.revision,
                  scope.history.incarnationId() == current.history.incarnationId() else { return false }
            pending.remove(row.id)
        }
        return pending.isEmpty
    }

    func refresh(afterViewportRevision revision: UInt64?) {
        guard let revision, !isTileLayer, !loading, !rows.isEmpty, error == nil,
              let scope = reader.readScope?(), scope.revision == revision, !scope.history.isClosed(),
              let first = rows.first?.readScope, !first.history.isClosed(),
              first.history.incarnationId() == scope.history.incarnationId(),
              first.revision <= revision, revision - first.revision <= 1,
              rows.allSatisfy({ $0.readScope?.revision == first.revision }) else {
            reload()
            return
        }
        // Manual edits publish both an immediate refresh and a later
        // reconciled snapshot at the same revision. Both are view-only.
        if first.revision != revision { rows = rows.map { $0.rebound(to: scope) } }
    }

    func reload() {
        pageTask?.cancel()
        generation += 1
        rows = []
        if tileScope == nil { selection = [] }
        total = 0
        unfilteredTotal = 0
        loading = false
        error = nil
        loadNextPage()
    }

    func loadNextPage() {
        guard let layerID, !loading, rows.isEmpty || hasMore else { return }
        if isTileLayer, let tiles = reader.tiles {
            loadTilePage(layerID: layerID, tiles: tiles)
            return
        }
        let offset = rows.count
        let generation = generation
        let reader = reader
        let readScope = reader.readScope?()
        let query = TableQuery(offset: UInt64(offset), limit: Self.pageSize,
                               sort: sortOrder.first?.spec, filter: appliedFilter)
        loading = true
        error = nil
        pageTask = Task {
            let worker = Task.detached { () throws -> (LayerSchema?, TablePage?, SortSpec?) in
                let schema = offset == 0 ? try reader.schema(layerID) : nil
                // A tile cache's rows are never read as an imported table.
                if let schema, isTileCacheTable(schema.table), reader.tiles != nil {
                    return (schema, nil, nil)
                }
                var currentQuery = query
                if let schema, let sort = query.sort, !schema.columns.contains(where: { $0.name == sort.column }) {
                    currentQuery.sort = nil // Undo/drop may have removed the sorted column.
                }
                let page = try reader.page(layerID, currentQuery)
                return (schema, page, currentQuery.sort)
            }
            let result = await withTaskCancellationHandler {
                await worker.result
            } onCancel: {
                worker.cancel()
            }
            guard !Task.isCancelled, generation == self.generation else { return }
            loading = false
            switch result {
            case let .success((schema, nil, _)):
                // A tile layer: browse its cache through a snapshot instead.
                if let schema { schemaColumns = schema.columns }
                tileLayer = true
                loadNextPage()
            case let .success((schema, page?, sort)):
                if let schema {
                    unfilteredTotal = schema.rowCount
                    schemaColumns = schema.columns
                }
                if sort == nil && !sortOrder.isEmpty { sortOrder = [] }
                columns = page.columns
                total = page.total
                rows.append(contentsOf: page.rows.map { AttributeRow($0, readScope: readScope) })
            case let .failure(failure):
                error = tableErrorMessage(failure)
            }
        }
    }

    /// The next page of the tile snapshot, taking the snapshot first (the
    /// view's tiles; the one cached zoom when no canvas frame asked yet).
    private func loadTilePage(layerID: String, tiles: TileTableReader) {
        let offset = rows.count
        let generation = generation
        let existing = tileScope
        let sort = sortOrder.first.flatMap { sort in
            // Tile and Source ID do not sort; a property key does.
            existing?.columns.contains(where: { $0.key == sort.column }) == true ? sort.spec : nil
        }
        let query = TableQuery(offset: UInt64(offset), limit: Self.pageSize, sort: sort, filter: appliedFilter)
        loading = true
        error = nil
        pageTask = Task {
            let worker = Task.detached { () throws -> (TileTableScopeInfo, TileTablePage) in
                let scope = try existing ?? Self.takeSnapshot(layerID: layerID, tiles: tiles)
                return (scope, try tiles.page(layerID, scope.snapshotId, query))
            }
            let result = await withTaskCancellationHandler { await worker.result } onCancel: { worker.cancel() }
            guard !Task.isCancelled, generation == self.generation else { return }
            loading = false
            switch result {
            case let .success((scope, page)):
                tileScope = scope
                tileSnapshotHolds = true
                confirmedTileRows.formUnion(page.rows.map(\.featureId))
                unfilteredTotal = page.scopeRows
                newerTiles = page.newerTiles
                if query.sort == nil && !sortOrder.isEmpty { sortOrder = [] }
                columns = TileTableColumns.leading
                    + page.columns.map { ColumnInfo(name: $0.key, dataType: $0.types.joined(separator: " | ")) }
                total = page.total
                rows.append(contentsOf: page.rows.map(AttributeRow.init(tile:)))
            case let .failure(failure):
                tileSnapshotHolds = false
                error = tableErrorMessage(failure)
            }
        }
    }

    /// A snapshot of the view's tiles, or of the only cached zoom before a
    /// canvas frame has asked for the layer.
    nonisolated private static func takeSnapshot(layerID: String, tiles: TileTableReader) throws -> TileTableScopeInfo {
        do {
            return try tiles.scope(layerID, nil)
        } catch {
            let zooms = (try? tiles.scope(layerID, 0))?.availableZooms ?? []
            guard zooms.count == 1, let only = zooms.first else { throw error }
            return try tiles.scope(layerID, only.zoom)
        }
    }

    /// Browse the cache as it is now: take a new snapshot, keep the selected
    /// features that are still the same features and drop the others,
    /// saying how many went. Rows never change without this.
    func refreshTiles() {
        guard let layerID, let tiles = reader.tiles, let old = tileScope else { return }
        let selected = selection.sorted()
        let generation = generation &+ 1
        self.generation = generation
        pageTask?.cancel()
        loading = true
        error = nil
        let zoom: UInt8? = old.scope == "zoom" ? old.zoom : nil
        pageTask = Task {
            let worker = Task.detached { () throws -> (TileTableScopeInfo, Set<Int64>, Int) in
                let scope = try zoom.map { try tiles.scope(layerID, $0) } ?? Self.takeSnapshot(layerID: layerID, tiles: tiles)
                guard !selected.isEmpty else { return (scope, [], 0) }
                // Current for the old snapshot (unchanged since) and for the
                // new one (still in scope): anything else is dropped.
                let unchanged = Set(try tiles.resolve(layerID, old.snapshotId, selected).current)
                let kept = Set(try tiles.resolve(layerID, scope.snapshotId, selected).current).intersection(unchanged)
                return (scope, kept, selected.count - kept.count)
            }
            let result = await withTaskCancellationHandler { await worker.result } onCancel: { worker.cancel() }
            guard !Task.isCancelled, generation == self.generation else { return }
            loading = false
            switch result {
            case let .success((scope, kept, dropped)):
                tileScope = scope
                confirmedTileRows = kept
                tileSnapshotHolds = true
                rows = []
                total = 0
                newerTiles = 0
                refreshNote = dropped == 0 ? nil
                    : "\(dropped) selected \(dropped == 1 ? "feature was" : "features were") dropped: \(dropped == 1 ? "it" : "they") changed or left the cache."
                loadNextPage()
                selection = kept
            case let .failure(failure):
                error = tableErrorMessage(failure)
            }
        }
    }

    /// Return applies only the text that this check validated. Editing or
    /// switching layers while it runs cancels that application.
    func validateFilter(apply: Bool = false) {
        filterTask?.cancel()
        filterError = nil
        guard let layerID else { return }
        let sql = filterText.trimmingCharacters(in: .whitespacesAndNewlines)
        let reader = reader
        let tileSnapshot = isTileLayer ? tileScope?.snapshotId : nil
        if isTileLayer && tileSnapshot == nil { return }
        filterTask = Task {
            if !apply {
                try? await Task.sleep(for: .milliseconds(300))
                guard !Task.isCancelled else { return }
            }
            let worker = Task.detached { () -> String? in
                guard !sql.isEmpty else { return nil }
                do {
                    if let snapshot = tileSnapshot, let tiles = reader.tiles {
                        return try tiles.checkFilter(layerID, snapshot, sql)
                    }
                    return try reader.checkFilter(layerID, sql)
                } catch { return tableErrorMessage(error) }
            }
            let message = await withTaskCancellationHandler { await worker.value } onCancel: { worker.cancel() }
            guard !Task.isCancelled, self.layerID == layerID else { return }
            filterError = message
            if apply, message == nil {
                appliedFilter = sql.isEmpty ? nil : sql
                reload()
            }
        }
    }

    func clearFilter() {
        filterTask?.cancel()
        filterText = ""
        appliedFilter = nil
        filterError = nil
        reload()
    }

    func cancel() {
        pageTask?.cancel()
        filterTask?.cancel()
        generation += 1
        loading = false
    }
}

nonisolated func tableErrorMessage(_ error: Error) -> String {
    if case let EngineError.Failed(message) = error { return message }
    return error.localizedDescription
}
