// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import SwiftUI

/// SwiftUI's Table only accepts a Text header. Attach the native header
/// context menu so a secondary click identifies the intended column.
struct TableHeaderMenu: NSViewRepresentable {
    let columns: [ColumnInfo]
    let locked: Bool
    let recalculate: (ColumnInfo) -> Void
    let delete: (ColumnInfo) -> Void

    func makeCoordinator() -> Coordinator { Coordinator(self) }
    func makeNSView(context: Context) -> Anchor {
        let anchor = Anchor()
        anchor.install = { [weak coordinator = context.coordinator] view in coordinator?.install(in: view) }
        return anchor
    }
    func updateNSView(_ anchor: Anchor, context: Context) {
        context.coordinator.parent = self
        anchor.install?(anchor)
    }

    final class Anchor: NSView {
        var install: ((NSView) -> Void)?
        override func viewDidMoveToWindow() {
            super.viewDidMoveToWindow()
            DispatchQueue.main.async { [weak self] in
                guard let self else { return }
                install?(self)
            }
        }
        override func layout() { super.layout(); install?(self) }
    }

    @MainActor
    final class Coordinator: NSObject, NSMenuDelegate {
        var parent: TableHeaderMenu
        weak var table: NSTableView?
        private let menu = NSMenu()
        init(_ parent: TableHeaderMenu) {
            self.parent = parent
            super.init()
            menu.delegate = self
            menu.autoenablesItems = false
        }
        func install(in anchor: NSView) {
            guard table == nil else { return }
            var ancestor = anchor.superview
            while let view = ancestor {
                if let table = findTable(in: view), let header = table.headerView {
                    self.table = table
                    table.allowsColumnReordering = false
                    header.menu = menu
                    return
                }
                ancestor = view.superview
            }
        }
        private func findTable(in view: NSView) -> NSTableView? {
            if let table = view as? NSTableView, !(table is NSOutlineView) { return table }
            for child in view.subviews {
                if let table = findTable(in: child) { return table }
            }
            return nil
        }
        func menuNeedsUpdate(_ menu: NSMenu) {
            menu.removeAllItems()
            guard let table, let header = table.headerView else { return }
            let point = header.convert(table.window?.mouseLocationOutsideOfEventStream ?? .zero, from: nil)
            let index = header.column(at: point) - 1 // The first column is the feature id.
            guard parent.columns.indices.contains(index) else { return }
            let column = parent.columns[index]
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
            guard let column = column(for: sender) else { return }
            parent.recalculate(column)
        }
        @objc private func deleteColumn(_ sender: NSMenuItem) {
            guard let column = column(for: sender) else { return }
            parent.delete(column)
        }
        private func column(for item: NSMenuItem) -> ColumnInfo? {
            guard !parent.locked, let name = item.representedObject as? String else { return nil }
            return parent.columns.first { $0.name == name }
        }
    }
}
