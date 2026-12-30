// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import SwiftUI
import XCTest
@testable import BetterCartography

extension StudioSmokeTests {
    @MainActor
    func testStudioTableReview() async throws {
        let sample = try await StudioSample.open()
        let doc = sample.document
        let layer = sample.rivers
        defer { doc.close() }
        let table = try XCTUnwrap(sample.controller.canvas?.table)
        func wait(_ message: String, _ ready: () -> Bool) async throws {
            let deadline = ContinuousClock.now.advanced(by: .seconds(55))
            while !ready() {
                guard ContinuousClock.now < deadline else {
                    XCTFail(message)
                    throw StudioSample.Failure.terrainDidNotSettle
                }
                try await sample.settle()
            }
        }
        func show<V: View>(_ content: V) -> NSWindow {
            let sheet = NSWindow(contentViewController: NSHostingController(rootView: content))
            sheet.styleMask = [.titled, .fullSizeContentView]
            sheet.titleVisibility = .hidden
            sheet.titlebarAppearsTransparent = true
            sample.window.beginSheet(sheet, completionHandler: nil)
            return sheet
        }
        func capture(_ surface: NSWindow, _ state: String) async throws {
            try await sample.settle()
            let image = try await StudioWindowCapture.capture(surface)
            let png = try XCTUnwrap(image.representation(using: .png, properties: [:]))
            try png.write(to: sample.output.appending(path: "studio-\(state).png"), options: .withoutOverwriting)
        }

        try await sample.resize(1340, 860)
        sample.controller.toggleAttributeTable(nil)
        try await wait("Read Rivers") { table.total == 24 && !table.loading }
        table.filterText = "name = 'Snake River'"
        table.validateFilter(apply: true)
        try await wait("Filter") { table.total == 2 && !table.loading && doc.state.tableSummary?.filtered == true }
        let before = doc.engine.revision()
        // Each programmatic command represents a separate AppKit event.
        let history = try XCTUnwrap(doc.undoManager)
        XCTAssertEqual(history.groupingLevel, 0)
        history.groupsByEvent = false
        defer { history.groupsByEvent = true }
        let calc = CalculationEditor(document: doc, layerID: layer, column: nil)
        let calculator = show(FieldCalculatorSheet(editor: calc))
        calc.draft = .init(name: "stream_code", dataType: "VARCHAR", expression: "gnis_id")
        await calc.review()
        try await wait("Review calculation") { calc.schema != nil && (calc.preview != nil || calc.issue != nil) }
        XCTAssertEqual(calc.preview?.rows, 24, calc.issue ?? "")
        try await capture(calculator, "calculate")
        sample.window.endSheet(calculator)
        try await sample.settle()
        XCTAssertEqual(doc.engine.revision(), before)
        let file = sample.output.appending(path: "Watersheds.csv")
        for duplicate in [true, false] {
            var source = "gnis_id,basin_note\n01533479,Headwaters\n00000000,Other\n,Missing\n"
            if duplicate { source += "01533479,Repeated\n" }
            try Data(source.utf8).write(to: file)
            let model = LocalIntakeModel(document: doc, path: file, joinDestination: layer)
            let sheet = show(JoinTableSheet(model: model, layerID: layer))
            try await wait("Inspect CSV") { model.report != nil || model.message != nil }
            let draft = try XCTUnwrap(model.drafts.first, model.message ?? "")
            draft.accepted = true
            model.join.key = "gnis_id"
            model.join.otherKey = "gnis_id"
            await model.reviewJoin(refresh: false)?.value
            let result = try XCTUnwrap(model.joinResult?.review, model.message ?? "")
            XCTAssertEqual(result.diagnostics.matched, 2)
            XCTAssertEqual(result.diagnostics.unmatchedLayer, 22)
            XCTAssertEqual(result.diagnostics.duplicateSheet, duplicate ? 1 : 0)
            XCTAssertEqual(result.diagnostics.nullSheet, 1)
            XCTAssertEqual(result.diagnostics.unconvertible, 0)
            XCTAssertEqual(doc.engine.revision(), before)
            try await capture(sheet, duplicate ? "join-duplicate" : "join-review")
            if duplicate {
                XCTAssertNil(model.applyJoin())
                XCTAssertEqual(doc.engine.revision(), before)
            } else {
                history.beginUndoGrouping()
                await model.applyJoin()?.value
                history.endUndoGrouping()
                XCTAssertTrue(model.joined, model.message ?? "")
            }
            if sample.window.attachedSheet === sheet { sample.window.endSheet(sheet) }
            try await sample.settle()
        }
        let joined = TableQuery(offset: 0, limit: 24, sort: nil, filter: "gnis_id = '01533479' AND sheet_basin_note = 'Headwaters'")
        XCTAssertEqual(try doc.engine.queryTable(layerId: layer, query: joined).total, 2)
        XCTAssertEqual(doc.undoManager?.undoActionName, "Join Spreadsheet")
        let binding = try XCTUnwrap(doc.engine.workbookLink(layerId: layer))
        history.beginUndoGrouping()
        XCTAssertTrue(doc.performScopedEngineEdit("Detach Join") { engine, admission in
            try engine.detachWorkbookNative(admission: admission, saved: binding.saved)
            return true
        })
        history.endUndoGrouping()
        try await sample.settle()
        XCTAssertNil(try doc.engine.workbookLink(layerId: layer))
        XCTAssertEqual(try doc.engine.queryTable(layerId: layer, query: joined).total, 2)
        doc.undoManager?.undo()
        try await sample.settle()
        XCTAssertNotNil(try doc.engine.workbookLink(layerId: layer))
        doc.undoManager?.undo()
        try await sample.settle()
        XCTAssertThrowsError(try doc.engine.queryTable(layerId: layer, query: joined))
        XCTAssertEqual(try doc.engine.describeLayer(layerId: layer).rowCount, 24)
    }
}
