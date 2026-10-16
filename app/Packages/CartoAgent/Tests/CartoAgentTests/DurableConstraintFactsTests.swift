// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import FoundationModels
import Testing
@testable import CartoAgent

@Suite(ConversationFixtureLifetime())
struct DurableConstraintFactsTests {
    @Test func structuredJSONKeepsEveryEngineUnsignedRevisionExactly() throws {
        let examples: [(String, JSONValue)] = [
            ("-9223372036854775808", .integer(Int64.min)),
            ("9223372036854775807", .integer(Int64.max)),
            ("9223372036854775808", .unsignedInteger(UInt64(Int64.max) + 1)),
            ("18446744073709551615", .unsignedInteger(UInt64.max)),
        ]
        for (text, exact) in examples {
            let value = try JSONValue.parse(text)
            #expect(value == exact)
            #expect(value.jsonText == text)
            #expect(try JSONValue.parse(value.jsonText) == exact)
            #expect(Set([value, exact]).count == 1)
        }
        #expect(try JSONValue.parse("9223372036854775807") != JSONValue.parse("9223372036854775808"))
        #expect(try JSONValue.parse("18446744073709551614") != JSONValue.parse("18446744073709551615"))
    }

    private func record(engine: Engine, store: ConversationStore, fixture: (conversation: UUID, run: UUID, prompt: Int64),
                        operation: String, arguments: JSONValue, index: Int) throws -> Outcome {
        let invoker = try engine.beginNativeAgentRun(documentID: engine.documentId())
        let key = OperationKey(runID: fixture.run, index: index)
        let request = JSONValue.object(["operation_id": .string(operation), "arguments": arguments,
            "expected_revision": .integer(Int64(engine.revision())), "idempotency_key": .string(key.description)])
        try store.record(.init(conversationID: fixture.conversation, runID: fixture.run, kind: .toolCall,
            operationKey: key, capabilityID: operation, payload: .bounded(arguments.jsonText, limit: BoundedJSON.argumentLimit)))
        let trusted = try JSONValue.parse(invoker.authorizeUserConstraintRequest(requestJSON: request.jsonText, userEventID: fixture.prompt))
        var authorized = try #require(request.objectValue)
        authorized["approval_id"] = .string(try #require(trusted["approval_id"]?.stringValue))
        let outcome = Outcome.decode(try invoker.invokeAuthorized(requestJSON: JSONValue.object(authorized).jsonText))
        try #require(outcome.tag == "success", "The actual engine request must succeed before testing durable facts: \(outcome.jsonText)")
        try store.recordToolOutcome(.init(conversationID: fixture.conversation, runID: fixture.run, kind: .toolResult,
            operationKey: key, capabilityID: operation, revision: outcome.revision), argumentsJSON: arguments.jsonText, outcome: outcome)
        return outcome
    }

    @Test func actualEngineConstraintResultsSurviveStoreReopenWithTheirOriginalFullProvenance() throws {
        let directory = try TemporaryDirectory(), engine = Engine()
        let service = ConversationFixtures.service(directory)
        let (store, _) = try ConversationFixtures.open(service, engine.documentId())
        let fixture = try ConversationFixtures.seed(store)
        let arguments = try JSONValue.parse("""
            {"record":{"id":"owned-opaque-id","kind":"preserve_manual_labels","text":"Keep my placements",
            "value":null,"scope":{"document_id":"\(engine.documentId())","layer_ids":[],"region":null,"stale_layer_ids":[]},
            "provenance":{"source":"user_explicit","event_id":\(fixture.prompt),"stated_at_revision":0},
            "lifetime":{"kind":"until_revoked","expires_at_revision":18446744073709551615},"active":true}}
            """)
        let outcome = try record(engine: engine, store: store, fixture: fixture,
            operation: "agent.constraint.add", arguments: arguments, index: 2)
        guard case .success(_, let actual, _) = outcome else { throw CocoaError(.coderInvalidValue) }
        let saved = try #require(try store.engineConstraintFacts().first)
        #expect(saved.record == actual && saved.constraintID == "owned-opaque-id")
        #expect(saved.record["lifetime"]?["expires_at_revision"] == .unsignedInteger(UInt64.max))
        #expect(saved.record["provenance"]?["event_id"] == .integer(fixture.prompt))
        let sourceProject = try engine.projectJson()
        let reopened = Engine(); try reopened.loadProjectJson(json: sourceProject)
        let freshService = ConversationFixtures.service(directory)
        let (freshStore, _) = try ConversationFixtures.open(freshService, reopened.documentId())
        #expect(try freshStore.engineConstraintFacts().first?.record == actual)
        let preparation = try freshStore.prepareConstraintFacts(conversationID: fixture.conversation)
        let binding = try reopened.beginNativeAgentRun(documentID: reopened.documentId())
        let raw = try #require(try binding.restoreConstraintFacts(json: preparation.hostJSON(conversationID: fixture.conversation),
            expectedRevision: reopened.revision()))
        let restored = Outcome.decode(raw)
        let confirmed = try freshStore.acknowledgeConstraintRestoration(restored, conversationID: fixture.conversation)
        #expect(try JSONValue.parse(confirmed) == .array([actual]))
        // The result remains a fact, not a replayed trusted user event or approval.
        let removal = Outcome.decode(try binding.invoke(operationID: "agent.constraint.remove",
            argumentsJSON: #"{"id":"owned-opaque-id"}"#, expectedRevision: reopened.revision(), idempotencyKey: "fresh-remove"))
        guard case .needsApproval = removal else { Issue.record("Restored fact minted authority: \(removal)"); return }
    }
    private func arguments(engine: Engine, event: Int64, id: String, lifetime: String = "until_revoked",
                           expiry: JSONValue = .null) -> JSONValue {
        .object(["record": .object([
            "id": .string(id), "kind": .string("preserve_manual_labels"), "text": .string("Keep my placements"), "value": .null,
            "scope": .object(["document_id": .string(engine.documentId()), "layer_ids": .array([]), "region": .null, "stale_layer_ids": .array([])]),
            "provenance": .object(["source": .string("user_explicit"), "event_id": .integer(event),
                                   "stated_at_revision": .integer(Int64(engine.revision()))]),
            "lifetime": .object(["kind": .string(lifetime), "expires_at_revision": expiry]), "active": .bool(true)
        ])])
    }

    private func freshPrompt(_ text: String, store: ConversationStore,
                             fixture: (conversation: UUID, run: UUID, prompt: Int64)) throws -> (conversation: UUID, run: UUID, prompt: Int64) {
        let event = try store.record(.init(conversationID: fixture.conversation, runID: fixture.run, kind: .userPrompt, text: text))
        return (fixture.conversation, fixture.run, event)
    }

    @Test func actualSetAndRemovalKeepOriginalRecordsAndRetainHistoryUntilExplicitRevocation() throws {
        let directory = try TemporaryDirectory(), engine = Engine(), clock = TestClock()
        let service = ConversationFixtures.service(directory, clock: clock)
        let (store, _) = try ConversationFixtures.open(service, engine.documentId())
        let initial = try ConversationFixtures.seed(store)
        _ = try record(engine: engine, store: store, fixture: initial, operation: "agent.constraint.add",
            arguments: arguments(engine: engine, event: initial.prompt, id: "durable"), index: 2)
        let edit = try freshPrompt("Update my constraint wording", store: store, fixture: initial)
        let updated = try record(engine: engine, store: store, fixture: edit, operation: "agent.constraint.set",
            arguments: .object(["id": .string("durable"), "patch": .object(["text": .string("Keep these original manual placements")])]), index: 3)
        guard case .success(_, let actual, _) = updated else { throw CocoaError(.coderInvalidValue) }
        try store.endRun(initial.run, state: .completed, finalRevision: engine.revision(), transcript: nil)
        clock.advance(days: 40)
        #expect(try service.setRetention(.init(days: 30)).conversationsRemoved == 0)
        #expect(throws: ConversationStoreError.protectedHistory) { try store.removeConversation(initial.conversation) }
        #expect(throws: ConversationStoreError.protectedHistory) { try service.remove(documentID: engine.documentId()) }
        let revokeRun = try store.beginRun(conversationID: initial.conversation, model: ConversationFixtures.model,
                                           goal: "Revoke the constraint", baseRevision: engine.revision())
        let revokeEvent = try store.record(.init(conversationID: initial.conversation, runID: revokeRun, kind: .userPrompt, text: "Revoke the constraint"))
        let revoke = (conversation: initial.conversation, run: revokeRun, prompt: revokeEvent)
        _ = try record(engine: engine, store: store, fixture: revoke, operation: "agent.constraint.remove",
            arguments: .object(["id": .string("durable")]), index: 1)
        try store.endRun(revokeRun, state: .completed, finalRevision: engine.revision(), transcript: nil)
        let tombstone = try #require(try store.engineConstraintFacts().first)
        #expect(tombstone.removed && tombstone.record == actual)
        #expect(tombstone.operationKey == OperationKey(runID: revokeRun, index: 1))
        #expect(try store.prepareConstraintFacts(conversationID: initial.conversation).records.isEmpty)
        try service.remove(documentID: engine.documentId())
        #expect(!service.hasStore(documentID: engine.documentId()))
    }

    @Test func conversationAndDocumentLifetimesAreNotPromotedToUntilRevokedOnFreshOpen() throws {
        let directory = try TemporaryDirectory(), engine = Engine()
        let service = ConversationFixtures.service(directory)
        let (store, _) = try ConversationFixtures.open(service, engine.documentId())
        let initial = try ConversationFixtures.seed(store)
        _ = try record(engine: engine, store: store, fixture: initial, operation: "agent.constraint.add",
            arguments: arguments(engine: engine, event: initial.prompt, id: "conversation", lifetime: "conversation"), index: 2)
        let next = try freshPrompt("Keep this while the document is open", store: store, fixture: initial)
        _ = try record(engine: engine, store: store, fixture: next, operation: "agent.constraint.add",
            arguments: arguments(engine: engine, event: next.prompt, id: "document", lifetime: "document"), index: 3)
        try store.endRun(initial.run, state: .completed, finalRevision: engine.revision(), transcript: nil)
        let other = try store.createConversation(title: "Another actual host conversation")
        let same = try store.prepareConstraintFacts(conversationID: initial.conversation)
        #expect(same.records.compactMap { $0["id"]?.stringValue } == ["conversation"])
        let switched = try store.prepareConstraintFacts(conversationID: other)
        #expect(switched.records.isEmpty && switched.retiredIDs == ["conversation"])
        // A proposed switch does not alter durable evidence before host admission.
        #expect(try store.engineConstraintFacts().allSatisfy { !$0.removed })
        let reopened = Engine(); try reopened.loadProjectJson(json: engine.projectJson())
        let binding = try reopened.beginNativeAgentRun(documentID: reopened.documentId())
        let outcome = Outcome.decode(try #require(try binding.restoreConstraintFacts(json: switched.hostJSON(conversationID: other), expectedRevision: reopened.revision())))
        #expect(try JSONValue.parse(store.acknowledgeConstraintRestoration(outcome, conversationID: other)) == .array([]))
        let facts = try store.engineConstraintFacts()
        #expect(facts.first { $0.constraintID == "conversation" }?.removed == true)
        #expect(facts.first { $0.constraintID == "document" }?.removed == false)
    }

    @Test func revisionExpiryStopsRestorationAndHistoryProtectionOnlyAfterActualHostValidation() throws {
        let directory = try TemporaryDirectory(), engine = Engine()
        let service = ConversationFixtures.service(directory)
        let (store, _) = try ConversationFixtures.open(service, engine.documentId())
        let fixture = try ConversationFixtures.seed(store)
        _ = try record(engine: engine, store: store, fixture: fixture, operation: "agent.constraint.add",
            arguments: arguments(engine: engine, event: fixture.prompt, id: "expires", expiry: .integer(0)), index: 2)
        try store.endRun(fixture.run, state: .completed, finalRevision: engine.revision(), transcript: nil)
        try #require(try engine.setCrs(crs: "EPSG:4326"), "Expiry requires an actual revision-changing manual command")
        #expect(engine.revision() > 0)
        #expect(throws: ConversationStoreError.protectedHistory) { try service.remove(documentID: engine.documentId()) }
        let preparation = try store.prepareConstraintFacts(conversationID: fixture.conversation)
        let binding = try engine.beginNativeAgentRun(documentID: engine.documentId())
        let result = Outcome.decode(try #require(try binding.restoreConstraintFacts(json: preparation.hostJSON(conversationID: fixture.conversation), expectedRevision: engine.revision())))
        #expect(try JSONValue.parse(store.acknowledgeConstraintRestoration(result, conversationID: fixture.conversation)) == .array([]))
        #expect(try store.engineConstraintFacts().first?.removed == true)
        try service.remove(documentID: engine.documentId())
        #expect(!service.hasStore(documentID: engine.documentId()))
    }

    @Test func actualRunnerCompactsWholeOldTurnsAndRestatesFullFactsGoalAndUnresolvedQuestions() async throws {
        let harness = try await AgentRunnerTests.harness([FakeTurn(steps: [.text("The stored facts are available; no map changes were made.")])])
        let conversation = try #require(harness.store.conversations().first).id
        let oldRun = try harness.store.beginRun(conversationID: conversation, model: ConversationFixtures.model,
                                               goal: "Keep my manual placements", baseRevision: 0)
        let prompt = try harness.store.record(.init(conversationID: conversation, runID: oldRun, kind: .userPrompt, text: "Keep my manual placements"))
        let fixture = (conversation: conversation, run: oldRun, prompt: prompt)
        let output = try record(engine: harness.host.engine, store: harness.store, fixture: fixture, operation: "agent.constraint.add",
            arguments: arguments(engine: harness.host.engine, event: prompt, id: "compact-original", expiry: .unsignedInteger(UInt64.max)), index: 1)
        guard case .success(_, let fact, _) = output else { throw CocoaError(.coderInvalidValue) }
        try harness.store.endRun(oldRun, state: .completed, finalRevision: 0, transcript: nil)
        let question = "Which of the two surveyed labels should be the final anchor?"
        _ = try harness.store.openQuestion(conversationID: conversation, text: question, sourceEventID: prompt)
        let history = Transcript(entries: [
            .prompt(.init(id: "old-prompt", segments: [Fixtures.text("old-p", String(repeating: "historical filler ", count: 20_000))])),
            .response(.init(id: "old-response", segments: [Fixtures.text("old-r", "The old turn is complete.")])),
            .prompt(.init(id: "latest-prompt", segments: [Fixtures.text("latest-p", "Inspect my current map.")])),
            .response(.init(id: "latest-response", segments: [Fixtures.text("latest-r", "No prior edits are inferred.")]))
        ])
        let goal = "Explain the current map while preserving the manual placements"
        let stream = harness.runner.subscribe()
        _ = try await harness.runner.start(goal: goal, profile: AgentRunnerTests.profile, history: history)
        let (_, events) = try await AgentRunnerTests.ended(stream)
        #expect(events.contains { if case .compacted(let handoff) = $0.value {
            handoff.droppedEntryIDs.contains("old-prompt") && handoff.droppedEntryIDs.contains("old-response")
        } else { false } })
        let instructions = try #require(harness.provider.lastInstructions)
        #expect(instructions.contains("Current goal: " + goal))
        #expect(instructions.contains(question))
        #expect(instructions.contains(JSONValue.array([fact]).jsonText))
        #expect(instructions.contains("facts, not new authorization"))
        #expect(harness.host.engine.revision() == 0 && !harness.host.engine.canUndo())
    }

    @Test func firstGenerationRefusesAnIndivisibleFactBudgetInsteadOfSilentlyDroppingQuestions() async throws {
        let harness = try await AgentRunnerTests.harness([FakeTurn(steps: [.text("This generation must not begin.")])])
        let conversation = try #require(harness.store.conversations().first).id
        let event = try harness.store.record(.init(conversationID: conversation, kind: .userPrompt, text: "A still-unresolved material question"))
        let question = String(repeating: "Which exact surveyed anchor applies? ", count: 4_000)
        let questionID = try harness.store.openQuestion(conversationID: conversation, text: question, sourceEventID: event)
        let stream = harness.runner.subscribe()
        _ = try await harness.runner.start(goal: "Explain my map", profile: AgentRunnerTests.profile,
            limits: .init(contextTokens: 4096, reservedOutputTokens: 512))
        let (summary, _) = try await AgentRunnerTests.ended(stream)
        #expect(summary.stage == .failed && harness.provider.model.turnsPlayed == 0)
        #expect(summary.message.contains("configured context: 4096 tokens; output reserve: 512 tokens"))
        #expect(summary.message.contains("Confirmed facts and unresolved questions were retained"))
        #expect(harness.provider.lastInstructions == nil && harness.host.calls.isEmpty)
        #expect(harness.store.openQuestions(conversationID: conversation).map(\.text) == [question])
        #expect(harness.host.engine.revision() == 0)
        // The same normal budget/provider can generate once the user actually
        // dismisses this question; the first refusal was not a tiny base budget.
        try harness.store.dismissQuestion(questionID)
        let retry = harness.runner.subscribe()
        _ = try await harness.runner.start(goal: "Explain my map", profile: AgentRunnerTests.profile,
            limits: .init(contextTokens: 4096, reservedOutputTokens: 512))
        let (retried, _) = try await AgentRunnerTests.ended(retry)
        #expect(retried.stage == .completed && harness.provider.model.turnsPlayed == 1)
    }

    @Test func aLaterConversationCannotPruneTheOriginalSourceOfAnActiveUntilRevokedFact() throws {
        let directory = try TemporaryDirectory(), engine = Engine(), clock = TestClock()
        let service = ConversationFixtures.service(directory, clock: clock)
        let (store, _) = try ConversationFixtures.open(service, engine.documentId())
        let source = try ConversationFixtures.seed(store)
        _ = try record(engine: engine, store: store, fixture: source, operation: "agent.constraint.add",
            arguments: arguments(engine: engine, event: source.prompt, id: "original-source"), index: 2)
        try store.endRun(source.run, state: .completed, finalRevision: 0, transcript: nil)
        let other = try store.createConversation(title: "Revise wording without changing original provenance")
        let run = try store.beginRun(conversationID: other, model: ConversationFixtures.model, goal: "Revise the wording", baseRevision: 0)
        let event = try store.record(.init(conversationID: other, runID: run, kind: .userPrompt, text: "Make the wording more explicit"))
        _ = try record(engine: engine, store: store, fixture: (other, run, event), operation: "agent.constraint.set",
            arguments: .object(["id": .string("original-source"), "patch": .object(["text": .string("Keep these surveyed manual placements")])]), index: 1)
        try store.endRun(run, state: .completed, finalRevision: 0, transcript: nil)
        let fact = try #require(try store.engineConstraintFacts().first)
        #expect(fact.conversationID == other && fact.record["provenance"]?["event_id"] == .integer(source.prompt))
        clock.advance(days: 40)
        #expect(try service.setRetention(.init(days: 30)).conversationsRemoved == 0)
        for conversation in [source.conversation, other] {
            #expect(throws: ConversationStoreError.protectedHistory) { try store.removeConversation(conversation) }
        }
        #expect(store.events(conversationID: source.conversation).contains { $0.id == source.prompt })
    }

    @Test func credentialChangingTypedPersistenceRefusesWithoutStoringSecretsOrCancellingTheActualEffect() throws {
        let directory = try TemporaryDirectory(), host = RunnerHost()
        let (store, _) = try ConversationFixtures.open(ConversationFixtures.service(directory), host.documentID())
        let conversation = try store.createConversation(title: "Owned synthetic credential refusal")
        let run = try store.beginRun(conversationID: conversation, model: ConversationFixtures.model, goal: "A constraint with synthetic sensitive text", baseRevision: 0)
        let user = try store.record(.init(conversationID: conversation, runID: run, kind: .userPrompt, text: "Keep the exact constraint text"))
        let key = OperationKey(runID: run, index: 1), operation = "agent.constraint.add"
        let secret = "hf_SyntheticFixtureToken123456789"
        let initial = arguments(engine: host.engine, event: user, id: "sensitive")
        var typed = try #require(initial["record"]?.objectValue)
        typed["text"] = .string("The exact user constraint includes " + secret)
        let args = JSONValue.object(["record": .object(typed)])
        let binding = try host.beginRun(documentID: host.documentID(), capabilityScope: .full)
        let monitor = AgentRunMonitor(host: binding, scope: .full, documentID: host.documentID(), runID: run,
            limits: .init(), store: store, conversationID: conversation, initialRevision: 0, emit: { _, _ in })
        try monitor.prepareMetadata()
        try store.record(.init(conversationID: conversation, runID: run, kind: .toolCall, operationKey: key,
            capabilityID: operation, payload: .bounded(args.jsonText, limit: BoundedJSON.argumentLimit)))
        try store.setEffect(key, status: .prepared, jobID: nil, revisionBefore: 0, revisionAfter: nil, flags: [], capabilityID: operation)
        let request = JSONValue.object(["operation_id": .string(operation), "arguments": args,
            "expected_revision": .integer(0), "idempotency_key": .string(key.description)])
        let trusted = try JSONValue.parse(binding.authorizeUserConstraintRequest(requestJSON: request.jsonText, userEventID: user))
        var authorized = try #require(request.objectValue)
        authorized["approval_id"] = .string(try #require(trusted["approval_id"]?.stringValue))
        let actual = Outcome.decode(try binding.invokeAuthorized(requestJSON: JSONValue.object(authorized).jsonText))
        try #require(actual.tag == "success", "The real engine must establish the source fact first: \(actual.jsonText)")
        #expect(try JSONValue.parse(host.engine.contextSnapshotJson())["constraints"]?.arrayValue?.first?["text"] == typed["text"])
        monitor.resolved(operationID: operation, argumentsJSON: args.jsonText, expectedRevision: 0, key: key.description, outcome: actual)
        #expect(monitor.snapshot.haltKind == .persistence)
        #expect(monitor.snapshot.completions.map(\.outcome) == [actual])
        #expect(!monitor.snapshot.completions.contains { if case .cancelled = $0.outcome { true } else { false } })
        #expect(monitor.snapshot.reason?.contains("exact durable facts contain credentials") == true)
        #expect(try store.engineConstraintFacts().isEmpty)
        #expect(store.effect(key)?.status == .prepared, "Persistence is unresolved, not a fabricated rollback or completed evidence write")
        let saved = String(decoding: try ConversationCoding.encoder().encode(store.allEvents()), as: UTF8.self)
        #expect(!saved.contains(secret) && saved.contains("redacted"))
        #expect(!String(describing: ConversationStoreError.credentialFactPersistenceRefused).contains(secret))
    }

    @Test func explicitImportKeepsOriginalTypedMetadataAsForeignHistoryWithoutRestoringLiveFacts() throws {
        let directory = try TemporaryDirectory(), sourceEngine = Engine(), targetEngine = Engine()
        let service = ConversationFixtures.service(directory)
        let (source, _) = try ConversationFixtures.open(service, sourceEngine.documentId())
        let fixture = try ConversationFixtures.seed(source)
        let added = try record(engine: sourceEngine, store: source, fixture: fixture, operation: "agent.constraint.add",
            arguments: arguments(engine: sourceEngine, event: fixture.prompt, id: "foreign-original", expiry: .unsignedInteger(UInt64.max)), index: 2)
        guard case .success(_, let original, _) = added else { throw CocoaError(.coderInvalidValue) }
        try source.endRun(fixture.run, state: .completed, finalRevision: 0, transcript: nil)
        #expect(try service.importHistory(from: sourceEngine.documentId(), into: targetEngine.documentId()) == 1)
        let (target, _) = try ConversationFixtures.open(service, targetEngine.documentId())
        let imported = try #require(try target.engineConstraintFacts().first)
        #expect(imported.record == original && imported.removed)
        #expect(imported.record["scope"]?["document_id"] == .string(sourceEngine.documentId()))
        #expect(target.events(conversationID: fixture.conversation).contains { $0.id == imported.resultEventID && $0.kind == .toolResult })
        let preparation = try target.prepareConstraintFacts(conversationID: fixture.conversation)
        #expect(!preparation.needsHostPublication && preparation.records.isEmpty)
        #expect(try !target.documentHasActiveConstraints())
        let binding = try targetEngine.beginNativeAgentRun(documentID: targetEngine.documentId())
        let actual = Outcome.decode(try #require(try binding.restoreConstraintFacts(json: preparation.hostJSON(conversationID: fixture.conversation), expectedRevision: 0)))
        #expect(try JSONValue.parse(target.acknowledgeConstraintRestoration(actual, conversationID: fixture.conversation)) == .array([]))
        #expect(try JSONValue.parse(targetEngine.contextSnapshotJson())["constraints"] == .array([]))
        #expect(targetEngine.pendingApprovalsJson() == "[]" && targetEngine.revision() == 0)
    }

    @Test func earlyArgumentValidationRemainsAResultWithoutInventingAPreInvocationCall() throws {
        let directory = try TemporaryDirectory()
        let (store, _) = try ConversationFixtures.open(ConversationFixtures.service(directory), ConversationFixtures.documentID())
        let fixture = try ConversationFixtures.seed(store)
        let key = OperationKey(runID: fixture.run, index: 2)
        let result = Outcome.validationError([.init(path: "/", code: "invalid_json", message: "Expected JSON")])
        try store.recordToolOutcome(.init(conversationID: fixture.conversation, runID: fixture.run, kind: .toolResult,
            operationKey: key, capabilityID: "layer.opacity.set", payload: .bounded(result.jsonText, limit: BoundedJSON.resultLimit)),
            argumentsJSON: "invalid json", outcome: result)
        #expect(store.events(conversationID: fixture.conversation).contains { $0.kind == .toolResult && $0.operationKey == key })
        #expect(try store.engineConstraintFacts().isEmpty)
    }

    @Test func actualConstraintResultCannotBeAttachedToDifferentRecordedArguments() throws {
        let directory = try TemporaryDirectory(), engine = Engine()
        let (store, _) = try ConversationFixtures.open(ConversationFixtures.service(directory), engine.documentId())
        let fixture = try ConversationFixtures.seed(store)
        let key = OperationKey(runID: fixture.run, index: 2), operation = "agent.constraint.add"
        let args = arguments(engine: engine, event: fixture.prompt, id: "actual-result")
        let other = arguments(engine: engine, event: fixture.prompt, id: "different-invocation")
        try store.record(.init(conversationID: fixture.conversation, runID: fixture.run, kind: .toolCall, operationKey: key,
            capabilityID: operation, payload: .bounded(other.jsonText, limit: BoundedJSON.argumentLimit)))
        let binding = try engine.beginNativeAgentRun(documentID: engine.documentId())
        let request = JSONValue.object(["operation_id": .string(operation), "arguments": args,
            "expected_revision": .integer(0), "idempotency_key": .string(key.description)])
        let trusted = try JSONValue.parse(binding.authorizeUserConstraintRequest(requestJSON: request.jsonText, userEventID: fixture.prompt))
        var authorized = try #require(request.objectValue)
        authorized["approval_id"] = .string(try #require(trusted["approval_id"]?.stringValue))
        let actual = Outcome.decode(try binding.invokeAuthorized(requestJSON: JSONValue.object(authorized).jsonText))
        try #require(actual.tag == "success", "The real engine must establish the original result: \(actual.jsonText)")
        #expect(throws: ConversationStoreError.notFound("exact originating constraint invocation")) {
            try store.recordToolOutcome(.init(conversationID: fixture.conversation, runID: fixture.run, kind: .toolResult,
                operationKey: key, capabilityID: operation), argumentsJSON: args.jsonText, outcome: actual)
        }
        #expect(try store.engineConstraintFacts().isEmpty)
        #expect(!store.events(conversationID: fixture.conversation).contains { $0.kind == .toolResult && $0.operationKey == key })
    }

}
