// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation

/// Capture the source table incarnation before reading any of its row IDs.
struct AttributeReadScope: Sendable {
    let history: DocumentLifecycleControl
    let revision: UInt64
}

struct AttributeRow: Identifiable, Sendable {
    let id: Int64
    let cells: [CellValue]
    private(set) var readScope: AttributeReadScope?

    func rebound(to scope: AttributeReadScope) -> Self {
        var copy = self
        copy.readScope = scope
        return copy
    }

    init(_ row: TablePageRow, readScope: AttributeReadScope? = nil) {
        id = row.featureId
        cells = row.cells
        self.readScope = readScope
    }
}

/// SwiftUI tracks the header's column and direction here; DuckDB orders the
/// entire result before paging, so sorting never means sorting one page.
struct AttributeSort: SortComparator {
    let column: String
    let index: Int
    var order: SortOrder = .forward
    var spec: SortSpec { SortSpec(column: column, descending: order == .reverse) }

    func compare(_ lhs: AttributeRow, _ rhs: AttributeRow) -> ComparisonResult {
        let left = lhs.cells.indices.contains(index) ? lhs.cells[index] : .null
        let right = rhs.cells.indices.contains(index) ? rhs.cells[index] : .null
        // NULLs remain last in either direction, matching the engine.
        if left == .null { return right == .null ? .orderedSame : .orderedDescending }
        if right == .null { return .orderedAscending }
        let result: ComparisonResult
        switch (left, right) {
        case let (.integer(a), .integer(b)):
            result = a == b ? .orderedSame : a < b ? .orderedAscending : .orderedDescending
        case let (.real(a), .real(b)):
            result = a == b ? .orderedSame : a < b ? .orderedAscending : .orderedDescending
        default:
            result = left.tableText.compare(right.tableText)
        }
        guard order == .reverse else { return result }
        return result == .orderedAscending ? .orderedDescending
            : result == .orderedDescending ? .orderedAscending : .orderedSame
    }
}

extension CellValue {
    var tableText: String {
        switch self {
        case .null: "∅"
        case let .boolean(value): value ? "true" : "false"
        case let .integer(value): String(value)
        case let .real(value): String(value)
        case let .text(value), let .other(value): value
        }
    }
    var isNumber: Bool {
        switch self { case .integer, .real: true; default: false }
    }
}
