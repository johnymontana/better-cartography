// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import XCTest
@testable import BetterCartography

extension StudioSmokeTests {
    @MainActor
    func testStudioPlacement() async throws {
        let output = URL(fileURLWithPath: try XCTUnwrap(Bundle.main.object(forInfoDictionaryKey: "CartoAgentQARoot") as? String))
        let doc = MapDocument()
        defer { doc.close() }
        let path = output.appending(path: "Names.geojson")
        let data = #"""
        {"type":"FeatureCollection","features":[
          {"type":"Feature","properties":{"name":"École de la Vallée des Glaciers"},"geometry":{"type":"Point","coordinates":[15,24]}},
          {"type":"Feature","properties":{"name":"École de la Vallée des Glaciers"},"geometry":{"type":"Point","coordinates":[17,24]}},
          {"type":"Feature","properties":{"name":"وادي الجبل"},"geometry":{"type":"Point","coordinates":[19,23]}},
          {"type":"Feature","properties":{"name":"Pin Lake"},"geometry":{"type":"Point","coordinates":[16,21]}}
        ]}
        """#
        try Data(data.utf8).write(to: path)
        XCTAssertTrue(doc.performEngineEdit("Import", changesSchema: true, onError: { XCTFail(String(describing: $0)) }) {
            _ = try $0.importVector(path: path.path, name: "Names")
            return true
        })
        let id = try XCTUnwrap(doc.state.layers.first?.id)
        let engine = doc.engine
        let query = TableQuery(offset: 0, limit: 20, sort: nil, filter: nil)
        let all = try engine.queryTable(layerId: id, query: query).rows
        let pinned = try XCTUnwrap(all.last?.featureId)
        let edit = LabelOverride(position: MapPoint(x: 16, y: 21.4), rotationDeg: -10, hidden: false, text: nil)
        XCTAssertTrue(doc.performEngineEdit("Label villages", onError: { XCTFail(String(describing: $0)) }) { engine in
            _ = try engine.setCrs(crs: "EPSG:4326")
            try engine.setViewExtent(extent: ViewExtent(minX: 9, minY: 17, maxX: 24, maxY: 28))
            _ = try engine.setStyle(layerId: id, json: #"{"rules":[{"name":"Villages","symbol":{"layers":[{"type":"label","size":13,"suppress_duplicates":true,"text":{"sql":"name"}}]}}]}"#)
            return try engine.setLabelOverride(layerId: id, featureId: pinned, labelOverride: edit)
        })
        doc.state.selectedLayerIDs = [id]
        try doc.engine.savePackage(path: output.appending(path: "Villages.bcarto").path)
        NSDocumentController.shared.addDocument(doc)
        doc.makeWindowControllers()
        try await StudioSample.activateHost()
        doc.showWindows()
        let host = try XCTUnwrap(doc.windowControllers.first as? MapWindowController)
        let window = try XCTUnwrap(host.window)
        window.makeKeyAndOrderFront(nil)
        let sample = StudioSample(document: doc, window: window, controller: host, rivers: id, output: output)
        try await sample.resize(1280, 800)
        host.showStyle(nil)
        let canvas = try XCTUnwrap(host.canvas)
        func report() async throws -> LabelReview {
            for _ in 0..<60 {
                try await sample.settle()
                if let f = canvas.inspection.frame, f.revision == doc.state.revision,
                   let review = try? LabelReview.capture(engine), !review.report.decisions.isEmpty { return review }
            }
            throw StudioSample.Failure.terrainDidNotSettle
        }
        let first = try await report()
        let rows = first.report.decisions
        XCTAssertTrue(rows.contains { $0.text == "وادي الجبل" })
        let suppressed = try XCTUnwrap(rows.first { $0.reason == "duplicate_name" })
        XCTAssertTrue(first.perform(.select, row: suppressed, document: doc) { XCTFail(String(describing: $0)) })
        let model = PlacementSelection()
        model.choose(suppressed)
        try await sample.settle()
        try await sample.capture("placement-crowded")
        let original = try engine.styleRules(layerId: id)
        var changed = original
        guard case var .label(spec) = original.rules[suppressed.rule].layers[suppressed.symbol] else {
            return XCTFail("Missing label class")
        }
        spec.suppressDuplicates = false
        changed.rules[suppressed.rule].layers[suppressed.symbol] = .label(label: spec)
        XCTAssertTrue(doc.performEngineEdit("Show names") { try $0.setStyleRules(layerId: id, rules: changed) })
        XCTAssertFalse(first.perform(.reset, row: suppressed, document: doc) { _ in })
        let after = try await report()
        model.reconcile(after.report.decisions, target: doc.state.selectedLabel)
        XCTAssertEqual(model.current?.id, suppressed.id)
        XCTAssertNotEqual(model.current?.reason, "duplicate_name")
        let scale = doc.state.scaleDenominator
        canvas.zoomIn(nil)
        let next = try await report()
        XCTAssertNotEqual(scale, doc.state.scaleDenominator)
        model.reconcile(next.report.decisions, target: doc.state.selectedLabel)
        XCTAssertEqual(model.current?.id, suppressed.id)
        XCTAssertTrue(next.report.decisions.contains { $0.text == "وادي الجبل" })
        XCTAssertEqual(try engine.labelOverrides(layerId: id).first { $0.featureId == pinned }?.labelOverride, edit)
        XCTAssertEqual(try engine.queryTable(layerId: id, query: query).rows, all)
        try await sample.settle()
        try await sample.capture("placement-detail")
        XCTAssertTrue(host.switchStudio(to: .drawing))
        canvas.board.choose(.labels)
        let editor = try XCTUnwrap(canvas.board.labels.editor)
        for _ in 0..<45 {
            try await sample.settle()
            if editor.registration() != nil && editor.cycle(forward: true) { break }
        }
        let item = try XCTUnwrap(canvas.board.labels.subject)
        canvas.board.labels.inspectClass(item)
        try await sample.settle()
        XCTAssertEqual(host.studio.mode, .workbench)
        XCTAssertEqual(doc.state.selectedLabel?.featureID, item.label.featureId)
        XCTAssertNil(doc.state.labelClassRequest)
        try await sample.settle()
        try await sample.capture("placement-class")
    }
}
