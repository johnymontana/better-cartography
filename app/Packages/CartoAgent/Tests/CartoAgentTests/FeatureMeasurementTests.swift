// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import FoundationModels
import Testing
@testable import CartoAgent

struct FeatureMeasurementTests {
    @Test func aReadingCannotPublishOrChangePolicy() throws {
        let bridge = try ToolBridge(invoker: Engine(), runID: UUID())
        let request = RoutingRequest(text: "How long is this in miles?")
        let names = bridge.nextTurnTools(phase: .control, request: request).map(\.name)
        for id in ["host_selection_get", "projection_measurement_policy_get", "projection_measurement_get"] {
            #expect(names.contains(id))
        }
        for id in ["projection.measurement_policy.set", "data.derived.apply", "agent.proposal.begin", "layer.name.set"] {
            let row = try #require(bridge.catalog.manifest.row(id: id))
            #expect(bridge.turn.collaborationRefusal(row: row, argumentsJSON: "{}")?.tag == "denied")
        }
        #expect(SpatialAnalysis.match("create a layer with length fields for the selected trails") == .measure)
        #expect(SpatialAnalysis.match("show land within 500 metres of this trail") != .reading)
        #expect(SpatialReview.format("how long in miles", length: 1609.344, area: 0) == "1 mi")
        #expect(SpatialReview.format("area in square kilometres", length: 0, area: 1_000_000) == "1 km²")
        #expect(SpatialReview.format("area in feet", length: 10, area: 100) == nil)
        #expect(SpatialReview.format("area", length: 10, area: 0) == nil)
    }

    @Test func measuredSourceGeometryKeepsItsHolesAndHorizontalUnits() throws {
        let engine = Engine()
        let before = try engine.measurementPolicy()
        let revision = engine.revision()
        func measure(_ rings: String, crs: String = "EPSG:32611") throws -> Double {
            let input = """
            {"source":{"type":"wkt","source_crs":"\(crs)","wkt":"POLYGON(\(rings))"},
             "policy":{"method":"planar","processing_crs":"EPSG:32611","tolerance_m":0.01,"vertical_unit":"unknown"}}
            """
            let record = try JSONValue.parse(engine.inspectMeasurement(requestJson: input))
            return try #require(record["area_m2"]?.doubleValue)
        }
        let shell = "(500000 4500000,500010 4500000,500010 4500010,500000 4500010,500000 4500000)"
        let hole = "(500002 4500002,500002 4500004,500004 4500004,500004 4500002,500002 4500002)"
        let square = try measure(shell)
        let cutout = try measure(shell + "," + hole)
        #expect(abs(square - 100) < 0.001)
        #expect(abs(cutout - 96) < 0.001)
        #expect(throws: (any Error).self) { try measure(shell, crs: "") }
        #expect(try engine.measurementPolicy() == before)
        #expect(engine.revision() == revision)
    }
}
