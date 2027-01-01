// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import Testing
@testable import CartoAgent

@Suite(ConversationFixtureLifetime(), .serialized, .timeLimit(.minutes(1)))
struct MapComparisonTests {
    private let skill = "map-comparison"
    private let goal = "Compare vacancy across these two years. Has the pattern really changed?"

    private func data(_ year: Int) throws -> String {
        let file = URL(filePath: #filePath).deletingLastPathComponent()
            .appending(path: "../../../../../evals/skills/data/vacancy-\(year).geojson").standardized
        return try String(contentsOf: file, encoding: .utf8)
    }

    @discardableResult
    private func classify(_ f: MapCheckFixture, _ year: Int, cuts: [Int64], divisor: String? = nil) throws -> String {
        let id = try f.layer("Districts \(year)", data: data(year))
        let spec: JSONValue = .object([
            "value_sql": .string("vacancy_pct"), "denominator_sql": divisor.map(JSONValue.string) ?? .null,
            "method": .string("manual"), "breaks": .array(cuts.map(JSONValue.integer)),
            "classes": .integer(Int64(cuts.count + 1)), "units": .string("%"),
            "low": .string("#e6f4f2"), "high": .string("#133d60"),
            "null_color": .string("#d6d6d6"), "invalid_color": .string("#aa2489")
        ])
        let result = try f.invoke("style.thematic.preview", .object(["layer_id": .string(id), "spec": spec]))
        let review = try #require(result["review"])
        try f.invoke("style.thematic.apply", .object(["layer_id": .string(id), "review": review]))
        return id
    }

    @Test func detectFalseSwitchByIDAcrossReorderedRecordsAndDecline() async throws {
        let f = try MapCheckFixture()
        try classify(f, 2010, cuts: [10, 20])
        try classify(f, 2020, cuts: [12, 24])
        let before = try f.engine.projectJson()
        let result = try await f.run(goal, skill: skill, replies: ["Sources verified", "Keep both maps"])
        #expect(result.stage == .completed, "\(result.message)")
        #expect(result.message.contains("False color change · 002 at 10 % stays in class 2"))
        #expect(result.message.contains("3 higher, 0 lower, 1 unchanged, 2 unchecked"))
        #expect(result.message.contains("missing 1, invalid 1"))
        #expect(result.message.contains("counts [1, 2, 1]"))
        #expect(result.message.contains("undefined at zero"))
        #expect(result.message.contains("Proofs unverified"))
        #expect(result.toolCompletions.filter { $0.operationID == "style.thematic.preview" }.count == 3)
        #expect(!result.toolCompletions.contains { $0.operationID == "style.thematic.apply" })
        #expect(try f.engine.projectJson() == before)
    }

    @Test func explicitApprovalChangesOnlyReceiverAndRechecksBothProofs() async throws {
        let page = try PageSkillFixture()
        let f = try MapCheckFixture(engine: page.engine)
        let first = try classify(f, 2010, cuts: [10, 20])
        let second = try classify(f, 2020, cuts: [12, 24])
        for hidden in [second, first] {
            let id = try page.page()
            let frame = try page.frame(id, scale: 4_000_000)
            try f.invoke("art.frame_override.set", .object([
                "art_id": .string(frame), "layer_id": .string(hidden), "visible": .bool(false)
            ]))
            try f.invoke("page.legend.add", .object([
                "page_id": .string(id), "frame": .string(frame), "entries_policy": .string("visible_in_frame"),
                "at_pt": .array([.integer(36), .integer(420)])
            ]))
        }
        let revision = f.engine.revision()
        let earlier = try f.engine.getStyle(layerId: first)
        let later = try f.engine.getStyle(layerId: second)
        // An assistant run's classification change always waits for the
        // engine's own approval. Deny keeps both styles. Allow runs the exact request.
        let declined = try await f.run("Compare district rates between periods.", skill: skill,
                                       replies: ["Sources verified", "Apply to later year"],
                                       approval: .init(operation: "style.thematic.apply", allow: false))
        #expect(declined.stage == .cancelled, "\(declined.message)")
        #expect(try f.engine.getStyle(layerId: first) == earlier)
        #expect(f.engine.revision() == revision)
        #expect(try f.engine.getStyle(layerId: second) == later)
        let result = try await f.run("Compare district rates between periods.", skill: skill,
                                     replies: ["Sources verified", "Apply to later year"],
                                     approval: .init(operation: "style.thematic.apply", allow: true))
        #expect(result.stage == .completed && result.message.contains("Undo"), "\(result.message)")
        #expect(result.message.contains("revision \(revision + 1)"), "\(result.message)")
        #expect(f.engine.revision() == revision + 1)
        #expect(try f.engine.getStyle(layerId: first) == earlier)
        #expect(try f.engine.getStyle(layerId: second) != later)
        let again = try await f.run(goal, skill: skill, replies: ["Sources verified"])
        #expect(again.message.contains("Both keys match") && again.message.contains("Unchanged · 002"), "\(again.message)")
        #expect(again.message.contains("Frames match") && again.message.contains("Both legends list"))
        #expect(again.toolCompletions.filter { $0.operationID == "page.legend.get" }.count == 2)
        #expect(again.toolCompletions.filter { $0.operationID == "style.thematic.preview" }.count == 3)
        #expect(f.engine.revision() == revision + 1)
        _ = try f.engine.undo()
        #expect(try f.engine.getStyle(layerId: second) == later)
    }

    @Test func editWhileApprovalCardIsOpenInvalidatesTheExactRequest() async throws {
        let f = try MapCheckFixture()
        let first = try classify(f, 2010, cuts: [10, 20])
        let second = try classify(f, 2020, cuts: [12, 24])
        let original = try f.engine.getStyle(layerId: second)
        let revision = f.engine.revision()
        let result = try await f.run(goal, skill: skill, replies: ["Sources verified", "Apply to later year"],
                                     approval: .init(operation: "style.thematic.apply", allow: true) {
            try f.engine.setLayerVisibility(id: first, visible: false)
        })
        #expect(result.stage == .failed)
        #expect(!result.message.contains("Applied the fixed key"))
        #expect(f.engine.revision() == revision + 1)
        #expect(try f.engine.getStyle(layerId: second) == original)
    }

    @Test(arguments: [false, true])
    func emptyBinsStayAndDifferentFrameScalesOrPageRotationsNeedReview(rotate: Bool) async throws {
        let page = try PageSkillFixture()
        let f = try MapCheckFixture(engine: page.engine)
        let first = try classify(f, 2010, cuts: [10, 20, 40])
        let second = try classify(f, 2020, cuts: [10, 20, 40])
        for hidden in [second, first] {
            let id = try page.page()
            let frame = try page.frame(id, scale: !rotate && hidden == first ? 500_000 : 750_000)
            if rotate && hidden == first {
                _ = try f.engine.artTransform(requestJson:
                    #"{"art_ids":["\#(frame)"],"op":{"type":"rotate","angle_deg":30}}"#)
            }
            try f.invoke("art.frame_override.set", .object([
                "art_id": .string(frame), "layer_id": .string(hidden), "visible": .bool(false)
            ]))
            try f.invoke("page.legend.add", .object([
                "page_id": .string(id), "frame": .string(frame), "at_pt": .array([.integer(36), .integer(420)])
            ]))
        }
        let result = try await f.run(goal, skill: skill, replies: ["Sources verified"])
        #expect(result.message.contains("counts [1, 2, 1, 0]") && result.message.contains("Proofs differ"))
    }

    @Test func incompatibleDenominatorsAndUnverifiedBoundariesDoNotReachPreview() async throws {
        let f = try MapCheckFixture()
        try classify(f, 2010, cuts: [10, 20], divisor: "households")
        try classify(f, 2020, cuts: [12, 24], divisor: "residents")
        let before = try f.engine.projectJson()
        let declined = try await f.run(goal, skill: skill, replies: ["Unknown or incompatible"]) {
            #expect($0.question.contains("cannot prove common boundaries"))
        }
        #expect(declined.message.contains("No trend established"))
        let refused = try await f.run(goal, skill: skill, replies: ["Sources verified"])
        #expect(refused.stage == .failed && refused.message.contains("denominator"))
        #expect(!refused.toolCompletions.contains { $0.operationID == "style.thematic.preview" })
        #expect(try f.engine.projectJson() == before)
    }

    @Test func missingVintageOrDuplicateIDStopsTheCheck() async throws {
        for invalid in [try data(2020).replacingOccurrences(of: "\"year\"", with: "\"other\""),
                        try data(2020).replacingOccurrences(of: "\"002\"", with: "\"001\"")] {
            let f = try MapCheckFixture()
            _ = try f.layer("Earlier", data: data(2010))
            _ = try f.layer("Later", data: invalid)
            let result = try await f.run(goal, skill: skill)
            #expect(result.stage == .failed && result.message.contains("No trend"))
            #expect(!result.toolCompletions.contains { $0.operationID == "style.thematic.query_binding" })
        }
    }

    @Test func staleReplyAndDirectModelWritesAreDenied() async throws {
        let f = try MapCheckFixture()
        let first = try classify(f, 2010, cuts: [10, 20])
        let second = try classify(f, 2020, cuts: [12, 24])
        let original = try f.engine.getStyle(layerId: second)
        let stale = try await f.run(goal, skill: skill, replies: ["Sources verified", "Apply to later year"]) {
            if $0.options.contains("Apply to later year") { try f.engine.setLayerVisibility(id: first, visible: false) }
        }
        #expect(stale.stage == .failed)
        #expect(try f.engine.getStyle(layerId: second) == original)
        let bridge = try ToolBridge(invoker: f.engine, runID: UUID())
        _ = bridge.nextTurnTools(phase: .documentData, request: .init(text: goal))
        for op in ["style.thematic.apply", "style.thematic.remove_binding", "layer.visibility.set"] {
            let row = try #require(bridge.catalog.manifest.row(id: op))
            #expect(bridge.turn.collaborationRefusal(row: row, argumentsJSON: "{}") != nil)
        }
        #expect(SkillDiscovery.choose("Change the vacancy map palette.") == .playbook("map-color"))
        #expect(SkillDiscovery.choose("Shade districts by vacancy rate.") == .playbook("thematic-fill"))
    }
}
