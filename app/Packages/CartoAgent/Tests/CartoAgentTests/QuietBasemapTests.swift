// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import Testing
@testable import CartoAgent

struct QuietBasemapTests {
    let goal = "Keep the evacuation routes exactly as drawn. Push minor streets and background fills back, but leave crossings and towns easy to find."
    let args = #"{"layer_id":"s"}"#
    let row = #"{"id":"s","kind":"vector","name":"Streets","visible":true,"locked":false,"assistant_protected":false,"opacity":1}"#
    let stroke = ##"{"type":"stroke","color":"#111111","width":1.2}"##
    let change = #"{"operation":"layer.style.set_patch","arguments":{"layer_id":"s","patch":[{"op":"replace","path":"/rules/0/symbol/layers/0/width","value":0.75}]}}"#

    @Test func fixesSubjectAndBindsOnlyCompleteUniqueContextNames() throws {
        #expect(SkillDiscovery.choose(goal) == .playbook("quiet-basemap"))
        #expect(SkillDiscovery.choose("Make the main route thicker") == .playbook("style-labels"))
        let layers = ["Evacuation Routes", "Minor Streets", "Background Fills", "Crossings", "Streets"].map { (id: $0, name: $0) }
        let request = StyleRequest(goal)
        #expect(request.targets(layers: layers, selection: ["Crossings"]) == ["Background Fills", "Minor Streets"])
        #expect(request.targets(layers: layers + [("dup", "MINOR STREETS")], selection: nil) == [])
        let bridge = try ToolBridge(invoker: Engine(), runID: UUID())
        let tools = bridge.nextTurnTools(phase: .styleLabels, request: .init(text: goal)).map(\.name)
        #expect(Set(tools.dropFirst(ControlToolName.all.count)) == [
            "agent_proposal_begin", "layer_tree_list", "layer_style_get", "label_override_list", "art_tree_list"
        ])
        let switched = bridge.generationTools(phase: .output, request: .init(text: "art.frame_override.list")).map(\.name)
        #expect(switched.contains("art_frame_override_list"))
        #expect(!switched.contains("art_frame_override_set"))
    }

    func prepared(_ text: String = "push streets back, but keep towns") throws -> QuietBasemap {
        var proof = QuietBasemap(try #require(QuietBasemap.Request(text)))
        proof.note("layer.tree.list", arguments: "{}", result: try .parse("[\(row)]"), at: 3)
        proof.note("art.tree.list", arguments: "{}", result: .array([]), at: 3)
        proof.note("label.override.list", arguments: args, result: .array([]), at: 3)
        proof.note("layer.style.get", arguments: args, result: try style(stroke), at: 3)
        return proof
    }

    func style(_ symbols: String) throws -> JSONValue {
        try .parse(#"{"rules":[{"symbol":{"layers":[\#(symbols)]}}]}"#)
    }

    func proposal(_ step: String) -> String {
        #"{"base_revision":3,"steps":[\#(step)]}"#
    }

    @Test func aReplyCanProtectLandmarksButNeverAddAnEditableLayer() throws {
        var proof = try prepared("quiet streets")
        #expect(proof.refusal(proposal(change), at: 3) != nil)
        proof.protect("Keep towns and bridges")
        #expect(proof.refusal(proposal(change), at: 3) == nil)
        #expect(proof.refusal(proposal(change), at: 4) != nil)
        for alternate in [
            change.replacingOccurrences(of: #""s""#, with: #""towns""#),
            change.replacingOccurrences(of: "replace", with: "remove"),
            change.replacingOccurrences(of: "0.75", with: "2"),
            change.replacingOccurrences(of: "width", with: "dash"),
            #"{"operation":"layer.visibility.set","arguments":{"layer_id":"s","visible":false}}"#
        ] {
            let candidate = #"{"base_revision":3,"steps":[\#(change)],"alternative_steps":[\#(alternate)]}"#
            #expect(proof.refusal(candidate, at: 3) != nil)
        }
        proof.protect("Keep streets")
        #expect(proof.refusal(proposal(change), at: 3) != nil)
    }

    @Test func preserveNamedContextAcrossQuestionReplies() throws {
        for reply in ["Leave Streets unchanged", "Preserve Streets", "Keep “Streets”", "Streets"] {
            var proof = try prepared()
            proof.protect(reply)
            #expect(proof.refusal(proposal(change), at: 3) != nil)
        }
        var proof = try prepared("quiet streets")
        proof.protect("Streets")
        proof.protect("Keep towns")
        #expect(proof.refusal(proposal(change), at: 3) != nil)
    }

    @Test func inspectAllFramesAndRejectUnsafePaintOrLabels() throws {
        var proof = try prepared()
        proof.note("art.tree.list", arguments: "{}",
                   result: try .parse(#"[{"node":{"kind":{"type":"frame"},"id":"f"}}]"#), at: 3)
        #expect(proof.refusal(proposal(change), at: 3) != nil)
        for overridden in [true, false] {
            let layers = #"{"art_id":"f","layers":[{"layer_id":"s","frame_visible":true,"overridden":\#(overridden)}]}"#
            proof.note("art.frame_override.list", arguments: #"{"art_id":"f"}"#, result: try .parse(layers), at: 3)
            #expect((proof.refusal(proposal(change), at: 3) != nil) == overridden)
        }
        for unsafe in [
            stroke + #",{"type":"label"}"#,
            stroke.replacingOccurrences(of: "1.2", with: #"1.2,"gradient":{}"#),
            stroke.replacingOccurrences(of: ##""#111111""##, with: #"{"sql":"paint"}"#),
            stroke.replacingOccurrences(of: "1.2", with: #"{"sql":"size"}"#)
        ] {
            proof.note("layer.style.get", arguments: args, result: try style(unsafe), at: 3)
            #expect(proof.refusal(proposal(change), at: 3) != nil)
        }
        proof.note("layer.style.get", arguments: args, result: try style(stroke), at: 3)
        for field in ["locked", "assistant_protected"] {
            let unsafe = row.replacingOccurrences(of: "\"\(field)\":false", with: "\"\(field)\":true")
            proof.note("layer.tree.list", arguments: "{}", result: try .parse("[\(unsafe)]"), at: 3)
            #expect(proof.refusal(proposal(change), at: 3) != nil)
        }
    }

    @Test func opacityIsExplicitAndNeverFadesNames() throws {
        let lower = proposal(#"{"operation":"layer.opacity.set","arguments":{"layer_id":"s","opacity":0.82}}"#)
        let ordinary = try prepared()
        #expect(ordinary.refusal(lower, at: 3) != nil)
        var approved = try prepared("quiet streets with 82% opacity, but keep routes")
        #expect(approved.refusal(lower, at: 3) == nil)
        #expect(approved.refusal(lower.replacingOccurrences(of: "0.82", with: "0.5"), at: 3) != nil)
        approved.note("label.override.list", arguments: args, result: .array([.object([:])]), at: 3)
        #expect(approved.refusal(lower, at: 3) != nil)
    }
}
