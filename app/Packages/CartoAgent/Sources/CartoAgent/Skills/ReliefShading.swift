// Better Cartography — proprietary, see app/LICENSE.
import Foundation

/// A higher light makes slopes less contrasty. Follow only the actual shade
/// output and its active scale branches. Never replace the user's graph
/// with a stock preset, renumber a node or change an elevation operation.
public enum ReliefShading {
    static func matches(_ intent: String) -> Bool {
        let words = Set(intent.split { !$0.isLetter })
        guard !words.isDisjoint(with: ["mountains", "ridges", "relief", "hillshade", "terrain", "shading"]) else { return false }
        return ["soften ", "lighten ", "tone down ", "reduce the contrast of "].contains(where: intent.hasPrefix)
            || (intent.hasPrefix("make ") && ["less intense", "softer", "less prominent"].contains(where: intent.contains))
    }

    static func softened(_ value: JSONValue) -> JSONValue? {
        guard var graph = value.objectValue, graph["version"] == .integer(1),
              var nodes = graph["nodes"]?.arrayValue, nodes.count <= 128 else { return nil }
        func index(_ ref: JSONValue?) -> Int? {
            guard ref?["input"] == .string("node"), let id = ref?["id"]?.stringValue,
                  let i = nodes.firstIndex(where: { $0["id"] == .string(id) }),
                  nodes[i]["enabled"] == .bool(true) else { return nil }
            return i
        }
        guard let output = index(graph["output"]), let operation = nodes[output]["operation"],
              operation["type"] == .string("shade_to_color_v1"), let shade = index(operation["shade"]),
              let blend = nodes[shade]["operation"] else { return nil }
        var branches = Set<Int>()
        switch blend["type"]?.stringValue {
        case "scale_blend_shade_v1":
            guard let fine = index(blend["fine"]), let coarse = index(blend["coarse"]) else { return nil }
            branches = [fine, coarse]
        case "combine_shade_v1":
            // Sky visibility has no sun angle. Leave its sampling and the
            // blend weights alone, and adjust each contributing light once.
            guard let inputs = blend["inputs"]?.arrayValue, inputs.count <= 256 else { return nil }
            for input in inputs {
                guard let weight = input["weight"]?.doubleValue, weight.isFinite, weight >= 0 else { return nil }
                guard weight > 0 else { continue }
                guard let i = index(input["input"]) else { return nil }
                if nodes[i]["operation"]?["type"] != .string("horizon_sky_view_v1") { branches.insert(i) }
            }
            guard !branches.isEmpty else { return nil }
        default:
            branches = [shade]
        }
        for i in branches {
            guard var node = nodes[i].objectValue, var light = node["operation"]?.objectValue,
                  let type = light["type"]?.stringValue, ["classic", "multidirectional"].contains(type),
                  let angle = light["altitude_deg"]?.doubleValue, (0..<65).contains(angle) else { return nil }
            light["altitude_deg"] = .number(min(65, angle + 10))
            node["operation"] = .object(light)
            nodes[i] = .object(node)
        }
        graph["nodes"] = .array(nodes)
        return .object(graph)
    }

    public static func ready(_ reports: JSONValue, layer: String) -> Bool {
        let matches = (reports.arrayValue ?? []).filter { $0["layer"] == .string(layer) }
        guard matches.count == 1, let row = matches.first else { return false }
        return row["stage"] == .string("ready") && row["displayed_quality"] == .string("final")
            && row["quality"] == .string("final") && row["compatible_fallback"] == .bool(false)
            && row["diagnostic"]?.stringValue == nil
    }

    struct Hold: Error { let message: String; init(_ message: String) { self.message = message } }

    static func target(in tree: JSONValue) throws -> String {
        let layers = (tree.arrayValue ?? []).filter { $0["kind"] == .string("terrain") && $0["visible"] == .bool(true) }
        guard !layers.isEmpty else { throw Hold("Show a prepared elevation surface in Terrain first. No data was downloaded.") }
        guard layers.count == 1, let layer = layers.first, let id = layer["id"]?.stringValue else {
            throw Hold("Keep one relief layer visible so the target is clear.")
        }
        guard layer["locked"] == .bool(false), layer["assistant_protected"] != .bool(true) else {
            throw Hold("The relief is locked or protected. Its light was left unchanged.")
        }
        return id
    }

    /// The host computes a single candidate from verified reads in the
    /// normal serial action slot. Apply remains a separate native action.
    static func stage(bridge: ToolBridge, monitor: AgentRunMonitor) async -> String? {
        await bridge.turn.withActionSlot { revision in
            func inspect(_ id: String, _ args: JSONValue = .object([:])) throws -> JSONValue {
                guard let tool = bridge.catalog.tool(named: CapabilityManifest.toolName(for: id)),
                      tool.row.kind == "inspect", tool.row.isImplemented, monitor.currentRevision() == revision,
                      monitor.reserveWorkflowCall() else { throw Hold("A required read is unavailable or the view changed.") }
                let reply = tool.run(argumentsJSON: args.jsonText, expectedRevision: nil)
                guard case .success(revision, let result, _) = reply.outcome else {
                    throw Hold("Check \(id) before trying to soften this relief.")
                }
                return result
            }
            do {
                let tree = try inspect("layer.tree.list")
                let id = try target(in: tree)
                let args: JSONValue = .object(["layer_id": .string(id)])
                let summary = try inspect("terrain.layer.get", args)
                guard summary["layer_id"] == .string(id), summary["diagnostics"] == .array([]),
                      let document = summary["document"], document["processing"]?.objectValue != nil,
                      document["preprocessing"]?.objectValue != nil,
                      let scale = document["map_scale_denominator"]?.doubleValue, scale > 0,
                      let sources = document["sources"]?.arrayValue, !sources.isEmpty,
                      sources.allSatisfy({ $0["revision"] != nil && $0["revision"] != .null }) else {
                    throw Hold("Check source readiness, units and working scale in Terrain before changing the shading.")
                }
                let pipeline = try inspect("terrain.pipeline.get", args)
                let presets = try inspect("terrain.builtin_preset.list")
                let view = try inspect("view.scale.get", .object(["width": .integer(640), "height": .integer(480)]))
                guard presets.arrayValue?.isEmpty == false, let viewScale = view.doubleValue, viewScale > 0,
                      pipeline == document["pipeline"], let candidate = softened(pipeline) else {
                    throw Hold("Review the active light and scale in Terrain. A safe altitude change was not available.")
                }
                guard ready(try inspect("terrain.render_status.get"), layer: id) else {
                    throw Hold("Wait for the current Final relief in the canvas, then ask again. A stale or fallback view cannot be compared.")
                }
                let rationale = "Raise the active light by up to 10° for softer shadows. Ridges may look flatter. Check towns and rivers at 1∶\(scale.rounded().formatted()) and compare the 640 × 480 view at 1∶\(viewScale.rounded().formatted())."
                let step: JSONValue = .object(["operation": .string("terrain.pipeline.set"),
                    "arguments": .object(["layer_id": .string(id), "pipeline": candidate])])
                let proposal: JSONValue = .object(["title": .string("Soften shaded relief"), "rationale": .string(rationale),
                    "base_revision": .integer(Int64(clamping: revision)), "steps": .array([step])])
                guard bridge.turn.requiresRelief, bridge.turn.requiresProposal,
                      let tool = bridge.catalog.tool(named: "agent_proposal_begin"),
                      monitor.currentRevision() == revision, monitor.reserveWorkflowCall() else {
                    throw Hold("The map changed or the run has no room to stage this comparison.")
                }
                let outcome = bridge.turn.withReliefCandidate(proposal) {
                    tool.run(argumentsJSON: proposal.jsonText, expectedRevision: revision).outcome
                }
                guard case .success(revision, let result, _) = outcome, result["state"] == .string("previewing"),
                      monitor.snapshot.stagedProposal?.baseRevision == revision else {
                    throw Hold("A relief comparison was not staged. Check the source, lock and map revision.")
                }
                return nil
            } catch let error as Hold {
                return error.message
            } catch {
                return "Check the relief settings in Terrain."
            }
        }
    }
}
