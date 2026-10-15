// Better Cartography — proprietary, see app/LICENSE.
import Foundation
import FoundationModels
import CartoEngine
import Testing
@testable import CartoAgent

/// Provider-facing schema and literal round trips, not actual-model quality.
struct GoalControlArgumentsTests {
    @Test func planAndWitnessControlsExposeStructuredDataRatherThanJSONStrings() throws {
        let control = try SchemaBridgeTests.encoded(SwitchPhaseTool.Arguments.generationSchema)
        let finish = try SchemaBridgeTests.encoded(FinishTool.Arguments.generationSchema)
        let bridge = try ToolBridge(invoker: Engine(), runID: UUID())
        let tools = bridge.generationTools(phase: .documentData, request: RoutingRequest(text: "List the layers and report their names without changing the map."))
        let schemas = try tools.map { tool in
            JSONValue.object(["name": .string(tool.name), "description": .string(tool.description),
                              "parameters": try SchemaBridgeTests.encoded(tool.parameters)])
        }
        // Captured once in the focused checkpoint log for actual emitted-schema
        // inspection before inference. This is not a model-quality assertion.
        print("GOAL_CONTROL_SCHEMA_AUDIT " + JSONValue.array(schemas).jsonText)
        #expect(control["properties"]?["goal_plan"] != nil)
        #expect(control["properties"]?["goal_plan_json"] == nil)
        #expect(finish["properties"]?["witnesses"]?["type"] == .string("array"))
        #expect(finish["properties"]?["witnesses_json"] == nil)

        let plan = try SchemaBridgeTests.encoded(GoalPlanInput.generationSchema)
        #expect(plan["properties"]?["version"]?["minimum"] == .integer(1))
        #expect(plan["properties"]?["version"]?["maximum"] == .integer(1))
        #expect(plan["properties"]?["steps"]?["minItems"] == .integer(1))
        #expect(plan["properties"]?["steps"]?["maxItems"] == .integer(8))
        let step = try SchemaBridgeTests.encoded(GoalStepInput.generationSchema)
        #expect(step["properties"]?["kind"]?["enum"] == .array(["effect", "inspection", "verification", "answer"].map(JSONValue.string)))
        #expect(step["properties"]?["arguments"]?["type"] != .string("string"), "The actual provider schema must not turn literal arguments back into JSON text")
    }

    @Test func structuredInputKeepsLiteralJSONAndDoesNotRepairGuessedData() throws {
        let original = #"{"version":1,"steps":[{"id":"edit","description":"A model interpretation only","kind":"effect","operation_id":"layer_opacity_set","arguments":{"layer_id":"guessed","opacity":0.6},"grounding":[{"argument":"layer_id","operation_key":"also-guessed","pointer":"/0/id"}]},{"id":"verify","description":"Check literal values","kind":"verification","operation_id":"layer.tree.list","arguments":{},"result_checks":[{"pointer":"/0/opacity","equals":0.6}],"verifies":["edit"]}]}"#
        let input = try GoalPlanInput(GeneratedContent(json: original))
        let actual = try JSONValue.parse(input.generatedContent.jsonString)
        let source = try JSONValue.parse(original)
        #expect(actual["steps"]?.arrayValue?.first?["arguments"] == source["steps"]?.arrayValue?.first?["arguments"])
        #expect(actual["steps"]?.arrayValue?.last?["result_checks"] == source["steps"]?.arrayValue?.last?["result_checks"])
        #expect(actual["steps"]?.arrayValue?.first?["arguments"]?["layer_id"] == .string("guessed"), "Transport never converts a guessed target into trusted evidence")
        let witnesses = #"{"summary":"Model-authored text","outcome":"done","witnesses":[{"step_id":"edit","operation_key":"guessed"}]}"#
        let finish = try FinishTool.Arguments(GeneratedContent(json: witnesses))
        #expect(finish.witnesses?.first?.operation_key == "guessed")
    }
}
