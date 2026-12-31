// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import Testing
@testable import CartoAgent

struct StyleRequestTests {
    private let goal = "Give rivers more presence and leave the town names where I put them"
    private let layers = [(id: "1", name: "Rivers"), (id: "2", name: "Towns")]

    @Test func aReliefComparisonDoesNotBindTheTownsItIsMeantToEmphasize() {
        let request = StyleRequest("Soften the mountains so the towns stand out")
        #expect(request.targets(layers: layers, selection: ["2"]) == nil)
    }

    @Test func onlyNamedOrAttachedTargetsAreReused() {
        let request = StyleRequest(goal)
        #expect(request.targets(layers: layers, selection: ["2"]) == ["1"])
        #expect(request.targets(layers: layers + [("3", "Rivers")], selection: nil) == [])
        let selected = StyleRequest("Make the selected layers more prominent")
        #expect(selected.targets(layers: layers, selection: ["1", "2"]) == ["1", "2"])
        #expect(selected.targets(layers: layers, selection: nil) == [])
        #expect(!StyleRequest(#"Hide "make rivers more prominent""#).emphasis)
    }

    @Test func emphasisPrioritizesCurrentValuesAndPreservesBothVariants() throws {
        let bridge = try ToolBridge(invoker: Engine(), runID: UUID())
        let names = bridge.nextTurnTools(phase: .documentData, request: .init(text: goal)).map(\.name)
        #expect(Set(names.dropFirst(ControlToolName.all.count)) == [
            "agent_proposal_begin", "layer_tree_list", "style_simple_get", "layer_style_get", "label_override_list"
        ])
        let row = try #require(bridge.catalog.manifest.row(id: "agent.proposal.begin"))
        let step = #"{"operation":"style.simple.set","arguments":{"layer_id":"1","width":1.2}}"#
        let allowed = #"{"steps":[\#(step)]}"#
        #expect(bridge.turn.collaborationRefusal(row: row, argumentsJSON: allowed) == nil)
        let moved = #"{"steps":[\#(step)],"alternative_steps":[{"operation":"label.override.set","arguments":{"layer_id":"2"}}]}"#
        #expect(bridge.turn.collaborationRefusal(row: row, argumentsJSON: moved) != nil)
        #expect(!StyleRequest.onlyFeaturePaint(allowed.replacingOccurrences(of: "width", with: "opacity")))
    }

    @Test func adviceCannotBeTurnedIntoAnEditBySwitchingPhase() throws {
        let bridge = try ToolBridge(invoker: Engine(), runID: UUID())
        let request = RoutingRequest(text: "How could I make the rivers more prominent?")
        let tools = bridge.nextTurnTools(phase: .styleLabels, request: request)
        #expect(tools.contains { $0.name == "style_simple_get" })
        #expect(!tools.contains { $0.name == "agent_proposal_begin" })
        let switched = bridge.generationTools(phase: .styleLabels, request: .init(text: "style.simple.set"))
        #expect(!switched.contains { $0.name == "style_simple_set" })
        for id in ["style.simple.set", "agent.proposal.begin", "label.override.set"] {
            let row = try #require(bridge.catalog.manifest.row(id: id))
            #expect(bridge.turn.collaborationRefusal(row: row, argumentsJSON: "{}") != nil)
        }
    }

    @Test func explicitConstraintRequestKeepsItsApprovalPath() throws {
        let text = "Add an active preserve_manual_labels constraint for this map, lasting until revoked: " +
            "keep my manual label placements. Use agent.constraint.add and verify its constraint ID. Do not edit the map."
        let bridge = try ToolBridge(invoker: Engine(), runID: UUID())
        let tools = bridge.nextTurnTools(phase: .control, request: .init(text: text))
        #expect(tools.contains { $0.name == "agent_constraint_add" })
        let add = try #require(bridge.catalog.manifest.row(id: "agent.constraint.add"))
        #expect(bridge.turn.collaborationRefusal(row: add, argumentsJSON: "{}") == nil)
        let change = try #require(bridge.catalog.manifest.row(id: "layer.style.set_patch"))
        #expect(bridge.turn.collaborationRefusal(row: change, argumentsJSON: "{}") != nil)
        #expect(StyleRequest(text.replacingOccurrences(of: "agent.constraint.add", with: "‘agent.constraint.add’")).adviceOnly)
    }

    @Test func repairingOversetProtectsTheCopyAndTypeAcrossPhaseChanges() throws {
        let goal = "Set its frame to 300 by 90 points with 4 pt inset, vertically centered. " +
            "Verify it fits without editing the wording or font size."
        let bridge = try ToolBridge(invoker: Engine(), runID: UUID())
        _ = bridge.nextTurnTools(phase: .output, request: .init(text: goal))
        let tools = bridge.generationTools(phase: .output, request: .init(text: "art.text.set_frame"))
        #expect(tools.contains { $0.name == "art_text_set_frame" })
        let frame = try #require(bridge.catalog.manifest.row(id: "art.text.set_frame"))
        let content = try #require(bridge.catalog.manifest.row(id: "art.text.set"))
        #expect(bridge.turn.collaborationRefusal(row: frame, argumentsJSON: "{}") == nil)
        #expect(bridge.turn.collaborationRefusal(row: content, argumentsJSON: "{}") != nil)
        #expect(StyleRequest("How could I resize the text frame without editing the font?").adviceOnly)
        #expect(StyleRequest("Set its frame to 300 points without editing the font or the map.").adviceOnly)
        #expect(StyleRequest("Advice only. " + goal).adviceOnly)
    }

    @Test func boundedWidthDoesNotPayForOrStageAPlaybook() throws {
        let request = RoutingRequest(text: "Set Rivers stroke width to 2 points.")
        #expect(SkillDiscovery.choose(request.text) != .playbook("style-labels"))
        let bridge = try ToolBridge(invoker: Engine(), runID: UUID())
        let tools = bridge.nextTurnTools(phase: .styleLabels, request: request)
        #expect(tools.contains { $0.name == "style_simple_set" })
        #expect(!bridge.turn.requiresProposal)
    }
}
