// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import FoundationModels
import Testing

@testable import CartoAgent

struct ModelHostAdapterTests {
    @Test func localRuntimeFactoryInjectsOnlyTheTypedAdapterAndDoesNotInstallMissingModels() throws {
        let directory = try TemporaryDirectory()
        let root = directory.url.appendingPathComponent("Models", isDirectory: true)
        let coordinator = ResourceCoordinator(profile: .higher, pressure: FakeMemoryPressureSource(), thermal: FakeThermalStateSource())
        let adapter = try ModelHostAdapter.live(rootDirectory: root, coordinator: coordinator)
        let engine = Engine()
        let host = HeadlessDocumentHost(engine: engine, modelAdapter: adapter)
        let binding = try host.beginRun(documentID: engine.documentId(), capabilityScope: .full)
        let result = Outcome.decode(try binding.invoke(operationID: "model.catalog.list", argumentsJSON: "{}",
            expectedRevision: nil, idempotencyKey: "factory-catalog"))
        guard case .success(_, let page, _) = result else {
            Issue.record("Typed configured runtime did not return its actual empty-store catalog: \(result)")
            return
        }
        #expect(page["entries"]?.arrayValue?.first?["state"]?["state"] == .string("missing"))
        let paths = FileManager.default.enumerator(atPath: root.path)?.allObjects as? [String] ?? []
        #expect(!paths.contains { $0.hasSuffix(".safetensors") })
        #expect(engine.jobList().isEmpty && engine.revision() == 0 && !engine.canUndo())
    }

    @Test(arguments: [false, true])
    func allFiveRowsRunThroughTheManifestBridgeAndActualEnginePolicy(headless: Bool) async throws {
        let setup = try ModelManagementTests.Setup()
        try await setup.installAll()
        let engine = Engine()
        let host: any AgentRunHost =
            headless
            ? HeadlessDocumentHost(engine: engine, modelAdapter: ModelHostAdapter(management: setup.management))
            : try NativeHostRouter(engine: engine, modelAdapter: ModelHostAdapter(management: setup.management))
        let run = try host.beginRun(documentID: engine.documentId(), capabilityScope: .full)
        let turn = TurnContext(runID: UUID(), startingRevision: 0)
        let tools = try ToolCatalog(
            manifest: CapabilityManifest(json: engine.capabilitiesJson()), invoker: run, turn: turn)
        func call(_ name: String, _ arguments: String = "{}") async throws -> Outcome {
            let tool = try #require(tools.tool(named: name))
            return try await tool.call(arguments: GeneratedContent(json: arguments)).outcome
        }
        for id in ModelHostAdapter.operationIDs {
            let row = try #require(tools.manifest.rows.first { $0.id == id })
            #expect(row.isImplemented)
        }
        let catalog = try await call("model_catalog_list")
        guard case .success(_, let catalogResult, _) = catalog else {
            Issue.record("Catalog failed: \(catalog)")
            return
        }
        #expect(catalogResult["entries"]?.arrayValue?.count == 1)
        #expect(catalogResult["total"] == .integer(2) && catalogResult["next_offset"] == .integer(1))
        let second = try await call("model_catalog_list", #"{"offset":1,"limit":1}"#)
        guard case .success(_, let secondResult, _) = second else {
            Issue.record("Second catalog page failed")
            return
        }
        #expect(secondResult["entries"]?.arrayValue?.count == 1 && secondResult["next_offset"] == .null)
        #expect(catalogResult["entries"]?.arrayValue?.first?["state"]?["state"] == .string("verified"))
        let profile = try await call("model_profile_get")
        #expect(profile.tag == "success")
        let providers = try await call("model_provider_list")
        #expect(providers.tag == "success")
        let set = try await call("model_profile_set", #"{"profile_id":"system-only"}"#)
        guard case .needsApproval(let approval, _, _) = set else {
            Issue.record("Settings must stage approval")
            return
        }
        // The bridge's own exact first call carries the stable key; actual native
        // user approval then replays the exact payload through this same run.
        let key = try #require(turn.calls.last?.key)
        try run.approve(approvalID: approval)
        let approved = JSONValue.object([
            "operation_id": .string("model.profile.set"), "arguments": .object(["profile_id": .string("system-only")]),
            "expected_revision": .integer(0), "idempotency_key": .string(key), "approval_id": .string(approval),
        ])
        let changed = try run.invokeAuthorized(requestJSON: approved.jsonText)
        #expect(Outcome.decode(changed).tag == "success")
        #expect(try run.invokeAuthorized(requestJSON: approved.jsonText) == changed)
        var retried = try #require(approved.objectValue)
        retried.removeValue(forKey: "approval_id")
        #expect(try run.invokeAuthorized(requestJSON: JSONValue.object(retried).jsonText) == changed)
        #expect(await setup.management.profile().id == "system-only")
        #expect(engine.revision() == 0 && !engine.canUndo())
        let verify = try await call("model_weights_verify", #"{"repo":"test-org/fake-model-4bit"}"#)
        guard case .jobStarted(let job, _) = verify else {
            Issue.record("Expected actual verification job: \(verify)")
            return
        }
        try await wait { engine.jobRecord(jobId: job)?.state == .completed }
        let record = try #require(engine.jobRecord(jobId: job))
        #expect(record.kind == .model && record.operationId == "model.weights.verify")
        let result = try JSONValue.parse(try #require(record.resultJson))
        #expect(result["all_ok"] == .bool(true))
        #expect(result["files"]?.arrayValue?.allSatisfy { $0["ok"] == .bool(true) } == true)
    }

    @Test func headlessRuntimeUsesTheSameTypedStoreAndDoesNotInventOSConsent() async throws {
        let setup = try ModelManagementTests.Setup()
        let engine = Engine()
        let binding = try HeadlessDocumentHost(engine: engine, modelAdapter: ModelHostAdapter(management: setup.management)).beginRun(
            documentID: engine.documentId(), capabilityScope: .full)
        let result = Outcome.decode(
            try binding.invoke(
                operationID: "capability.registry.run", argumentsJSON: #"{"id":"model.catalog.list","arguments":{}}"#,
                expectedRevision: 0, idempotencyKey: "wrapped-catalog"))
        #expect(result.tag == "success")
        let native = try NativeHostRouter(engine: engine, modelAdapter: ModelHostAdapter(management: setup.management)).bindAgentRun(
            documentID: engine.documentId())
        let equivalent = Outcome.decode(
            try native.invoke(
                operationID: "model.catalog.list", argumentsJSON: "{}", expectedRevision: 0,
                idempotencyKey: "native-catalog"))
        #expect(result == equivalent)
        let invalid = Outcome.decode(
            try binding.invoke(
                operationID: "model.catalog.list", argumentsJSON: #"{"invented":true}"#, expectedRevision: nil,
                idempotencyKey: "invalid"))
        #expect(invalid.tag == "validation_error")
        let standalone = Engine()
        let noRuntime = try HeadlessDocumentHost(engine: standalone).beginRun(
            documentID: standalone.documentId(), capabilityScope: .full)
        let unavailable = Outcome.decode(
            try noRuntime.invoke(
                operationID: "model.catalog.list", argumentsJSON: "{}", expectedRevision: nil,
                idempotencyKey: "no-runtime"))
        #expect(
            unavailable
                == .needsInput(
                    field: "model_host_runtime",
                    question: "This operation requires the configured local model-management runtime"))
    }

    @Test func previewAndStopCannotAcquireModelAuthority() throws {
        let setup = try ModelManagementTests.Setup()
        let engine = Engine()
        let router = try NativeHostRouter(engine: engine, modelAdapter: ModelHostAdapter(management: setup.management))
        let preview = try router.bindAgentRun(
            documentID: engine.documentId(),
            allowedOperationIDs: AgentCapabilityScope.interactivePreview.allowedOperationIDs.map { $0.sorted() },
            refuseConstrainedMutations: true)
        let result = Outcome.decode(
            try preview.invoke(
                operationID: "model.catalog.list", argumentsJSON: "{}", expectedRevision: nil,
                idempotencyKey: "preview-model"))
        #expect(result.tag == "unavailable")
        let full = try router.bindAgentRun(documentID: engine.documentId())
        full.stopCommitAdmission()
        let stopped = Outcome.decode(
            try full.invoke(
                operationID: "model.catalog.list", argumentsJSON: "{}", expectedRevision: nil,
                idempotencyKey: "stopped-model"))
        #expect(stopped.tag != "success")
    }

    @Test func stoppedVerificationKeepsBusyEntryAndPhysicalWorkerUntilHashSettles() async throws {
        let gate = Locked(false)
        let entered = Locked(0)
        defer { gate.withLock { $0 = true } }
        let setup = try ModelManagementTests.Setup(hashGate: gate, hashEntered: entered)
        try await setup.installAll()
        let before = setup.text.store.installRecord(repo: setup.text.entry.repo, commit: setup.text.entry.commit)
        let engine = Engine()
        let router = try NativeHostRouter(engine: engine, modelAdapter: ModelHostAdapter(management: setup.management))
        let run = try router.bindAgentRun(documentID: engine.documentId())
        let outcome = Outcome.decode(
            try run.invoke(
                operationID: "model.weights.verify",
                argumentsJSON: JSONValue.object(["repo": .string(setup.text.entry.repo)]).jsonText, expectedRevision: 0,
                idempotencyKey: "held-hash"))
        guard case .jobStarted(let job, _) = outcome else {
            Issue.record("Expected tracked job")
            return
        }
        try await wait { entered.withLock { $0 > 0 } }
        run.stopCommitAdmission()
        try await wait { engine.jobRecord(jobId: job)?.cancelRequested == true }
        #expect(engine.jobRecord(jobId: job)?.state == .cancelling)
        let consent = try await setup.management.deletionImpact(entryID: setup.text.entry.id)
        await #expect(throws: InstallError.busy(entryID: setup.text.entry.id)) {
            try await setup.management.remove(entryID: setup.text.entry.id, consent: consent)
        }
        #expect(FileManager.default.fileExists(atPath: setup.text.snapshot.path))
        gate.withLock { $0 = true }
        try await wait { engine.jobRecord(jobId: job)?.state == .cancelled }
        #expect(setup.text.store.installRecord(repo: setup.text.entry.repo, commit: setup.text.entry.commit) == before)
    }

    @Test func finalActorPublicationGuardPreservesProfilesAndVerificationRecords() async throws {
        let setup = try ModelManagementTests.Setup()
        try await setup.installAll()
        let before = await setup.management.profile()
        await #expect(throws: CancellationError.self) {
            try await setup.management.setProfile(id: "system-only", admitPublication: { false })
        }
        #expect(await setup.management.profile() == before)
        let record = setup.text.store.installRecord(repo: setup.text.entry.repo, commit: setup.text.entry.commit)
        await #expect(throws: CancellationError.self) {
            try await setup.management.verify(entryID: setup.text.entry.id, admitPublication: { false })
        }
        #expect(setup.text.store.installRecord(repo: setup.text.entry.repo, commit: setup.text.entry.commit) == record)
    }

    @Test func sharedResourceAdmissionRefusesModelHashingUnderCriticalPressure() async throws {
        let entered = Locked(0)
        let gate = Locked(true)
        let setup = try ModelManagementTests.Setup(hashGate: gate, hashEntered: entered)
        try await setup.installAll()
        let engine = Engine()
        let coordinator = ResourceCoordinator(
            profile: Coordination.sixteenGB, pressure: FakeMemoryPressureSource(.critical),
            thermal: FakeThermalStateSource())
        let bridge = coordinator.attach(to: engine)
        defer { bridge.detach() }
        #expect(JobKind.model.isHeavy)
        let router = try NativeHostRouter(engine: engine, modelAdapter: ModelHostAdapter(management: setup.management))
        let run = try router.bindAgentRun(documentID: engine.documentId())
        let result = Outcome.decode(
            try run.invoke(
                operationID: "model.weights.verify",
                argumentsJSON: JSONValue.object(["repo": .string(setup.text.entry.repo)]).jsonText, expectedRevision: 0,
                idempotencyKey: "critical-model-hash"))
        #expect(result.tag != "job_started")
        #expect(entered.withLock { $0 } == 0)
    }

    @Test func staleApprovedProfileRequestCannotWriteTheSavedSelection() async throws {
        let setup = try ModelManagementTests.Setup()
        let before = await setup.management.profile()
        let engine = Engine()
        let router = try NativeHostRouter(engine: engine, modelAdapter: ModelHostAdapter(management: setup.management))
        let run = try router.bindAgentRun(documentID: engine.documentId())
        var request: [String: JSONValue] = [
            "operation_id": .string("model.profile.set"), "arguments": .object(["profile_id": .string("system-only")]),
            "expected_revision": .integer(0), "idempotency_key": .string("stale-profile"),
        ]
        let result = Outcome.decode(try run.invokeAuthorized(requestJSON: JSONValue.object(request).jsonText))
        guard case .needsApproval(let id, _, _) = result else {
            Issue.record("Expected settings approval")
            return
        }
        try run.approve(approvalID: id)
        request["approval_id"] = .string(id)
        _ = try engine.setCrs(crs: "EPSG:4326")
        let stale = Outcome.decode(try run.invokeAuthorized(requestJSON: JSONValue.object(request).jsonText))
        #expect(stale.tag == "stale_revision")
        #expect(await setup.management.profile() == before)
    }

    @Test func eachWholeShippedCatalogEntryFitsTheEscapedToolEnvelopeWithVerificationMetadata() throws {
        let catalog = try ModelCatalog.shipped()
        // A metadata-only serialization fixture over the exact shipped file pins;
        // it does not claim that this test hashed actual model weights.
        for (offset, entry) in catalog.entries.enumerated() {
            let record = InstallRecord(
                repo: entry.repo, commit: entry.commit, entryID: entry.id, files: entry.files,
                source: .unknown, timings: .init(downloadMs: nil, verificationMs: 123))
            let status = ModelManagement.CatalogStatus(entry: entry, state: .verified(record))
            let row = try modelCatalogStatusJSON(status)
            let value = try JSONValue.object([
                "entries": .array([row]), "profiles": modelJSON(catalog.profiles),
                "offset": .integer(Int64(offset)), "limit": .integer(1),
                "total": .integer(Int64(catalog.entries.count)),
                "next_offset": offset + 1 < catalog.entries.count ? .integer(Int64(offset + 1)) : .null,
                "truncated": .bool(false),
            ])
            let reply = OutcomeRepresentation(
                operationID: "model.catalog.list", toolName: "model_catalog_list",
                outcome: .success(revision: 0, result: value, summary: "Read the configured local model store"))
            #expect(reply.delivery.status == .complete)
            #expect(try JSONValue.parse(try #require(reply.delivery.presentedJSON)) == value)
            let escaped = try JSONEncoder().encode([
                "role": "tool", "tool_call_id": UUID().uuidString, "content": reply.text,
            ])
            #expect(escaped.count <= OutcomeRepresentation.resultLimit)
            #expect(row["entry"]?["files"]?.arrayValue?.count == entry.files.count)
            #expect(row["state"]?["record"]?["files"]?.arrayValue?.count == entry.files.count)
            #expect(row["entry"]?["reference"]?["revision"] == .string(entry.commit))
        }
    }

    private func wait(_ predicate: @Sendable () -> Bool) async throws {
        let end = ContinuousClock.now + .seconds(5)
        while !predicate(), ContinuousClock.now < end { try await Task.sleep(for: .milliseconds(5)) }
        #expect(predicate())
    }
}
