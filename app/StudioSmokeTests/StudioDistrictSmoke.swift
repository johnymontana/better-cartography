// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import SwiftUI
import XCTest
@testable import BetterCartography

/// Match the table's SwiftUI sheet environment so Cancel and successful
/// Apply both dismiss through the production view's own DismissAction.
@MainActor @Observable private final class DistrictJoinPresentation {
    var shown = false
}

private struct DistrictJoinHost: View {
    @Bindable var presentation: DistrictJoinPresentation
    let model: LocalIntakeModel
    let layer: String

    var body: some View {
        Color.clear.sheet(isPresented: $presentation.shown) {
            JoinTableSheet(model: model, layerID: layer)
        }
    }
}

extension StudioSmokeTests {
    /// Six keys chosen to expose numeric coercion, zero and absent bases.
    @MainActor
    func testStudioDistrictAtlas() async throws {
        let root = URL(fileURLWithPath: try XCTUnwrap(Bundle.main.object(forInfoDictionaryKey: "CartoAgentQARoot") as? String))
        let source = root.appending(path: "Districts.geojson")
        let keys = ["001", "1", "010", "10", "020", "030"]
        let features = keys.enumerated().map { i, key in
            let x = i % 3, y = i / 3
            return #"{"type":"Feature","properties":{"code":"\#(key)"},"geometry":{"type":"Polygon","coordinates":[[[\#(x),\#(y)],[\#(x+1),\#(y)],[\#(x+1),\#(y+1)],[\#(x),\#(y+1)],[\#(x),\#(y)]]]}}"#
        }
        try #"{"type":"FeatureCollection","features":[\#(features.joined(separator: ","))]}"#
            .write(to: source, atomically: true, encoding: .utf8)
        let type = "com.bettercartography.bcarto.project"
        let file = root.appending(path: "Before.bcarto")
        let copy = root.appending(path: "Atlas.bcarto")
        let seed = MapDocument()
        let layer = try seed.engine.importVector(path: source.path, name: "Districts").id
        _ = try seed.engine.zoomToAll()
        try seed.engine.savePackage(path: file.path)
        seed.close()
        let original = try Data(contentsOf: file.appending(path: "project.json"))
        let json = try XCTUnwrap(JSONSerialization.jsonObject(with: original) as? [String: Any])
        // The engine writes the minimum compatible version. This fixture
        // predates thematic recipes. Never forge a version on a newer file.
        XCTAssertLessThan(try XCTUnwrap(json["schema_version"] as? Int), 23)
        let doc = MapDocument()
        var closed = false
        defer { if !closed { doc.close() } }
        try doc.read(from: file, ofType: type)
        doc.fileType = type
        doc.fileURL = file
        let parent = doc.engine.documentId()
        NSDocumentController.shared.addDocument(doc)
        doc.makeWindowControllers()
        try await StudioSample.activateHost()
        doc.showWindows()
        let host = try XCTUnwrap(doc.windowControllers.first as? MapWindowController)
        let window = try XCTUnwrap(host.window)
        window.makeKeyAndOrderFront(nil)
        let ui = StudioSample(document: doc, window: window, controller: host, rivers: "", output: root)
        try await ui.resize(1280, 800)
        doc.state.selectedLayerIDs = [layer]
        let history = try XCTUnwrap(doc.undoManager)
        history.groupsByEvent = false
        defer { history.groupsByEvent = true }
        func edit(_ body: () -> Void) {
            history.beginUndoGrouping()
            defer { history.endUndoGrouping() }
            body()
        }
        let fileCSV = root.appending(path: "Counts.csv")
        let raw = "code,visits,pop\n001,1,100\n1,9,100\n010,5,100\n10,7,0\n020,,100\n999,4,80\n"
        let before = doc.engine.revision()
        for trial in 0...2 {
            let duplicate = trial == 0
            try (raw + (duplicate ? "001,20,100\n" : "")).write(to: fileCSV, atomically: true, encoding: .utf8)
            let model = LocalIntakeModel(document: doc, path: fileCSV, joinDestination: layer)
            let presentation = DistrictJoinPresentation()
            let anchor = NSHostingView(rootView: DistrictJoinHost(presentation: presentation, model: model, layer: layer))
            anchor.frame = NSRect(x: 0, y: 0, width: 1, height: 1)
            try XCTUnwrap(window.contentView).addSubview(anchor)
            defer { anchor.removeFromSuperview() }
            presentation.shown = true
            for _ in 0..<95 where model.report == nil && model.message == nil { try await ui.settle() }
            let draft = try XCTUnwrap(model.drafts.first, model.message ?? "")
            draft.accepted = true
            model.join.key = "code"
            model.join.otherKey = "code"
            await model.reviewJoin(refresh: false)?.value
            let review = try XCTUnwrap(model.joinResult?.review, model.message ?? "")
            XCTAssertEqual(review.diagnostics.duplicateSheet, duplicate ? 1 : 0)
            XCTAssertEqual(review.diagnostics.matched, 5)
            XCTAssertEqual(review.diagnostics.unmatchedLayer, 1)
            XCTAssertEqual(doc.engine.revision(), before)
            if duplicate { XCTAssertNil(model.applyJoin()) }
            if trial == 2 {
                history.beginUndoGrouping()
                await model.applyJoin()?.value
                history.endUndoGrouping()
                XCTAssertTrue(model.joined, model.message ?? "")
            }
            if trial != 2 { presentation.shown = false }
            for _ in 0..<40 where window.attachedSheet != nil { try await ui.settle() }
            XCTAssertNil(window.attachedSheet)
            try await ui.settle()
            if trial != 2 {
                XCTAssertNil(try doc.engine.workbookLink(layerId: layer))
                XCTAssertEqual(doc.engine.revision(), before)
            }
        }
        func verifyKeys(_ source: Engine) throws {
            for (code, count) in [("001", 1), ("1", 9), ("010", 5)] {
                let query = TableQuery(offset: 0, limit: 6, sort: nil, filter: "code = '\(code)' AND sheet_visits = \(count)")
                XCTAssertEqual(try source.queryTable(layerId: layer, query: query).total, 1)
            }
        }
        try verifyKeys(doc.engine)
        let layout = try XCTUnwrap(host.layoutWorkspace?.model)
        edit { _ = layout.addPage(LayoutPageSpec(name: "District rates", sizePt: [595, 842])) }
        edit { _ = layout.addMapFrame() }
        edit { layout.addLegend() }
        let legend = try XCTUnwrap(layout.selectedLegend)
        doc.state.selectedLayerIDs = [layer]
        let inspector = ThematicInspectorModel(document: doc)
        let sheet = NSHostingController(rootView: ThematicInspector(model: inspector))
        inspector.host = sheet
        sheet.sizingOptions = .preferredContentSize
        let presenter = try XCTUnwrap(window.contentViewController)
        presenter.presentAsSheet(sheet)
        try await ui.settle()
        inspector.draft.recipe.valueSql = "100.0 * TRY_CAST(sheet_visits AS DOUBLE)"
        inspector.draft.denominator = "TRY_CAST(sheet_pop AS DOUBLE)"
        inspector.draft.recipe.units = "visits per 100 residents"
        inspector.draft.recipe.classes = 3
        inspector.draft.recipe.method = "manual"
        inspector.draft.cuts = "3, 7"
        await inspector.preview()?.value
        let report = try XCTUnwrap(inspector.report, inspector.message ?? "")
        XCTAssertTrue(report.reconciles)
        XCTAssertEqual(report.summary.rows, 6)
        XCTAssertEqual(report.summary.counts, [1, 1, 1])
        XCTAssertEqual(report.summary.zeroDenominators, 1)
        XCTAssertEqual(report.summary.nulls, 2)
        XCTAssertEqual(report.summary.excluded, 3)
        let target = try XCTUnwrap(report.legends.first { $0.id == legend.id })
        inspector.legendID = legend.id
        try await ui.settle()
        let panel = try XCTUnwrap(window.attachedSheet)
        let image = try await StudioWindowCapture.capture(panel)
        try XCTUnwrap(image.representation(using: .png, properties: [:])).write(to: root.appending(path: "studio-district-rates.png"))
        edit { XCTAssertTrue(inspector.commit(), inspector.message ?? "") }
        presenter.dismiss(sheet)
        let rules = try doc.engine.styleRules(layerId: layer)
        XCTAssertEqual(rules.rules.count, 5)
        for (entry, rule) in zip(report.classes, rules.rules) {
            XCTAssertEqual(entry.label, rule.name)
            XCTAssertTrue(rule.layers.contains {
                if case .fill(.constant(let color), _) = $0 { return color.hex == entry.color.lowercased() }
                return false
            })
        }
        host.showLayout()
        try await ui.settle()
        try await ui.capture("district-legend")
        XCTAssertTrue(host.switchStudio(to: .proof))
        try await ui.settle()
        try await ui.capture("district-proof")
        XCTAssertTrue(host.switchStudio(to: .workbench))
        try await withCheckedThrowingContinuation { (c: CheckedContinuation<Void, Error>) in
            doc.save(to: copy, ofType: type, for: .saveAsOperation) { error in
                if let error { c.resume(throwing: error) } else { c.resume() }
            }
        }
        let fork = doc.engine.documentId()
        XCTAssertNotEqual(fork, parent)
        XCTAssertEqual(doc.engine.parentDocumentId(), parent)
        XCTAssertEqual(try Data(contentsOf: file.appending(path: "project.json")), original)
        doc.close()
        closed = true
        let reopened = MapDocument()
        defer { reopened.close() }
        try reopened.read(from: copy, ofType: type)
        XCTAssertEqual(reopened.engine.documentId(), fork)
        try verifyKeys(reopened.engine)
        reopened.state.selectedLayerIDs = [layer]
        let restored = ThematicInspectorModel(document: reopened)
        let binding = try XCTUnwrap(restored.saved, restored.message ?? "Missing classification")
        XCTAssertEqual(binding.counts, [1, 1, 1])
        XCTAssertEqual(restored.draft.recipe.units, "visits per 100 residents")
        await restored.preview()?.value
        let fresh = try XCTUnwrap(restored.report, restored.message ?? "Missing classification")
        XCTAssertTrue(fresh.reconciles)
        XCTAssertEqual(fresh.summary.rows, 6)
        XCTAssertEqual(fresh.summary.counts, binding.counts)
        XCTAssertEqual(fresh.summary.excluded, 3)
        XCTAssertEqual(fresh.summary.zeroDenominators, 1)
        XCTAssertEqual(fresh.summary.nulls, 2)
        XCTAssertEqual(try reopened.engine.styleRules(layerId: layer), rules)
        XCTAssertNotNil(try reopened.engine.workbookLink(layerId: layer))
        let linked = try JSONDecoder().decode(LayoutLegendEntries.self, from: Data(reopened.engine.pageLegendOverrides(artId: legend.id).utf8))
        let entries = linked.entries.filter { $0.id.layer_id == layer }
        XCTAssertEqual(entries.map(\.label), target.entries.map(\.label))
        XCTAssertEqual(entries.map(\.hidden), target.entries.map(\.hidden))
    }
}
