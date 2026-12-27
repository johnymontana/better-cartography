// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import SwiftUI
import XCTest
@testable import BetterCartography

extension MilestoneHost {
    func measurement() async throws {
        document.showMeasurementInspector(nil)
        let presented = try await sheet()
        let model = try XCTUnwrap(presented.contentViewController as? NSHostingController<MeasurementInspector>).rootView.model
        let before = document.engine.revision()
        try await settle()
        try await complete(model.measure(), "Measure route", model.message)
        let review = try XCTUnwrap(model.measured, model.message ?? "No measurement")
        XCTAssertEqual(review.policy.method, "ellipsoidal")
        XCTAssertGreaterThan(review.lengthM, 0)
        XCTAssertEqual(document.engine.revision(), before)
        try await capture("444-measurement", end: true)
        try await closeSheet()
    }

    func labels() async throws {
        let roads = (0..<42).map { i -> String in
            let name = i.isMultiple(of: 2) ? "A\(i)" : ""
            return #"{"type":"Feature","properties":{"name":"\#(name)","alternate":"M\#(i)"},"geometry":{"type":"Point","coordinates":[\#(8 + 14 * (i % 7)),\#(8 + 11 * (i / 7))]}}"#
        }
        let features = #"{"type":"FeatureCollection","features":[\#(roads.joined(separator: ","))]}"#
        let id = try add(file("junctions.geojson", features), name: "Route junctions")
        let engine = document.engine
        let table = try engine.queryTable(layerId: id, query: .init(offset: 0, limit: 3, sort: nil, filter: nil))
        let hidden = try XCTUnwrap(table.rows.first).featureId
        let fallback = LabelNameFallback.sql(["name", "alternate"])
        let label: [String: Any] = ["type": "label", "shield": "road", "text": ["sql": fallback]]
        let rule: [String: Any] = ["name": "Road", "symbol": ["layers": [label]]]
        let data = try JSONSerialization.data(withJSONObject: ["rules": [rule]])
        let style = String(decoding: data, as: UTF8.self)
        let changed = edit {
            document.performEngineEdit("Review shields", onError: { XCTFail(String(describing: $0)) }) { engine in
                _ = try engine.setCrs(crs: "EPSG:4326")
                _ = try engine.setStyle(layerId: id, json: style)
                try engine.setViewExtent(extent: .init(minX: 0, minY: 0, maxX: 100, maxY: 75))
                return try engine.setLabelOverride(layerId: id, featureId: hidden, labelOverride:
                    .init(position: nil, rotationDeg: nil, hidden: true, text: nil))
            }
        }
        XCTAssertTrue(changed)
        try await journey.rendered(document, "449-shields", terrainIDs: [])
        let review = try LabelReview.capture(engine)
        let rows = review.report.decisions.filter { $0.layerId == id }
        let row = try XCTUnwrap(rows.first { $0.featureId == hidden && $0.state == "hidden" })
        XCTAssertTrue(rows.contains { $0.text.hasPrefix("M") && $0.placed > 0 })
        XCTAssertTrue(review.perform(.select, row: row, document: document) { XCTFail(String(describing: $0)) })
        XCTAssertEqual(document.state.selectedFeatureIDs, [hidden])
        try journey.log("449-shields: \(rows.count) decisions, \(rows.filter { $0.placed > 0 }.count) placed, \(row.explanation).")
    }

    private func population() async throws -> ThematicInspectorModel {
        let records = [-4, 2, 2, 80].enumerated().map { i, people in
            #"{"type":"Feature","properties":{"people":\#(people),"total":\#(people + 100)},"geometry":{"type":"Point","coordinates":[\#(10 + i * 15),35]}}"#
        }
        let text = #"{"type":"FeatureCollection","features":[\#(records.joined(separator: ","))]}"#
        try add(file("township.geojson", text), name: "Township population")
        document.showThematicInspector(nil)
        let presented = try await sheet()
        let model = try XCTUnwrap(presented.contentViewController as? NSHostingController<ThematicInspector>).rootView.model
        try await journey.wait("Thematic field catalog", timeout: .seconds(20)) { !model.catalogRequest.isLoading }
        _ = try XCTUnwrap(model.catalog, model.message ?? "No field catalog")
        return model
    }

    private func breaks(_ model: ThematicInspectorModel) {
        model.draft.recipe.valueSql = "people"
        model.draft.recipe.method = "manual"
        model.draft.recipe.classes = 2
        model.draft.recipe.units = "people"
        model.draft.cuts = "4"
    }

    func classification() async throws {
        let model = try await population()
        breaks(model)
        try await settle()
        try await complete(model.preview(), "Classification preview", model.message)
        let initial = try XCTUnwrap(model.report, model.message ?? "No classification")
        XCTAssertEqual(initial.summary.counts, [3, 1])
        XCTAssertEqual(initial.summary.negative, 1)
        try await capture("439-breaks", end: true)
        try await closeSheet()
    }

    func magnitude() async throws {
        let model = try await population()
        let before = document.engine.revision()
        breaks(model)
        try await settle()
        try await complete(model.preview(), "Baseline class preview", model.message)
        _ = try XCTUnwrap(model.report, model.message ?? "Missing initial classes")
        model.draft.magnitude.enabled = true
        model.draft.magnitude.samples = "2, 4"
        XCTAssertNil(model.report)
        try await settle()
        try await complete(model.preview(), "Magnitude preview", model.message)
        let sizing = try XCTUnwrap(model.report?.sizes, model.message ?? "No proportional sizes")
        XCTAssertEqual(sizing.entries.first(where: { $0.value == 4 })?.diameterPt, 12)
        XCTAssertEqual(document.engine.revision(), before)
        try await capture("440-magnitude", end: true)
        XCTAssertTrue(edit { model.commit() })
        model.probe = "0, 1, 4, null, -1, 80"
        model.inspectSizes()
        XCTAssertEqual(model.measured.count, 6)
        XCTAssertEqual(model.measured.last?.status, "capped")
        try await closeSheet()
    }

    func preset() async throws {
        let model = try await population()
        let catalog = try XCTUnwrap(model.catalog, model.message ?? "No preset catalog")
        var spec = try XCTUnwrap(catalog.starters.first { $0.id == "population-circles" }).spec
        spec.classes = 2
        spec.units = "people"
        spec.palette = try XCTUnwrap(catalog.palettes.first { $0.name == "Tidewater" })
        try model.bind(spec, field: "people", denominator: nil, policy: "recalculate")
        try await settle()
        try await complete(model.preview(), "Rebound preset preview", model.message)
        _ = try XCTUnwrap(model.report, model.message ?? "No rebound preset")
        try await capture("441-preset")
        try await closeSheet()
    }

    func boundaries() async throws {
        let id = try add(file("seam.geojson", #"""
        {"type":"FeatureCollection","features":[
         {"type":"Feature","properties":{"code":"west"},"geometry":{"type":"Polygon","coordinates":[[[0,0],[10,0],[11,2],[9,4],[11,6],[9,8],[10,10],[0,10],[0,0]]]}},
         {"type":"Feature","properties":{"code":"east"},"geometry":{"type":"Polygon","coordinates":[[[10,0],[20,0],[20,10],[10,10],[9,8],[11,6],[9,4],[11,2],[10,0]]]}}
        ]}
        """#), name: "Survey boundaries")
        document.showGeographicFeatures(nil)
        let presented = try await sheet()
        let model = try XCTUnwrap(presented.contentViewController as? NSHostingController<GeographicEditInspector>).rootView.model
        try await journey.wait("Imported source schema", timeout: .seconds(20)) { !model.crs.isEmpty || model.message != nil }
        XCTAssertTrue(model.isFork)
        model.draft.key = "code"
        model.draft.name = "Edited districts"
        try await settle()
        try await complete(model.preview(), "Editable copy preview", model.message)
        _ = try XCTUnwrap(model.review, model.message ?? "No fork preview")
        try await capture("446-local-copy")
        XCTAssertTrue(edit { model.apply() })
        XCTAssertNotEqual(model.layerID, id)
        try await journey.wait("Editable copy", timeout: .seconds(20)) { !model.request.isLoading }
        let info = try XCTUnwrap(model.inspection, model.message ?? "No local features")
        let west = try XCTUnwrap(info.features.first { $0.sources == ["west"] })
        let east = try XCTUnwrap(info.features.first { $0.sources == ["east"] })
        model.draft.id = west.id
        model.draft.neighbor = east.id
        let line = try XCTUnwrap(info.surface?.paths.first { $0.id == west.id })
        let start = try XCTUnwrap(line.points.dropFirst(3).first)
        let point = CGPoint(x: start[0], y: start[1])
        let revision = document.engine.revision()
        model.draft.drag = .init(start: point, end: CGPoint(x: point.x + 10, y: point.y))
        try await settle()
        try await complete(model.preview(), "Shared edge preview", model.message)
        let adjustment = try XCTUnwrap(model.adjustment, model.message ?? "No shared-edge review")
        XCTAssertEqual(Set(adjustment.affected), Set([west.id, east.id]))
        XCTAssertEqual(document.engine.revision(), revision)
        try await capture("447-shared-edge", end: true)
        XCTAssertTrue(edit { model.apply() })
        try await journey.wait("Reload changed boundaries", timeout: .seconds(20)) { !model.request.isLoading }
        XCTAssertEqual(undo.undoActionName, "Edit Local Features")
        try await closeSheet()
        undo.undo()
        XCTAssertEqual(try document.engine.describeLayer(layerId: id).rowCount, 2)
        XCTAssertEqual(try document.engine.describeLayer(layerId: model.layerID).rowCount, 2)
        undo.redo()
    }
}
