// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import Testing
@testable import CartoAgent

struct ReliefShadingTests {
    @Test func allBuiltinsKeepEveryFrequencyAndLightDirection() throws {
        let engine = Engine()
        let reply = try engine.invoke(operationId: "terrain.builtin_preset.list", argumentsJson: "{}",
                                      expectedRevision: nil, idempotencyKey: nil)
        guard case .success(_, let payload, _) = Outcome.decode(reply) else {
            Issue.record("Missing terrain presets"); return
        }
        let presets = try #require(payload.arrayValue)
        #expect(presets.count >= 6)
        for preset in presets {
            let original = try #require(preset["pipeline"])
            let new = try #require(ReliefShading.softened(original))
            let before = try #require(original["nodes"]?.arrayValue)
            let after = try #require(new["nodes"]?.arrayValue)
            #expect(original["output"] == new["output"])
            try #require(before.count == after.count)
            let edits = before.indices.filter { before[$0] != after[$0] }
            #expect(edits.count == 2)
            for index in edits {
                var node = try #require(before[index].objectValue)
                var op = try #require(node["operation"]?.objectValue)
                let oldAngle = try #require(op["altitude_deg"]?.doubleValue)
                op["altitude_deg"] = .number(min(oldAngle + 10, 65))
                node["operation"] = .object(op)
                #expect(after[index] == .object(node))
            }
        }
    }

    @Test func hiddenLockedOrProtectedReliefCannotBeTargeted() throws {
        let entry = #"{"id":"r","kind":"terrain","visible":true,"locked":false,"assistant_protected":false}"#
        let layer = try JSONValue.parse(entry)
        #expect(try ReliefShading.target(in: .array([layer])) == "r")
        for key in ["visible", "locked", "assistant_protected"] {
            var fields = try #require(layer.objectValue)
            fields[key] = .bool(key != "visible")
            let invalid = JSONValue.object(fields)
            #expect(throws: ReliefShading.Hold.self) { try ReliefShading.target(in: .array([invalid])) }
        }
        #expect(throws: ReliefShading.Hold.self) { try ReliefShading.target(in: .array([layer, layer])) }
        #expect(throws: ReliefShading.Hold.self) { try ReliefShading.target(in: .array([])) }
    }

    @Test func finalRequiresAnActualDisplayedTargetNotAQueuedFallback() throws {
        let current = #"[{"layer":"r","stage":"ready","quality":"final","displayed_quality":"final","compatible_fallback":false}]"#
        #expect(ReliefShading.ready(try JSONValue.parse(current), layer: "r"))
        #expect(!ReliefShading.ready(try JSONValue.parse(current), layer: "other"))
        for (field, replacement) in [("ready", "queued"), ("final", "preview"), ("false", "true")] {
            let report = try JSONValue.parse(current.replacingOccurrences(of: field, with: replacement))
            #expect(!ReliefShading.ready(report, layer: "r"))
        }
        #expect(ReliefShading.softened(.object([:])) == nil)
    }

    @Test func broadGoalNeverOpensAnAlternateWritePath() throws {
        let goal = "Soften the mountains so the towns stand out"
        #expect(SkillDiscovery.choose(goal) == .playbook("relief-shading"))
        let bridge = try ToolBridge(invoker: Engine(), runID: UUID())
        _ = bridge.nextTurnTools(phase: .terrain, request: .init(text: goal))
        #expect(bridge.turn.requiresProposal && bridge.turn.requiresRelief)
        for id in ["terrain.pipeline.set", "agent.proposal.begin", "terrain.preset.apply", "layer.opacity.set"] {
            let row = try #require(bridge.catalog.manifest.row(id: id))
            #expect(bridge.turn.collaborationRefusal(row: row, argumentsJSON: "{}") != nil)
        }
    }
}
