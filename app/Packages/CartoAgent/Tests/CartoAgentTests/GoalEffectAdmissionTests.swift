// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import Testing
@testable import CartoAgent

/// Literal runner admission tests only; scripted facts are not model quality or
/// proof that a model-authored plan includes all actual user intent.
struct GoalEffectAdmissionTests {
    let fixture = GoalEvidenceTests()
    func key(_ index: Int) -> OperationKey { OperationKey(runID: fixture.run, index: index) }
    func reserve(_ ledger: inout GoalEffectAdmission, _ operation: String, _ arguments: JSONValue,
                 index: Int, revision: UInt64 = 1, completions: [AgentToolCompletion]? = nil,
                 trusted: Set<OperationKey> = []) throws {
        try ledger.reserve(operationID: operation, arguments: arguments, expectedRevision: revision,
            key: key(index), completions: completions ?? [fixture.ground()], jobs: [], trustedKeys: trusted)
    }
    func plan(_ steps: [JSONValue], after: Int = 2) throws -> BoundGoalPlan {
        try BoundGoalPlan.admit(json: JSONValue.object(["version": .integer(1), "steps": .array(steps)]).jsonText,
            runID: fixture.run, goalEpoch: 0, afterIndex: after, manifest: CapabilityManifest.load(from: Engine()),
            completions: [fixture.ground()], epochStartIndex: 0, revision: 1)
    }
    func completion(_ key: OperationKey, operation: String, arguments: JSONValue, outcome: Outcome,
                    expected: UInt64 = 1) -> AgentToolCompletion {
        AgentToolCompletion(key: key, operationID: operation, arguments: arguments, expectedRevision: expected, outcome: outcome)
    }

    @Test func extraMutationFieldsRefuseBeforeReservationAndExactIndependentStepsRemainAvailable() throws {
        var ledger = GoalEffectAdmission(plan: try fixture.plan())
        let style = fixture.actual()[1].arguments
        var extra = try #require(style.objectValue)
        extra["fill"] = .string("#000000")
        #expect(throws: BoundGoalPlan.Problem.self) { try reserve(&ledger, "style.simple.set", .object(extra), index: 3) }
        #expect(ledger.keys.isEmpty)
        try reserve(&ledger, "layer.opacity.set", fixture.actual()[2].arguments, index: 4)
        try reserve(&ledger, "style.simple.set", style, index: 5)
        #expect(ledger.keys == ["opacity": key(4), "style": key(5)], "Independent effects need not follow declaration order")
        #expect(throws: BoundGoalPlan.Problem.self) { try reserve(&ledger, "style.simple.set", style, index: 6, revision: 9) }
        #expect(ledger.keys["style"] == key(5), "A later manual revision never reopens a consumed effect")
    }

    @Test func onlyProvenNoEffectValidationAndStaleOutcomesReleaseAnOccurrence() throws {
        let arguments = fixture.actual()[1].arguments
        var ledger = GoalEffectAdmission(plan: try fixture.plan())
        try reserve(&ledger, "style.simple.set", arguments, index: 3)
        ledger.resolved(completion(key(3), operation: "style.simple.set", arguments: arguments,
            outcome: .validationError([ValidationProblem(path: "/width", code: "range", message: "No effect")])))
        #expect(ledger.keys.isEmpty)
        try reserve(&ledger, "style.simple.set", arguments, index: 4)
        ledger.resolved(completion(key(4), operation: "style.simple.set", arguments: arguments,
            outcome: .staleRevision(expected: 1, actual: 2)))
        #expect(ledger.keys.isEmpty)
        try reserve(&ledger, "style.simple.set", arguments, index: 5, revision: 2)
        for outcome in [Outcome.needsApproval(approvalID: "actual", effect: "reversible_edit", scope: fixture.layer),
                        .success(revision: 3, result: .bool(true), summary: "Actual effect"),
                        .failed(message: "Unknown later result"), .cancelled(jobID: nil)] {
            ledger.resolved(completion(key(5), operation: "style.simple.set", arguments: arguments, outcome: outcome, expected: 2))
            #expect(ledger.keys["style"] == key(5))
            #expect(throws: BoundGoalPlan.Problem.self) { try reserve(&ledger, "style.simple.set", arguments, index: 6, revision: 3) }
        }
    }

    @Test func continuationsRequireOriginalKeyArgumentsRevisionAndCurrentEpochReservation() throws {
        let plan = try fixture.plan()
        let arguments = fixture.actual()[1].arguments
        var ledger = GoalEffectAdmission(plan: plan)
        try reserve(&ledger, "style.simple.set", arguments, index: 3)
        let pending = completion(key(3), operation: "style.simple.set", arguments: arguments,
            outcome: .needsInput(field: "native", question: "Actual host decision"))
        #expect(ledger.permitsContinuation(pending))
        #expect(!ledger.permitsContinuation(completion(key(4), operation: pending.operationID, arguments: arguments, outcome: pending.outcome)))
        #expect(!ledger.permitsContinuation(completion(key(3), operation: pending.operationID, arguments: .object([:]), outcome: pending.outcome)))
        #expect(!ledger.permitsContinuation(completion(key(3), operation: pending.operationID, arguments: arguments, outcome: pending.outcome, expected: 2)))
        #expect(!GoalEffectAdmission(plan: plan).permitsContinuation(pending), "A fresh epoch cannot borrow the archived reservation")
        #expect(throws: BoundGoalPlan.Problem.self) { try reserve(&ledger, "layer.opacity.set", fixture.actual()[2].arguments, index: 3) }
        var other = GoalEffectAdmission(plan: plan)
        #expect(throws: BoundGoalPlan.Problem.self) { try reserve(&other, pending.operationID, arguments, index: 3, trusted: [key(3)]) }
        #expect(other.keys.isEmpty, "A trusted producer key cannot be forged into a model action")
    }

    @Test func explicitIdenticalOccurrencesHaveDistinctKeysAndCannotShareOneFinishWitness() throws {
        let original = try #require(JSONValue.parse(fixture.planJSON())["steps"]?.arrayValue)
        var first = try #require(original[0].objectValue), second = first
        first["id"] = .string("first"); second["id"] = .string("second")
        var verify = try #require(original[2].objectValue)
        verify["verifies"] = .array([.string("first"), .string("second")])
        let bound = try plan([.object(first), .object(second), .object(verify)])
        var ledger = GoalEffectAdmission(plan: bound)
        let arguments = fixture.actual()[1].arguments
        try reserve(&ledger, "style.simple.set", arguments, index: 3)
        try reserve(&ledger, "style.simple.set", arguments, index: 4)
        #expect(ledger.keys == ["first": key(3), "second": key(4)])
        #expect(throws: BoundGoalPlan.Problem.self) { try reserve(&ledger, "style.simple.set", arguments, index: 5) }
        let witness = JSONValue.array([("first", 3), ("second", 3), ("style-values", 5)].map { id, index in
            .object(["step_id": .string(id), "operation_key": .string(key(index).description)])
        }).jsonText
        #expect(!bound.report(witnessJSON: witness, completions: fixture.actual(), finalRevision: 3,
            hasModelAnswer: false, effectAdmissions: ledger.keys).isComplete)
    }

    @Test func actualInnerWrapperArgumentsCannotHideAnExtraMutationOrDifferentOperation() throws {
        let original = try #require(JSONValue.parse(fixture.planJSON())["steps"]?.arrayValue)
        var wrapped = try #require(original[0].objectValue)
        wrapped["operation_id"] = .string("capability.registry.run")
        wrapped["arguments"] = .object(["id": .string("style.simple.set"), "arguments": fixture.actual()[1].arguments])
        var ledger = GoalEffectAdmission(plan: try plan([.object(wrapped), original[2]]))
        let exact = try #require(wrapped["arguments"])
        var extra = try #require(fixture.actual()[1].arguments.objectValue)
        extra["fill"] = .string("#000000")
        #expect(throws: BoundGoalPlan.Problem.self) { try reserve(&ledger, "capability.registry.run", .object([
            "id": .string("style.simple.set"), "arguments": .object(extra)]), index: 3) }
        #expect(throws: BoundGoalPlan.Problem.self) { try reserve(&ledger, "capability.registry.run", .object([
            "id": .string("layer.tree.list"), "arguments": .object([:])]), index: 4) }
        #expect(ledger.keys.isEmpty)
        try reserve(&ledger, "capability.registry.run", exact, index: 5)
        #expect(ledger.keys == ["style": key(5)])
    }

    @Test func inspectionBindingsNeedFreshActualFactsAndDynamicAmbiguityFailsClosed() throws {
        func read(_ id: String) -> JSONValue { .object(["id": .string(id), "description": .string("Read actual ID"),
            "kind": .string("inspection"), "operation_id": .string("layer.tree.list"), "arguments": .object([:])]) }
        func effect(_ id: String, source: String) -> JSONValue { .object(["id": .string(id), "description": .string("Rename actual inspected layer"),
            "kind": .string("effect"), "operation_id": .string("layer.name.set"), "arguments": .object(["name": .string("Renamed")]),
            "bindings": .array([.object(["argument": .string("layer_id"), "from_step": .string(source), "pointer": .string("/0/id")])])]) }
        func verify(_ effects: [String]) -> JSONValue { .object(["id": .string("verify"), "description": .string("Inspect final name"),
            "kind": .string("verification"), "operation_id": .string("layer.tree.list"), "arguments": .object([:]),
            "verifies": .array(effects.map(JSONValue.string)), "result_checks": .array([.object(["pointer": .string("/0/name"), "equals": .string("Renamed")])])]) }
        let arguments = JSONValue.object(["layer_id": .string(fixture.layer), "name": .string("Renamed")])
        var ledger = GoalEffectAdmission(plan: try plan([read("read"), effect("rename", source: "read"), verify(["rename"])]))
        #expect(throws: BoundGoalPlan.Problem.self) { try reserve(&ledger, "layer.name.set", arguments, index: 3, revision: 2) }
        let fresh = fixture.completion(4, "layer.tree.list", .object([:]), .array([.object(["id": .string(fixture.layer)])]), revision: 2)
        try reserve(&ledger, "layer.name.set", arguments, index: 5, revision: 2, completions: [fixture.ground(), fresh])
        #expect(ledger.keys["rename"] == key(5))
        var ambiguous = GoalEffectAdmission(plan: try plan([read("a"), read("b"), effect("one", source: "a"), effect("two", source: "b"), verify(["one", "two"])]))
        do { try reserve(&ambiguous, "layer.name.set", arguments, index: 3); Issue.record("Ambiguous binding sources admitted") }
        catch let problem as BoundGoalPlan.Problem { #expect(problem.code == "runner.goal_step_ambiguous") }
        #expect(ambiguous.keys.isEmpty)
    }

    @Test func createdIdentifierBindingsUseLatestActualReservedResultAndNeverTrustedOrFailedEvidence() throws {
        let steps = try #require(JSONValue.parse(GoalScript.json(["version": 1, "steps": [
            ["id": "import", "description": "Import the requested local file", "kind": "effect", "operation_id": "data.file.import", "arguments": ["path": "/tmp/owned-rivers.geojson", "name": "New Rivers"]],
            ["id": "rename", "description": "Rename the actual imported layer", "kind": "effect", "operation_id": "layer.name.set", "arguments": ["name": "Renamed"],
             "bindings": [["argument": "layer_id", "from_step": "import", "pointer": "/id"]]],
            ["id": "verify", "description": "Inspect final imported name", "kind": "verification", "operation_id": "layer.tree.list", "arguments": [:],
             "verifies": ["import", "rename"], "result_checks": [["pointer": "/0/name", "equals": "Renamed"]]],
        ]]))["steps"]?.arrayValue)
        var imported = GoalEffectAdmission(plan: try plan(steps))
        let importArguments = try #require(steps[0]["arguments"])
        let renameArguments = JSONValue.object(["layer_id": .string(fixture.layer), "name": .string("Renamed")])
        try reserve(&imported, "data.file.import", importArguments, index: 3)
        let pending = completion(key(3), operation: "data.file.import", arguments: importArguments,
            outcome: .needsApproval(approvalID: "actual", effect: "reversible_edit", scope: "local source"))
        let success = completion(key(3), operation: pending.operationID, arguments: importArguments,
            outcome: .success(revision: 2, result: .object(["id": .string(fixture.layer)]), summary: "Actual imported ID"))
        let failure = completion(key(3), operation: pending.operationID, arguments: importArguments,
            outcome: .failed(message: "Later factual failure cannot reuse the old success"))
        for evidence in [[pending], [pending, success, failure]] {
            var rejected = imported
            #expect(throws: BoundGoalPlan.Problem.self) {
                try reserve(&rejected, "layer.name.set", renameArguments, index: 4, revision: 2, completions: evidence)
            }
            #expect(rejected.keys == ["import": key(3)])
        }
        var trusted = imported
        #expect(throws: BoundGoalPlan.Problem.self) {
            try reserve(&trusted, "layer.name.set", renameArguments, index: 4, revision: 2, completions: [success], trusted: [key(3)])
        }
        var wrong = imported
        #expect(throws: BoundGoalPlan.Problem.self) {
            try reserve(&wrong, "layer.name.set", .object(["layer_id": .string(UUID().uuidString), "name": .string("Renamed")]),
                index: 4, revision: 2, completions: [pending, success])
        }
        try reserve(&imported, "layer.name.set", renameArguments, index: 4, revision: 2, completions: [pending, success])
        #expect(imported.keys == ["import": key(3), "rename": key(4)])
    }

    @Test func noncanonicalOptionalNullPlanIsRejectedWithoutRewritingItsFrozenLiteral() throws {
        let engine = Engine()
        let manifest = try CapabilityManifest.load(from: engine)
        let catalog = try ToolCatalog(manifest: manifest, invoker: engine, turn: TurnContext(runID: fixture.run, startingRevision: 1))
        let bound = try fixture.plan()
        try bound.requireCanonicalArguments(catalog: catalog)
        let original = try #require(JSONValue.parse(fixture.planJSON())["steps"]?.arrayValue)
        var effect = try #require(original[0].objectValue)
        var arguments = try #require(effect["arguments"]?.objectValue)
        arguments["width"] = .null
        effect["arguments"] = .object(arguments)
        let noncanonical = try plan([.object(effect), original[2]])
        do { try noncanonical.requireCanonicalArguments(catalog: catalog); Issue.record("Noncanonical optional null was silently accepted") }
        catch let problem as BoundGoalPlan.Problem {
            #expect(problem.code == "goal_plan.noncanonical_arguments" && problem.field == "/width")
            #expect(problem.message.contains("original null") && problem.message.contains("<omitted>"))
        }
        #expect(noncanonical.draft.steps.first?.arguments?["width"] == .null, "The original literal remains unchanged")
    }

    @Test func repeatedExternalOccurrencesNeedActualSynchronousSuccessAndNoUnsettledWork() throws {
        let manifest = try CapabilityManifest.load(from: Engine())
        let row = try #require(manifest.row(id: "data.file.import"))
        let success = completion(key(3), operation: row.id, arguments: .object([:]),
            outcome: .success(revision: 2, result: .object(["id": .string(fixture.layer)]), summary: "Actual synchronous import"))
        #expect(AgentRunMonitor.permitsAnotherExternalOccurrence(after: success, row: row, inFlight: false, hasJobWork: false))
        #expect(!AgentRunMonitor.permitsAnotherExternalOccurrence(after: success, row: row, inFlight: true, hasJobWork: false))
        #expect(!AgentRunMonitor.permitsAnotherExternalOccurrence(after: success, row: row, inFlight: false, hasJobWork: true),
                "A completed logical record cannot stand in for physical settlement")
        for outcome in [Outcome.jobStarted(jobID: "real", kind: "import"), .failed(message: "Unknown"), .cancelled(jobID: "real"),
                        .needsApproval(approvalID: "old", effect: "reversible_edit", scope: "file"), .needsInput(field: "file", question: "Actual picker")] {
            let unresolved = completion(key(3), operation: row.id, arguments: success.arguments, outcome: outcome)
            #expect(!AgentRunMonitor.permitsAnotherExternalOccurrence(after: unresolved, row: row, inFlight: false, hasJobWork: false))
        }
    }
}
