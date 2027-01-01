// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import Testing
@testable import CartoAgent

@Suite(ConversationFixtureLifetime(), .serialized, .timeLimit(.minutes(2)))
struct AnalysisSensitivityTests {
    private let skill = "analysis-sensitivity"
    private let goal = "Which clinics fall within reach of a bus stop if I change the straight-line limit from 500 to 800 metres?"

    private func data(_ path: String) throws -> String {
        let location = URL(filePath: #filePath).deletingLastPathComponent()
            .appending(path: "../../../../../" + path).standardized
        return try String(contentsOf: location, encoding: .utf8)
    }

    private func clinics() throws -> (MapCheckFixture, String, String) {
        let f = try MapCheckFixture()
        let source = try f.layer("Clinics", data: data("evals/skills/data/sensitivity-clinics.geojson"))
        let other = try f.layer("Stops", data: data("evals/skills/data/sensitivity-stops.geojson"))
        try f.select([source])
        return (f, source, other)
    }

    @Test func inclusiveNearestUsesCompleteTotalsAndDiscardPreservesInputs() async throws {
        let (f, _, _) = try clinics()
        let before = try f.engine.projectJson()
        let result = try await f.run(goal, skill: skill, replies: ["Compare both", "Discard"])
        #expect(result.stage == .completed && result.sensitivity == nil, "\(result.message)")
        #expect(result.message.contains("500 m · 2 matched") && result.message.contains("800 m · 3 matched"))
        #expect(result.message.contains("Stable · C499, C500"))
        #expect(result.message.contains("New · C501") && result.message.contains("Excluded · C801"))
        #expect(result.message.contains("travel time"))
        #expect(result.toolCompletions.filter { $0.operationID == "data.derived.describe" }.count == 2)
        #expect(result.toolCompletions.filter { $0.operationID == "data.derived.preview" }.count == 2)
        #expect(try f.engine.projectJson() == before)
    }

    @Test func chosenFreshReportSupportsOneNativeAddAndUndo() async throws {
        let (f, primary, other) = try clinics()
        let revision = f.engine.revision()
        let originals = try [primary, other].map { try f.engine.getStyle(layerId: $0) }
        let result = try await f.run(goal, skill: skill, replies: ["Compare both", "Review second"])
        let run = try #require(result.skillReads.first?.key.runID)
        let offer = try #require(SpatialReview(summary: result, run: run))
        #expect(offer.source == primary && offer.selectedRows == [])
        let request = try #require(offer.request)
        #expect(request["process"]?["operation"]?["maximum"]?.doubleValue == 800)
        #expect(result.toolCompletions.filter { $0.operationID == "data.derived.preview" }.count == 3)
        #expect(!result.toolCompletions.contains { $0.operationID == "data.derived.apply" })
        #expect(f.engine.revision() == revision)
        #expect(SpatialReview(summary: result, run: UUID()) == nil)
        let report = try f.invoke("data.derived.preview", .object(["request": request]))
        let added = try f.invoke("data.derived.apply", .object(["report": report]))
        #expect(added["report"]?["process"]?["distance"]?["unmatched"] == .integer(1))
        #expect(f.engine.listLayers().count == 3 && f.engine.revision() == revision + 1)
        #expect(try f.engine.getStyle(layerId: primary) == originals[0])
        #expect(try f.engine.getStyle(layerId: other) == originals[1])
        _ = try f.engine.undo()
        #expect(Set(f.engine.listLayers().map(\.id)) == [primary, other])
    }

    @Test func withinAndCoveredByCountUniqueKeysAtTheBoundary() async throws {
        let f = try MapCheckFixture()
        let sites = try f.layer("Sites", data: data("testdata/m5.5/join-points.geojson"))
        _ = try f.layer("Zones", data: data("testdata/m5.5/join-zones.geojson"))
        try f.select([sites])
        let result = try await f.run("Compare within and covered by for sites in zones.", skill: skill,
                                     replies: ["Compare both", "Discard"])
        #expect(result.message.contains("3 matched") && result.message.contains("4 matched"), "\(result.message)")
        #expect(result.message.contains("New · corner") && result.message.contains("Neither · 1"))
    }

    @Test func sampledKeysDoNotReplaceFullCounts() async throws {
        let f = try MapCheckFixture()
        let records = (1...70).map { x in
            #"{"type":"Feature","properties":{"clinic_id":"C\#(100+x)"},"geometry":{"type":"Point","coordinates":[\#(500450+x),\#(4000000+x%2)]}}"#
        }.joined(separator: ",")
        let points = #"{"type":"FeatureCollection","crs":{"type":"name","properties":{"name":"EPSG:32631"}},"features":[\#(records)]}"#
        let sites = try f.layer("Clinics", data: points)
        _ = try f.layer("Stops", data: data("evals/skills/data/sensitivity-stops.geojson"))
        try f.select([sites])
        let result = try await f.run(goal, skill: skill, replies: ["Compare both", "Discard"])
        #expect(result.message.contains("50 matched") && result.message.contains("70 matched"), "\(result.message)")
        #expect(result.message.contains("Newly included · 20") && result.message.contains("Only sampled keys"))
        #expect(!result.message.contains("C170"))
    }

    @Test func projectionAndSelectionChangesPreventHandoff() async throws {
        let (f, primary, other) = try clinics()
        let result = try await f.run(goal, skill: skill, replies: ["Compare both", "Review first"]) { prompt in
            if prompt.options.contains("Review first") { try f.select([other]) }
        }
        #expect(result.stage == .failed && result.sensitivity == nil)
        try f.select([primary])
        let stale = try await f.run(goal, skill: skill, replies: ["Compare both"]) { _ in
            try f.engine.setLayerVisibility(id: other, visible: false)
        }
        #expect(stale.stage == .failed && stale.sensitivity == nil)
        #expect(!stale.toolCompletions.contains { $0.operationID == "data.derived.preview" })
    }

    @Test func removedSelectionDoesNotCompareTheRemainingLayer() async throws {
        let (f, primary, _) = try clinics()
        try f.engine.removeLayer(id: primary)
        try f.select([])
        let selection = try f.invoke("host.selection.get")
        #expect(selection["stale"]?.arrayValue?.first?["kind"] == .string("layer"))
        let result = try await f.run("Compare buffer radii of 50 and 100 metres.", skill: skill)
        #expect(result.message.contains("Select a primary vector layer"))
        #expect(!result.toolCompletions.contains { $0.operationID == "data.layer.describe" })
    }

    @Test func compareBuffersWithoutInventingMembershipAndRequireClearUnits() async throws {
        let (f, _, _) = try clinics()
        let result = try await f.run("Compare buffer radii of 50 and 100 metres.", skill: skill,
                                     replies: ["Compare both", "Discard"])
        #expect(result.message.contains("chord error") && !result.message.contains("matched"))
        for invalid in ["Compare buffers of 5 and 10.", "Compare nearest limits of 5 km and 10 m.",
                        "Compare nearest limits of 5 and 10 metres or kilometres.",
                        "Compare buffer radii of 5 and 10 km or miles.",
                        "Change nearest distance from -5 to 5 metres.", "Compare buffers of 5 and 5 m."] {
            #expect(throws: MapCheck.Block.self) { try AnalysisSensitivity.Scenarios(invalid) }
        }
        #expect(SkillDiscovery.choose("Draw one 500 m buffer around the trail.") == .playbook("distance-buffer"))
    }
}
