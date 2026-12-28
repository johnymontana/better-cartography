// Better Cartography — proprietary, see app/LICENSE.
import Foundation
import Testing
@testable import CartoAgent

struct VisualHierarchyTests {
    let goal = "Make the rivers the first thing I see, but retain the mountains"

    @Test func separatesEmphasisAndTypographicRequests() {
        #expect(SkillDiscovery.choose(goal) == .playbook("visual-hierarchy"))
        #expect(SkillDiscovery.choose("Make the lakes stand out.") == .playbook("style-labels"))
        #expect(SkillDiscovery.choose("Give rivers more presence and leave the town names where I put them") == .playbook("style-labels"))
        #expect(SkillDiscovery.choose("Give this map a type hierarchy.") == .playbook("map-typography"))
        #expect(SkillDiscovery.choose("Hide ‘visual hierarchy’") == .direct)
        #expect(StyleRequest("How could I make Countries the first thing I see?").adviceOnly)
    }

    @Test func bothVariantsRespectBackgroundAndRevision() throws {
        let subjects = [(id:"r", name:"Rivers"), (id:"t", name:"Mountains")]
        let request = StyleRequest(goal)
        #expect(request.targets(layers: subjects, selection: ["t"]) == ["r"])
        var proof = VisualHierarchy(request: request)
        let read = try JSONValue.parse(#"[{"id":"r","name":"Rivers","visible":true,"locked":false},{"id":"t","name":"Mountains","visible":true,"locked":false}]"#)
        proof.note("layer.tree.list", arguments: "{}", result: read, at: 1)
        let step = #"{"operation":"style.simple.set","arguments":{"layer_id":"r","width":1.3}}"#
        func proposal(_ variant: String) -> String { #"{"steps":[\#(step)],"alternative_steps":[\#(variant)]}"# }
        #expect(!proof.permits(proposal(step), at: 1))
        for id in ["r","t"] {
            proof.note("layer.style.get", arguments: #"{"layer_id":"\#(id)"}"#, result: .object([:]), at: 1)
        }
        #expect(proof.permits(proposal(step), at: 1))
        #expect(!proof.permits(proposal(step), at: 2))
        for invalid in [
            #"{"operation":"layer.visibility.set","arguments":{"layer_id":"r","visible":false}}"#,
            #"{"operation":"layer.opacity.set","arguments":{"layer_id":"r","opacity":0}}"#,
            #"{"operation":"style.simple.set","arguments":{"layer_id":"t","width":1}}"#,
            #"{"operation":"label.override.remove","arguments":{"layer_id":"r","feature_id":1}}"#
        ] {
            #expect(!proof.permits(proposal(invalid), at: 1))
        }
        let locked = try JSONValue.parse(read.jsonText.replacingOccurrences(of: "false", with: "true"))
        proof.note("layer.tree.list", arguments: "{}", result: locked, at: 1)
        #expect(!proof.permits(proposal(step), at: 1))
    }
}
