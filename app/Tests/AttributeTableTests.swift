// Better Cartography — proprietary, see app/LICENSE.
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
}
