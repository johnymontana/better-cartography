import CartoEngine
import Foundation
import FoundationModels
import Testing
@testable import CartoAgent

struct ProposalRoutingTests {
    @Test func explicitCompoundValuesStayDirectAndSubjectiveDesignStages() {
        for text in ["Set Countries blue and Trail stroke width to 2 pt", "Rename Countries to Land and set opacity to 0.5", "List the layers", "Describe this DEM source", "Make the river stroke thinner"] {
            #expect(PhaseRouter.collaborationRoute(for: .init(text: text)) == .direct, "\(text)")
        }
        for text in ["Make this visitor map easier to read", "Improve the terrain colors", "Make the map nicer", "Make this trail stand out for print", "Restyle this map"] {
            #expect(PhaseRouter.collaborationRoute(for: .init(text: text)) == .proposal, "\(text)")
        }
    }
    @Test func switchDiscoveryAndDirectCatalogCannotBypassTheTrustedGoal() throws {
        let (engine, layer, directory) = try BridgeFixtures.engineWithSquare()
        _ = directory
        let bridge = try ToolBridge(invoker: engine, runID: UUID())
        let before = try engine.projectJson()
        let tools = bridge.generationTools(phase: .styleLabels, request: .init(text: "Make this map easier to read"))
        #expect(tools.count <= PhaseRouter.maximumTools)
        #expect(Array(tools.prefix(5)).map(\.name) == ControlToolName.all)
        #expect(tools.dropFirst(5).allSatisfy { tool in
            guard let row = bridge.catalog.tool(named: tool.name)?.row else { return false }
            return row.kind == "inspect" || row.id == "agent.proposal.begin"
        })
        let phase = SwitchPhaseTool(ranking: bridge.router.ranking, state: bridge.controls, turn: bridge.turn)
        let answer = phase.switchPhase(to: "style_labels", reason: "Read style.simple.get before preparing the proposal")
        let next = try #require(bridge.controls.takePhaseSwitch())
        #expect(bridge.generationTools(for: next).map(\.name) == next.toolNames)
        #expect(answer.contains("agent_proposal_begin"))
        #expect(next.toolNames.contains("style_simple_get"), "the real current-value read survives the sticky proposal route")
        for (id, arguments) in [
            ("layer.opacity.set", #"{"layer_id":"\#(layer.id)","opacity":0.3}"#),
            ("agent.changeset.begin", #"{"operation_id":"bypass","label":"Bypass","reads":[],"steps":[{"operation":"layer.opacity.set","arguments":{"layer_id":"\#(layer.id)","opacity":0.3}}]}"#),
            ("capability.registry.run", #"{"id":"layer.opacity.set","arguments":{"layer_id":"\#(layer.id)","opacity":0.3}}"#)
        ] {
            let tool = try #require(bridge.catalog.tool(named: CapabilityManifest.toolName(for: id)))
            #expect(tool.invoke(argumentsJSON: arguments).outcome.tag == "denied", "\(id)")
        }
        let read = try #require(bridge.catalog.tool(named: "layer_tree_list"))
        #expect(read.invoke(argumentsJSON: "{}").outcome.tag == "success")
        #expect(try engine.projectJson() == before)
        #expect(bridge.turn.requiresProposal)
    }
}
