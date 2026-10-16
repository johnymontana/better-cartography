// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import FoundationModels
import Testing
@testable import CartoAgent

/// The bridge's tools through a real `LanguageModelSession` driven by the scripted fake
/// model (#502): the session parses each scripted tool call against the tool's runtime
/// schema, runs it, and records its prompt representation as the transcript's tool
/// output. This proves the plumbing, not how any real model chooses tools (#48/#511).
struct FakeProviderRoutingTests {
    /// Every tool output of a result's transcript, by tool name.
    static func outputs(_ result: GenerationResult) -> [(tool: String, text: String)] {
        result.transcript.compactMap { entry -> (String, String)? in
            guard case .toolOutput(let output) = entry else { return nil }
            let text = output.segments.compactMap { segment -> String? in
                if case .text(let text) = segment { return text.content }
                return nil
            }.joined(separator: "\n")
            return (output.toolName, text)
        }
    }

    static func run(_ calls: [(String, String)], bridge: ToolBridge, phase: ToolPhase, text: String,
                    presentation: GoalPlanPresentation = .needsPlan) async throws -> GenerationResult {
        // One model turn per call, so calls run in order; then the answer.
        let script = calls.map { FakeTurn(steps: [.toolCall(name: $0.0, argumentsJSON: $0.1)]) }
            + [FakeTurn(steps: [.text("Done.")])]
        let provider = Fixtures.textProvider(script)
        bridge.beginTurn()
        let tools = bridge.generationTools(phase: phase, request: RoutingRequest(text: text), presentation: presentation)
        for (name, _) in calls {
            #expect(tools.contains { $0.name == name }, "\(name) is routed to \(phase)")
        }
        return try await provider.generate(GenerationRequest(instructions: "You edit a map.", prompt: Prompt(text),
                                                             tools: tools)).result()
    }

    @Test func discoveryListsAPhasesDomain() async throws {
        let bridge = try ToolBridge(invoker: Engine(), runID: UUID())
        let result = try await Self.run([
            ("discover_capabilities", #"{"domain": "terrain"}"#),
            ("discover_capabilities", #"{"domain": "terrain", "state": "unavailable"}"#),
            ("discover_capabilities", #"{"query": "contour lines"}"#),
        ], bridge: bridge, phase: .terrain, text: "what can you do with terrain?")
        let outputs = Self.outputs(result)
        #expect(outputs.map(\.tool) == Array(repeating: "discover_capabilities", count: 3))
        // Bounded: 40 lines and a note of how many more the filters left out.
        let framed = outputs[0].text.split(separator: "\n")
        #expect(framed.first == Substring("operation_key: \(OperationKey(runID: bridge.turn.runID, index: 1))"))
        let lines = framed.dropFirst()
        #expect(lines.count == DiscoverCapabilitiesTool.lineLimit + 1)
        #expect(lines.dropLast().allSatisfy { $0.hasPrefix("terrain_") })
        #expect(lines.last?.hasPrefix("… ") == true)
        // Terrain v2 says so.
        let framedUnavailable = outputs[1].text.split(separator: "\n")
        #expect(framedUnavailable.first == Substring("operation_key: \(OperationKey(runID: bridge.turn.runID, index: 2))"))
        let unavailable = framedUnavailable.dropFirst()
        #expect(!unavailable.isEmpty && unavailable.allSatisfy { $0.contains("[unavailable (M3.5 #317/#318/#477), ") })
        #expect(outputs[1].text.contains("terrain_retouch_apply — "))
        #expect(outputs[2].text.contains("terrain_contours_run — "))
        #expect(result.text == "Done.")
    }

    @Test func theLayerListReachesTheTranscriptWithIds() async throws {
        let (engine, layer, directory) = try BridgeFixtures.engineWithSquare()
        _ = directory
        let bridge = try ToolBridge(invoker: engine, runID: UUID())
        let result = try await Self.run([("layer_tree_list", "{}")], bridge: bridge, phase: .documentData,
                                        text: "which layers are there?")
        let output = try #require(Self.outputs(result).first)
        #expect(output.tool == "layer_tree_list")
        #expect(output.text.hasPrefix("outcome: success\noperation: layer.tree.list\nrevision: 1"))
        #expect(output.text.contains(#""id":"\#(layer.id)""#))
        #expect(output.text.contains(#""parent_id":null"#))
        #expect(result.toolCallNames == ["layer_tree_list"])
    }

    /// In every phase the model can discover the phase's domain and invoke a routed
    /// domain tool, and the outcome reaches the transcript, unavailable ones explicitly.
    @Test func everyPhaseDiscoversAndInvokes() async throws {
        let (engine, _, directory) = try BridgeFixtures.engineWithSquare()
        _ = directory
        let bridge = try ToolBridge(invoker: engine, runID: UUID())
        for phase in ToolPhase.allCases {
            let routed = bridge.router.domainTools(for: phase, request: RoutingRequest(text: ""))
            let tool = try #require(routed.first, "\(phase)")
            let domain = try #require(phase.domains.sorted().first)
            let result = try await Self.run([("discover_capabilities", #"{"domain": "\#(domain)"}"#), (tool.name, "{}")],
                                            bridge: bridge, phase: phase, text: "", presentation: .frozen(epoch: 0))
            let outputs = Self.outputs(result)
            #expect(outputs.map(\.tool) == ["discover_capabilities", tool.name], "\(phase)")
            #expect(outputs.first?.text.isEmpty == false)
            let text = try #require(outputs.last?.text)
            #expect(text.hasPrefix("outcome: "), "\(phase): \(text)")
            #expect(text.contains("operation: \(tool.row.id)"))
            if !tool.row.isImplemented {
                #expect(text.hasPrefix("outcome: unavailable"), "\(phase): \(text)")
                #expect(text.contains("state: \(tool.row.availability.state)"))
            }
        }
    }

    @Test func aTerrainV2ToolReportsItsMilestone() async throws {
        let (engine, layer, directory) = try BridgeFixtures.engineWithSquare()
        _ = directory
        let bridge = try ToolBridge(invoker: engine, runID: UUID())
        let result = try await Self.run([("terrain_retouch_apply", #"{"layer_id": "\#(layer.id)"}"#)], bridge: bridge,
                                        phase: .terrain, text: "retouch the terrain", presentation: .frozen(epoch: 0))
        let output = try #require(Self.outputs(result).first)
        #expect(output.text.hasPrefix("outcome: unavailable\noperation: terrain.retouch.apply\nstate: unavailable\nmilestone: M3.5"))
    }

    @Test func inspectReducesARowToItsArguments() async throws {
        let bridge = try ToolBridge(invoker: Engine(), runID: UUID())
        let result = try await Self.run([("inspect", #"{"tool_name": "export_raster_run"}"#)], bridge: bridge,
                                        phase: .output, text: "export a PNG")
        let text = try #require(Self.outputs(result).first).text
        #expect(text.contains("operation: export.raster.run"))
        #expect(text.contains("availability: implemented"))
        #expect(text.contains("- format: enum, required, one of png | tiff | jpeg"))
        #expect(text.contains("- dpi: number, unit dpi, optional"))
        let inspect = try #require(bridge.router.controlTools.compactMap { $0 as? InspectTool }.first)
        #expect(inspect.inspect(toolName: "set_projection").hasPrefix("No tool is named set_projection"))
    }

    @Test func askUserAndFinishLandInTheControlState() async throws {
        let bridge = try ToolBridge(invoker: Engine(), runID: UUID())
        let result = try await Self.run([
            ("ask_user", #"{"question": "Which layer is the rivers layer?", "field": "layer_id", "options": ["Rivers", "Lakes"]}"#),
            ("finish", #"{"summary": "Waiting for the layer.", "outcome": "blocked"}"#),
        ], bridge: bridge, phase: .control, text: "make the rivers blue")
        #expect(Self.outputs(result).map(\.tool) == ["ask_user", "finish"])
        #expect(bridge.controls.pendingQuestion == PendingQuestion(question: "Which layer is the rivers layer?",
                                                                  field: "layer_id", options: ["Rivers", "Lakes"]))
        #expect(bridge.controls.completion == Completion(summary: "Waiting for the layer.", outcome: .blocked))
        // Control calls take keys too. The session may run one turn's tool calls
        // concurrently, so keys follow execution order, not transcript order.
        #expect(bridge.turn.calls.map(\.operationID).sorted() == ["ask_user", "finish"])
        #expect(Set(bridge.turn.calls.map(\.key)).count == 2)
        #expect(bridge.controls.takePendingQuestion() != nil)
        #expect(bridge.controls.pendingQuestion == nil)
    }

    @Test func aPhaseSwitchRoutesTheNextTurn() async throws {
        let engine = Engine()
        let directory = try TemporaryDirectory()
        let path = directory.url.appendingPathComponent("unapproved.png").path
        let arguments = JSONValue.object(["path": .string(path), "format": .string("png")]).jsonText
        let bridge = try ToolBridge(invoker: engine, runID: UUID())
        _ = try await Self.run([("switch_phase", #"{"phase": "output", "reason": "export a PNG"}"#)], bridge: bridge,
                               phase: .documentData, text: "reproject, then export a PNG", presentation: .frozen(epoch: 0))
        let next = try #require(bridge.controls.takePhaseSwitch())
        let result = try await Self.run([("export_raster_run", arguments)], bridge: bridge,
                                        phase: next.phase, text: next.reason, presentation: .frozen(epoch: 0))
        let output = try #require(Self.outputs(result).first)
        #expect(output.text.hasPrefix("outcome: needs_approval\noperation: export.raster.run\napproval_id: "))
        #expect(output.text.contains("effect: file_overwrite\nscope: export.raster.run"))
        #expect(engine.jobList().isEmpty && engine.revision() == 0)
        #expect(FileManager.default.fileExists(atPath: directory.url.path))
        #expect(!FileManager.default.fileExists(atPath: path))
    }
}
