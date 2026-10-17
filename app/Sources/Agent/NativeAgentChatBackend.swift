// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoAgent
import CartoEngine
import Foundation
import FoundationModels

/// Actual document/store/runner adapter. It never finds a target from the key window,
/// guesses a selected layer, or constructs a second invocation/approval path.
@MainActor
final class NativeAgentChatBackend: AgentChatBackend {
    private weak var document: MapDocument?
    private let coordinator: ResourceCoordinator
    private let management: () throws -> ModelManagement
    private let session: DocumentConversationSession
    private let settings: AgentChatSettings
    private let skillLibrary: BundledSkillLibrary?
    private var requiresBundledSkills = false
    private let prepareProfile: (@Sendable (ResourceCoordinator) async throws -> ModelProfile)?
    private var current: (conversationID: UUID, incarnation: UUID, scope: AgentCapabilityScope, runner: AgentRunner)?

    init(document: MapDocument, coordinator: ResourceCoordinator = AgentResources.coordinator,
         management: @escaping () throws -> ModelManagement = AgentResources.modelManagement,
         session: DocumentConversationSession? = nil,
         settings: AgentChatSettings = .shared,
         prepareProfile: (@Sendable (ResourceCoordinator) async throws -> ModelProfile)? = nil,
         skillLibrary: BundledSkillLibrary? = nil) {
        self.document = document; self.coordinator = coordinator; self.management = management
        self.session = session ?? document.conversationSession; self.prepareProfile = prepareProfile
        self.settings = settings
        self.skillLibrary = skillLibrary
    }
    static func product(document: MapDocument) -> NativeAgentChatBackend {
        let backend = NativeAgentChatBackend(document: document)
        backend.requiresBundledSkills = true
        return backend
    }

    /// This is the accepted native mirror, not a Session read. UI event handling
    /// and Stop must remain available while an inspection holds the engine lock.
    private var acceptedIdentity: (id: String, incarnation: UUID)? {
        guard let document else { return nil }
        let lifecycle = document.engine.documentLifecycleControl()
        guard !lifecycle.isClosed(), let incarnation = UUID(uuidString: lifecycle.incarnationId()) else { return nil }
        return (lifecycle.documentId(), incarnation)
    }
    var documentID: String { acceptedIdentity?.id ?? "" }
    var documentName: String { document?.displayName ?? "Closed map" }
    var incarnation: UUID? { acceptedIdentity?.incarnation }
    var nativePreparationInFlight: Bool { AgentNativePreparationActivity.shared.isPreparing(documentID: documentID) }
    var capabilityScope: AgentCapabilityScope { settings.capabilityScope }

    func history(conversationID: UUID?) async throws -> AgentChatHistory {
        guard let document else { throw AgentRunnerError.wrongDocument }
        let engine = document.engine; let session = session; let path = document.fileURL?.path
        guard let accepted = acceptedIdentity else { throw AgentRunnerError.wrongDocument }
        return try await Self.offMain {
            let info = engine.documentInfo()
            let current = engine.documentLifecycleControl()
            guard !current.isClosed(), info.documentId == accepted.id,
                  current.incarnationId() == accepted.incarnation.uuidString.lowercased() else { throw AgentRunnerError.wrongDocument }
            guard let store = try session.store(documentID: info.documentId, parentDocumentID: info.parentDocumentId,
                                                currentRevision: info.revision, packagePath: path) else { return AgentChatHistory() }
            let conversations = store.conversations()
            let selected = conversationID.flatMap { id in conversations.contains { $0.id == id } ? id : nil } ?? conversations.first?.id
            guard let selected else { return AgentChatHistory(conversations: conversations) }
            return AgentChatHistory(conversations: conversations, selected: selected,
                                    events: store.recentEvents(conversationID: selected),
                                    runs: store.runs(conversationID: selected))
        }
    }

    func captureSubmissionContext(source: AgentChatContextSource) throws -> AgentChatSubmissionContext {
        guard let document else { throw AgentRunnerError.wrongDocument }
        return try document.captureAgentSubmissionContext(source: source)
    }
    func releaseSubmissionContext(_ context: AgentChatSubmissionContext) {
        document?.releaseAgentSubmissionContext(context)
    }

    func prepare(conversationID: UUID?, title: String, context: AgentChatSubmissionContext) async throws -> (AgentRunner, UUID, ModelProfile, Transcript?) {
        // Snapshot the host preference before suspending. Settings changes affect
        // the next request, never the authority of an already preparing/running one.
        let scope = capabilityScope
        guard let document else { throw AgentRunnerError.wrongDocument }
        guard !nativePreparationInFlight else { throw Self.nativePreparationError() }
        try context.validate(lifecycle: document.engine.documentLifecycleControl())
        // Existing raw + accepted-raster preflight may truthfully refuse while
        // work remains pending. No native edit/History permit crosses an await.
        try document.flushPendingDocumentEdits()
        try document.bindAgentSubmissionContext(context)
        var transferred = false
        defer { if !transferred { document.releaseAgentSubmissionContext(context) } }
        guard let accepted = acceptedIdentity else { throw AgentRunnerError.wrongDocument }
        let incarnation = accepted.incarnation
        let engine = document.engine; let id = accepted.id
        let session = session; let path = document.fileURL?.path
        let (store, conversation) = try await Self.offMain {
            let info = engine.documentInfo()
            let current = engine.documentLifecycleControl()
            guard !current.isClosed(), info.documentId == id,
                  current.incarnationId() == incarnation.uuidString.lowercased() else { throw AgentRunnerError.wrongDocument }
            guard let store = try session.store(documentID: id, parentDocumentID: info.parentDocumentId,
                                                currentRevision: info.revision, packagePath: path, create: true) else { throw AgentRunnerError.wrongDocument }
            let conversation: UUID
            if let conversationID, store.conversations().contains(where: { $0.id == conversationID }) { conversation = conversationID }
            else { conversation = try store.createConversation(title: String(title.prefix(160))) }
            return (store, conversation)
        }
        // Resolve signed resources before any provider preparation. Nil remains
        // source-compatible trusted injection; the actual product factory requires them.
        let library: BundledSkillLibrary?
        if let skillLibrary { library = skillLibrary }
        else if requiresBundledSkills {
            library = try await Self.offMain {
                try BundledAgentSkills.load(manifest: CapabilityManifest(json: engine.capabilitiesJson()))
            }
        } else { library = nil }
        guard let resourceIdentity = acceptedIdentity, resourceIdentity.id == id,
              resourceIdentity.incarnation == incarnation else { throw AgentRunnerError.wrongDocument }
        guard !nativePreparationInFlight else { throw Self.nativePreparationError() }
        let profile: ModelProfile
        if let prepareProfile { profile = try await prepareProfile(coordinator) }
        else { profile = try await management().prepareSelectedProviders(on: coordinator) }
        guard let currentIdentity = acceptedIdentity, currentIdentity.id == id,
              currentIdentity.incarnation == incarnation else { throw AgentRunnerError.wrongDocument }
        guard !nativePreparationInFlight else { throw Self.nativePreparationError() }
        // Publish the captured selection with newly captured live revision/view.
        // No model-authored source/event_id is interpreted as a user constraint.
        guard document.matchesAgentSubmissionContext(context) else { throw CancellationError() }
        try await document.synchronizeAgentContext()
        guard document.matchesAgentSubmissionContext(context) else { throw CancellationError() }
        guard let synchronizedIdentity = acceptedIdentity, synchronizedIdentity.id == id,
              synchronizedIdentity.incarnation == incarnation else { throw AgentRunnerError.wrongDocument }
        guard !nativePreparationInFlight else { throw Self.nativePreparationError() }
        if let current, current.conversationID == conversation, current.incarnation == incarnation, current.scope == scope {
            let history = try await current.runner.continuationTranscript()
            guard document.matchesAgentSubmissionContext(context) else { throw CancellationError() }
            try await document.synchronizeAgentContext()
            guard document.matchesAgentSubmissionContext(context) else { throw CancellationError() }
            try context.validate(lifecycle: document.engine.documentLifecycleControl())
            guard !nativePreparationInFlight else { throw Self.nativePreparationError() }
            transferred = true
            return (current.runner, conversation, profile, history)
        }
        current?.runner.stop()
        let adapter = try await document.prepareNativeAgentHost(expectedIncarnation: incarnation.uuidString.lowercased())
        let runner = AgentRunner(documentID: id, host: adapter.router, coordinator: coordinator,
                                 store: store, conversationID: conversation, jobBridge: document.agentJobBridge,
                                 capabilityScope: scope, skillLibrary: library)
        current = (conversation, incarnation, scope, runner)
        let history = try await runner.continuationTranscript()
        guard document.matchesAgentSubmissionContext(context) else { throw CancellationError() }
        try await document.synchronizeAgentContext()
        guard document.matchesAgentSubmissionContext(context) else { throw CancellationError() }
        try context.validate(lifecycle: document.engine.documentLifecycleControl())
        guard !nativePreparationInFlight else { throw Self.nativePreparationError() }
        transferred = true
        return (runner, conversation, profile, history)
    }

    private static func nativePreparationError() -> NSError {
        NSError(domain: "BetterCartography.History", code: 1, userInfo: [NSLocalizedDescriptionKey:
            AgentNativePreparationActivity.holdMessage])
    }

    func proposalStaged(_ completion: AgentToolCompletion) {
        guard let current, current.incarnation == incarnation else { return }
        document?.proposalModel.accept(completion, expectedIncarnation: current.incarnation.uuidString.lowercased())
    }

    func proposalStaged(_ completion: AgentToolCompletion, humanRequest: String, runID: UUID, requiredTargets: [String]?) {
        guard let document, let current, current.incarnation == incarnation,
              completion.key.runID == runID, case .success(_, let result, _) = completion.outcome,
              let record = try? JSONDecoder().decode(AgentProposalRecord.self, from: Data(result.jsonText.utf8)) else { return }
        let context = ProposalRequestContext(humanRequest: humanRequest, runID: runID, documentID: documentID,
            incarnation: current.incarnation.uuidString.lowercased(), targetLayerIDs: requiredTargets ?? Array(Set(record.steps.compactMap(\.layerID))).sorted())
        document.proposalModel.accept(completion, expectedIncarnation: current.incarnation.uuidString.lowercased(), context: context)
    }

    /// The engine's staged record of `approvalID` (`pending_approvals_json`, current
    /// revision only); `nil` when it is gone or cannot be read.
    func approvalDetails(approvalID: String) -> AgentApprovalDetails? {
        guard let document, let pending = try? JSONValue.parse(document.engine.pendingApprovalsJson()),
              let row = pending.arrayValue?.first(where: { $0["approval_id"]?.stringValue == approvalID }),
              let reason = row["reason_code"]?.stringValue else { return nil }
        return AgentApprovalDetails(reasonCode: reason,
                                    targets: row["targets"]?.arrayValue?.compactMap(\.stringValue) ?? [],
                                    summary: row["summary"]?.stringValue ?? "")
    }

    func hasNativeRequest(_ completion: AgentToolCompletion) -> Bool {
        guard let document, let adapter = try? document.nativeAgentHost() else { return false }
        return adapter.router.pendingRequests.contains { $0.operationKey == completion.key.description }
    }

    func nativeHandler(_ completion: AgentToolCompletion) throws -> (@Sendable (NativeHostContinuation) async throws -> Outcome)? {
        guard let document, current?.incarnation == incarnation else { throw AgentRunnerError.wrongDocument }
        let adapter = try document.nativeAgentHost()
        guard let pending = adapter.router.pendingRequests.first(where: { $0.operationKey == completion.key.description }),
              let permission = adapter.permission(requestID: pending.id) else { return nil }
        // AppKit gathered the actual decision on MainActor before the runner resumes.
        // The private router entry/handle retains its matching run binding (#44/#579).
        return { continuation in
            guard continuation.documentID == pending.documentID, continuation.pending.key == completion.key else {
                return .failed(message: "The original native request changed. No effect was issued.")
            }
            return Outcome.decode(await adapter.complete(permission: permission))
        }
    }

    private nonisolated static func offMain<T: Sendable>(_ work: @escaping @Sendable () throws -> T) async throws -> T {
        try await withCheckedThrowingContinuation { continuation in
            DispatchQueue.global(qos: .userInitiated).async { continuation.resume(with: Result(catching: work)) }
        }
    }
}
