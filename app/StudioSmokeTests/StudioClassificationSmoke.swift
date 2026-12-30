// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import SwiftUI
import XCTest
@testable import BetterCartography

extension StudioSmokeTests {
    @MainActor
    func testStudioClassification() async throws {
        let sample = try await StudioSample.open()
        let doc = sample.document
        defer { doc.close() }
        try await sample.resize(1320, 840)
        let lakes = try XCTUnwrap(doc.state.layers.first { $0.name == "Lakes" })
        let history = try XCTUnwrap(doc.undoManager)
        XCTAssertEqual(history.groupingLevel, 0)
        history.groupsByEvent = false
        defer { history.groupsByEvent = true }
        func edit(_ body: () -> Void) {
            history.beginUndoGrouping()
            defer { history.endUndoGrouping() }
            body()
        }
        let layout = LayoutWorkspaceModel(document: doc)
        edit { _ = layout.addPage(LayoutPageSpec(name: "Lake atlas", sizePt: [595, 842])) }
        edit { _ = layout.addMapFrame() }
        edit { layout.addLegend() }
        let legend = try XCTUnwrap(layout.selectedLegend)
        doc.state.selectedLayerIDs = [lakes.id]
        try await sample.settle()
        let before = try doc.engine.projectJson()
        let inspector = ThematicInspectorModel(document: doc)
        let host = NSHostingController(rootView: ThematicInspector(model: inspector))
        inspector.host = host
        host.sizingOptions = .preferredContentSize
        let presenter = try XCTUnwrap(sample.window.contentViewController)
        presenter.presentAsSheet(host)
        try await sample.settle()
        let sheet = try XCTUnwrap(sample.window.attachedSheet)
        func capture(_ state: String) async throws {
            try await sample.settle()
            let image = try await StudioWindowCapture.capture(sheet)
            let png = try XCTUnwrap(image.representation(using: .png, properties: [:]))
            try png.write(to: sample.output.appending(path: "studio-\(state).png"), options: .withoutOverwriting)
        }
        inspector.draft.recipe.valueSql = #""areasqkm""#
        inspector.draft.recipe.units = "km²"
        inspector.draft.recipe.classes = 3
        await inspector.preview()?.value
        let quantile = try XCTUnwrap(inspector.report, inspector.message ?? "")
        XCTAssertTrue(quantile.reconciles)
        XCTAssertEqual(quantile.summary.rows, Int(try doc.engine.describeLayer(layerId: lakes.id).rowCount))
        XCTAssertTrue(quantile.legends.contains { $0.id == legend.id && $0.page == "Lake atlas" })
        inspector.legendID = legend.id
        inspector.highlighted = quantile.classes.first?.id
        try await capture("lake-quantiles")
        inspector.draft.recipe.method = "manual"
        inspector.draft.cuts = "3, 10"
        inspector.draft.denominator = "missing_divisor"
        await inspector.preview()?.value
        XCTAssertNil(inspector.report)
        XCTAssertFalse(inspector.mayApply)
        XCTAssertNotNil(inspector.message)
        XCTAssertEqual(inspector.draft.cuts, "3, 10")
        try await capture("lake-denominator")
        inspector.draft.denominator = ""
        await inspector.preview()?.value
        let manual = try XCTUnwrap(inspector.report, inspector.message ?? "")
        XCTAssertTrue(manual.reconciles)
        XCTAssertEqual(inspector.legendID, legend.id)
        let target = try XCTUnwrap(manual.legends.first { $0.id == legend.id })
        XCTAssertNil(target.error)
        XCTAssertFalse(target.entries.isEmpty)
        XCTAssertEqual(try doc.engine.projectJson(), before)
        try await capture("lake-manual")
        edit { XCTAssertTrue(inspector.commit(), inspector.message ?? "") }
        XCTAssertEqual(inspector.saved?.counts, manual.summary.counts)
        XCTAssertEqual(history.undoActionName, "Apply Thematic Classification")
        let rules = try doc.engine.styleRules(layerId: lakes.id).rules
        XCTAssertEqual(rules.count, manual.classes.count + 2)
        for (entry, rule) in zip(manual.classes, rules) {
            XCTAssertEqual(rule.name, entry.label)
            let fills = rule.layers.compactMap { layer -> String? in
                guard case let .fill(.constant(color), _) = layer else { return nil }
                return color.hex
            }
            XCTAssertTrue(fills.contains(entry.color.lowercased()), "Expected \(entry.color), found \(fills)")
        }
        let linked = try JSONDecoder().decode(LayoutLegendEntries.self,
            from: Data(doc.engine.pageLegendOverrides(artId: legend.id).utf8))
        let entries = linked.entries.filter { $0.id.layer_id == lakes.id }
        XCTAssertEqual(entries.map(\.label), target.entries.map(\.label))
        XCTAssertEqual(entries.map(\.hidden), target.entries.map(\.hidden))
        presenter.dismiss(host)
        try await sample.settle()
        history.undo()
        inspector.reload()
        XCTAssertNil(inspector.saved)
        XCTAssertEqual(history.redoActionName, "Apply Thematic Classification")
    }
}
