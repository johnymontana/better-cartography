// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import Testing
@testable import CartoAgent

/// Deterministic literal-evidence checks, not model-quality qualification.
struct GoalEvidenceTests {
    let run = UUID()
    let layer = "45f5fa7b-6d20-4423-8667-2d943607bcb8"
    var admissions: [String: OperationKey] { ["style": OperationKey(runID: run, index: 3), "opacity": OperationKey(runID: run, index: 4)] }
    func key(_ index: Int) -> String { OperationKey(runID: run, index: index).description }
    func completion(_ index: Int, _ id: String, _ args: JSONValue, _ result: JSONValue, revision: UInt64 = 1) -> AgentToolCompletion {
        AgentToolCompletion(key: OperationKey(runID: run, index: index), operationID: id, arguments: args,
                            expectedRevision: id.hasSuffix(".set") ? revision - 1 : nil,
                            outcome: .success(revision: revision, result: result, summary: "Actual test outcome"))
    }
    func grounding() -> [[String: String]] { [["argument": "layer_id", "operation_key": key(1), "pointer": "/0/id"]] }
    func planJSON() throws -> String {
        let value: [String: Any] = ["version": 1, "steps": [
            ["id": "style", "description": "Set stroke and width", "kind": "effect", "operation_id": "style.simple.set",
             "arguments": ["layer_id": layer, "stroke": "#1D4ED8", "width": 2], "grounding": grounding()],
            ["id": "opacity", "description": "Set opacity", "kind": "effect", "operation_id": "layer.opacity.set",
             "arguments": ["layer_id": layer, "opacity": 0.6], "grounding": grounding()],
            ["id": "style-values", "description": "Verify stroke and width", "kind": "verification", "operation_id": "style.simple.get",
             "arguments": ["layer_id": layer], "result_checks": [["pointer": "/stroke", "equals": "#1d4ed8"], ["pointer": "/width", "equals": 2]],
             "verifies": ["style"], "grounding": grounding()],
            ["id": "opacity-value", "description": "Verify opacity", "kind": "verification", "operation_id": "layer.tree.list",
             "arguments": [:], "result_checks": [["pointer": "/0/id", "equals": layer], ["pointer": "/0/opacity", "equals": 0.6]], "verifies": ["opacity"]],
            ["id": "report", "description": "Report resulting values", "kind": "answer"],
        ]]
        return String(decoding: try JSONSerialization.data(withJSONObject: value, options: [.sortedKeys]), as: UTF8.self)
    }
    func ground() -> AgentToolCompletion {
        completion(1, "layer.tree.list", .object([:]), .array([.object(["id": .string(layer), "name": .string("Rivers")])]), revision: 1)
    }
    func plan(completions: [AgentToolCompletion]? = nil) throws -> BoundGoalPlan {
        try BoundGoalPlan.admit(json: planJSON(), runID: run, goalEpoch: 0, afterIndex: 2,
                              manifest: CapabilityManifest.load(from: Engine()), completions: completions ?? [ground()],
                              epochStartIndex: 0, revision: 1)
    }
    func actual() -> [AgentToolCompletion] {
        [ground(),
         completion(3, "style.simple.set", .object(["layer_id": .string(layer), "stroke": .string("#1D4ED8"), "width": .integer(2)]), .bool(true), revision: 2),
         completion(4, "layer.opacity.set", .object(["layer_id": .string(layer), "opacity": .number(0.6)]), .bool(true), revision: 3),
         completion(5, "style.simple.get", .object(["layer_id": .string(layer)]), .object(["stroke": .string("#1d4ed8"), "width": .integer(2)]), revision: 3),
         completion(6, "layer.tree.list", .object([:]), .array([.object(["id": .string(layer), "name": .string("Renamed Rivers"), "opacity": .number(0.6)])]), revision: 3)]
    }
    func witnesses(_ replacements: [String: Int] = [:]) -> String {
        JSONValue.array([("style", 3), ("opacity", 4), ("style-values", 5), ("opacity-value", 6)].map { name, index in
            .object(["step_id": .string(name), "operation_key": .string(key(replacements[name] ?? index))])
        } + [.object(["step_id": .string("report")])]).jsonText
    }

    private func observation(_ calls: [AgentToolCompletion], trusted: Set<OperationKey> = [],
                             stopped: Bool = false, inFlight: Set<String> = [], pending: AgentToolCompletion? = nil,
                             unresolved: Set<String> = [], reconciling: Set<String> = []) -> AgentRunMonitor.Snapshot {
        AgentRunMonitor.Snapshot(stopped: stopped, stage: stopped ? .cancelling : .inspecting,
            haltKind: stopped ? .user : nil, reason: nil, pending: pending, completions: calls, inFlight: inFlight,
            calls: calls.count, unresolvedValidation: [], unresolvedFailures: unresolved, activeSeconds: 0,
            jobs: [], pendingJobIDs: [], reconcilingJobIDs: reconciling, recovery: nil, planRecovery: nil,
            trustedKeys: trusted, effectAdmissions: [:])
    }

    @Test func observationNeedsCurrentSubstantiveReadAndActualAnswerFromThisUserEpoch() throws {
        let manifest = try CapabilityManifest.load(from: Engine())
        let read = ground()
        func problem(_ snapshot: AgentRunMonitor.Snapshot, epoch: Int = 0, revision: UInt64 = 1, answer: Bool = true) -> String? {
            ReadAnswerCompletion.problem(runID: run, epochStartIndex: epoch, snapshot: snapshot, manifest: manifest,
                                         revision: revision, hasAnswer: answer)
        }
        #expect(problem(observation([read])) == nil)
        #expect(problem(observation([read]), answer: false) != nil)
        #expect(problem(observation([read]), revision: 2) != nil, "A manual revision invalidates the earlier read")
        #expect(problem(observation([read]), epoch: 1) != nil)
        #expect(problem(observation([read], trusted: [read.key])) != nil, "Trusted host work cannot witness a model observation")
        let schema = completion(2, "capability.registry.describe", .object(["id": .string("layer.tree.list")]), .object([:]))
        #expect(problem(observation([schema])) != nil)
        let foreign = AgentToolCompletion(key: OperationKey(runID: UUID(), index: 2), operationID: read.operationID,
            arguments: read.arguments, expectedRevision: nil, outcome: read.outcome)
        #expect(problem(observation([foreign])) != nil)
    }

    @Test func observationUsesEffectiveWrapperAndNeverHidesEvenADeniedEffectAttempt() throws {
        let manifest = try CapabilityManifest.load(from: Engine())
        let wrappedRead = completion(1, "capability.registry.run", .object([
            "id": .string("layer.tree.list"), "arguments": .object([:])]), .array([]))
        let wrappedEffect = AgentToolCompletion(key: OperationKey(runID: run, index: 2), operationID: "capability.registry.run",
            arguments: .object(["id": .string("layer.opacity.set"), "arguments": .object(["layer_id": .string(layer), "opacity": .number(0.6)])]),
            expectedRevision: 1, outcome: .denied(reasonCode: "runner.goal_plan_required", scope: "layer.opacity.set"))
        #expect(ReadAnswerCompletion.problem(runID: run, epochStartIndex: 0, snapshot: observation([wrappedRead]),
            manifest: manifest, revision: 1, hasAnswer: true) == nil)
        #expect(ReadAnswerCompletion.problem(runID: run, epochStartIndex: 0, snapshot: observation([wrappedRead, wrappedEffect]),
            manifest: manifest, revision: 1, hasAnswer: true)?.contains("action was attempted") == true)
        let unknown = completion(2, "unknown.operation", .object([:]), .null)
        #expect(ReadAnswerCompletion.problem(runID: run, epochStartIndex: 0, snapshot: observation([wrappedRead, unknown]),
            manifest: manifest, revision: 1, hasAnswer: true) != nil)
    }

    @Test func observationCannotCloseStoppedFailedPendingOrPhysicallyUnsettledWork() throws {
        let manifest = try CapabilityManifest.load(from: Engine())
        let read = ground()
        let pending = AgentToolCompletion(key: read.key, operationID: read.operationID, arguments: read.arguments,
            expectedRevision: nil, outcome: .needsInput(field: "layer", question: "Which layer?"))
        let blocked = [observation([read], stopped: true), observation([read], inFlight: [read.key.description]),
            observation([read], pending: pending), observation([read], unresolved: [read.key.description]),
            observation([read], reconciling: ["physical-job"])]
        for snapshot in blocked {
            #expect(ReadAnswerCompletion.problem(runID: run, epochStartIndex: 0, snapshot: snapshot,
                manifest: manifest, revision: 1, hasAnswer: true) != nil)
        }
        let failed = AgentToolCompletion(key: read.key, operationID: read.operationID, arguments: read.arguments,
            expectedRevision: nil, outcome: .failed(message: "Actual later failure"))
        #expect(ReadAnswerCompletion.problem(runID: run, epochStartIndex: 0, snapshot: observation([read, failed]),
            manifest: manifest, revision: 1, hasAnswer: true) != nil, "Latest factual result for a reused key wins")
        #expect(ReadAnswerCompletion.problem(runID: run, epochStartIndex: 0, snapshot: observation([pending, read]),
            manifest: manifest, revision: 1, hasAnswer: true) == nil)
    }

    @Test func exactIndependentEffectsAndFreshValuesVerifyDespiteRename() throws {
        let report = try plan().report(witnessJSON: witnesses(), completions: actual(), finalRevision: 3, hasModelAnswer: true, effectAdmissions: admissions)
        #expect(report.isComplete)
        #expect(report.verifiedStepIDs == ["style", "opacity", "style-values", "opacity-value"])
        #expect(report.modelAuthoredAnswerStepIDs == ["report"])
    }

    @Test func opacityOnlyCannotWitnessStrokeOrItsValues() throws {
        let onlyOpacity = actual().filter { $0.operationID != "style.simple.set" && $0.operationID != "style.simple.get" }
        let report = try plan().report(witnessJSON: witnesses(["style": 4, "style-values": 6]),
                                       completions: onlyOpacity, finalRevision: 3, hasModelAnswer: true, effectAdmissions: admissions)
        #expect(!report.isComplete)
        #expect(report.unresolved.contains { $0.hasPrefix("style:") })
        #expect(report.unresolved.contains { $0.hasPrefix("style-values:") })
    }

    @Test func finalManualRevisionChangeInvalidatesOldVerificationWithoutReplayingEffects() throws {
        let recorded = actual()
        let report = try plan().report(witnessJSON: witnesses(), completions: recorded, finalRevision: 4, hasModelAnswer: true, effectAdmissions: admissions)
        #expect(!report.isComplete)
        #expect(report.verifiedStepIDs == ["style", "opacity"])
        #expect(recorded.count == 5)
    }

    @Test func futureEarlierForeignKeysAndWrongArgumentsCannotSubstitute() throws {
        let plan = try plan()
        #expect(!plan.report(witnessJSON: witnesses(["style": 1]), completions: actual(), finalRevision: 3, hasModelAnswer: true, effectAdmissions: admissions).isComplete)
        var calls = actual()
        calls[1] = completion(3, "style.simple.set", .object(["layer_id": .string(UUID().uuidString), "stroke": .string("#1D4ED8"), "width": .integer(2)]), .bool(true), revision: 2)
        #expect(!plan.report(witnessJSON: witnesses(), completions: calls, finalRevision: 3, hasModelAnswer: true, effectAdmissions: admissions).isComplete)
        let foreign = witnesses().replacingOccurrences(of: run.uuidString.lowercased(), with: UUID().uuidString.lowercased())
        #expect(!plan.report(witnessJSON: foreign, completions: actual(), finalRevision: 3, hasModelAnswer: true, effectAdmissions: admissions).isComplete)
    }

    @Test func plansCannotRetroactivelyExplainEarlierEffectsOrGuessTargets() throws {
        #expect(throws: (any Error).self) { try plan(completions: actual()) }
        #expect(throws: (any Error).self) { try plan(completions: []) }
        let stale = completion(1, "layer.tree.list", .object([:]), .array([.object(["id": .string(layer)])]), revision: 0)
        #expect(throws: (any Error).self) { try plan(completions: [stale]) }
    }

    @Test func readAndAnswerDoNotStandInForAnEffect() throws {
        let plan = try plan()
        let noAnswer = plan.report(witnessJSON: witnesses(), completions: actual(), finalRevision: 3, hasModelAnswer: false, effectAdmissions: admissions)
        #expect(noAnswer.unresolved.contains { $0.contains("no actual model-authored answer") })
        let noWitnesses = plan.report(witnessJSON: nil, completions: actual(), finalRevision: 3, hasModelAnswer: true, effectAdmissions: admissions)
        #expect(!noWitnesses.isComplete)
        let retro = plan.report(witnessJSON: witnesses(["style": 5]), completions: actual(), finalRevision: 3, hasModelAnswer: true, effectAdmissions: admissions)
        #expect(!retro.isComplete)
    }

    @Test func rfc6901IsLiteralAndDoesNotCoerceSearchOrExecute() throws {
        let value = try JSONValue.parse(#"{"a/b":{"~x":[false,null,2]},"":4}"#)
        #expect(JSONPointer.value(at: "/a~1b/~0x/2", in: value) == .integer(2))
        #expect(JSONPointer.value(at: "/a~1b/~0x/01", in: value) == nil)
        #expect(JSONPointer.value(at: "/a~1b/~0x/-", in: value) == nil)
        #expect(JSONPointer.value(at: "/", in: value) == .integer(4))
        #expect(!JSONPointer.isValid("/bad~2escape"))
        #expect(JSONPointer.value(at: "$.a[*]", in: value) == nil)
    }
    @Test func latestApprovalResolutionWinsAndLaterFailureCannotReuseEarlierSuccess() throws {
        let plan = try plan()
        let calls = actual()
        let key = calls[1].key
        let pending = AgentToolCompletion(key: key, operationID: calls[1].operationID, arguments: calls[1].arguments,
            expectedRevision: 1, outcome: .needsApproval(approvalID: "actual", effect: "reversible_edit", scope: layer))
        let granted = [calls[0], pending] + Array(calls.dropFirst())
        #expect(plan.report(witnessJSON: witnesses(), completions: granted, finalRevision: 3, hasModelAnswer: true, effectAdmissions: admissions).isComplete)
        let unknown = AgentToolCompletion(key: key, operationID: calls[1].operationID, arguments: calls[1].arguments,
            expectedRevision: 1, outcome: .failed(message: "Later actual outcome is unknown"))
        #expect(!plan.report(witnessJSON: witnesses(), completions: granted + [unknown], finalRevision: 3, hasModelAnswer: true, effectAdmissions: admissions).isComplete)
    }

    @Test func extraMutatingFieldsAndTrustedProducerKeysCannotWitnessModelActions() throws {
        let plan = try plan()
        var calls = actual()
        var arguments = try #require(calls[1].arguments.objectValue)
        arguments["fill"] = .string("#000000")
        calls[1] = completion(3, "style.simple.set", .object(arguments), .bool(true), revision: 2)
        #expect(!plan.report(witnessJSON: witnesses(), completions: calls, finalRevision: 3, hasModelAnswer: true, effectAdmissions: admissions).isComplete)
        let trusted = Set([OperationKey(runID: run, index: 3)])
        #expect(!plan.report(witnessJSON: witnesses(), completions: actual(), finalRevision: 3, hasModelAnswer: true, effectAdmissions: admissions, trustedKeys: trusted).isComplete)
    }

    @Test func identifierArraysRetainManifestShapeAndRequireEveryLiteralTarget() throws {
        let parameter = try JSONDecoder().decode(ParameterRow.self, from: Data(#"{"name":"layer_ids","type":"array","of":{"type":"layer_id"},"required":true}"#.utf8))
        #expect(parameter.of?["type"] == .string("layer_id"))
        #expect(TargetFacts.identifierPaths(type: parameter.type, of: parameter.of,
            value: .array([.string(layer), .string("other")]), path: "/layer_ids") == ["/layer_ids/0", "/layer_ids/1"])
        #expect(!TargetFacts.isIdentifierShape(type: "sql", of: nil))
        #expect(TargetFacts.isIdentifierValue(.array([.integer(1)]), type: "array", of: .object(["type": .string("feature_id")])))
        #expect(!TargetFacts.isIdentifierValue(.array([.string("one")]), type: "array", of: .object(["type": .string("feature_id")])))
    }

    @Test func wrapperClassificationUsesTheActualInnerManifestRow() throws {
        let manifest = try CapabilityManifest.load(from: Engine())
        let read = EffectiveInvocation.resolve(operationID: "capability.registry.run", arguments: .object([
            "id": .string("layer.tree.list"), "arguments": .object([:])]), manifest: manifest)
        let edit = EffectiveInvocation.resolve(operationID: "capability.registry.run", arguments: .object([
            "id": .string("layer.opacity.set"), "arguments": .object(["layer_id": .string(layer), "opacity": .number(0.6)])]), manifest: manifest)
        #expect(read?.row.kind == "inspect")
        #expect(edit?.row.kind == "action" && edit?.row.effect == "reversible_edit")
        #expect(EffectiveInvocation.resolve(operationID: "capability.registry.run", arguments: .object([
            "id": .string("capability.registry.run"), "arguments": .object([:])]), manifest: manifest) == nil)
    }

    @Test func nativeReceiptChecksRequireActualLatestStructuredFacts() throws {
        let manifest = try CapabilityManifest.load(from: Engine())
        func receiptPlan(_ id: String, pointer: String, equals: JSONValue) throws -> BoundGoalPlan {
            let json = JSONValue.object(["version": .integer(1), "steps": .array([.object([
                "id": .string("native"), "description": .string("Obtain the actual native receipt"),
                "kind": .string("effect"), "operation_id": .string(id), "arguments": .object([:]),
                "proof": .string("receipt"), "result_checks": .array([.object(["pointer": .string(pointer), "equals": equals])])])])]).jsonText
            return try BoundGoalPlan.admit(json: json, runID: run, goalEpoch: 0, afterIndex: 1,
                                          manifest: manifest, completions: [], epochStartIndex: 0, revision: 0)
        }
        let saved = try receiptPlan("host.document.save", pointer: "/written_revision", equals: .string("0"))
        let save = completion(2, "host.document.save", .object([:]), .object(["written_revision": .string("0"), "document_id": .string(UUID().uuidString), "path": .string("/tmp/saved.bcarto")]), revision: 0)
        let witness = JSONValue.array([.object(["step_id": .string("native"), "operation_key": .string(key(2))])]).jsonText
        let report = saved.report(witnessJSON: witness, completions: [save], finalRevision: 0, hasModelAnswer: false, effectAdmissions: ["native": OperationKey(runID: run, index: 2)])
        #expect(report.isComplete && report.receiptStepIDs == ["native"])
        let failed = AgentToolCompletion(key: save.key, operationID: save.operationID, arguments: save.arguments, expectedRevision: 0,
                                        outcome: .failed(message: "Actual late callback failed"))
        #expect(!saved.report(witnessJSON: witness, completions: [save, failed], finalRevision: 0, hasModelAnswer: true, effectAdmissions: ["native": OperationKey(runID: run, index: 2)]).isComplete)
        let close = try receiptPlan("host.document.close", pointer: "/closed", equals: .bool(true))
        let stillOpen = completion(2, "host.document.close", .object([:]), .object(["saved": .bool(true), "closed": .bool(false)]), revision: 0)
        #expect(!close.report(witnessJSON: witness, completions: [stillOpen], finalRevision: 0, hasModelAnswer: true, effectAdmissions: ["native": OperationKey(runID: run, index: 2)]).isComplete)
        #expect(throws: (any Error).self) { try receiptPlan("host.view.toggle_layers_sidebar", pointer: "", equals: .null) }
    }

    @Test func unknownReadValuesNeedNoInventedChecksAndCanPrecedeAdmissionWithinTheUserEpoch() throws {
        let json = #"{"version":1,"steps":[{"id":"read","description":"Read actual unknown layer names","kind":"inspection","operation_id":"layer_tree_list","arguments":{}},{"id":"answer","description":"Report actual names","kind":"answer"}]}"#
        let manifest = try CapabilityManifest.load(from: Engine())
        let plan = try BoundGoalPlan.admit(json: json, runID: run, goalEpoch: 1, afterIndex: 3,
            manifest: manifest, completions: [ground()], epochStartIndex: 0, revision: 1)
        #expect(plan.draft.steps.first?.operationID == "layer.tree.list", "Only the immutable manifest canonicalizes an exact unambiguous tool name")
        let witnesses = JSONValue.array([.object(["step_id": .string("read"), "operation_key": .string(key(1))]),
                                         .object(["step_id": .string("answer")])]).jsonText
        let report = plan.report(witnessJSON: witnesses, completions: [ground()], finalRevision: 1, hasModelAnswer: true, effectAdmissions: [:])
        #expect(report.isComplete && report.inspectionRevisions == ["read": 1])
        #expect(!plan.report(witnessJSON: witnesses, completions: [ground()], finalRevision: 2, hasModelAnswer: true, effectAdmissions: [:]).isComplete,
                "A manual edit invalidates the factual read-only final answer without replaying effects")
        let nextEpoch = try BoundGoalPlan.admit(json: json, runID: run, goalEpoch: 2, afterIndex: 3,
            manifest: manifest, completions: [ground()], epochStartIndex: 2, revision: 1)
        #expect(!nextEpoch.report(witnessJSON: witnesses, completions: [ground()], finalRevision: 1, hasModelAnswer: true, effectAdmissions: [:]).isComplete,
                "An earlier user epoch's key cannot witness this goal's inspection")
        let verification = json.replacingOccurrences(of: "\"kind\":\"inspection\"", with: "\"kind\":\"verification\",\"result_checks\":[{\"pointer\":\"/0/name\",\"equals\":\"Rivers\"}]")
        let finalPlan = try BoundGoalPlan.admit(json: verification, runID: run, goalEpoch: 1, afterIndex: 3,
            manifest: manifest, completions: [ground()], epochStartIndex: 0, revision: 1)
        #expect(!finalPlan.report(witnessJSON: witnesses, completions: [ground()], finalRevision: 1, hasModelAnswer: true, effectAdmissions: [:]).isComplete,
                "Final verification cannot be retroactive even when a prior literal result matches")
    }

    @Test func planDiagnosticsRejectUnknownAmbiguousNamesAndExposeTheSpecificMissingField() throws {
        let manifest = try CapabilityManifest.load(from: Engine())
        do {
            _ = try BoundGoalPlan.decodePlan(#"{"steps":[]}"#, manifest: manifest)
            Issue.record("Missing version was accepted")
        } catch let problem as BoundGoalPlan.Problem {
            #expect(problem.code == "goal_plan.missing_field" && problem.field == "/version")
            #expect(problem.diagnostic["code"] == .string("goal_plan.missing_field"))
        }
        do {
            _ = try BoundGoalPlan.decodePlan(#"{"version":1,"steps":[{"id":"read","description":"Read","kind":"inspection","arguments":"{}"}]}"#, manifest: manifest)
            Issue.record("Arguments JSON string was accepted")
        } catch let problem as BoundGoalPlan.Problem {
            #expect(problem.code == "goal_plan.field_type" && problem.field == "/steps/0/arguments")
        }
        let json = #"{"version":1,"steps":[{"id":"read","description":"Read","kind":"inspection","operation_id":"invented_tool","arguments":{}}]}"#
        #expect(throws: BoundGoalPlan.Problem.self) { try BoundGoalPlan.decodePlan(json, manifest: manifest) }
        let ambiguous = CapabilityManifest(rows: [
            CapabilityRow(id: "a.b", domain: "layer", kind: "inspect", summary: "First"),
            CapabilityRow(id: "a_b", domain: "layer", kind: "inspect", summary: "Second"),
        ])
        #expect(throws: BoundGoalPlan.Problem.self) {
            try BoundGoalPlan.decodePlan(json.replacingOccurrences(of: "invented_tool", with: "a_b"), manifest: ambiguous)
        }
    }

}
