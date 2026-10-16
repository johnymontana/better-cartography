// Better Cartography — proprietary, see app/LICENSE.
import Foundation
import FoundationModels
import CartoEngine
import Testing
@testable import CartoAgent

/// Provider-facing schema and literal round trips, not actual-model quality.
struct GoalControlArgumentsTests {
    @Test func actualSDKEffectDescriptionsAdvertiseTheExistingPlanPrerequisiteInAnImmutableWindow() async throws {
        let engine = Engine()
        let bridge = try ToolBridge(invoker: engine, runID: UUID())
        let request = RoutingRequest(text: "layer_name_set layer_tree_list")
        let initial = bridge.generationTools(phase: .documentData, request: request, presentation: .needsPlan)
        let frozen = bridge.generationTools(phase: .documentData, request: request, presentation: .frozen(epoch: 0))
        let edit = try #require(initial.first { $0.name == "layer_name_set" })
        let read = try #require(initial.first { $0.name == "layer_tree_list" })
        let admittedEdit = try #require(frozen.first { $0.name == edit.name })
        #expect(edit.description.hasPrefix("Runner prerequisite: admit goal_plan via switch_phase before this effect."))
        #expect(!read.description.contains("goal_plan"), "Actual inspections remain usable before plan admission")
        #expect(!admittedEdit.description.contains("goal_plan"))
        #expect(initial.map(\.name) == frozen.map(\.name) && initial.count == 7, "Presentation does not change the ranked domain window")
        #expect(try SchemaBridgeTests.encoded(edit.parameters) == SchemaBridgeTests.encoded(admittedEdit.parameters))

        let seen = Locked<[LanguageModelExecutorGenerationRequest]>([])
        let provider = Fixtures.textProvider([FakeTurn(steps: [
            .observeRequest { value in seen.withLock { $0.append(value) } }, .text("Presentation probe ended."),
        ])])
        _ = try await provider.generate(GenerationRequest(instructions: "Inspect the unchanged tool presentation",
            prompt: FoundationModels.Prompt("Presentation probe"), tools: initial, profile: GenerationProfile())).result()
        let actual = try #require(seen.withLock { $0.first })
        #expect(actual.enabledToolDefinitions == initial.map { Transcript.ToolDefinition(tool: $0) },
                "The actual SDK request retains the pre-admission snapshot after another presentation was constructed")
        #expect(engine.revision() == 0 && !engine.canUndo())
    }

    @Test func registryWrapperDescriptionKeepsItsInnerReadEffectDistinction() throws {
        let bridge = try ToolBridge(invoker: Engine(), runID: UUID())
        let wrapper = try #require(bridge.catalog.tool(named: "capability_registry_run"))
        let initial = wrapper.presenting(.needsPlan)
        #expect(initial.description.hasPrefix("Runner prerequisite: inner effects require goal_plan admitted via switch_phase; inner reads do not."))
        #expect(wrapper.presenting(.frozen(epoch: 0)).description == wrapper.description)
        #expect(initial.presenting(.needsPlan).description == initial.description, "Re-presentation cannot duplicate the prerequisite")
        #expect(try SchemaBridgeTests.encoded(initial.parameters) == SchemaBridgeTests.encoded(wrapper.parameters))
        #expect(EffectiveInvocation.resolve(operationID: wrapper.row.id,
            arguments: .object(["id": .string("layer.tree.list"), "arguments": .object([:])]),
            manifest: bridge.catalog.manifest)?.row.kind == "inspect")
        #expect(EffectiveInvocation.resolve(operationID: wrapper.row.id,
            arguments: .object(["id": .string("layer.name.set"), "arguments": .object([:])]),
            manifest: bridge.catalog.manifest)?.row.kind == "action")
    }

    @Test func frozenPresentationRetainsUnexpectedPlanPresenceThroughActualSDKDecoding() async throws {
        for supplied in [JSONValue.null, .object(["malformed": .bool(true)])] {
            let bridge = try ToolBridge(invoker: Engine(), runID: UUID())
            let request = RoutingRequest(text: "List layers")
            let full = try #require(bridge.generationTools(phase: .documentData, request: request).first { $0.name == "switch_phase" })
            let frozen = try #require(bridge.generationTools(phase: .documentData, request: request,
                presentation: .frozen(epoch: 1)).first { $0.name == "switch_phase" })
            #expect(try SchemaBridgeTests.encoded(full.parameters)["properties"]?["goal_plan"] != nil)
            #expect(try SchemaBridgeTests.encoded(frozen.parameters)["properties"]?["goal_plan"] == nil)
            let seen = Locked<[LanguageModelExecutorGenerationRequest]>([])
            let capture: @Sendable (LanguageModelExecutorGenerationRequest) -> Void = { value in seen.withLock { $0.append(value) } }
            let arguments = JSONValue.object(["phase": .string("style_labels"), "reason": .string("Attempt plan replacement"), "goal_plan": supplied])
            let provider = Fixtures.textProvider([
                FakeTurn(steps: [.observeRequest(capture), .toolCall(name: "switch_phase", argumentsJSON: arguments.jsonText)]),
                FakeTurn(steps: [.observeRequest(capture), .text("The supplied plan was refused.")]),
            ])
            let handle = provider.generate(GenerationRequest(instructions: "Use the frozen phase-only control", prompt: FoundationModels.Prompt("Probe raw presence"),
                tools: [frozen], profile: GenerationProfile()))
            let result = try await handle.result()
            let requests = seen.withLock { $0 }
            #expect(requests.count == 2, "Exercise the actual SDK callable and internal continuation, not only DTO decoding")
            #expect(requests.allSatisfy { $0.enabledToolDefinitions == [Transcript.ToolDefinition(tool: frozen)] })
            let output = try #require(GoalScript.outputs(result.transcript).last)
            #expect(output.text.contains("goal_plan.frozen"), "Unknown properties must reach the manual decoder; ignoring them is not a bounded diagnostic")
            #expect(bridge.controls.pendingPhaseSwitch == nil && bridge.controls.takeProposedPlan() == nil)
            // Existing snapshots stay immutable when a later outer generation
            // restores full presentation for a real new goal epoch.
            let restored = bridge.generationTools(phase: .documentData, request: request, presentation: .needsPlan)
            let restoredControl = try #require(restored.first { $0.name == "switch_phase" })
            #expect(try SchemaBridgeTests.encoded(restoredControl.parameters)["properties"]?["goal_plan"] != nil)
            #expect(try SchemaBridgeTests.encoded(frozen.parameters)["properties"]?["goal_plan"] == nil)
        }
    }

    @Test func actualSDKOptionalNullAndOmissionRouteEquallyWhileMalformedPlansAreRefused() async throws {
        var routes: [PhaseSwitch] = []
        let supplied: [JSONValue?] = [nil, .null, .object(["malformed": .bool(true)])]
        for (index, rawPlan) in supplied.enumerated() {
            let engine = Engine()
            let bridge = try ToolBridge(invoker: engine, runID: UUID())
            let control = try #require(bridge.generationTools(phase: .documentData, request: RoutingRequest(text: "Read layers"))
                .first { $0.name == "switch_phase" })
            var fields: [String: JSONValue] = ["phase": .string("style_labels"), "reason": .string("style_simple_get")]
            if let rawPlan { fields["goal_plan"] = rawPlan }
            let provider = Fixtures.textProvider([
                FakeTurn(steps: [.toolCall(name: "switch_phase", argumentsJSON: JSONValue.object(fields).jsonText)]),
                FakeTurn(steps: [.text("Optional plan transport probe ended.")]),
            ])
            let handle = provider.generate(GenerationRequest(instructions: "Probe the actual optional plan callable",
                prompt: FoundationModels.Prompt("Choose the read-only style tool window"), tools: [control], profile: GenerationProfile()))
            if index < 2 {
                let result = try await handle.result()
                let output = try #require(GoalScript.outputs(result.transcript).last)
                #expect(output.text.contains("phase style_labels is active"))
                routes.append(try #require(bridge.controls.takePhaseSwitch()))
            } else {
                // SDK decoding may fail or offer its own bounded repair. A
                // malformed supplied object must never run the phase control.
                _ = try? await handle.result()
                #expect(provider.model.turnsPlayed >= 1)
                #expect(bridge.controls.pendingPhaseSwitch == nil)
            }
            #expect(bridge.controls.takeProposedPlan() == nil, "Omitted/null plans grant nothing; malformed data is not admitted")
            #expect(engine.revision() == 0 && !engine.canUndo(), "These actual SDK calls perform no project effects")
        }
        try #require(routes.count == 2)
        #expect(routes[0] == routes[1], "Only before admission, optional null preserves omission's routing semantics")
    }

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
        #expect(Set(plan["properties"]?.objectValue?.keys.map { $0 } ?? []) == ["steps"])
        #expect(plan["properties"]?["steps"]?["minItems"] == .integer(1))
        #expect(plan["properties"]?["steps"]?["maxItems"] == .integer(8))
        let step = try SchemaBridgeTests.encoded(GoalStepInput.generationSchema)
        #expect(Set(step["properties"]?.objectValue?.keys.map { $0 } ?? []) ==
                ["operation_id", "arguments", "result_checks", "verifies", "bindings", "proof"])
        #expect(step["properties"]?["arguments"]?["type"] != .string("string"), "The actual provider schema must not turn literal arguments back into JSON text")
    }

    @Test func actualSDKCompactPlanTransportKeepsRawLegacyFieldsAndRefusesUnknownOnes() async throws {
        let compact = #"{"steps":[{"operation_id":"layer.tree.list","arguments":{}}]}"#
        let legacy = #"{"version":1,"steps":[{"id":"read","description":"Explicit legacy metadata","kind":"inspection","operation_id":"layer.tree.list","arguments":{},"grounding":[]}]}"#
        let nullable = #"{"version":1,"steps":[{"id":"read","description":"Nullable optional fields","kind":"inspection","operation_id":"layer.tree.list","arguments":{},"proof":null,"bindings":null,"verifies":null,"grounding":null,"result_checks":null},{"id":"answer","description":"Legacy answer","kind":"answer","operation_id":null,"arguments":null}]}"#
        for json in [compact, legacy, nullable] {
            let bridge = try ToolBridge(invoker: Engine(), runID: UUID())
            let tool = try #require(bridge.generationTools(phase: .documentData, request: RoutingRequest(text: "Read layers"))
                .first { $0.name == "switch_phase" })
            let payload = JSONValue.object(["phase": .string("document_data"), "reason": .string("Read actual facts"),
                "goal_plan": try JSONValue.parse(json)])
            let provider = Fixtures.textProvider([
                FakeTurn(steps: [.toolCall(name: "switch_phase", argumentsJSON: payload.jsonText)]),
                FakeTurn(steps: [.text("Transport probe ended.")]),
            ])
            _ = try await provider.generate(GenerationRequest(prompt: FoundationModels.Prompt("Transport probe"), tools: [tool])).result()
            let raw = try #require(bridge.controls.takeProposedPlan())
            #expect(try JSONValue.parse(raw) == JSONValue.parse(json), "No legacy metadata disappears under the compact schema")
            #expect(bridge.turn.calls.allSatisfy { $0.operationID == "switch_phase" }, "Plan transport is not an engine invocation")
        }
        let bridge = try ToolBridge(invoker: Engine(), runID: UUID())
        let tool = try #require(bridge.generationTools(phase: .documentData, request: RoutingRequest(text: "Read layers"))
            .first { $0.name == "switch_phase" })
        let unknown = #"{"phase":"style_labels","reason":"style_simple_get","goal_plan":{"steps":[{"operation_id":"layer.tree.list","arguments":{},"invented":true}]}}"#
        let provider = Fixtures.textProvider([
            FakeTurn(steps: [.toolCall(name: "switch_phase", argumentsJSON: unknown)]),
            FakeTurn(steps: [.text("Unknown field was refused.")]),
        ])
        _ = try? await provider.generate(GenerationRequest(prompt: FoundationModels.Prompt("Unknown transport probe"), tools: [tool])).result()
        #expect(provider.model.turnsPlayed >= 1)
        #expect(bridge.controls.takeProposedPlan() == nil && bridge.controls.pendingPhaseSwitch == nil)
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

    @Test func actualCallableSchemaAddsOnlyRecursiveLiteralNullAndPreservesOmission() throws {
        let original = try SchemaBridgeTests.encoded(SwitchPhaseTool.Arguments.generationSchema)
        let bridge = try ToolBridge(invoker: Engine(), runID: UUID())
        let tool = try #require(bridge.generationTools(phase: .documentData, request: RoutingRequest(text: "List layers")).first { $0.name == "switch_phase" })
        let actual = try SchemaBridgeTests.encoded(tool.parameters)
        #expect(actual == (try GoalControlSchema.includingLiteralNull(in: original)))
        var restored = try #require(actual.objectValue)
        var defs = try #require(restored["$defs"]?.objectValue)
        var literal = try #require(defs["GeneratedContent"]?.objectValue)
        let branches = try #require(literal["anyOf"]?.arrayValue)
        #expect(branches.contains(.object(["type": .string("null")])))
        literal["anyOf"] = .array(branches.filter { $0["type"] != .string("null") })
        defs["GeneratedContent"] = .object(literal); restored["$defs"] = .object(defs)
        #expect(JSONValue.object(restored) == original, "The sole schema change is a recursive null branch")
        let json = #"{"version":1,"steps":[{"id":"read","description":"Literal transport only","kind":"inspection","operation_id":"layer.tree.list","arguments":{"explicit":null,"nested":[false,{"value":null}]},"result_checks":[{"pointer":"/parent_id","equals":null}]}]}"#
        let input = try GoalPlanInput(GeneratedContent(json: json))
        let value = try JSONValue.parse(input.generatedContent.jsonString)
        let step = try #require(value["steps"]?.arrayValue?.first)
        #expect(step["arguments"]?["explicit"] == .null)
        #expect(step["arguments"]?["omitted"] == nil)
        #expect(step["arguments"]?["nested"] == .array([.bool(false), .object(["value": .null])]))
        #expect(step["result_checks"]?.arrayValue?.first?["equals"] == .null)
        #expect(throws: GoalLiteralDecodingProblem.self) {
            try GoalResultCheckInput(GeneratedContent(json: #"{"pointer":"/parent_id"}"#))
        }
        #expect(throws: GoalControlSchema.Problem.self) { try GoalControlSchema.includingLiteralNull(in: .object([:])) }
        var changed = try #require(original.objectValue)
        var changedDefs = try #require(changed["$defs"]?.objectValue)
        changedDefs["GeneratedContent"] = .object(["title": .string("GeneratedContent"), "anyOf": .array([.object(["type": .string("string")])])])
        changed["$defs"] = .object(changedDefs)
        #expect(throws: GoalControlSchema.Problem.self) { try GoalControlSchema.includingLiteralNull(in: .object(changed)) }
    }

    @Test func actualSDKCallableDecoderRetainsRequiredLiteralNullAndRejectsOmission() async throws {
        for includeLiteral in [true, false] {
            let bridge = try ToolBridge(invoker: Engine(), runID: UUID())
            let tool = try #require(bridge.generationTools(phase: .documentData, request: RoutingRequest(text: "List layers")).first { $0.name == "switch_phase" })
            let check: JSONValue = includeLiteral ? .object(["pointer": .string("/parent_id"), "equals": .null]) : .object(["pointer": .string("/parent_id")])
            let arguments = JSONValue.object(["phase": .string("document_data"), "reason": .string("Read actual facts"), "goal_plan": .object([
                "version": .integer(1), "steps": .array([.object(["id": .string("read"), "description": .string("Literal transport probe"),
                    "kind": .string("inspection"), "operation_id": .string("layer.tree.list"), "arguments": .object(["nested": .array([.null])]),
                    "result_checks": .array([check])])])])])
            let provider = Fixtures.textProvider([FakeTurn(steps: [.toolCall(name: "switch_phase", argumentsJSON: arguments.jsonText)]), FakeTurn(steps: [.text("Transport probe")])])
            let handle = provider.generate(GenerationRequest(prompt: FoundationModels.Prompt("Probe literal decoding"), tools: [tool]))
            if includeLiteral {
                _ = try await handle.result()
                let plan = try #require(bridge.controls.takeProposedPlan())
                let actual = try JSONValue.parse(plan)
                #expect(actual["steps"]?.arrayValue?.first?["result_checks"]?.arrayValue?.first?["equals"] == .null)
                #expect(actual["steps"]?.arrayValue?.first?["arguments"]?["nested"] == .array([.null]))
            } else {
                // The SDK may report argument decoding failure or offer its
                // own repair. Either way the incomplete control never runs.
                _ = try? await handle.result()
                #expect(provider.model.turnsPlayed >= 1)
                #expect(bridge.controls.pendingPhaseSwitch == nil && bridge.controls.takeProposedPlan() == nil)
            }
        }
    }
}
