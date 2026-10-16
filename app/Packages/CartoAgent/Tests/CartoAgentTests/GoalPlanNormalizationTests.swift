// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import Testing
@testable import CartoAgent

/// Deterministic compact-plan checks. Scripted outcomes and SDK fixtures are not
/// actual-model success or native qualification.
struct GoalPlanNormalizationTests {
    let fixture = GoalEvidenceTests()
    var manifest: CapabilityManifest { get throws { try CapabilityManifest.load(from: Engine()) } }

    func compact() -> JSONValue {
        .object(["steps": .array([
            .object(["operation_id": .string("layer_name_set"),
                "arguments": .object(["layer_id": .string(fixture.layer), "name": .string("Diagnostic Rivers")])]),
            .object(["operation_id": .string("layer.tree.list"), "arguments": .object([:]),
                "result_checks": .array([
                    .object(["pointer": .string("/0/id"), "equals": .string(fixture.layer)]),
                    .object(["pointer": .string("/0/name"), "equals": .string("Diagnostic Rivers")]),
                ]), "verifies": .array([.string("1")])]),
        ])])
    }

    func admit(_ value: JSONValue, reads: [AgentToolCompletion]? = nil,
               epoch: Int = 0, revision: UInt64 = 1, trusted: Set<OperationKey> = []) throws -> BoundGoalPlan {
        try BoundGoalPlan.admit(json: value.jsonText, runID: fixture.run, goalEpoch: 0, afterIndex: 2,
            manifest: manifest, completions: reads ?? [fixture.ground()], epochStartIndex: epoch,
            revision: revision, trustedKeys: trusted)
    }

    func replacingFirst(_ fields: [String: JSONValue]) -> JSONValue {
        var root = compact().objectValue ?? [:]
        var steps = root["steps"]?.arrayValue ?? []
        var first = steps[0].objectValue ?? [:]
        first.merge(fields) { _, new in new }
        steps[0] = .object(first); root["steps"] = .array(steps)
        return .object(root)
    }

    @Test func compactRenameMatchesExplicitLegacyAdmissionAndRetainsEffectAndVerificationChecks() throws {
        let compact = try admit(compact())
        let fact = JSONValue.object(["argument": .string("layer_id"), "operation_key": .string(fixture.key(1)), "pointer": .string("/0/id")])
        var explicit = self.compact().objectValue ?? [:]
        explicit["version"] = .integer(1)
        explicit["steps"] = .array((explicit["steps"]?.arrayValue ?? []).enumerated().map { index, value in
            var step = value.objectValue ?? [:]
            step["id"] = .string(String(index + 1))
            step["description"] = .string(index == 0 ? "layer.name.set" : "layer.tree.list")
            step["kind"] = .string(index == 0 ? "effect" : "verification")
            if index == 0 { step["grounding"] = .array([fact]) }
            return .object(step)
        })
        #expect(compact.draft == (try admit(.object(explicit))).draft)
        #expect(compact.draft.steps.map(\.id) == ["1", "2"])
        #expect(compact.draft.steps.first?.operationID == "layer.name.set")
        let bridge = try ToolBridge(invoker: Engine(), runID: fixture.run)
        try compact.requireCanonicalArguments(catalog: bridge.catalog)
        var ledger = GoalEffectAdmission(plan: compact)
        let arguments = try #require(compact.draft.steps.first?.arguments)
        let editKey = OperationKey(runID: fixture.run, index: 3)
        #expect(throws: BoundGoalPlan.Problem.self) {
            try ledger.reserve(operationID: "layer.name.set", arguments: .object(["layer_id": .string(fixture.layer), "name": .string("Wrong")]),
                expectedRevision: 1, key: editKey, completions: [fixture.ground()], jobs: [], trustedKeys: [])
        }
        try ledger.reserve(operationID: "layer.name.set", arguments: arguments, expectedRevision: 1,
            key: editKey, completions: [fixture.ground()], jobs: [], trustedKeys: [])
        let edit = fixture.completion(3, "layer.name.set", arguments, .bool(true), revision: 2)
        let read = fixture.completion(4, "layer.tree.list", .object([:]),
            .array([.object(["id": .string(fixture.layer), "name": .string("Diagnostic Rivers")])]), revision: 2)
        let witnesses = JSONValue.array([
            .object(["step_id": .string("1"), "operation_key": .string(fixture.key(3))]),
            .object(["step_id": .string("2"), "operation_key": .string(fixture.key(4))]),
        ]).jsonText
        let calls = [fixture.ground(), edit, read]
        #expect(compact.report(witnessJSON: witnesses, completions: calls, finalRevision: 2,
            hasModelAnswer: true, effectAdmissions: ledger.keys).isComplete)
        #expect(!compact.report(witnessJSON: witnesses, completions: calls, finalRevision: 3,
            hasModelAnswer: true, effectAdmissions: ledger.keys).isComplete, "Newer manual state invalidates the old verification")
        #expect(!compact.report(witnessJSON: nil, completions: calls, finalRevision: 2,
            hasModelAnswer: true, effectAdmissions: ledger.keys).isComplete, "Finish witnesses remain explicit")
    }

    @Test func explicitLegacyMetadataBindingsAndReceiptProofRemainExact() throws {
        let legacy = try fixture.planJSON()
        let admitted = try BoundGoalPlan.admit(json: legacy, runID: fixture.run, goalEpoch: 0, afterIndex: 2,
            manifest: manifest, completions: [fixture.ground()], epochStartIndex: 0, revision: 1)
        #expect(admitted.draft == (try BoundGoalPlan.decodePlan(legacy, manifest: manifest)))
        let advanced = #"{"version":1,"steps":[{"id":"read","description":"Explicit read","kind":"inspection","operation_id":"layer.tree.list","arguments":{}},{"id":"edit","description":"Explicit bound edit","kind":"effect","operation_id":"layer.name.set","arguments":{"name":"Bound name"},"bindings":[{"argument":"layer_id","from_step":"read","pointer":"/0/id"}]},{"id":"verify","description":"Explicit final check","kind":"verification","operation_id":"layer.tree.list","arguments":{},"verifies":["edit"],"result_checks":[{"pointer":"/0/name","equals":"Bound name"}]},{"id":"report","description":"Explicit answer","kind":"answer"}]}"#
        let normalized = try GoalPlanNormalization.normalize(advanced, runID: fixture.run, manifest: manifest,
            completions: [fixture.ground()], epochStartIndex: 0, revision: 1, trustedKeys: [])
        #expect(try JSONValue.parse(normalized) == JSONValue.parse(advanced))
        #expect((try admit(JSONValue.parse(advanced))).draft.steps[1].bindings?.first?.fromStep == "read")
        let receipt = #"{"version":1,"steps":[{"id":"cancel","description":"Actual acknowledgement","kind":"effect","operation_id":"job.registry.cancel","arguments":{"job_id":"actual"},"proof":"receipt","result_checks":[{"pointer":"/accepted","equals":true}]}]}"#
        let receiptNormalized = try GoalPlanNormalization.normalize(receipt, runID: fixture.run, manifest: manifest,
            completions: [], epochStartIndex: 0, revision: 1, trustedKeys: [])
        #expect(try JSONValue.parse(receiptNormalized) == JSONValue.parse(receipt), "Receipt metadata and checks are never rewritten")
    }

    @Test func invalidRequiredMetadataAndUnknownFieldsAreRefusedRatherThanDiscarded() throws {
        for field in ["id", "description", "kind", "arguments"] {
            #expect(throws: (any Error).self) { try admit(replacingFirst([field: .null])) }
        }
        var nullVersion = compact().objectValue ?? [:]; nullVersion["version"] = .null
        #expect(throws: BoundGoalPlan.Problem.self) { try admit(.object(nullVersion)) }
        let invalid: [[String: JSONValue]] = [["kind": .string("invented")], ["proof": .string("invented")],
                                             ["id": .integer(1)], ["description": .string("")]]
        for fields in invalid {
            #expect(throws: BoundGoalPlan.Problem.self) { try admit(replacingFirst(fields)) }
        }
        let unknowns = [
            replacingFirst(["invented": .bool(true)]),
            replacingFirst(["result_checks": .array([.object(["pointer": .string(""), "equals": .null, "invented": .bool(true)])])]),
            replacingFirst(["grounding": .array([.object(["argument": .string("layer_id"), "operation_key": .string(fixture.key(1)), "pointer": .string("/0/id"), "invented": .bool(true)])])]),
            replacingFirst(["bindings": .array([.object(["argument": .string("layer_id"), "from_step": .string("0"), "pointer": .string("/id"), "invented": .bool(true)])])]),
        ]
        for value in unknowns {
            do { _ = try admit(value); Issue.record("Unknown metadata was discarded") }
            catch let problem as BoundGoalPlan.Problem { #expect(problem.code == "goal_plan.unknown_field") }
        }
        var unknownRoot = compact().objectValue ?? [:]; unknownRoot["invented"] = .bool(true)
        #expect(throws: BoundGoalPlan.Problem.self) { try admit(.object(unknownRoot)) }
    }

    @Test func nullableLegacyFieldsRemainExactAndNullGroundingNeverBecomesAutomaticProvenance() throws {
        let nullable = replacingFirst(["proof": .null, "bindings": .null, "verifies": .null, "result_checks": .null])
        let admitted = try admit(nullable)
        #expect(admitted.draft.steps[0].proof == nil && admitted.draft.steps[0].bindings == nil)
        #expect(admitted.draft.steps[0].verifies == nil && admitted.draft.steps[0].resultChecks == nil)
        #expect(admitted.draft.steps[0].grounding?.count == 1, "Only absent grounding is derived")
        let normalized = try JSONValue.parse(GoalPlanNormalization.normalize(nullable.jsonText, runID: fixture.run,
            manifest: manifest, completions: [fixture.ground()], epochStartIndex: 0, revision: 1, trustedKeys: []))
        let first = try #require(normalized["steps"]?.arrayValue?.first)
        for field in ["proof", "bindings", "verifies", "result_checks"] { #expect(first[field] == .null) }
        #expect(throws: BoundGoalPlan.Problem.self) { try admit(replacingFirst(["grounding": .null])) }
        var effectOnly = nullable.objectValue ?? [:]
        effectOnly["steps"] = .array([try #require(effectOnly["steps"]?.arrayValue?.first)])
        #expect(throws: BoundGoalPlan.Problem.self) { try admit(.object(effectOnly)) }
        let answer = #"{"version":1,"steps":[{"id":"answer","description":"Explicit answer","kind":"answer","operation_id":null,"arguments":null,"proof":null,"bindings":null,"verifies":null,"grounding":null,"result_checks":null}]}"#
        let normalizedAnswer = try GoalPlanNormalization.normalize(answer, runID: fixture.run, manifest: manifest,
            completions: [], epochStartIndex: 0, revision: 1, trustedKeys: [])
        #expect(try JSONValue.parse(normalizedAnswer) == JSONValue.parse(answer))
        #expect((try admit(JSONValue.parse(answer))).draft.steps[0].kind == .answer)
    }

    @Test func omittedGroundingRequiresActualCurrentRunEpochRevisionAndExcludesTrustedAndSchemaReads() throws {
        let read = fixture.ground()
        let foreign = AgentToolCompletion(key: OperationKey(runID: UUID(), index: 1), operationID: read.operationID,
            arguments: read.arguments, expectedRevision: nil, outcome: read.outcome)
        let schema = fixture.completion(1, "capability.registry.describe", .object(["id": .string("layer.tree.list")]),
            .array([.object(["id": .string(fixture.layer)])]))
        let list = fixture.completion(1, "capability.registry.list", .object([:]),
            .array([.object(["id": .string(fixture.layer)])]))
        let failure = AgentToolCompletion(key: read.key, operationID: read.operationID, arguments: read.arguments,
            expectedRevision: nil, outcome: .failed(message: "Latest actual failure"))
        for reads in [[], [foreign], [schema], [list], [read, failure]] {
            #expect(throws: BoundGoalPlan.Problem.self) { try admit(compact(), reads: reads) }
        }
        #expect(throws: BoundGoalPlan.Problem.self) { try admit(compact(), epoch: 1) }
        #expect(throws: BoundGoalPlan.Problem.self) { try admit(compact(), revision: 2) }
        #expect(throws: BoundGoalPlan.Problem.self) { try admit(compact(), trusted: [read.key]) }
        let wrapper = fixture.completion(1, "capability.registry.run",
            .object(["id": .string("layer.tree.list"), "arguments": .object([:])]),
            .array([.object(["id": .string(fixture.layer)])]))
        #expect((try admit(compact(), reads: [wrapper])).draft.steps[0].grounding?.first?.operationKey == fixture.key(1))
        let noID = replacingFirst(["arguments": .object(["name": .string("Diagnostic Rivers")])])
        #expect(throws: BoundGoalPlan.Problem.self) { try admit(noID) }
        let guessed = replacingFirst(["arguments": .object(["layer_id": .string("guessed"), "name": .string("Diagnostic Rivers")])])
        #expect(throws: BoundGoalPlan.Problem.self) { try admit(guessed) }
    }

    @Test func duplicateEligibleReadsChooseLatestKeyAndDeterministicPointerWithoutRepairingExplicitGrounding() throws {
        let latest = fixture.completion(2, "layer.tree.list", .object([:]), .object([
            "z": .object(["id": .string(fixture.layer)]), "a/b~c": .object(["id": .string(fixture.layer)]),
        ]))
        let reads = [latest, fixture.ground()]
        let fact = try #require(admit(compact(), reads: reads).draft.steps[0].grounding?.first)
        #expect(fact.operationKey == fixture.key(2) && fact.pointer == "/a~1b~0c/id")
        let bad = replacingFirst(["grounding": .array([.object(["argument": .string("layer_id"),
            "operation_key": .string(fixture.key(1)), "pointer": .string("/0/name")])])])
        #expect(throws: BoundGoalPlan.Problem.self) { try admit(bad, reads: reads) }
        #expect(throws: BoundGoalPlan.Problem.self) { try admit(replacingFirst(["grounding": .array([])]), reads: reads) }
    }

    @Test func exactTypedIDArraysStayOneFactAndNonIDOrMistypedValuesAreNeverCoerced() throws {
        let ids = JSONValue.array([.string(fixture.layer), .string("c1267853-a92e-4a98-842a-3f43d517a43b")])
        let read = fixture.completion(1, "layer.tree.list", .object([:]), .object(["ids": ids]))
        let group = JSONValue.object(["steps": .array([
            .object(["operation_id": .string("layer.tree.group"), "arguments": .object(["layer_ids": ids, "name": .string("Group")])]),
            .object(["operation_id": .string("layer.tree.list"), "arguments": .object([:]), "verifies": .array([.string("1")]),
                "result_checks": .array([.object(["pointer": .string("/0/name"), "equals": .string("Group")])])]),
        ])])
        let admitted = try admit(group, reads: [read])
        #expect(admitted.draft.steps[0].grounding == [GoalTargetGrounding(argument: "layer_ids", operationKey: fixture.key(1), pointer: "/ids")])
        #expect(admitted.draft.steps[0].arguments?["layer_ids"] == ids)
        let custom = CapabilityManifest(rows: [
            CapabilityRow(id: "test.read", domain: "data", kind: "inspect", summary: "Literal test only", arguments: [
                ParameterRow(name: "sql", type: "string", required: true),
                ParameterRow(name: "path", type: "resource", required: true),
                ParameterRow(name: "feature", type: "feature_id", required: true),
            ]),
            CapabilityRow(id: "source.read", domain: "data", kind: "inspect", summary: "Actual scripted facts"),
        ])
        let literal = JSONValue.object(["sql": .string(fixture.layer), "path": .string(fixture.layer), "feature": .string("7")])
        let plan = JSONValue.object(["steps": .array([.object(["operation_id": .string("test.read"), "arguments": literal])])])
        let source = fixture.completion(1, "source.read", .object([:]), .array([.string(fixture.layer), .integer(7)]))
        let normalized = try JSONValue.parse(GoalPlanNormalization.normalize(plan.jsonText, runID: fixture.run, manifest: custom,
            completions: [source], epochStartIndex: 0, revision: 1, trustedKeys: []))
        let step = try #require(normalized["steps"]?.arrayValue?.first)
        #expect(step["arguments"] == literal && step["grounding"] == nil,
                "Text, paths and string-valued feature IDs do not acquire invented typed provenance")
    }

    @Test func originalExpandedAndTraversalBoundsFailClosedWithoutChangingExplicitLegacyGrounding() throws {
        let oversized = JSONValue.object(["steps": .array([.object(["operation_id": .string("layer.tree.list"),
            "arguments": .object([:]), "description": .string(String(repeating: "x", count: BoundGoalPlan.byteLimit))])])])
        #expect(throws: BoundGoalPlan.Problem.self) { try admit(oversized) }
        var justUnder = JSONValue.object(["steps": .array([.object(["operation_id": .string("layer.tree.list"),
            "arguments": .object([:]), "result_checks": .array([.object(["pointer": .string(""), "equals": .string("")])])])])])
        let padding = BoundGoalPlan.byteLimit - justUnder.jsonText.utf8.count - 1
        justUnder = .object(["steps": .array([.object(["operation_id": .string("layer.tree.list"), "arguments": .object([:]),
            "result_checks": .array([.object(["pointer": .string(""), "equals": .string(String(repeating: "x", count: padding))])])])])])
        #expect(justUnder.jsonText.utf8.count < BoundGoalPlan.byteLimit)
        #expect(throws: BoundGoalPlan.Problem.self) { try admit(justUnder) }
        var nested = JSONValue.string(fixture.layer)
        for _ in 0..<65 { nested = .object(["x": nested]) }
        let read = fixture.completion(1, "layer.tree.list", .object([:]), nested)
        #expect(throws: BoundGoalPlan.Problem.self) { try admit(compact(), reads: [read]) }
        let explicit = replacingFirst(["grounding": .array([.object(["argument": .string("layer_id"),
            "operation_key": .string(fixture.key(1)), "pointer": .string(String(repeating: "/x", count: 65))])])])
        #expect((try admit(explicit, reads: [read])).draft.steps[0].grounding?.count == 1)
    }
}
