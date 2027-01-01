// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import Testing
@testable import CartoAgent

@Suite(ConversationFixtureLifetime(), .serialized, .timeLimit(.minutes(1)))
struct SourceCompatibilityTests {
    let skill = "source-compatibility"
    let goal = "Can I compare last year's district counts with these boundaries across the entire county?"

    @Test func onlyDeliveredSourceComparisons() {
        for text in [goal, "Are these two sources compatible?", "Check source compatibility."] {
            #expect(SkillDiscovery.choose(text) == .playbook(skill))
        }
        for other in ["Which DEM fits my download budget?", "Can I take this map offline?",
                      "Join this table by district ID.", "Check source compatibility then join my layers."] {
            #expect(SkillDiscovery.choose(other) != .playbook(skill))
        }
    }

    @Test func deliveryDatesAreSeparateFromObservationsAndPublishedCoverage() throws {
        let schema = try JSONValue.parse(#"{"columns":[{"name":"district_id"}],"geometry_type":"Polygon","crs":"EPSG:4326"}"#)
        let descriptor = try JSONValue.parse(#"{"release":{"id":"R1"},"coverage":"global"}"#)
        let source = #"""
        {"dataset_id":"counties","release":{"id":"R1","date":"2025-01-03"},"retrieved_on":"2025-02-02",
         "requested_area":{"bounds":{"west":1,"south":2,"east":5,"north":6}},
         "delivered_area":{"west":1,"south":2,"east":5,"north":6},"completeness":{"kind":"complete"},
         "transformations":[],"imagery":{"scenes":[{"datetime":"2024-01-03"}]}}
        """#
        func read(_ s: String) throws -> SourceCompatibility.Evidence {
            .init(title: "Districts", schema: schema, snapshot: try JSONValue.parse(s), descriptor: descriptor)
        }
        let first = try read(source)
        #expect(first.blockers.isEmpty)
        // Each delivery fully covers its own request, but the second one
        // cannot support any part of the first county.
        let elsewhere = try read(source.replacingOccurrences(of: #""west":1"#, with: #""west":11"#)
            .replacingOccurrences(of: #""east":5"#, with: #""east":15"#))
        #expect(elsewhere.blockers.isEmpty)
        #expect(SourceCompatibility.conflicts(first, first).isEmpty)
        #expect(SourceCompatibility.conflicts(first, elsewhere).contains { $0.contains("do not overlap") })
        for fact in ["R1", "2024-01-03", "2025-01-03", "2025-02-02", "complete", "delivered 1.0, 2.0 to 5.0, 6.0"] {
            #expect(first.report.contains(fact))
        }
        let second = try read(source.replacingOccurrences(of: "[]", with: #"["District split","cut features to the area"]"#)
            .replacingOccurrences(of: #""delivered_area":{"west":1"#, with: #""delivered_area":{"west":3"#)
            .replacingOccurrences(of: "R1", with: "R2").replacingOccurrences(of: "complete\"", with: "partial\""))
        #expect(first.fields == second.fields)
        for risk in ["Clipped", "fall short", "crosswalk", "Release differs", "Incomplete"] {
            #expect(second.report.contains(risk))
        }
        let local = SourceCompatibility.Evidence(title: "Local", schema: schema, snapshot: nil, descriptor: descriptor)
        #expect(local.report.contains("Observation period unknown") && local.report.contains("delivered unknown"))
        #expect(!local.report.contains("R1"))
    }

    @Test func compareLocalDistrictsWithoutFetchingOrEditing() async throws {
        let f = try MapCheckFixture()
        let a = try f.layer("Counts"), b = try f.layer("Boundaries")
        try f.select([a, b])
        let project = try f.engine.projectJson(), revision = f.engine.revision(), undo = f.engine.canUndo()
        let result = try await f.run(goal, skill: skill, replies: ["District split"]) { question in
            #expect(question.question.contains(a) && question.question.contains(b))
            #expect(question.question.contains("entire county"))
        }
        #expect(result.stage == .completed, "\(result.message)")
        #expect(result.message.contains("crosswalk") && result.message.contains("Missing local provenance"))
        let ids = result.toolCompletions.map(\.operationID)
        #expect(ids.filter { $0 == "catalog.source.describe" }.count == 2)
        #expect(ids.allSatisfy { ["host.selection.get", "layer.tree.list", "catalog.source.list",
                                  "catalog.source.describe", "data.layer.describe"].contains($0) })
        let cancelled = try await f.run(goal, skill: skill, replies: ["Cancel"])
        #expect(cancelled.message.contains("Cancelled"))
        #expect(try f.engine.projectJson() == project)
        #expect(f.engine.revision() == revision && f.engine.canUndo() == undo)
    }

    @Test func blockStaleSelectionAndMapChanges() async throws {
        let f = try MapCheckFixture()
        let a = try f.layer("Counts"), b = try f.layer("Boundaries")
        try f.select([a, b])
        let selected = try await f.run(goal, skill: skill, replies: ["Unknown"]) { _ in try f.select([a]) }
        #expect(selected.stage == .failed && selected.message.contains("selection changed"))
        try f.select([a, b])
        let stale = try await f.run(goal, skill: skill, replies: ["Unknown"]) { _ in
            _ = try f.layer("New boundaries")
        }
        #expect(stale.stage == .failed && stale.message.contains("changed"))
    }
}
