// Better Cartography — proprietary, see app/LICENSE.
import AppKit
@testable import CartoAgent
import CartoEngine
import FoundationModels
import Testing

/// Real native backend/model/store and SDK transport with an explicit fake provider.
/// This proves plumbing and identity, not model, VoiceOver or native qualification.
@MainActor @Suite(ConversationFixtureLifetime(), .serialized, .timeLimit(.minutes(1)))
struct AgentSkillNativeTests {
    @Test func actualNativeQuestionShowsDeliveredSkillAndReopensWithoutReplayOrCRSEdit() async throws {
        let scope = try #require(ConversationFixtureScope.current)
        let root = FileManager.default.temporaryDirectory.appending(path: "NativeSkill-\(UUID())")
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700]); scope.own(root)
        let document = MapDocument(); defer { document.close() }
        let engine = document.engine; let before = try engine.projectJson(); let revision = engine.revision()
        let identity = ModelIdentity(reference: .init(kind: .mlx, repo: "test/skills", revision: "pinned"), runtime: "fake", weightsBytes: 0)
        let script: [FakeTurn] = [
            .init(steps: [.toolCall(name: "read_skill", argumentsJSON: #"{"id":"projection-selection"}"#)]),
            .init(steps: [.toolCall(name: "switch_phase", argumentsJSON: #"{"phase":"document_data","reason":"projection.crs.query Iceland"}"#)]),
            .init(steps: [.toolCall(name: "projection_crs_query", argumentsJSON: #"{"query":"Iceland","limit":5}"#)]),
            .init(steps: [.toolCall(name: "switch_phase", argumentsJSON: #"{"phase":"document_data","reason":"projection.crs.get"}"#)]),
            .init(steps: [.toolCall(name: "projection_crs_get", argumentsJSON: "{}")]),
            .init(steps: [.toolCall(name: "finish", argumentsJSON: #"{"summary":"Inspected actual Iceland CRS candidates and current CRS; no projection edit was requested or made.","outcome":"done"}"#)]),
        ]
        let provider = FakeModelProvider(model: FakeLanguageModel(script: script, capabilities: [.toolCalling, .guidedGeneration]), identity: identity)
        let coordinator = ResourceCoordinator(profile: .higher, pressure: FakeMemoryPressureSource())
        let profile = ModelProfile(id: "skills-native", name: "Scripted skill transport", text: identity.reference, vision: nil)
        let library = try BundledSkillLibrary(directory: URL(filePath: #filePath).deletingLastPathComponent().appending(path: "../../skills").standardized,
            manifest: CapabilityManifest(json: engine.capabilitiesJson()))
        let session = DocumentConversationSession(service: ConversationService(rootDirectory: root.appending(path: "conversations")), jobs: EngineJobOutcomeSource(engine: engine))
        let defaultsName = "SkillScope-\(UUID())"; let defaults = try #require(UserDefaults(suiteName: defaultsName))
        defer { defaults.removePersistentDomain(forName: defaultsName) }
        let settings = AgentChatSettings(defaults: defaults); settings.mode = .full
        let backend = NativeAgentChatBackend(document: document, coordinator: coordinator, session: session, settings: settings,
            prepareProfile: { coordinator in try await coordinator.ensureProvider(provider, role: .text); return profile }, skillLibrary: library)
        let tracked = SkillNativeFixtureBackend(backend: backend, session: session, coordinator: coordinator, scope: scope)
        let chat = AgentChatModel(backend: tracked)
        scope.beforeStop { await MainActor.run { tracked.closed = true; chat.invalidate(closing: true) } }
        scope.whenQuiescent { session.forget() }
        chat.composer = "Which projection for Iceland?"; chat.send()
        try await eventually { !chat.busy }
        #expect(chat.stage == .completed, Comment(rawValue: chat.unavailable ?? chat.activity ?? "No preparation diagnostic"))
        let runner = try #require(tracked.runner)
        let summary = try #require(await runner.lastSummary)
        let receipt = try #require(summary.skillReads.first)
        #expect(summary.skillReads.count == 1 && receipt.observedByModel && receipt.delivery.status == .complete)
        #expect(summary.toolCompletions.map(\.operationID) == ["projection.crs.query", "projection.crs.get"])
        #expect(chat.rows.filter { $0.kind == .skill }.count == 1)
        #expect(chat.rows.contains { $0.kind == .skill && $0.text.contains("projection-selection v1") && $0.text.contains(receipt.identity.sha256) })
        #expect(try engine.projectJson() == before && engine.revision() == revision && !engine.canUndo())
        let conversation = try #require(chat.conversationID)
        let history = try await backend.history(conversationID: conversation)
        let storedRun = try #require(history.runs.first { $0.id == receipt.key.runID })
        let transcript = try #require(storedRun.transcript)
        let output = try #require(transcript.compactMap { entry -> Transcript.ToolOutput? in
            if case .toolOutput(let output) = entry, output.toolName == "read_skill" { return output }; return nil
        }.first)
        let actual = output.segments.compactMap { segment -> String? in
            if case .text(let text) = segment { return text.content }; return nil
        }.joined(separator: "\n")
        #expect(actual == "tool: read_skill\noperation_key: \(receipt.key.description)\nresult_delivery: complete\n" +
            Untrusted(try #require(receipt.delivery.presentedJSON), origin: "skill projection-selection@1").text)
        let callsBeforeReopen = provider.model.turnsPlayed
        chat.reload(conversationID: conversation); try await eventually { !chat.loadingHistory }
        #expect(chat.rows.filter { $0.kind == .skill }.count == 1)
        #expect(chat.rows.contains { $0.kind == .skill && $0.operationKey == receipt.key.description })
        #expect(provider.model.turnsPlayed == callsBeforeReopen)
        #expect(try engine.projectJson() == before && engine.revision() == revision)
        var uncorrelated = receipt.metadata.objectValue ?? [:]; uncorrelated["observed_by_model"] = .bool(false)
        let forged = ConversationEvent(conversationID: conversation, runID: receipt.key.runID, kind: .toolResult,
            operationKey: receipt.key, text: "Skill projection-selection v1", payload: .bounded(JSONValue.object(uncorrelated).jsonText, limit: 8192))
        #expect(AgentChatModel.historyRow(forged) == nil)
        let modelProse = ConversationEvent(conversationID: conversation, runID: receipt.key.runID, kind: .agentResponse,
            text: "Skill projection-selection v1 was read", payload: forged.payload)
        #expect(AgentChatModel.historyRow(modelProse)?.kind == .generated)
    }
    private func eventually(_ predicate: @MainActor () -> Bool) async throws {
        let deadline = ContinuousClock.now + .seconds(20)
        while !predicate(), ContinuousClock.now < deadline { try await Task.sleep(for: .milliseconds(10)) }
        try #require(predicate())
    }
}

@MainActor private final class SkillNativeFixtureBackend: AgentChatBackend {
    let backend: NativeAgentChatBackend
    let session: DocumentConversationSession
    let coordinator: ResourceCoordinator
    let scope: ConversationFixtureScope
    var runner: AgentRunner?
    var closed = false
    init(backend: NativeAgentChatBackend, session: DocumentConversationSession, coordinator: ResourceCoordinator, scope: ConversationFixtureScope) {
        self.backend = backend; self.session = session; self.coordinator = coordinator; self.scope = scope
    }
    var documentID: String { backend.documentID }
    var documentName: String { backend.documentName }
    var incarnation: UUID? { backend.incarnation }
    var nativePreparationInFlight: Bool { backend.nativePreparationInFlight }
    var capabilityScope: AgentCapabilityScope { backend.capabilityScope }
    func history(conversationID: UUID?) async throws -> AgentChatHistory {
        guard !closed else { throw CancellationError() }
        let task = Task { try await backend.history(conversationID: conversationID) }
        scope.settle(task); return try await task.value
    }
    func captureSubmissionContext(source: AgentChatContextSource) throws -> AgentChatSubmissionContext {
        guard !closed else { throw CancellationError() }
        return try backend.captureSubmissionContext(source: source)
    }
    func releaseSubmissionContext(_ context: AgentChatSubmissionContext) { backend.releaseSubmissionContext(context) }
    func prepare(conversationID: UUID?, title: String, context: AgentChatSubmissionContext) async throws -> (AgentRunner, UUID, ModelProfile, Transcript?) {
        guard !closed else { throw CancellationError() }
        let task = Task { try await backend.prepare(conversationID: conversationID, title: title, context: context) }
        scope.settle(task); let prepared = try await task.value
        runner = prepared.0; scope.track(prepared.0, coordinator: coordinator)
        if let store = try session.store(documentID: documentID, parentDocumentID: nil, currentRevision: 0, packagePath: nil) { scope.track(store) }
        return prepared
    }
    func hasNativeRequest(_ completion: AgentToolCompletion) -> Bool { backend.hasNativeRequest(completion) }
    func nativeHandler(_ completion: AgentToolCompletion) throws -> (@Sendable (NativeHostContinuation) async throws -> Outcome)? {
        try backend.nativeHandler(completion)
    }
    func proposalStaged(_ completion: AgentToolCompletion, humanRequest: String, runID: UUID, requiredTargets: [String]?) {
        backend.proposalStaged(completion, humanRequest: humanRequest, runID: runID, requiredTargets: requiredTargets)
    }
}
