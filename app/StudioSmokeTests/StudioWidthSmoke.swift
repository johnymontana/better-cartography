// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import SwiftUI
import XCTest
@testable import BetterCartography

extension StudioSmokeTests {
    @MainActor
    func testStudioScope() async throws {
        let sample = try await StudioSample.open()
        let document = sample.document
        defer { document.close() }
        let model = try XCTUnwrap(sample.controller.canvas?.table)
        let engine = document.engine
        let layer = sample.rivers
        let original = try engine.styleRules(layerId: layer)
        guard case let .stroke(stroke) = original.rules.first?.layers.first else { return XCTFail("Missing stroke") }
        func wait(_ message: String, _ ready: () -> Bool) async throws {
            let deadline = ContinuousClock.now.advanced(by: .seconds(45))
            while !ready() {
                guard ContinuousClock.now < deadline else {
                    XCTFail("\(message) · \(model.scopeSummary)")
                    throw StudioSample.Failure.terrainDidNotSettle
                }
                try await sample.settle()
            }
        }
        try await sample.resize(1380, 900)
        sample.controller.showStyle(nil)
        sample.controller.toggleAttributeTable(nil)
        try await wait("Read Rivers") { !model.loading && model.total == 24 }
        model.filterText = "name = 'Snake River'"
        model.validateFilter(apply: true)
        try await wait("Filter") { document.state.tableSummary?.sharedName == "Snake River" }
        let selected = try XCTUnwrap(model.rows.last?.id)

        func makeReview() -> StrokeWidthReview {
            StrokeWidthReview(document: document, layerID: layer, layerName: "Rivers", style: original,
                              rule: 0, pass: 0, width: stroke.width)
        }
        let all = makeReview()
        all.input.width = "1.2"
        await all.check()
        XCTAssertEqual(all.preview?.matched, 24, all.error ?? "Missing layer count")
        XCTAssertEqual(all.input.name, "Snake River")
        all.input.scope = .name
        XCTAssertNil(all.preview)
        XCTAssertEqual(try engine.styleRules(layerId: layer), original)
        func present(_ review: StrokeWidthReview, _ name: String, count: Int64) async throws -> StyleRules {
            let host = NSHostingController(rootView: StrokeWidthEditor(review: review, close: {}))
            let sheet = NSWindow(contentViewController: host)
            sheet.styleMask = [.titled, .fullSizeContentView]
            sheet.titleVisibility = .hidden
            sheet.titlebarAppearsTransparent = true
            sample.window.beginSheet(sheet, completionHandler: nil)
            defer { sample.window.endSheet(sheet) }
            try await wait("Plan width") { review.preview != nil || review.error != nil }
            let plan = try XCTUnwrap(review.preview, review.error ?? "Missing preview")
            XCTAssertEqual(plan.matched, count)
            XCTAssertEqual(plan.total, 24)
            try await sample.settle()
            let image = try await StudioWindowCapture.capture(sheet)
            let png = try XCTUnwrap(image.representation(using: .png, properties: [:]))
            try png.write(to: sample.output.appending(path: "studio-scope-\(name).png"), options: .withoutOverwriting)
            XCTAssertTrue(review.apply(), review.error ?? "")
            XCTAssertEqual(document.undoManager?.undoActionName, "Change Scoped Stroke Width")
            var updated = original
            var painted = stroke
            painted.width = .sql(plan.expression)
            updated.rules[0].layers[0] = .stroke(stroke: painted)
            XCTAssertEqual(try engine.styleRules(layerId: layer), updated)
            return updated
        }

        model.selection = [selected]
        try await wait("Selected before style") { document.state.tableSummary?.confirmedIDs == [selected] }
        let byName = makeReview()
        byName.input = all.input
        _ = try await present(byName, "name", count: 2)
        try await sample.settle()
        XCTAssertEqual(model.selection, [selected])
        XCTAssertEqual(document.state.selectedFeatureIDs, [selected])
        document.undoManager?.undo()
        try await wait("Undo") { (try? engine.styleRules(layerId: layer)) == original && !model.loading && model.total == 2 }
        try await sample.settle()
        XCTAssertEqual(model.selection, [selected], "History revision \(String(describing: document.rowPreservingRevision)), current \(engine.revision()), \(model.selectionNotice ?? "no notice")")
        try await wait("Read selection") { document.state.tableSummary?.confirmedIDs == [selected] }
        let one = makeReview()
        one.input.scope = .selection
        one.input.width = "1.2"
        await one.check()
        XCTAssertEqual(one.preview?.matched, 1, one.error ?? "")
        model.selection = []
        try await wait("Stale selection") { one.preview == nil }
        XCTAssertFalse(one.apply())
        model.selection = [selected]
        try await wait("Select again") { document.state.tableSummary?.confirmedIDs == [selected] }
        let single = makeReview()
        single.input.scope = .selection
        single.input.width = "1.2"
        let expected = try await present(single, "selected", count: 1)
        try await sample.settle()
        XCTAssertEqual(model.selection, [selected])
        XCTAssertEqual(document.state.selectedFeatureIDs, [selected])
        model.clearFilter()
        try await wait("Restore full table") { !model.loading && model.total == 24 }
        let url = sample.output.appending(path: "Scoped.bcarto", directoryHint: .isDirectory)
        try await withCheckedThrowingContinuation { (continuation: CheckedContinuation<Void, Error>) in
            document.save(to: url, ofType: "com.bettercartography.bcarto.project", for: .saveOperation) { error in
                if let error { continuation.resume(throwing: error) } else { continuation.resume() }
            }
        }
        let reopened = Engine()
        try reopened.openPackage(path: url.path)
        XCTAssertEqual(try reopened.styleRules(layerId: layer), expected)
        guard case let .stroke(updated) = expected.rules[0].layers[0], case let .sql(sql) = updated.width else {
            return XCTFail("Missing width condition")
        }
        func matches(_ value: Double) throws -> TablePage {
            try reopened.queryTable(layerId: layer, query: TableQuery(offset: 0, limit: 24, sort: nil, filter: "(\(sql)) = \(value)"))
        }
        XCTAssertEqual(try matches(1.2).rows.map(\.featureId), [selected])
        XCTAssertEqual(try matches(0.8).total, 23)
    }
}
