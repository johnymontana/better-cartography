// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import XCTest
@testable import BetterCartography

extension StudioSmokeTests {
    @MainActor
    func testStudioTableScope() async throws {
        let sample = try await StudioSample.open()
        let document = sample.document
        defer { document.close() }
        let canvas = try XCTUnwrap(sample.controller.canvas)
        let model = try XCTUnwrap(canvas.table)
        func wait(_ message: String, _ ready: () -> Bool) async throws {
            let deadline = ContinuousClock.now.advanced(by: .seconds(90))
            while !ready() {
                guard ContinuousClock.now < deadline else {
                    XCTFail("\(message) · \(model.scopeSummary) · \(model.error ?? model.filterError ?? "")")
                    throw StudioSample.Failure.terrainDidNotSettle
                }
                try await sample.settle()
            }
        }
        try await sample.resize(1360, 840)
        sample.controller.toggleAttributeTable(nil)
        try await wait("Rivers table") { !model.loading && model.total == 24 }
        func nativeTable(_ view: NSView) -> NSTableView? {
            if let table = view as? NSTableView, table.accessibilityLabel() == "Attributes" { return table }
            for child in view.subviews {
                if let match = nativeTable(child) { return match }
            }
            return nil
        }
        let table = try XCTUnwrap(nativeTable(try XCTUnwrap(sample.window.contentView)))
        let start = document.engine.revision()
        model.filterText = "name = 'Snake River'"
        try await sample.settle()
        model.validateFilter(apply: true)
        try await wait("Snake River filter") { !model.loading && model.total == 2 && table.numberOfRows == 2 }
        let chosen = try XCTUnwrap(model.rows.last?.id)
        let reference = HostContextPayload.FeatureRef(layerID: sample.rivers, featureID: chosen)
        func check() {
            XCTAssertEqual(model.selection, [chosen])
            XCTAssertEqual(model.hostSelection, [chosen])
            XCTAssertEqual(document.state.selectedFeatureIDs, [chosen])
            XCTAssertEqual(HostContextSync.payload(state: document.state, engine: document.engine).selectedFeatureIDs, [reference])
            XCTAssertEqual(document.state.tableSummary?.counts, model.scopeSummary)
            XCTAssertEqual(table.selectedRow, model.rows.firstIndex(where: { $0.id == chosen }))
        }
        table.selectRowIndexes(IndexSet(integer: 1), byExtendingSelection: false)
        try await wait("Initial map focus") { canvas.canZoomToSelection }
        let column = try XCTUnwrap(model.columns.first { $0.name.lowercased() == "huc8" }?.name)
        for forward in [true, false] {
            table.sortDescriptors = [NSSortDescriptor(key: column, ascending: forward)]
            try await sample.settle()
            try await wait("Sort and rebind") {
                model.sortOrder.first?.spec.descending == !forward && !model.loading && canvas.canZoomToSelection
            }
            check()
            XCTAssertEqual(model.scopeSummary, "1 selected · 2 matching · 24 total")
            if forward {
                XCTAssertEqual(document.engine.revision(), start)
                try await sample.capture("table-filter")
                sample.window.makeFirstResponder(table)
                sample.controller.zoomToSelection(nil)
                try await wait("Zoom retained row") { document.engine.revision() > start && canvas.canZoomToSelection }
                XCTAssertEqual(document.undoManager?.undoActionName, "Zoom to Selection")
            }
        }
        let zoomed = document.engine.revision()
        model.reload(keepingSelection: true)
        try await wait("Re-read rows") { !model.loading && model.total == 2 && table.numberOfRows == 2 }
        check()
        model.clearFilter()
        try await wait("Clear filter") { !model.loading && model.total == 24 && table.numberOfRows == 24 }
        try await sample.settle()
        check()
        XCTAssertEqual(document.engine.revision(), zoomed)
        try await sample.capture("table-clear")

        // A choice from Label Placement or the native host supersedes the
        // table, even within the same layer, with no document mutation.
        let other = try XCTUnwrap(model.rows.first(where: { $0.id != chosen })?.id)
        document.state.selectedFeatureLayerID = sample.rivers
        document.state.selectedFeatureIDs = [other]
        XCTAssertNil(CanvasSelection.fromTable(model, state: document.state))
        try await wait("Selection from another inspector") {
            model.hostSelection == [other] && table.selectedRow == model.rows.firstIndex(where: { $0.id == other })
        }
        model.reload(keepingSelection: true)
        try await wait("Keep newer selection") { !model.loading && table.numberOfRows == 24 }
        XCTAssertEqual(CanvasSelection.fromTable(model, state: document.state)?.ids, [other])
        XCTAssertEqual(document.state.selectedFeatureIDs, [other])
        XCTAssertEqual(document.engine.revision(), zoomed)
    }
}
