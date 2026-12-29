// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import Testing
@testable import CartoAgent

struct NamePlacementTests {
    @Test func distinctFromReviewAndManualHide() throws {
        let goal = "Use full trail names in the detail map and shorter ones on the overview"
        #expect(SkillDiscovery.choose(goal) == .playbook("name-placement"))
        #expect(SkillDiscovery.choose("Why is my town missing?") == .playbook("label-review"))
        #expect(SkillDiscovery.choose("Hide only the selected country label.") != .playbook("name-placement"))
        let bridge = try ToolBridge(invoker: Engine(), runID: UUID())
        let tools = bridge.nextTurnTools(phase: .styleLabels, request: .init(text: goal)).map(\.name)
        #expect(Set(tools.dropFirst(ControlToolName.all.count)) == [
            "agent_proposal_begin", "layer_tree_list", "layer_style_get", "label_override_list", "data_layer_describe"
        ])
        let check = bridge.generationTools(phase: .styleLabels, request: .init(text: "style.sql.check")).map(\.name)
        #expect(check.contains("style_sql_check"))
        #expect(!check.contains("label_override_set"))
        // The wide Countries schema must not be carried through another
        // phase switch. Both SQL checks can use this same tool list.
        let together = bridge.generationTools(phase: .documentData,
            request: .init(text: "data.layer.describe style.sql.check")).map(\.name)
        #expect(together.contains("data_layer_describe"))
        #expect(together.contains("style_sql_check"))
        #expect(together.contains("agent_proposal_begin"))
        #expect(!together.contains("layer_style_set_patch"))
    }

    @Test func noOverlapGapInventedNamesOrExistingLabelReplacement() throws {
        let path = URL(filePath: #filePath).deletingLastPathComponent()
            .appending(path: "../../../../../evals/skills/mocks/sk1108a-regions.mock.json").standardized
        let config = try JSONValue.parse(String(contentsOf: path, encoding: .utf8))
        let calls = try #require(config["script"]?.arrayValue?.compactMap { $0.arrayValue?.first })
        let proposal = try #require(calls.last?["arguments"]?.jsonText)
        let id = #"{"layer_id":"$layer:Countries"}"#
        var review = NamePlacement()
        review.observe("label.override.list", arguments: id, result: .array([]), at: 3)
        review.observe("layer.style.get", arguments: id,
                       result: try .parse(#"{"rules":[{"symbol":{"layers":[{"type":"fill"}]}}]}"#), at: 3)
        for call in calls where call["tool"] == .string("style_sql_check") {
            #expect(!review.permits(proposal, at: 3))
            review.observe("style.sql.check", arguments: try #require(call["arguments"]?.jsonText), result: .null, at: 3)
        }
        #expect(review.permits(proposal, at: 3))
        #expect(!review.permits(proposal, at: 4))
        for (existing, invalid) in [("25000.000000000004","25000"),("25000.000000000004","25001"),
                                    ("ABBREV","invented"),("/rules/-","/rules/0"),("layer.style.set_patch","layer.style.set")] {
            #expect(!review.permits(proposal.replacingOccurrences(of: existing, with: invalid), at: 3))
        }
        review.observe("layer.style.get", arguments: id,
                       result: try .parse(#"{"rules":[{"symbol":{"layers":[{"type":"label"}]}}]}"#), at: 4)
        #expect(!review.permits(proposal, at: 4))
    }
}
