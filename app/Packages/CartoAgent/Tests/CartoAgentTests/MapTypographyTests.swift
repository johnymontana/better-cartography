// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import Testing
@testable import CartoAgent

struct MapTypographyTests {
    @Test func typeSystemBindsOnlyNamedLayersAndKeepsTheControlSurface() throws {
        let goal = "Give the towns, rivers and lakes a consistent type system"
        #expect(SkillDiscovery.choose(goal) == .playbook("map-typography"))
        let layers = ["Towns", "Rivers", "Lakes", "Relief"].map { (id: $0, name: $0) }
        #expect(StyleRequest(goal).targets(layers: layers, selection: ["Relief"]) == ["Lakes", "Rivers", "Towns"])
        let bridge = try ToolBridge(invoker: Engine(), runID: UUID())
        let names = bridge.nextTurnTools(phase: .styleLabels, request: .init(text: goal)).map(\.name)
        #expect(Set(names.dropFirst(ControlToolName.all.count)) == [
            "agent_proposal_begin", "layer_tree_list", "layer_style_get", "data_layer_describe", "label_override_list"
        ])
        #expect(bridge.turn.requiresProposal)
        let change = try #require(bridge.catalog.manifest.row(id: "layer.style.set_patch"))
        #expect(bridge.turn.collaborationRefusal(row: change, argumentsJSON: "{}") != nil)
        for direct in ["Hide ‘Type system’", "Increase the town label size.",
                       "Hide only the selected country label. Keep the Countries layer visible and preserve all other manual label fields."] {
            #expect(SkillDiscovery.choose(direct) != .playbook("map-typography"))
            #expect(!StyleRequest(direct).typography)
        }
    }

    @Test func houseGuideAndCurrentLabelReadsBindBothVariants() throws {
        let args = #"{"layer_id":"layer"}"#
        let value = #"{"weight":600,"italic":false}"#
        let step = #"{"operation":"layer.style.set_patch","arguments":{"layer_id":"layer","patch":[{"op":"add","path":"/rules/0/symbol/layers/1/font","value":\#(value)}]}}"#
        func request(_ variant: String) -> String { #"{"steps":[\#(step)],"alternative_steps":[\#(variant)]}"# }
        var review = MapTypography()
        review.retainGuide("our guide forbids italics")
        let style = #"{"rules":[{"symbol":{"layers":[{"type":"marker"},{"type":"label","size":9}]}}]}"#
        review.note("layer.style.get", arguments: args, result: try .parse(style), at: 4)
        #expect(!review.permits(request(step), at: 4))
        review.note("label.override.list", arguments: args, result: .array([]), at: 4)
        #expect(review.permits(request(step), at: 4))
        #expect(!review.permits(request(step), at: 5))
        for (key, replacement) in [("false", "true"), ("/font", "/text"), ("layers/1", "layers/0"),
                                   ("layer.style.set_patch", "label.override.set"), ("add", "remove"),
                                   (value, #"{"weight":500,"italic":false,"family":"Missing 1107"}"#)] {
            #expect(!review.permits(request(step.replacingOccurrences(of: key, with: replacement)), at: 4))
        }
    }

    @Test func addingALabelRequiresARealColumnAndNeverArbitrarySQL() throws {
        var review = MapTypography()
        let args = #"{"layer_id":"layer"}"#
        let style = try JSONValue.parse(#"{"rules":[{"symbol":{"layers":[{"type":"fill"}]}}]}"#)
        review.note("layer.style.get", arguments: args, result: style, at: 4)
        review.note("label.override.list", arguments: args, result: .array([]), at: 4)
        let request = ##"{"steps":[{"operation":"layer.style.set_patch","arguments":{"layer_id":"layer","patch":[{"op":"add","path":"/rules/0/symbol/layers/-","value":{"type":"label","text":{"sql":"name"},"size":11,"color":"#005588","font":{"weight":400,"italic":true}}}]}}]}"##
        #expect(!review.permits(request, at: 4))
        review.note("data.layer.describe", arguments: args,
                    result: try .parse(#"{"columns":[{"name":"name"}]}"#), at: 4)
        #expect(review.permits(request, at: 4))
        #expect(!review.permits(request.replacingOccurrences(of: "name", with: "upper(name)"), at: 4))
    }
}
