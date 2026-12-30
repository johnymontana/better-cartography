// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import Foundation
import os
import Testing

@MainActor
struct AttributeTableTests {
    nonisolated private static let columns = [ColumnInfo(name: "population", dataType: "BIGINT")]

    nonisolated private static func schema(_ layer: String) -> LayerSchema {
        LayerSchema(table: layer, geometryColumn: "geom", geometryType: nil, crs: "EPSG:4326",
                    rowCount: 401, columns: columns, jsonProperties: [])
    }

    private func settle(_ condition: @MainActor () -> Bool) async throws {
        for _ in 0..<200 {
            if condition() { return }
            try await Task.sleep(for: .milliseconds(10))
        }
        Issue.record("The table operation did not settle")
    }

    @Test func viewportRefreshThenHistorySnapshotKeepTheSelectedFeature() async throws {
        let engine = Engine()
        var reader = AttributeTableReader(engine: engine)
        reader.schema = Self.schema
        reader.page = { _, _ in
            TablePage(columns: Self.columns, rows: [.init(featureId: 7, cells: [.integer(12)])], total: 1)
        }
        let model = AttributeTableModel(reader: reader)
        model.show(layerID: "roads")
        try await settle { !model.loading }
        model.selection = [7]
        try engine.setViewExtent(extent: ViewExtent(minX: -1, minY: -1, maxX: 1, maxY: 1))
        let revision = engine.revision()
        for _ in 0..<2 {
            model.refresh(rowPreservingRevision: revision)
            #expect(model.selection == [7])
            #expect(model.rows.first?.readScope?.revision == revision)
        }
        _ = try engine.setCrs(crs: "EPSG:32612")
        model.refresh(rowPreservingRevision: revision)
        #expect(model.selection.isEmpty)
        try await settle { !model.loading }
    }

    @Test func representationUsesTheRevisionOfTheDisplayedRowUntilTheTableReloads() async throws {
        let engine = Engine()
        var reader = AttributeTableReader(engine: engine)
        reader.schema = Self.schema
        reader.page = { _, _ in
            TablePage(columns: Self.columns, rows: [.init(featureId: 7, cells: [.integer(12)])], total: 1)
        }
        let model = AttributeTableModel(reader: reader)
        let initial = engine.revision()
        model.show(layerID: "roads")
        try await settle { !model.loading }
        let scope = try #require(model.rows.first?.readScope)
        _ = try engine.setCrs(crs: "EPSG:32612")
        #expect(engine.revision() > initial)
        #expect(model.rows.first?.readScope?.revision == initial)
        #expect(scope.history.sharesHistoryWith(other: engine.documentLifecycleControl()))
        model.reload()
        try await settle { !model.loading }
        #expect(model.rows.first?.readScope?.revision == engine.revision())
    }

    @Test func nativeRepresentationUndoAndRedoPreserveTheSourceThroughPackageReopen() throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: directory) }
        let file = directory.appendingPathComponent("road.geojson")
        try Data(#"{"type":"Feature","properties":{"name":"Access road"},"geometry":{"type":"LineString","coordinates":[[1,1],[8,1],[15,1]]}}"#.utf8).write(to: file)
        let document = MapDocument()
        defer { document.close() }
        let engine = document.engine
        let manager = try #require(document.undoManager)
        manager.groupsByEvent = false
        var importedLayerID: String?
        manager.beginUndoGrouping()
        let imported = document.performEngineEdit("Import Access Road", changesSchema: true) { engine in
            importedLayerID = try engine.importVector(path: file.path, name: "Access road").id
            return true
        }
        manager.endUndoGrouping()
        let layerID = try #require(imported ? importedLayerID : nil)
        func inspect(_ engine: Engine) throws -> RepresentationInspection {
            try RepresentationInspection.decode(engine.featureGeometryInspectRow(layerId: layerID, rowid: 0, frameId: nil))
        }
        let initial = try inspect(engine)
        let key = initial.key
        let owner = engine.documentLifecycleControl()
        let edited = try #require(initial.sourcePath.moving(.init(part: 0, ring: 0, node: 1), to: .init(x: 8, y: 5)))
        let request = try initial.editJSON(path: edited)
        var refusal: Error?
        func apply() -> Bool {
            document.performScopedEngineEdit("Edit Representation Geometry", expectedHistory: owner, onError: { refusal = $0 }) { engine, admission in
                try engine.featureGeometryEdit(admission: admission, layerId: layerID, key: key, frameId: nil, editJson: request)
            }
        }
        manager.beginUndoGrouping()
        let applied = apply()
        manager.endUndoGrouping()
        #expect(applied && refusal == nil)
        #expect(manager.undoActionName == "Edit Representation Geometry")
        let replayed = apply()
        #expect(!replayed && refusal != nil)
        #expect(manager.undoActionName == "Edit Representation Geometry")
        manager.undo()
        let undone = try inspect(engine)
        #expect(undone.origin == "source" && undone.representation == nil)
        manager.redo()
        let package = directory.appendingPathComponent("edited.bcarto")
        let type = "com.bettercartography.bcarto.project"
        try document.write(to: package, ofType: type, for: .saveOperation, originalContentsURL: nil)
        let reopened = MapDocument()
        defer { reopened.close() }
        try reopened.read(from: package, ofType: type)
        let saved = try inspect(reopened.engine)
        #expect(saved.origin == "layer" && saved.representation?.path == edited)
        #expect(saved.baseHash == initial.baseHash && saved.sourcePath == initial.sourcePath)
    }

    @Test func sortFilterAndRefreshKeepExactIDsOutsideTheFirstPage() async throws {
        let engine = Engine()
        var reader = AttributeTableReader(engine: engine)
        reader.schema = Self.schema
        reader.checkFilter = { _, _ in nil }
        reader.page = { _, query in
            let total: Int64 = query.filter == nil ? 401 : 2
            let start = Int64(query.offset)
            let end = min(total, start + Int64(query.limit))
            let ids = (start..<end).map { query.sort?.descending == true ? total - 1 - $0 : $0 }
            return TablePage(columns: Self.columns, rows: ids.map { .init(featureId: $0, cells: [.integer($0)]) },
                             total: total)
        }
        let model = AttributeTableModel(reader: reader)
        model.show(layerID: "water")
        try await settle { !model.loading }
        model.selection = [0]
        model.sortOrder = [AttributeSort(column: "population", index: 0, order: .reverse)]
        model.reload(keepingSelection: true)
        try await settle { !model.loading }
        #expect(model.rows.first?.id == 400 && model.offPageCount == 1)
        // Pan before the sort/read worker can publish on the main actor.
        model.reload(keepingSelection: true)
        #expect(model.loading)
        try engine.setViewExtent(extent: ViewExtent(minX: 0, minY: 0, maxX: 7, maxY: 7))
        model.refresh(rowPreservingRevision: engine.revision())
        try await settle { !model.loading }
        #expect(model.selection == [0] && model.offPageCount == 1)
        #expect(model.selectionNotice == nil)
        #expect(model.hostSelection == [0])
        model.filterText = "population < 2"
        model.validateFilter(apply: true)
        try await settle { !model.loading && model.appliedFilter != nil }
        #expect(model.scopeSummary == "1 selected · 2 matching · 401 total")
        #expect(model.rows.last?.id == 0 && model.hostSelection == [0])
        model.clearFilter()
        try await settle { !model.loading }
        #expect(model.hostSelection == [0] && model.offPageCount == 1)
        try engine.setViewExtent(extent: ViewExtent(minX: 1, minY: 1, maxX: 10, maxY: 10))
        model.refresh(rowPreservingRevision: engine.revision())
        #expect(model.hostSelection == [0])
        _ = try engine.setCrs(crs: "EPSG:4326")
        #expect(model.hostSelection.isEmpty)
        model.reload(keepingSelection: true)
        try await settle { !model.loading }
        #expect(model.selection.isEmpty && model.selectionNotice != nil)
        model.selection = [400]
        model.show(layerID: "roads")
        try await settle { !model.loading }
        #expect(model.selection.isEmpty && model.selectionNotice == nil)
    }

    @Test func pagingUsesServerOffsetsAndSortAcrossAllRows() async throws {
        let queries = OSAllocatedUnfairLock(initialState: [TableQuery]())
        let model = AttributeTableModel(reader: AttributeTableReader(page: { _, query in
            queries.withLock { $0.append(query) }
            let end = min(query.offset + UInt64(query.limit), 401)
            let rows = (query.offset..<end).map { TablePageRow(featureId: Int64($0), cells: [.integer(Int64($0))]) }
            return TablePage(columns: Self.columns, rows: rows, total: 401)
        }, schema: Self.schema, checkFilter: { _, _ in nil }))
        model.show(layerID: "countries")
        try await settle { !model.loading }
        #expect(model.rows.count == 200)
        model.loadNextPage()
        model.loadNextPage() // A second visible cell must not duplicate a page.
        try await settle { !model.loading }
        #expect(model.rows.count == 400)
        model.loadNextPage()
        try await settle { !model.loading }
        #expect(model.rows.count == 401)
        #expect(!model.hasMore)
        #expect(queries.withLock { $0.map(\.offset) } == [0, 200, 400])
        model.sortOrder = [AttributeSort(column: "population", index: 0, order: .reverse)]
        model.reload()
        try await settle { !model.loading }
        #expect(queries.withLock { $0.last?.sort } == SortSpec(column: "population", descending: true))
        #expect(queries.withLock { $0.last?.offset } == 0)
    }

    @Test func delayedChangeValidationCannotCancelReturnOnTheSameFilter() async throws {
        let model = AttributeTableModel(reader: AttributeTableReader(page: { _, query in
            TablePage(columns: Self.columns, rows: [], total: query.filter == nil ? 24 : 2)
        }, schema: Self.schema, checkFilter: { _, _ in nil }))
        model.show(layerID: "rivers")
        try await settle { !model.loading }
        model.filterText = "name = 'Snake River'"
        model.validateFilter(apply: true)
        model.validateFilter()
        try await settle { model.appliedFilter != nil && !model.loading }
        #expect(model.total == 2)
        #expect(model.appliedFilter == model.filterText)
    }

    @Test func rejectedFilterKeepsTheAppliedQueryAndClearingRestoresAllRows() async throws {
        let model = AttributeTableModel(reader: AttributeTableReader(page: { _, query in
            TablePage(columns: Self.columns, rows: [], total: query.filter == nil ? 401 : 51)
        }, schema: Self.schema, checkFilter: { _, sql in sql.contains(";") ? "Only one SQL expression is allowed" : nil }))
        model.show(layerID: "countries")
        try await settle { !model.loading }
        model.filterText = "continent = 'Africa'"
        model.validateFilter(apply: true)
        try await settle { model.appliedFilter != nil && !model.loading }
        #expect(model.total == 51)
        #expect(model.countText == "401 rows · 51 match the filter")
        model.filterText = "true; DROP TABLE countries"
        model.validateFilter(apply: true)
        try await settle { model.filterError != nil }
        #expect(model.appliedFilter == "continent = 'Africa'")
        #expect(model.total == 51)
        model.clearFilter()
        try await settle { !model.loading }
        #expect(model.appliedFilter == nil)
        #expect(model.total == 401)
        #expect(model.filterError == nil)
    }

    @Test func latePageCannotReplaceTheNewlySelectedLayer() async throws {
        let started = OSAllocatedUnfairLock(initialState: false)
        let model = AttributeTableModel(reader: AttributeTableReader(page: { layer, _ in
            if layer == "old" {
                started.withLock { $0 = true }
                Thread.sleep(forTimeInterval: 0.1)
            }
            return TablePage(columns: Self.columns,
                             rows: [.init(featureId: layer == "old" ? 1 : 2, cells: [.integer(1)])], total: 1)
        }, schema: Self.schema, checkFilter: { _, _ in nil }))
        model.show(layerID: "old")
        try await settle { started.withLock { $0 } }
        model.selection = [1]
        model.show(layerID: "new")
        try await settle { !model.loading }
        try await Task.sleep(for: .milliseconds(150))
        #expect(model.rows.map(\.id) == [2])
        #expect(model.selection.isEmpty)
        #expect(model.layerID == "new")
    }

    @Test func removingTheSortedColumnFallsBackToTableOrder() async throws {
        let removed = OSAllocatedUnfairLock(initialState: false)
        let lastSort = OSAllocatedUnfairLock(initialState: SortSpec?.none)
        let model = AttributeTableModel(reader: AttributeTableReader(page: { _, query in
            lastSort.withLock { $0 = query.sort }
            return TablePage(columns: [], rows: [], total: 0)
        }, schema: { layer in
            var schema = Self.schema(layer)
            if removed.withLock({ $0 }) { schema.columns = [] }
            return schema
        }, checkFilter: { _, _ in nil }))
        model.show(layerID: "countries")
        try await settle { !model.loading }
        model.sortOrder = [AttributeSort(column: "population", index: 0)]
        model.reload()
        try await settle { !model.loading }
        #expect(lastSort.withLock { $0?.column } == "population")
        removed.withLock { $0 = true }
        model.reload()
        try await settle { !model.loading }
        #expect(lastSort.withLock { $0 } == nil)
        #expect(model.sortOrder.isEmpty)
        #expect(model.error == nil)
    }

    @Test func staleFilterValidationCannotApplyOrReportAnOldError() async throws {
        let started = OSAllocatedUnfairLock(initialState: false)
        let model = AttributeTableModel(reader: AttributeTableReader(page: { _, _ in
            TablePage(columns: Self.columns, rows: [], total: 0)
        }, schema: Self.schema, checkFilter: { _, sql in
            if sql == "old" {
                started.withLock { $0 = true }
                Thread.sleep(forTimeInterval: 0.1)
                return "Old invalid expression"
            }
            return nil
        }))
        model.show(layerID: "countries")
        model.filterText = "old"
        model.validateFilter(apply: true)
        try await settle { started.withLock { $0 } }
        model.filterText = "population > 100"
        model.validateFilter(apply: true)
        try await settle { model.appliedFilter != nil && !model.loading }
        try await Task.sleep(for: .milliseconds(150))
        #expect(model.appliedFilter == "population > 100")
        #expect(model.filterError == nil)
    }

    @Test func sharedEngineErrorMessagePreservesCompleteRecoveryGuidance() {
        let message = """
        Class replacement needs review: manual label override 297 is attached to the old geometry.
        Compare feature keys and geometry signatures before replacing the layer; retain the current edits or create a new layer.
        """
        #expect(tableErrorMessage(EngineError.Failed(message: message)) == message)
        let other = NSError(domain: "ClassGenerationTest", code: 1, userInfo: [
            NSLocalizedDescriptionKey: "The generation could not finish. Try again.",
        ])
        #expect(tableErrorMessage(other) == other.localizedDescription)
    }

    @Test func cellFormattingPreservesIntegersAndSortKeepsNullLast() {
        #expect(CellValue.null.tableText == "∅")
        #expect(CellValue.integer(9_007_199_254_740_993).tableText == "9007199254740993")
        #expect(CellValue.boolean(false).tableText == "false")
        let small = AttributeRow(.init(featureId: 1, cells: [.integer(2)]))
        let big = AttributeRow(.init(featureId: 2, cells: [.integer(10)]))
        let null = AttributeRow(.init(featureId: 3, cells: [.null]))
        let ascending = AttributeSort(column: "population", index: 0)
        let descending = AttributeSort(column: "population", index: 0, order: .reverse)
        #expect(ascending.compare(small, big) == .orderedAscending)
        #expect(descending.compare(small, big) == .orderedDescending)
        #expect(ascending.compare(null, big) == .orderedDescending)
        #expect(descending.compare(null, big) == .orderedDescending)
    }

    // MARK: Vector tile layers (#273)

    nonisolated private static let tileTable = "__carto_tiles_0123abcd"

    nonisolated private static func tileSchema(_ layer: String) -> LayerSchema {
        LayerSchema(table: tileTable, geometryColumn: "geom", geometryType: nil, crs: "EPSG:3857",
                    rowCount: 9, columns: [], jsonProperties: [ColumnInfo(name: "class", dataType: "JSON")])
    }

    nonisolated private static func scope(_ snapshot: String, cached: Int = 3) -> TileTableScopeInfo {
        let json = """
        {"snapshot_id":"\(snapshot)","layer_id":"tiles","layer_name":"Water","scope":"view","zoom":1,
         "tiles":{"in_scope":4,"cached":\(cached),"empty":0,"pinned":0,"missing":\(4 - cached)},"rows":3,
         "source_ids":"recorded","complete":false,
         "coverage_note":"\(cached) of 4 tiles of the view cached at zoom 1. 3 rows are in these cached tiles only, not the whole source.",
         "lifetime_note":"Cached tiles are disposable.","columns":[{"key":"class","types":["VARCHAR"],"present":3}],
         "columns_truncated":false,"read_only":true,"read_only_reason":"Cached vector tiles are read-only.",
         "materialize":{"available":false,"reason":"Copying cached tile features is not available."},
         "available_zooms":[{"zoom":1,"tiles":\(cached)}],"view":null,"view_reason":null}
        """
        do { return try TileTableScopeInfo.decode(json) } catch {
            Issue.record("the scope fixture does not decode: \(error)")
            preconditionFailure("fixture")
        }
    }

    nonisolated private static func tilePage(_ snapshot: String, ids: [Int64], newer: UInt32 = 0,
                                             total: Int64? = nil) -> TileTablePage {
        TileTablePage(snapshotId: snapshot,
                      columns: [TilePropertyColumn(key: "class", types: ["VARCHAR"], present: UInt64(ids.count))],
                      rows: ids.map {
                          TileTableRow(featureId: $0, z: 1, x: 0, y: 0, sourceId: $0 == ids.first ? "7" : nil,
                                       cells: [.text("lake")], propertiesJson: #"{"class":"lake"}"#)
                      },
                      total: total ?? Int64(ids.count), scopeRows: total ?? Int64(ids.count), zoom: 1, snapshotTiles: 3,
                      newerTiles: newer)
    }

    /// A tile layer is browsed through one snapshot, never as an imported
    /// table: its rows carry the Tile and Source ID columns first, the count
    /// is of cached tiles, and the filter is checked on the snapshot.
    @Test func tileLayersBrowseOneSnapshotReadOnly() async throws {
        let snapshots = OSAllocatedUnfairLock(initialState: [String]())
        let filters = OSAllocatedUnfairLock(initialState: [String]())
        let tiles = TileTableReader(scope: { _, zoom in
            #expect(zoom == nil, "the view's tiles first")
            return Self.scope("tts1:a")
        }, page: { _, snapshot, _ in
            snapshots.withLock { $0.append(snapshot) }
            return Self.tilePage(snapshot, ids: [11, 12, 13])
        }, checkFilter: { _, snapshot, sql in
            filters.withLock { $0.append("\(snapshot) \(sql)") }
            return nil
        }, resolve: { _, _, ids in TileSelectionInfo(current: ids, stale: [], action: nil, zoomed: false) })
        let model = AttributeTableModel(reader: AttributeTableReader(page: { _, _ in
            Issue.record("a tile layer was read as an imported table")
            return TablePage(columns: [], rows: [], total: 0)
        }, schema: Self.tileSchema, checkFilter: { _, _ in
            Issue.record("a tile filter was checked as an imported table's")
            return nil
        }, tiles: tiles))
        model.show(layerID: "tiles")
        try await settle { !model.loading && model.tileScope != nil && !model.rows.isEmpty }
        #expect(model.isTileLayer)
        #expect(model.columns.map(\.name) == ["Tile", "Source ID", "class"])
        #expect(model.rows.first?.cells == [.text("1/0/0"), .other("7"), .text("lake")])
        #expect(model.rows.map(\.id) == [11, 12, 13])
        #expect(model.countText == "3 rows in 3 cached tiles at zoom 1")
        model.filterText = "properties->>'class' = 'lake'"
        model.validateFilter(apply: true)
        try await settle { model.appliedFilter != nil && !model.loading }
        #expect(filters.withLock { $0 } == ["tts1:a properties->>'class' = 'lake'"])
        #expect(snapshots.withLock { Set($0) } == ["tts1:a"], "every page reads the one snapshot")
    }

    /// Tiles arriving later never move rows: the page stays and a Refresh
    /// offer appears. Refresh keeps the selected features that are still
    /// the same (current for both snapshots), drops the others and says so;
    /// the host context only ever sees fids of the current rows.
    @Test func refreshKeepsCurrentSelectionAndDropsStaleOnes() async throws {
        let taken = OSAllocatedUnfairLock(initialState: 0)
        let tiles = TileTableReader(scope: { _, _ in
            let n = taken.withLock { $0 += 1; return $0 }
            return Self.scope(n == 1 ? "tts1:old" : "tts1:new", cached: n == 1 ? 3 : 4)
        }, page: { _, snapshot, _ in
            snapshot == "tts1:old" ? Self.tilePage(snapshot, ids: [1, 2, 3], newer: 1)
                : Self.tilePage(snapshot, ids: [1, 2, 4])
        }, checkFilter: { _, _, _ in nil }, resolve: { _, snapshot, ids in
            // As the engine answers: 2 was fetched again (stale for the old
            // snapshot, current for the new one), 3 left the cache, and 99
            // was never a feature.
            let features: Set<Int64> = snapshot == "tts1:old" ? [1, 3] : [1, 2, 4]
            let current = ids.filter { features.contains($0) }
            return TileSelectionInfo(current: current, stale: ids.filter { !current.contains($0) },
                                     action: nil, zoomed: false)
        })
        let model = AttributeTableModel(reader: AttributeTableReader(page: { _, _ in
            TablePage(columns: [], rows: [], total: 0)
        }, schema: Self.tileSchema, checkFilter: { _, _ in nil }, tiles: tiles))
        model.show(layerID: "tiles")
        try await settle { model.tileScope != nil && !model.rows.isEmpty && !model.loading }
        #expect(model.newerTiles == 1)
        model.selection = [1, 2, 3, 99]
        #expect(model.hostSelection == [1, 2, 3], "99 is no row of this snapshot")
        model.refreshTiles()
        try await settle { model.tileScope?.snapshotId == "tts1:new" && !model.rows.isEmpty && !model.loading }
        #expect(model.rows.map(\.id) == [1, 2, 4])
        #expect(model.selection == [1], "2 changed, 3 left the cache, 99 was never a row")
        #expect(model.hostSelection == [1])
        #expect(model.newerTiles == 0)
        #expect(model.refreshNote == "3 selected features were dropped: they changed or left the cache.")
    }

    /// Before any canvas frame asked for the layer, the view snapshot is
    /// refused; the one cached zoom is browsed instead.
    @Test func tileLayersWithoutAViewBrowseTheOnlyCachedZoom() async throws {
        let asked = OSAllocatedUnfairLock(initialState: [UInt8?]())
        let tiles = TileTableReader(scope: { _, zoom in
            asked.withLock { $0.append(zoom) }
            guard let zoom else { throw EngineError.Failed(message: "no canvas frame has asked for this layer") }
            return Self.scope("tts1:z\(zoom)")
        }, page: { _, snapshot, _ in Self.tilePage(snapshot, ids: [5]) },
           checkFilter: { _, _, _ in nil },
           resolve: { _, _, _ in TileSelectionInfo(current: [], stale: [], action: nil, zoomed: false) })
        let model = AttributeTableModel(reader: AttributeTableReader(page: { _, _ in
            TablePage(columns: [], rows: [], total: 0)
        }, schema: Self.tileSchema, checkFilter: { _, _ in nil }, tiles: tiles))
        model.show(layerID: "tiles")
        try await settle { model.tileScope != nil && !model.loading }
        #expect(asked.withLock { $0 } == [nil, 0, 1])
        #expect(model.tileScope?.snapshotId == "tts1:z1")
        #expect(model.error == nil)
    }

    /// A snapshot whose tiles were evicted or fetched again is refused on
    /// every read, with no newer tiles to count: the banner still offers
    /// Refresh, and Retry takes a new snapshot instead of reading the
    /// stale one again.
    @Test func staleSnapshotsRecoverThroughRefresh() async throws {
        let taken = OSAllocatedUnfairLock(initialState: 0)
        let stale = OSAllocatedUnfairLock(initialState: false)
        let tiles = TileTableReader(scope: { _, _ in
            let n = taken.withLock { $0 += 1; return $0 }
            return Self.scope(n == 1 ? "tts1:old" : "tts1:new")
        }, page: { _, snapshot, _ in
            if snapshot == "tts1:old" && stale.withLock({ $0 }) {
                throw EngineError.Failed(message: "tiles of this snapshot were evicted from the cache; "
                    + "describe the table again (Refresh) to browse the cache as it is now")
            }
            return snapshot == "tts1:old" ? Self.tilePage(snapshot, ids: [1, 2, 3])
                : Self.tilePage(snapshot, ids: [4, 5])
        }, checkFilter: { _, _, _ in nil },
           resolve: { _, _, ids in TileSelectionInfo(current: ids, stale: [], action: nil, zoomed: false) })
        let model = AttributeTableModel(reader: AttributeTableReader(page: { _, _ in
            TablePage(columns: [], rows: [], total: 0)
        }, schema: Self.tileSchema, checkFilter: { _, _ in nil }, tiles: tiles))
        model.show(layerID: "tiles")
        try await settle { model.tileScope != nil && !model.rows.isEmpty && !model.loading }
        #expect(!model.offersTileRefresh, "nothing newer and nothing failed")
        // A tile of the snapshot is evicted; the next reload (a pan commit)
        // reads the same snapshot and is refused.
        stale.withLock { $0 = true }
        model.reload()
        try await settle { model.error != nil && !model.loading }
        #expect(model.rows.isEmpty)
        #expect(model.newerTiles == 0)
        #expect(model.offersTileRefresh, "Refresh is offered without newer tiles")
        model.retry()
        try await settle { model.tileScope?.snapshotId == "tts1:new" && !model.rows.isEmpty && !model.loading }
        #expect(taken.withLock { $0 } == 2, "Retry took a new snapshot")
        #expect(model.rows.map(\.id) == [4, 5])
        #expect(model.error == nil)
        #expect(!model.offersTileRefresh)
    }

    @Test func tileRefreshRespectsNewerClearOrReplacement() async throws {
        let sequence = OSAllocatedUnfairLock(initialState: 0)
        let tiles = TileTableReader(scope: { _, _ in
            let next = sequence.withLock { $0 += 1; return $0 }
            return Self.scope("tts1:\(next)")
        }, page: { _, snapshot, _ in Self.tilePage(snapshot, ids: [1, 2]) },
           checkFilter: { _, _, _ in nil },
           resolve: { _, _, ids in TileSelectionInfo(current: ids, stale: [], action: nil, zoomed: false) })
        let model = AttributeTableModel(reader: AttributeTableReader(page: { _, _ in
            TablePage(columns: [], rows: [], total: 0)
        }, schema: Self.tileSchema, checkFilter: { _, _ in nil }, tiles: tiles))
        model.show(layerID: "tiles")
        try await settle { model.tileScope != nil && !model.rows.isEmpty && !model.loading }
        // Both actions are on the main actor before the worker can publish.
        for newer in [Set<Int64>(), [2]] {
            let old = model.tileScope?.snapshotId
            model.selection = [1]
            model.refreshTiles()
            #expect(model.hostSelection.isEmpty)
            model.selection = newer
            try await settle { !model.loading && !model.rows.isEmpty && model.tileScope?.snapshotId != old }
            #expect(model.selection == newer)
            #expect(model.hostSelection == newer)
        }
    }

    /// A selection of more rows than one agent call takes (Select All after
    /// paging past five pages) refreshes in one engine call each way: the
    /// engine resolves any number for the app, so Refresh and Retry never
    /// fail on the selection's size.
    @Test func refreshKeepsASelectionOfMoreThanAThousandRows() async throws {
        let ids = (1...1500).map(Int64.init)
        let taken = OSAllocatedUnfairLock(initialState: 0)
        let resolved = OSAllocatedUnfairLock(initialState: [Int]())
        let tiles = TileTableReader(scope: { _, _ in
            let n = taken.withLock { $0 += 1; return $0 }
            return Self.scope(n == 1 ? "tts1:old" : "tts1:new")
        }, page: { _, snapshot, query in
            let start = Int(query.offset)
            let end = min(start + Int(query.limit), ids.count)
            return Self.tilePage(snapshot, ids: Array(ids[start..<end]),
                                 newer: snapshot == "tts1:old" ? 1 : 0, total: Int64(ids.count))
        }, checkFilter: { _, _, _ in nil }, resolve: { _, _, selected in
            resolved.withLock { $0.append(selected.count) }
            return TileSelectionInfo(current: selected, stale: [], action: nil, zoomed: false)
        })
        let model = AttributeTableModel(reader: AttributeTableReader(page: { _, _ in
            TablePage(columns: [], rows: [], total: 0)
        }, schema: Self.tileSchema, checkFilter: { _, _ in nil }, tiles: tiles))
        model.show(layerID: "tiles")
        try await settle { model.tileScope != nil && !model.rows.isEmpty && !model.loading }
        while model.rows.count < ids.count {
            let before = model.rows.count
            model.loadNextPage()
            try await settle { model.rows.count > before && !model.loading }
        }
        model.selection = Set(ids)
        #expect(model.hostSelection.count == 1500)
        model.refreshTiles()
        try await settle { model.tileScope?.snapshotId == "tts1:new" && !model.rows.isEmpty && !model.loading }
        #expect(model.error == nil)
        #expect(resolved.withLock { $0 } == [1500, 1500])
        #expect(model.selection.count == 1500)
        #expect(model.refreshNote == nil)
        #expect(!model.offersTileRefresh)
    }

    /// A pan commit reloads the table: a tile layer's snapshot and so its
    /// selection stay, and Refresh still keeps the unchanged features. A
    /// read that finds the snapshot stale withdraws the selection from the
    /// host context until a Refresh confirms what is still current.
    @Test func tileSelectionsSurviveReloadsAndLeaveTheHostWhenStale() async throws {
        let taken = OSAllocatedUnfairLock(initialState: 0)
        let stale = OSAllocatedUnfairLock(initialState: false)
        let tiles = TileTableReader(scope: { _, _ in
            let n = taken.withLock { $0 += 1; return $0 }
            return Self.scope(n == 1 ? "tts1:old" : "tts1:new")
        }, page: { _, snapshot, _ in
            if snapshot == "tts1:old" && stale.withLock({ $0 }) {
                throw EngineError.Failed(message: "tiles of this snapshot were evicted from the cache")
            }
            return Self.tilePage(snapshot, ids: snapshot == "tts1:old" ? [1, 2, 3] : [1, 3])
        }, checkFilter: { _, _, _ in nil }, resolve: { _, _, ids in
            // 2 left the cache.
            TileSelectionInfo(current: ids.filter { $0 != 2 }, stale: ids.filter { $0 == 2 },
                              action: nil, zoomed: false)
        })
        let model = AttributeTableModel(reader: AttributeTableReader(page: { _, _ in
            TablePage(columns: [], rows: [], total: 0)
        }, schema: Self.tileSchema, checkFilter: { _, _ in nil }, tiles: tiles))
        model.show(layerID: "tiles")
        try await settle { model.tileScope != nil && !model.rows.isEmpty && !model.loading }
        model.selection = [1, 2]
        model.reload()
        try await settle { !model.rows.isEmpty && !model.loading }
        #expect(model.selection == [1, 2], "the snapshot is unchanged")
        #expect(model.hostSelection == [1, 2])
        stale.withLock { $0 = true }
        model.reload()
        try await settle { model.error != nil && !model.loading }
        #expect(model.selection == [1, 2])
        #expect(model.hostSelection.isEmpty, "no fid of a stale snapshot reaches the host")
        model.retry()
        try await settle { model.tileScope?.snapshotId == "tts1:new" && !model.rows.isEmpty && !model.loading }
        #expect(model.selection == [1])
        #expect(model.hostSelection == [1])
        #expect(model.refreshNote == "1 selected feature was dropped: it changed or left the cache.")
    }
}
