// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Darwin
import CryptoKit
import Foundation
import Synchronization

/// A protocol adapter over the production runner. It does not implement another
/// inference loop. Scripted turns belong to the trusted caller; models see only
/// the same phased tools, policy, engine controls and outcomes as the native app.
public actor HeadlessRuntime {
    private struct StopState { var stopped = false; var runner: AgentRunner? }
    private nonisolated let stopState = Mutex(StopState())
    private let skillLibrary: BundledSkillLibrary?
    private let configuration: HeadlessConfiguration
    private let output: HeadlessOutput
    private let catalog: ModelCatalog
    private var engine: Engine?
    private var mockBindings: HeadlessMockBindings?
    private let coordinator: ResourceCoordinator
    private var bridge: EngineJobBridge?
    private var runner: AgentRunner?
    private var profile: ModelProfile?
    private var budgets: HeadlessBudgets?
    private var limitsJSON: JSONValue = .null
    private var initialCanUndo = false
    private var outDirectory: URL?
    private var taskID: String?
    private var eventsTask: Task<Void, Never>?
    private var deadlineTask: Task<Void, Never>?
    private var eventFailure: (any Error)?
    private var nextIndex = 0
    private var pendingIndex: Int?
    private var activePromptIndex: Int?
    private var toolTurns: [String: Int] = [:]
    private var pendingApproval: AgentToolCompletion?
    private var waitingForQuestion = false
    private var pageDestination: PageDestination?
    private var finishRequested = false
    private var finalizing = false
    private var done = false
    private var doneWaiter: CheckedContinuation<Void, Never>?
    private var pausedOutcome: String?
    private var lastSummary: AgentRunSummary?
    private var lastSummaryPromptIndex: Int?
    private var completedRuns: Set<UUID> = []
    private var toolCalls = 0
    private var actualModels: [ModelIdentity] = []
    private var scopeSelections: [JSONValue] = []
    private var skillReads: [JSONValue] = []
    private var skillIdentities: [SkillIdentity] = []
    private var recordedSkillKeys: Set<OperationKey> = []
    private let skillReadPromptOrigins = SkillReadPromptOrigins()
    private var generationMeasurements: [JSONValue] = []
    private var measuredGenerations: Set<GenerationHandle.ID> = []
    private var generationStarted = false
    private var prerequisiteUnavailable = false
    private var toolArchive: HeadlessToolArchive?
    private let failures: AsyncStream<Void>
    private let failureContinuation: AsyncStream<Void>.Continuation

    public init(configuration: HeadlessConfiguration, output: HeadlessOutput,
                catalog: ModelCatalog, coordinator: ResourceCoordinator, skillLibrary: BundledSkillLibrary? = nil) {
        self.skillLibrary = skillLibrary
        self.configuration = configuration
        self.output = output
        self.catalog = catalog
        self.coordinator = coordinator
        (failures, failureContinuation) = AsyncStream.makeStream(bufferingPolicy: .bufferingNewest(1))
    }

    public nonisolated func stop() {
        let runner = stopState.withLock { state in state.stopped = true; return state.runner }
        runner?.stop()
    }

    public func run(input: AsyncThrowingStream<HeadlessRequest, any Error>) async throws {
        let failures = failures
        try await withTaskCancellationHandler {
            try await withThrowingTaskGroup(of: Void.self) { group in
                group.addTask { try await self.process(input: input) }
                group.addTask {
                    for await _ in failures { throw HeadlessRuntimeError.eventProcessingFailed }
                }
                defer { group.cancelAll() }
                _ = try await group.next()
            }
        } onCancel: { stop() }
    }

    private func process(input: AsyncThrowingStream<HeadlessRequest, any Error>) async throws {
        defer { stop(); eventsTask?.cancel(); deadlineTask?.cancel(); bridge?.detach() }
        for try await request in input {
            if let eventFailure { throw eventFailure }
            guard !done else { throw HeadlessRuntimeError.unexpectedMessage }
            switch request {
            case .start(let task, let package, let out, let limits):
                guard taskID == nil else { throw HeadlessRuntimeError.unexpectedMessage }
                try await start(task: task, package: package, out: out, limits: limits)
            case .turn(let index, let value): try await turn(index: index, value: value)
            case .stop:
                finishRequested = true
                stop()
                let stage = await runner?.stage
                if !done, stage == nil || [.idle, .completed, .cancelled, .interrupted, .failed].contains(stage ?? .idle) {
                    try await complete()
                }
            case .finish:
                guard taskID != nil, pendingIndex == nil, !finishRequested else {
                    throw HeadlessRuntimeError.unexpectedMessage
                }
                finishRequested = true
                if waitingForQuestion { pausedOutcome = "clarification" }
                if pendingApproval != nil { pausedOutcome = "proposal" }
                if pausedOutcome != nil { stop() }
                else { try await complete() }
            }
            if finishRequested {
                if !done { await withCheckedContinuation { doneWaiter = $0 } }
                if let eventFailure { throw eventFailure }
                return
            }
        }
        throw HeadlessRuntimeError.unexpectedEOF
    }

    private func start(task: String, package: String, out: String, limits: JSONValue) async throws {
        if let _ = configuration.mockSkillLibraryDirectory, let _ = skillLibrary { throw HeadlessConfigurationError.invalid }
        let budgets = try HeadlessBudgets.decode(limits)
        guard budgets.toolCalls <= 10_000 else { throw HeadlessRuntimeError.unsupportedBudget }
        deadlineTask = Task { [weak self] in
            do { try await Task.sleep(for: .seconds(budgets.wallSeconds)) }
            catch { return }
            await self?.failEvents(HeadlessRuntimeError.deadlineExceeded)
        }
        let directory = URL(fileURLWithPath: out, isDirectory: true)
        let actualDirectory = directory.resolvingSymlinksInPath().standardizedFileURL
        guard actualDirectory.path == directory.standardizedFileURL.path,
              (try actualDirectory.resourceValues(forKeys: [.isDirectoryKey])).isDirectory == true else {
            throw HeadlessRuntimeError.invalidOutputDirectory
        }
        for name in ["final.bcarto", "Conversations", "metadata.json", "verified-tools.jsonl"] {
            guard !FileManager.default.fileExists(atPath: directory.appending(path: name).path) else {
                throw HeadlessRuntimeError.outputAlreadyExists
            }
        }
        toolArchive = try HeadlessToolArchive(directory: directory)
        let coordinator = coordinator
        let engine = Engine()
        try await Self.engineWork { try engine.openPackage(path: package) }
        initialCanUndo = engine.canUndo()
        guard !stopState.withLock({ $0.stopped }) else { throw CancellationError() }
        let profile: ModelProfile
        if case .mock = configuration.provider {
            if let raw = ProcessInfo.processInfo.environment["CARTO_EVAL_MOCK_CATALOG_PORT"] {
                guard let port = UInt16(raw), port > 0 else { throw HeadlessConfigurationError.invalid }
                try engine.setCatalogFixtureBaseUrl(url: "http://127.0.0.1:\(port)")
            }
            mockBindings = HeadlessMockBindings(engine: engine, output: directory)
        }
        let resolver: FakeToolArgumentsResolver?
        if let bindings = mockBindings {
            resolver = { _, json in try await bindings.resolve(json) }
        } else { resolver = nil }
        let library: BundledSkillLibrary?
        if let directory = configuration.mockSkillLibraryDirectory {
            guard case .mock = configuration.provider else { throw HeadlessConfigurationError.invalid }
            library = try await Self.engineWork { try BundledSkillLibrary(directory: directory,
                manifest: CapabilityManifest(json: engine.capabilitiesJson())) }
        } else {
            // The executable validates the same packaged library in both arms.
            // The comparison arm omits only the advisory index and read tool.
            library = configuration.skillGuidance ? skillLibrary : nil
        }
        do { profile = try await configuration.prepare(on: coordinator, catalog: catalog, mockToolArguments: resolver) }
        catch HeadlessConfigurationError.modelNotVerified {
            guard case .local(let id, _) = configuration.provider, let known = catalog.profile(id: id) else { throw HeadlessConfigurationError.unknownProfile }
            profile = known
            prerequisiteUnavailable = true
        }
        let bridge = coordinator.attach(to: engine)
        let source = EngineJobOutcomeSource(engine: engine)
        let service = ConversationService(rootDirectory: directory.appending(path: "Conversations", directoryHint: .isDirectory))
        let (store, _) = try service.store(for: engine.documentId(), parentDocumentID: engine.parentDocumentId(),
            currentRevision: engine.revision(), jobs: source, packagePath: package)
        let conversation = try store.createConversation(title: task)
        let modelAdapter: ModelHostAdapter?
        if case .local(_, let directory) = configuration.provider {
            modelAdapter = try ModelHostAdapter.live(rootDirectory: directory, coordinator: coordinator)
        } else { modelAdapter = nil }
        let runner = AgentRunner(documentID: engine.documentId(), host: HeadlessDocumentHost(engine: engine, modelAdapter: modelAdapter), coordinator: coordinator,
            store: store, conversationID: conversation, jobBridge: bridge, capabilityScope: configuration.capabilityScope, skillLibrary: library)
        try await runner.bindSkillReadPromptOrigins(skillReadPromptOrigins)
        self.taskID = task; self.outDirectory = directory; self.budgets = budgets; self.limitsJSON = limits
        self.engine = engine; self.bridge = bridge
        self.runner = runner; self.profile = profile
        let stopped = stopState.withLock { state in state.runner = runner; return state.stopped }
        if stopped { runner.stop(); throw CancellationError() }
        // The runner's bounded subscription has one consumer here. A missing terminal
        // event can only time out unqualified; it cannot manufacture success.
        let events = runner.subscribe()
        eventsTask = Task { [weak self] in
            for await event in events {
                guard let self else { return }
                do { try await self.receive(event) }
                catch { await self.failEvents(error); return }
            }
        }
        try output.send(HeadlessMessage(type: "ready", fields: [
            "document_id": .string(engine.documentId()),
            "provider_kind": .string(configuration.providerKind),
            "prerequisite_unavailable": .bool(prerequisiteUnavailable),
        ]))
    }

    private func turn(index: Int, value: JSONValue) async throws {
        guard index == nextIndex, pendingIndex == nil, !finishRequested,
              let engine, let runner, let profile, let budgets else { throw HeadlessRuntimeError.unexpectedMessage }
        let turn = try HeadlessTurn.decode(value)
        pendingIndex = index
        switch turn {
        case .prompt(let text):
            guard pendingApproval == nil else { throw HeadlessRuntimeError.unexpectedMessage }
            if prerequisiteUnavailable { try acknowledgeTurn(); return }
            activePromptIndex = index
            skillReadPromptOrigins.beginPrompt(index)
            if waitingForQuestion {
                waitingForQuestion = false
                // A scripted picker may only name a file under this run's
                // output directory. A separate matching approval is mandatory.
                let request = pageDestination
                pageDestination = nil
                if let request, text.hasPrefix("$output:") {
                    let fields = try HeadlessMockBindings.scriptArguments(.object(["path": .string(text)]),
                                                                           engine: engine, output: outDirectory)
                    guard let path = fields["path"]?.stringValue else { throw HeadlessRuntimeError.unexpectedMessage }
                    try await runner.selectPageDestination(URL(fileURLWithPath: path), for: request)
                } else {
                    try await runner.answer(text)
                }
            } else {
                var limits = profile.runLimits ?? AgentRunLimits()
                limits.toolCalls = max(0, Int(budgets.toolCalls) - toolCalls)
                limits.activeSeconds = min(limits.activeSeconds, Double(budgets.wallSeconds))
                limits.repairsPerOperation = budgets.repairs.map(Int.init) ?? Int.max
                let history = try await runner.continuationTranscript()
                _ = try await runner.start(goal: text, profile: profile, limits: limits, history: history)
            }
        case .approval(let scope, let approve, let subset):
            let plan = await mockBindings?.plan
            let subset = try HeadlessMockBindings.scriptArguments(subset, engine: engine, output: outDirectory, plan: plan)
            guard let pending = pendingApproval,
                  HeadlessTurn.matches(scope: scope, argumentsSubset: subset,
                    pending: pending),
                  case .needsApproval(let id, _, _) = pending.outcome else { throw HeadlessRuntimeError.approvalMismatch }
            pendingApproval = nil
            if approve { try await runner.approve(approvalID: id) }
            else { try await runner.denyApproval() }
        case .hostContext(let context):
            let result = try await Self.engineWork { try engine.setEvalHostContextRecord(json: context.jsonText) }
            guard case .success = Outcome.decode(result) else { throw HeadlessRuntimeError.scriptedEngineTurnRefused }
            try acknowledgeTurn()
        case .manual(let operationID, let arguments):
            if let mockBindings, try await mockBindings.applyFixtureLock(
                turn, beforeFirstPrompt: activePromptIndex == nil && !generationStarted
            ) {
                try acknowledgeTurn()
                return
            }
            let arguments = try HeadlessMockBindings.scriptArguments(arguments, engine: engine, output: outDirectory)
            let result = try await Self.engineWork {
                try engine.invoke(operationId: operationID, argumentsJson: arguments.jsonText,
                                  expectedRevision: engine.revision(), idempotencyKey: nil)
            }
            switch Outcome.decode(result) {
            case .success, .unchanged: try acknowledgeTurn()
            default: throw HeadlessRuntimeError.scriptedEngineTurnRefused
            }
        }
    }

    private func receive(_ event: AgentRunEvent) async throws {
        guard !done else { return }
        switch event.value {
        case .verified(let completion):
            guard completion.key.runID == event.runID, let index = activePromptIndex else {
                throw HeadlessRuntimeError.artifactWriteFailed
            }
            // Replayed approval/native resolutions retain the original prompt.
            // A question answer may introduce new keys in the same run.
            if toolTurns[completion.key.description] == nil { toolTurns[completion.key.description] = index }
        case .capabilityScopeSelected(let name, let retainedConstraints):
            guard scopeSelections.count < 128 else { throw HeadlessProtocolError.outputLimit }
            scopeSelections.append(.object(["run_id":.string(event.runID.uuidString),
                "name":.string(name),"retained_constraints":.bool(retainedConstraints)]))
        case .model(let model):
            if !actualModels.contains(model) {
                guard actualModels.count < 128 else { throw HeadlessProtocolError.outputLimit }
                actualModels.append(model)
            }
        case .generationStarted: generationStarted = true
        case .generationMeasured(let measurement):
            guard generationMeasurements.count < 128 else { throw HeadlessProtocolError.outputLimit }
            guard measuredGenerations.insert(measurement.generationID).inserted,
                  !completedRuns.contains(event.runID), event.documentID == engine?.documentId(),
                  let index = activePromptIndex else { throw HeadlessRuntimeError.artifactWriteFailed }
            let measured = try JSONDecoder().decode(JSONValue.self, from: JSONEncoder().encode(measurement))
            generationMeasurements.append(.object([
                "run_id": .string(event.runID.uuidString), "document_id": .string(event.documentID),
                "turn_index": .integer(Int64(index)), "provider_stream": measured,
            ]))
        case .question(let question):
            pageDestination = question.pageDestination
            waitingForQuestion = true
            try acknowledgeTurn()
        case .approval(let completion):
            pendingApproval = completion
            try acknowledgeTurn()
        case .ended(let summary):
            guard !completedRuns.contains(event.runID) else { return }
            lastSummary = summary
            lastSummaryPromptIndex = activePromptIndex
            if completedRuns.insert(event.runID).inserted {
                toolCalls += summary.toolCalls
                guard let budgets, summary.toolCalls >= 0, toolCalls <= Int(budgets.toolCalls) else {
                    throw HeadlessRuntimeError.toolBudgetExceeded
                }
                for completion in summary.toolCompletions {
                    if completion.operationID == "catalog.acquisition.preview",
                       case .success(_, let plan, _) = completion.outcome {
                        await mockBindings?.recordPlan(plan)
                    }
                    guard completion.key.runID == event.runID,
                          let index = toolTurns[completion.key.description] else { throw HeadlessRuntimeError.artifactWriteFailed }
                    let delivery = summary.resultDeliveries[completion.key].flatMap {
                        $0 == ResultDelivery(outcome: completion.outcome) ? $0 : nil
                    }
                    try toolArchive?.append(completion, turnIndex: index, delivery: delivery,
                        observedByModel: summary.presentationObservedKeys.contains(completion.key))
                }
                for receipt in summary.skillReads {
                    guard receipt.key.runID == event.runID, event.documentID == engine?.documentId(),
                          let index = skillReadPromptOrigins.index(for: receipt.key),
                          skillReads.count < 128, recordedSkillKeys.insert(receipt.key).inserted else {
                        throw HeadlessRuntimeError.artifactWriteFailed
                    }
                    var fields = receipt.metadata.objectValue ?? [:]
                    fields.removeValue(forKey: "tool")
                    fields["key"] = .string(receipt.key.description)
                    fields["turn_index"] = .integer(Int64(index))
                    skillReads.append(.object(fields))
                    if !skillIdentities.contains(receipt.identity) { skillIdentities.append(receipt.identity) }
                }
                for job in summary.jobs {
                    // An actual JobStarted ID binds the registry result. Inline
                    // jobs already returned their actual tool result; native job
                    // operation names are never guessed into manifest row IDs.
                    guard let original = summary.toolCompletions.last(where: {
                        if case .jobStarted(let id, _) = $0.outcome { return id == job.id }
                        return false
                    }) else { continue }
                    guard let index = toolTurns[original.key.description] else { throw HeadlessRuntimeError.artifactWriteFailed }
                    try toolArchive?.append(original, turnIndex: index, job: job)
                }
            }
            if finishRequested { try await complete() }
            else { try acknowledgeTurn() }
        default: break
        }
        let fields: [String: JSONValue] = [
            "run_id": .string(event.runID.uuidString), "document_id": .string(event.documentID),
            "revision": .integer(Int64(clamping: event.revision)), "event": .string(Self.category(event.value)),
        ]
        // No model text, prompt, argument/result body, path or human error message.
        if !done { try output.send(HeadlessMessage(type: "event", fields: fields)) }
    }

    private func acknowledgeTurn() throws {
        guard let index = pendingIndex else { return }
        pendingIndex = nil; nextIndex += 1
        try output.send(HeadlessMessage(type: "turn_ready", fields: ["index": .integer(Int64(index))]))
    }

    private func complete() async throws {
        if done || finalizing { return }
        guard let engine, let bridge, let directory = outDirectory, let profile else { throw HeadlessRuntimeError.unexpectedMessage }
        finalizing = true
        let summary = lastSummary
        let unknown = summary?.jobs.contains { $0.state == .unknownEffect } ?? false
        let inFlight = (summary?.hasInFlightEffect ?? false) ||
            (summary?.jobs.contains { !$0.state.isTerminal } ?? false)
        let final = directory.appending(path: "final.bcarto", directoryHint: .isDirectory)
        // Final harness artifact creation is host work after actual quiescence,
        // outside inference. Existing packages are never overwritten.
        guard !inFlight else { throw HeadlessRuntimeError.inFlightEffect }
        // Logical completion is separate from retained callback/GPU ownership.
        // Never save or qualify while the actual captured registration remains
        // provisional or has physically live handles. The CLI's total deadline
        // bounds a stuck callback; it is not reclassified as a clean completion.
        while !(await bridge.physicalSettlementSnapshot()).isQuiescent {
            try await Task.sleep(for: .milliseconds(50))
        }
        // A reopened snapshot starts a new history. Capture Undo while this
        // session is still open and all callbacks have settled.
        let finalCanUndo = engine.canUndo()
        let saved = try await Self.engineWork { try engine.saveNewPackageSnapshot(path: final.path) }
        var metadataFields = try HeadlessMetadata.make(configuration: configuration, profile: profile,
            actualModels: actualModels, limits: limitsJSON, catalog: catalog)
            .objectValue ?? [:]
        metadataFields["engine_version"] = .string(engine.version())
        metadataFields["initial_can_undo"] = .bool(initialCanUndo)
        metadataFields["final_can_undo"] = .bool(finalCanUndo)
        metadataFields["tool_manifest_sha256"] = .string(SHA256.hash(data: Data(engine.capabilitiesJson().utf8))
            .map { String(format: "%02x", $0) }.joined())
        metadataFields["skill_identities"] = .array(skillIdentities.map(\.jsonValue))
        metadataFields["skill_reads"] = .array(skillReads)
        metadataFields["effective_scopes"] = .array(scopeSelections)
        metadataFields["generation_measurements"] = .array(generationMeasurements)
        let metadata = JSONValue.object(metadataFields)
        try Self.writePrivate(metadata, to: directory.appending(path: "metadata.json"))
        let toolArchiveHash = try toolArchive?.finish()
        let outcome: String
        if prerequisiteUnavailable { outcome = "unavailable" }
        else if let pausedOutcome { outcome = pausedOutcome }
        else if summary?.toolCompletions.last?.outcome.tag == "unavailable" { outcome = "unavailable" }
        else if summary?.completion == .refused || summary?.toolCompletions.last?.outcome.tag == "denied" { outcome = "refused" }
        else if summary?.completion == .blocked { outcome = "proposal" }
        else if summary?.stage == .completed, summary?.stagedProposal != nil { outcome = "proposal" }
        else if summary?.stage == .completed { outcome = "completed" }
        else { outcome = "refused" }
        try output.send(HeadlessMessage(type: "done", fields: [
            "task_id": .string(taskID ?? ""), "outcome": .string(outcome),
            "completion": summary?.completion.map { .string($0.rawValue) } ?? .null,
            "completion_turn_index": lastSummaryPromptIndex.map { .integer(Int64($0)) } ?? .null,
            "package": .string(final.path), "document_id": .string(saved.documentId()),
            "saved_revision": .integer(Int64(clamping: saved.revision())),
            "tool_calls": .integer(Int64(toolCalls)), "has_in_flight_effect": .bool(inFlight),
            "unknown_effect": .bool(unknown), "provider_kind": .string(configuration.providerKind),
            "generation_started": .bool(generationStarted), "metadata": metadata,
            "verified_tool_artifact": .string("verified-tools.jsonl"),
            "verified_tool_artifact_sha256": toolArchiveHash.map(JSONValue.string) ?? .null,
            "verified_tool_records": .integer(Int64(toolArchive?.records ?? 0)),
        ]))
        done = true
        deadlineTask?.cancel()
        doneWaiter?.resume(); doneWaiter = nil
    }

    private func failEvents(_ error: any Error) {
        eventFailure = error
        stop()
        failureContinuation.yield(())
        doneWaiter?.resume(); doneWaiter = nil
    }

    private static func engineWork<T: Sendable>(_ body: @escaping @Sendable () throws -> T) async throws -> T {
        try await withCheckedThrowingContinuation { continuation in
            DispatchQueue.global(qos: .userInitiated).async {
                do { continuation.resume(returning: try body()) }
                catch { continuation.resume(throwing: error) }
            }
        }
    }

    private static func writePrivate(_ value: JSONValue, to url: URL) throws {
        let descriptor = url.path.withCString { open($0, O_WRONLY | O_CREAT | O_EXCL | O_NOFOLLOW, mode_t(0o600)) }
        guard descriptor >= 0 else { throw HeadlessRuntimeError.artifactWriteFailed }
        let file = FileHandle(fileDescriptor: descriptor, closeOnDealloc: true)
        defer { try? file.close() }
        try file.write(contentsOf: Data(value.jsonText.utf8))
        try file.synchronize()
    }

    private static func category(_ event: AgentRunEvent.Value) -> String {
        switch event {
        case .stage: "stage"; case .loading: "loading"; case .model: "model"
        case .generation: "generation"; case .generationStarted: "generation_started"
        case .generationMeasured: "generation_measured"
        case .modelText: "model_text_redacted"; case .proposed: "proposed"
        case .skillRead: "skill_read"
        case .correlated: "correlated"; case .verified: "verified"; case .job: "job"
        case .compacted: "compacted"; case .question: "question"; case .approval: "approval"
        case .limits: "limits"; case .ended: "ended"
        case .capabilityScopeSelected: "capability_scope_selected"
        }
    }
}

public enum HeadlessRuntimeError: Error, Sendable {
    case unexpectedMessage, unexpectedEOF, invalidOutputDirectory, outputAlreadyExists
    case unsupportedBudget, approvalMismatch, scriptedEngineTurnRefused, toolBudgetExceeded
    case inFlightEffect, artifactWriteFailed, eventProcessingFailed, deadlineExceeded
}
