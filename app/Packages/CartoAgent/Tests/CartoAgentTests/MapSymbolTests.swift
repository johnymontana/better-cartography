// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import Testing
@testable import CartoAgent

struct MapSymbolTests {
    @Test func distinctMarksNeedTheExistingSymbolsAndPresets() throws {
        let goal = "Distinguish open and seasonal trails, road classes and campsites"
        let layers = ["Road", "Campsites", "Trails", "Relief"].map { (id: $0, name: $0) }
        #expect(SkillDiscovery.choose(goal) == .playbook("map-symbols"))
        #expect(StyleRequest(goal).targets(layers: layers, selection: []) == ["Campsites", "Road", "Trails"])
        let bridge = try ToolBridge(invoker: Engine(), runID: UUID())
        let tools = bridge.nextTurnTools(phase: .styleLabels, request: .init(text: goal)).map(\.name)
        #expect(Set(tools.dropFirst(ControlToolName.all.count)) == [
            "agent_proposal_begin", "layer_tree_list", "layer_style_get", "style_symbol_default_get", "style_preset_list"
        ])
        let linked = bridge.generationTools(phase: .output, request: .init(text: "page.legend.get")).map(\.name)
        #expect(linked.contains("page_legend_get"))
        #expect(!linked.contains("page_legend_set"))
        #expect(SkillDiscovery.choose("Which projection fits the trail map?") == .playbook("projection-selection"))
    }

    @Test func testedFieldsLeaveFiltersAndUserArtworkUntouched() throws {
        let style = try JSONValue.parse(#"{"rules":[{"symbol":{"layers":[{"type":"stroke","width":1},{"type":"marker","size":6},{"type":"svg"},{"type":"stroke","width":{"sql":"w"}}]}}]}"#)
        func allows(_ path: String, _ value: String) throws -> Bool {
            let patch = try JSONValue.parse(#"[{"op":"add","path":"/rules/0/symbol/layers/\#(path)","value":\#(value)}]"#)
            return MapSymbols.permits(patch, style: style)
        }
        #expect(try allows("0/width", "1.7"))
        #expect(try allows("0/dash", "[6,4]"))
        #expect(try allows("1/shape", #""diamond""#))
        #expect(try allows("1/size", "10"))
        #expect(try !allows("0/dash", "[1,0]"))
        #expect(try !allows("1/shape", #""campsite""#))
        #expect(try !allows("2/size", "10"))
        #expect(try !allows("3/width", "2"))
        #expect(!MapSymbols.permits(try .parse(#"[{"op":"remove","path":"/rules/0/filter"}]"#), style: style))
    }
}
