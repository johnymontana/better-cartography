// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import Testing
@testable import CartoAgent

struct LabelReviewTests {
    @Test func distinguishesIntentionalSuppressionFromBlockedAndClippedLabels() throws {
        let cases = [
            ("hidden_by_editor", "Hidden intentionally"),
            ("duplicate_name", "Duplicate suppressed by town:3"),
            ("outside_viewport", "Clipped by the view"),
            ("label_collision", "Blocked by town:3"),
            ("obstacle", "obstacle 17"),
            ("no_candidate", "No usable candidate geometry")
        ]
        for (reason, expected) in cases {
            let row = try JSONValue.parse(#"{"id":"town:7","reason":"\#(reason)","other_label":"town:3","obstacle":17}"#)
            let result = LabelReview.reason(row)
            #expect(result.contains(expected) && result.contains("town:7"))
        }
        for flag in ["truncated", "evidence_limited"] {
            let text = LabelReview.summary(.object([flag: .bool(true)]), collisions: .integer(0), scale: 50000)
            #expect(text.contains("Zoom closer"))
        }
    }

    @Test func absentRowsAndExpressionsAreNotEmptyNames() throws {
        let page = try JSONValue.parse(#"{"columns":[{"name":"name"}],"rows":[{"feature_id":12,"cells":["  "]},{"feature_id":13,"cells":["North"]}]}"#)
        #expect(LabelReview.isBlank(field: "name", feature: 12, page: page))
        #expect(!LabelReview.isBlank(field: "name", feature: 13, page: page))
        #expect(!LabelReview.isBlank(field: "name", feature: 14, page: page))
        #expect(!LabelReview.isBlank(field: "COALESCE(name, other)", feature: 12, page: page))
    }

    @Test func diagnosisAndRequestsToKeepPinsDoNotGrantRepair() throws {
        for goal in ["Why is this town missing?", "Fix overlapping labels but keep my pinned names"] {
            let bridge = try ToolBridge(invoker: Engine(), runID: UUID())
            let tools = bridge.nextTurnTools(phase: .styleLabels, request: .init(text: goal))
            #expect(bridge.turn.requiresAdviceOnly)
            #expect(!tools.contains { $0.name == "agent_proposal_begin_labels" })
            let repair = try #require(bridge.catalog.manifest.row(id: "agent.proposal.begin_labels"))
            #expect(bridge.turn.collaborationRefusal(row: repair, argumentsJSON: "{}") != nil)
        }
        let bridge = try ToolBridge(invoker: Engine(), runID: UUID())
        let repair = bridge.nextTurnTools(phase: .styleLabels, request: .init(text: "Fix overlapping labels"))
        #expect(repair.contains { $0.name == "agent_proposal_begin_labels" })
        #expect(!repair.contains { $0.name == "label_override_set" })
        #expect(SkillDiscovery.choose("Hide the layer named “Missing Labels”") == .direct)
    }
}
