// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import SwiftUI
import Testing

@MainActor
struct NativeAttributeTableTests {
    @Test func wideSchemaUsesCellsAndKeepsColumnsAcrossReloads() {
        let columns = (0..<169).map { ColumnInfo(name: "field_\($0)", dataType: "BIGINT") }
        let rows = (0..<177).map { id in
            AttributeRow(TablePageRow(featureId: Int64(id), cells: (0..<169).map { .integer(Int64($0)) }))
        }
        let view = NativeAttributeTable(columns: columns, rows: rows, selection: .constant([42]),
                                        sortOrder: .constant([]), locked: false,
                                        recalculate: { _ in }, delete: { _ in }, loadMore: {})
        let coordinator = view.makeCoordinator()
        let scroll = coordinator.makeScrollView()
        scroll.frame = NSRect(x: 0, y: 0, width: 800, height: 250)
        let table = coordinator.table
        #expect(table.numberOfRows == 177)
        #expect(table.numberOfColumns == 170)
        #expect(!coordinator.responds(to: NSSelectorFromString("tableView:viewForTableColumn:row:")))
        #expect(table.selectedRowIndexes == IndexSet(integer: 42))
        #expect(coordinator.tableView(table, objectValueFor: table.tableColumns[169], row: 176) as? String == "168")
        let first = table.tableColumns[1]
        first.width = 230
        coordinator.update(view)
        #expect(table.tableColumns[1] === first)
        #expect(table.tableColumns[1].width == 230)
        #expect(table.subviews.count < 20)
        coordinator.detach()
    }

    @Test func swappingTwoRowsChangesOnlyTheSelectedIndex() {
        var selected: Set<Int64> = [207]
        let first = AttributeRow(.init(featureId: 91, cells: [.integer(12)]))
        let second = AttributeRow(.init(featureId: 207, cells: [.integer(8)]))
        func table(_ rows: [AttributeRow]) -> NativeAttributeTable {
            NativeAttributeTable(columns: [.init(name: "Population", dataType: "BIGINT")],
                rows: rows, selection: Binding(get: { selected }, set: { selected = $0 }),
                sortOrder: .constant([]), locked: false, recalculate: { _ in }, delete: { _ in }, loadMore: {})
        }
        let coordinator = table([first, second]).makeCoordinator()
        let scroll = coordinator.makeScrollView()
        #expect(coordinator.table.selectedRow == 1)
        coordinator.update(table([]))
        #expect(selected == [207] && coordinator.table.selectedRow == -1)
        coordinator.update(table([second, first]))
        #expect(selected == [207] && coordinator.table.selectedRow == 0)
        #expect(scroll.documentView === coordinator.table)
        coordinator.detach()
    }

    @Test func nativeSelectionAndHeaderSortingUseFeatureIDsAndEngineColumns() {
        var selected: Set<Int64> = []
        var sorted: [AttributeSort] = []
        let view = NativeAttributeTable(columns: [.init(name: "Population", dataType: "BIGINT")],
            rows: [AttributeRow(.init(featureId: 91, cells: [.integer(12)])),
                   AttributeRow(.init(featureId: 207, cells: [.null]))],
            selection: Binding(get: { selected }, set: { selected = $0 }),
            sortOrder: Binding(get: { sorted }, set: { sorted = $0 }), locked: false,
            recalculate: { _ in }, delete: { _ in }, loadMore: {})
        let coordinator = view.makeCoordinator()
        let scroll = coordinator.makeScrollView()
        let table = coordinator.table
        table.selectRowIndexes(IndexSet(integer: 1), byExtendingSelection: false)
        #expect(selected == [207])
        table.sortDescriptors = [NSSortDescriptor(key: "Population", ascending: false)]
        #expect(sorted == [AttributeSort(column: "Population", index: 0, order: .reverse)])
        #expect(scroll.documentView === table)
        coordinator.detach()
    }
}
