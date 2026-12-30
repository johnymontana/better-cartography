// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import SwiftUI

/// Cell-based AppKit tables draw only visible cells. In particular, a wide
/// schema must never create one SwiftUI hosting view per attribute and row.
struct NativeAttributeTable: NSViewRepresentable {
    let columns: [ColumnInfo]
    let rows: [AttributeRow]
    @Binding var selection: Set<Int64>
    @Binding var sortOrder: [AttributeSort]
    let locked: Bool
    /// Leading columns that do not sort (a tile layer's Tile and Source ID).
    var unsortable = 0
    let recalculate: (ColumnInfo) -> Void
    let delete: (ColumnInfo) -> Void
    let loadMore: () -> Void
    var canLoadMore = false

    func makeCoordinator() -> Coordinator { Coordinator(self) }
    func makeNSView(context: Context) -> NSScrollView {
        context.coordinator.makeScrollView()
    }
    func updateNSView(_ view: NSScrollView, context: Context) {
        context.coordinator.update(self)
    }
    static func dismantleNSView(_ view: NSScrollView, coordinator: Coordinator) {
        coordinator.detach()
    }

    @MainActor
    final class Coordinator: NSObject, NSTableViewDataSource, NSTableViewDelegate, NSMenuDelegate {
        private var parent: NativeAttributeTable
        let table = NSTableView()
        private var schema: [ColumnInfo] = []
        private var rowIDs: [Int64] = []
        private var updating = false
        private var pageRequestQueued = false
        private let menu = NSMenu()

        init(_ parent: NativeAttributeTable) {
            self.parent = parent
            super.init()
            table.dataSource = self
            table.delegate = self
            table.allowsMultipleSelection = true
            table.allowsColumnReordering = false
            table.usesAlternatingRowBackgroundColors = true
            table.columnAutoresizingStyle = .noColumnAutoresizing
            table.rowHeight = 22
            table.setAccessibilityLabel("Attributes")
            menu.delegate = self
            menu.autoenablesItems = false
            table.headerView?.menu = menu
        }

        func makeScrollView() -> NSScrollView {
            let scroll = NSScrollView()
            scroll.hasHorizontalScroller = true
            scroll.hasVerticalScroller = true
            scroll.autohidesScrollers = true
            scroll.documentView = table
            scroll.contentView.postsBoundsChangedNotifications = true
            NotificationCenter.default.addObserver(self, selector: #selector(scrolled(_:)),
                name: NSView.boundsDidChangeNotification, object: scroll.contentView)
            update(parent)
            return scroll
        }

        func detach() {
            NotificationCenter.default.removeObserver(self)
            table.dataSource = nil
            table.delegate = nil
        }

        func update(_ parent: NativeAttributeTable) {
            self.parent = parent
            updating = true
            defer { updating = false }
            if schema != parent.columns || table.tableColumns.isEmpty {
                schema = parent.columns
                for column in table.tableColumns { table.removeTableColumn(column) }
                addColumn(id: "feature", title: "Feature ID", width: 90)
                for (index, column) in schema.enumerated() {
                    let native = addColumn(id: "attribute:\(index)", title: column.name, width: 150)
                    if index >= parent.unsortable {
                        native.sortDescriptorPrototype = NSSortDescriptor(key: column.name, ascending: true)
                    }
                    native.headerToolTip = "\(column.name) · \(column.dataType)"
                }
            }
            let ids = parent.rows.map(\.id)
            let replaced = rowIDs.isEmpty || !ids.starts(with: rowIDs)
            let orderChanged = rowIDs != ids
            if orderChanged {
                rowIDs = ids
                table.reloadData()
            } else {
                // Values can change after a calculation even when ids are stable.
                table.setNeedsDisplay(table.visibleRect)
            }
            let descriptors = parent.sortOrder.map { NSSortDescriptor(key: $0.column, ascending: $0.order == .forward) }
            if table.sortDescriptors != descriptors { table.sortDescriptors = descriptors }
            let selected = IndexSet(parent.rows.indices.filter { parent.selection.contains(parent.rows[$0].id) })
            if table.selectedRowIndexes != selected { table.selectRowIndexes(selected, byExtendingSelection: false) }
            if replaced, let row = selected.first, !ids.isEmpty, parent.selection.count == 1 {
                table.scrollRowToVisible(row)
            }
        }

        @discardableResult
        private func addColumn(id: String, title: String, width: CGFloat) -> NSTableColumn {
            let column = NSTableColumn(identifier: NSUserInterfaceItemIdentifier(id))
            column.title = title
            column.width = width
            column.minWidth = 70
            column.isEditable = false
            let cell = NSTextFieldCell(textCell: "")
            cell.font = .systemFont(ofSize: NSFont.smallSystemFontSize)
            cell.lineBreakMode = .byTruncatingTail
            column.dataCell = cell
            table.addTableColumn(column)
            return column
        }

        func numberOfRows(in tableView: NSTableView) -> Int { parent.rows.count }

        func tableView(_ tableView: NSTableView, objectValueFor column: NSTableColumn?, row: Int) -> Any? {
            value(column, row: row).tableText
        }

        func tableView(_ tableView: NSTableView, willDisplay cell: Any, for column: NSTableColumn?, row: Int) {
            guard let cell = cell as? NSTextFieldCell else { return }
            let value = value(column, row: row)
            cell.alignment = value.isNumber ? .right : .left
            cell.textColor = value == .null ? .secondaryLabelColor : .labelColor
            if row >= parent.rows.count - 20 { requestNextPage() }
        }

        private func value(_ column: NSTableColumn?, row: Int) -> CellValue {
            guard parent.rows.indices.contains(row), let column else { return .null }
            if column.identifier.rawValue == "feature" { return .integer(parent.rows[row].id) }
            guard let index = Int(column.identifier.rawValue.dropFirst("attribute:".count)),
                  parent.rows[row].cells.indices.contains(index) else { return .null }
            return parent.rows[row].cells[index]
        }

        func tableViewSelectionDidChange(_ notification: Notification) {
            guard !updating else { return }
            parent.selection = Set(table.selectedRowIndexes.compactMap { index in
                parent.rows.indices.contains(index) ? parent.rows[index].id : nil
            })
        }

        func tableView(_ tableView: NSTableView, sortDescriptorsDidChange oldDescriptors: [NSSortDescriptor]) {
            guard !updating else { return }
            parent.sortOrder = table.sortDescriptors.compactMap { descriptor in
                guard let key = descriptor.key, let index = schema.firstIndex(where: { $0.name == key }) else { return nil }
                return AttributeSort(column: key, index: index, order: descriptor.ascending ? .forward : .reverse)
            }
        }

        @objc private func scrolled(_ notification: Notification) {
            let visible = table.rows(in: table.visibleRect)
            if visible.location != NSNotFound, NSMaxRange(visible) >= parent.rows.count - 20 { requestNextPage() }
        }

        private func requestNextPage() {
            guard !pageRequestQueued, parent.canLoadMore, !parent.rows.isEmpty else { return }
            pageRequestQueued = true
            DispatchQueue.main.async { [weak self] in
                guard let self else { return }
                pageRequestQueued = false
                parent.loadMore()
            }
        }

        func menuNeedsUpdate(_ menu: NSMenu) {
            menu.removeAllItems()
            guard let header = table.headerView else { return }
            let point = header.convert(table.window?.mouseLocationOutsideOfEventStream ?? .zero, from: nil)
            let index = header.column(at: point) - 1
            guard schema.indices.contains(index) else { return }
            let column = schema[index]
            let title = NSMenuItem(title: "\(column.name) · \(column.dataType)", action: nil, keyEquivalent: "")
            title.isEnabled = false
            menu.addItem(title)
            for (title, action) in [("Recalculate…", #selector(recalculateColumn(_:))),
                                    ("Delete Column…", #selector(deleteColumn(_:)))] {
                let item = NSMenuItem(title: title, action: action, keyEquivalent: "")
                item.target = self
                item.representedObject = column.name
                item.isEnabled = !parent.locked
                menu.addItem(item)
            }
        }
        @objc private func recalculateColumn(_ sender: NSMenuItem) {
            if let column = column(for: sender) { parent.recalculate(column) }
        }
        @objc private func deleteColumn(_ sender: NSMenuItem) {
            if let column = column(for: sender) { parent.delete(column) }
        }
        private func column(for item: NSMenuItem) -> ColumnInfo? {
            guard !parent.locked, let name = item.representedObject as? String else { return nil }
            return schema.first { $0.name == name }
        }
    }
}
