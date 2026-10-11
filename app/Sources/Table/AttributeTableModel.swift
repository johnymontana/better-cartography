// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import Observation

/// Engine reads behind the table. The closures keep cancellation and paging
/// testable without starting an engine or opening a document.
struct AttributeTableReader: Sendable {
    var page: @Sendable (String, TableQuery) throws -> TablePage
    var schema: @Sendable (String) throws -> LayerSchema
    var checkFilter: @Sendable (String, String) throws -> String?

    init(engine: Engine) {
        page = { try engine.queryTable(layerId: $0, query: $1) }
        schema = { try engine.describeLayer(layerId: $0) }
        checkFilter = { try engine.checkTableFilter(layerId: $0, filter: $1) }
    }

    init(page: @escaping @Sendable (String, TableQuery) throws -> TablePage,
         schema: @escaping @Sendable (String) throws -> LayerSchema,
         checkFilter: @escaping @Sendable (String, String) throws -> String?) {
        self.page = page
        self.schema = schema
        self.checkFilter = checkFilter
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
    var filterText = ""
    var selection: Set<Int64> = []
    var sortOrder: [AttributeSort] = []

    @ObservationIgnored private let reader: AttributeTableReader
    @ObservationIgnored private var pageTask: Task<Void, Never>?
    @ObservationIgnored private var filterTask: Task<Void, Never>?
    @ObservationIgnored private var generation = 0
    static let pageSize: UInt32 = 200

    init(reader: AttributeTableReader) { self.reader = reader }

    var hasMore: Bool { Int64(rows.count) < total }
    var countText: String {
        appliedFilter == nil ? "\(unfilteredTotal) rows"
            : "\(unfilteredTotal) rows · \(total) match the filter"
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
        reload()
    }

    func reload() {
        pageTask?.cancel()
        generation += 1
        rows = []
        selection = []
        total = 0
        unfilteredTotal = 0
        loading = false
        error = nil
        loadNextPage()
    }

    func loadNextPage() {
        guard let layerID, !loading, rows.isEmpty || hasMore else { return }
        let offset = rows.count
        let generation = generation
        let reader = reader
        let query = TableQuery(offset: UInt64(offset), limit: Self.pageSize,
                               sort: sortOrder.first?.spec, filter: appliedFilter)
        loading = true
        error = nil
        pageTask = Task {
            let worker = Task.detached {
                let schema = offset == 0 ? try reader.schema(layerID) : nil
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
            case let .success((schema, page, sort)):
                if let schema {
                    unfilteredTotal = schema.rowCount
                    schemaColumns = schema.columns
                }
                if sort == nil && !sortOrder.isEmpty { sortOrder = [] }
                columns = page.columns
                total = page.total
                rows.append(contentsOf: page.rows.map(AttributeRow.init))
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
        filterTask = Task {
            if !apply {
                try? await Task.sleep(for: .milliseconds(300))
                guard !Task.isCancelled else { return }
            }
            let worker = Task.detached { () -> String? in
                guard !sql.isEmpty else { return nil }
                do { return try reader.checkFilter(layerID, sql) }
                catch { return tableErrorMessage(error) }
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
