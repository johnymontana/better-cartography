// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoAgent
import CartoEngine
import Foundation
import FoundationModels
import Synchronization
import Testing

/// Capture the actual production Engine binding; no invocation authority or
/// outcomes are fabricated. The SDK provider below is explicitly a test fake.
private final class ProfileTransitionHost: AgentRunHost, Sendable {
    let engine: Engine
    private let minted = Mutex<(any AgentRunBinding)?>(nil)
    init(engine: Engine) { self.engine = engine }
    var binding: (any AgentRunBinding)? { minted.withLock { $0 } }
    func beginRun(documentID: String, capabilityScope: AgentCapabilityScope) throws -> any AgentRunBinding {
        let actual = try engine.beginRun(documentID: documentID, capabilityScope: capabilityScope)
        minted.withLock { $0 = actual }
        return actual
    }
    func capabilitiesJSON() -> String { engine.capabilitiesJSON() }
    func describeCapability(id: String) throws -> String { try engine.describeCapability(id: id) }
    func currentRevision() -> UInt64 { engine.currentRevision() }
    func documentID() -> String { engine.documentID() }
    func approve(approvalID: String) throws { try engine.approve(approvalID: approvalID) }
    func revoke(approvalID: String) { engine.revoke(approvalID: approvalID) }
    func invokeAuthorized(requestJSON: String) throws -> String { try engine.invokeAuthorized(requestJSON: requestJSON) }
    func invoke(operationID: String, argumentsJSON: String, expectedRevision: UInt64?, idempotencyKey: String?) throws -> String {
        try engine.invoke(operationID: operationID, argumentsJSON: argumentsJSON, expectedRevision: expectedRevision, idempotencyKey: idempotencyKey)
    }
    func invokeForDocument(documentID: String, operationID: String, argumentsJSON: String, expectedRevision: UInt64?, idempotencyKey: String?) throws -> String {
        try engine.invokeForDocument(documentID: documentID, operationID: operationID, argumentsJSON: argumentsJSON,
                                     expectedRevision: expectedRevision, idempotencyKey: idempotencyKey)
    }
    func invokeAuthorizedForDocument(documentID: String, requestJSON: String) throws -> String {
        try engine.invokeAuthorizedForDocument(documentID: documentID, requestJSON: requestJSON)
    }
    func cancel(jobID: String) throws -> Bool { try engine.cancel(jobID: jobID) }
}

@MainActor
private final class ProfileTransitionChatBackend: AgentChatBackend {
    private weak var document: MapDocument?
    let runner: AgentRunner
    let conversation: UUID
    let profile: ModelProfile
    init(document: MapDocument, runner: AgentRunner, conversation: UUID, profile: ModelProfile) {
        self.document = document; self.runner = runner; self.conversation = conversation; self.profile = profile
    }
    var documentID: String { document?.engine.documentLifecycleControl().documentId() ?? "" }
    var documentName: String { "Owned profile transition test" }
    var incarnation: UUID? {
        guard let document else { return nil }
        return UUID(uuidString: document.engine.documentLifecycleControl().incarnationId())
    }
    func history(conversationID: UUID?) async throws -> AgentChatHistory { AgentChatHistory() }
    func captureSubmissionContext(source: AgentChatContextSource) throws -> AgentChatSubmissionContext {
        guard let document else { throw AgentRunnerError.wrongDocument }
        return try document.captureAgentSubmissionContext(source: source)
    }
    func releaseSubmissionContext(_ context: AgentChatSubmissionContext) { document?.releaseAgentSubmissionContext(context) }
    func prepare(conversationID: UUID?, title: String, context: AgentChatSubmissionContext) async throws -> (AgentRunner, UUID, ModelProfile, Transcript?) {
        guard let document, !document.engine.documentLifecycleControl().isClosed() else { throw AgentRunnerError.wrongDocument }
        try document.bindAgentSubmissionContext(context)
        try await document.synchronizeAgentContext()
        return (runner, conversation, profile, nil)
    }
    func hasNativeRequest(_ completion: AgentToolCompletion) -> Bool { false }
    func nativeHandler(_ completion: AgentToolCompletion) throws -> (@Sendable (NativeHostContinuation) async throws -> Outcome)? { nil }
}

/// Extend the existing serialized native Chat suite: process-wide Models changes
/// must not run concurrently with another test's shared NSDocumentController Chat.
extension NativeAgentChatTests {
    @Test(arguments: [false, true])
    func actualModelsControllerRevokesTheMintedChatControlBeforeProfilePersistenceFailsOrSucceeds(failSelection: Bool) async throws {
        let root = FileManager.default.temporaryDirectory.appendingPathComponent("Models596-\(UUID())")
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: root) }
        let document = MapDocument()
        NSDocumentController.shared.addDocument(document)
        defer { document.close(); NSDocumentController.shared.removeDocument(document) }
        let source = root.appendingPathComponent("river.geojson")
        try #"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{},"geometry":{"type":"LineString","coordinates":[[0,0],[1,1]]}}]}"#
            .write(to: source, atomically: true, encoding: .utf8)
        let layer = try document.engine.importVector(path: source.path, name: "Owned river")
        let id = document.engine.documentLifecycleControl().documentId()
        let service = ConversationService(rootDirectory: root.appendingPathComponent("history"))
        let (store, _) = try service.store(for: id, parentDocumentID: nil, currentRevision: document.engine.revision(),
                                         jobs: NoJobOutcomes(), packagePath: nil)
        let conversation = try store.createConversation(title: "Profile transition")
        let identity = ModelIdentity(reference: .init(kind: .mlx, repo: "test/profile596", revision: "pinned"), runtime: "explicit SDK fake", weightsBytes: 0)
        let provider = FakeModelProvider(model: FakeLanguageModel(script: [
            FakeTurn(steps: [.text("Holding the old reply"), .delay(.seconds(30)), .text("Late old reply")]),
        ], capabilities: [.toolCalling, .guidedGeneration]), identity: identity)
        let coordinator = ResourceCoordinator(profile: .higher, pressure: FakeMemoryPressureSource(), thermal: FakeThermalStateSource())
        try await coordinator.ensureProvider(provider, role: .text)
        let host = ProfileTransitionHost(engine: document.engine)
        let profile = ModelProfile(id: "test-profile596", name: "Explicit protocol fixture", text: identity.reference, vision: nil)
        let runner = AgentRunner(documentID: id, host: host, coordinator: coordinator, store: store,
                                 conversationID: conversation, capabilityScope: .interactivePreview)
        let chat = AgentChatModel(backend: ProfileTransitionChatBackend(document: document, runner: runner, conversation: conversation, profile: profile))
        #expect(document.installChatPresentationForTesting(chat))
        chat.composer = "Inspect this map"; chat.send()
        let deadline = ContinuousClock.now + .seconds(10)
        while provider.lastInstructions == nil, ContinuousClock.now < deadline {
            try await Task.sleep(for: .milliseconds(10))
        }
        #expect(provider.lastInstructions != nil, "The actual provider generation entry must be reached before the Models action")
        #expect(chat.busy)
        let binding = try #require(host.binding)
        #expect(Outcome.decode(try binding.invokeForDocument(documentID: id, operationID: "layer.tree.list", argumentsJSON: "{}",
            expectedRevision: nil, idempotencyKey: nil)).tag == "success")
        let before = try document.engine.projectJson(); let revision = document.engine.revision()
        let models = LocalModelStore(rootDirectory: root.appendingPathComponent("models"))
        let management = try ModelManagement.live(store: models, unload: { _ in })
        let controller = ModelManagerController(management: management, store: models, coordinator: coordinator)
        do {
            try await controller.setProfile(id: failSelection ? "not-in-the-catalog" : ModelProfile.systemID)
            #expect(!failSelection)
        } catch {
            #expect(failSelection && error is ModelManagerMessage)
        }
        #expect(binding.documentID().isEmpty, "The actual old engine control is revoked, independently of SDK cancellation")
        let rejected = Outcome.decode(try binding.invokeForDocument(documentID: id, operationID: "layer.opacity.set",
            argumentsJSON: #"{"layer_id":"\#(layer.id)","opacity":0.25}"#, expectedRevision: revision, idempotencyKey: "after-model-transition"))
        #expect(rejected.tag != "success")
        #expect(try document.engine.projectJson() == before && document.engine.revision() == revision)
        #expect(!document.engine.documentLifecycleControl().isClosed())
        #expect(!AgentNativePreparationActivity.shared.isPreparing(documentID: id))
        #expect(try ProfileStore(url: models.profileURL).load()?.id == (failSelection ? nil : ModelProfile.systemID))
        let settled = ContinuousClock.now + .seconds(10)
        while chat.busy, ContinuousClock.now < settled { try await Task.sleep(for: .milliseconds(10)) }
        #expect(chat.stage == .cancelled && !chat.rows.contains { $0.text.contains("Late old reply") })
    }
}
