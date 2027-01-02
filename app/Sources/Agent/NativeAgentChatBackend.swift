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
    var checksProfileBeforeSend: Bool { prepareProfile == nil }
    private let prepareProfile: (@Sendable (ResourceCoordinator) async throws -> ModelProfile)?
    private var current: (conversationID: UUID, incarnation: UUID, scope: AgentCapabilityScope, layout: LayoutTarget, runner: AgentRunner)?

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
    var workflowHost: WorkflowHost? {
        guard let document else { return nil }
        return WorkflowHost(engine: document.engine, session: session, packagePath: document.fileURL?.path)
    }
    var capabilityScope: AgentCapabilityScope { settings.capabilityScope }
    func blockConflictingReply(run: UUID) {
        document?.proposalModel.blockConflictingReply(run: run)
    }

    func validateForAsk(_ subject: StudioAskSubject, tracking: AgentRequestSelection?) throws {
        guard let document, subject.matches(document), subject.payload.revision == document.engine.revision() else {
            throw EngineError.Failed(message: "The selection changed. Check the current selection and ask again.")
        }
        guard !document.hasRegisteredDrafts else {
            throw EngineError.Failed(message: "Finish or cancel the pending edit before asking. Your request is still here.")
        }
        if let tracking { subject.track(document.state, for: tracking) }
    }

    func styleTargets(for goal: String, attachSelection: Bool) -> [String]? {
        guard let state = document?.state else { return nil }
        let request = StyleRequest(goal)
        return request.targets(layers: state.layers.filter { $0.kind == "vector" }.map { ($0.id, $0.name) },
                               selection: attachSelection ? Set(state.selectedLayerIDs) : nil)
    }

    /// A parked draft by itself must never redirect ordinary styling. Pin the
    /// explicit request before model preparation and re-plan after any flush.
    func widthPreparation(for goal: String) -> WidthPreparation? {
        let text = goal.lowercased()
        guard text.contains("width"), text.contains("preview") || text.contains("propos") else { return nil }
        let draft = document?.state.parkedWidth
        let quotesPlan = draft.map { !$0.expression.isEmpty && goal.range(of: $0.expression, options: .literal) != nil } ?? false
        let namesReview = ["parked width", "parked stroke width", "reviewed width", "reviewed stroke width"].contains(where: text.contains)
        guard quotesPlan || namesReview else { return nil }
        let specifiesExpression = text.contains("case when") || text.contains("expression is ")
        let revision = document?.state.revision
        return { [weak document] in
            let stale = EngineError.Failed(message: "Recheck and park the named stroke width for the selected layer before asking for this preview.")
            guard let document, let draft, !specifiesExpression || quotesPlan,
                  document.state.revision == revision, let revision, let expected = UInt64(exactly: revision),
                  let name = document.state.layers.first(where: { $0.id == draft.layer })?.name,
                  let points = Double(draft.input.width.trimmingCharacters(in: .whitespacesAndNewlines)) else { throw stale }
            let engine = document.engine
            let style = try await Self.offMain { try engine.styleRules(layerId: draft.layer) }
            guard let review = draft.resume(in: document, current: style, name: name) else { throw stale }
            await review.check()
            guard let checked = review.preview, document.state.revision == revision else { throw stale }
            let width = ReviewedStrokeWidth(revision: expected, layer: draft.layer, rule: draft.rule, pass: draft.pass,
                                            points: points, expression: checked.expression)
            return (draft.id, width)
        }
    }

    var skillFocus: Set<SkillFocus> {
        guard let state = document?.state else { return [] }
        var focus: Set<SkillFocus> = []
        for layer in state.layers where state.selectedLayerIDs.contains(layer.id) {
            switch layer.kind {
            case "vector": focus.insert(.vector)
            case "terrain": focus.insert(.terrain)
            case "raster": focus.insert(.raster)
            default: break
            }
        }
        if state.selectedLabel != nil { focus.insert(.label) }
        if !state.selectedArtIDs.isEmpty { focus.insert(.artwork) }
        return focus
    }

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
                                    runs: store.runs(conversationID: selected).filter {
                                        $0.state != .interrupted || !store.isWorkflowStep($0.id)
                                    }, checkpoint: WorkflowCheckpoint.load(store: store, documentID: info.documentId,
                                                                         conversation: selected))
        }
    }

    func prepare(conversationID: UUID?, title: String, attachSelection: Bool) async throws -> (AgentRunner, UUID, ModelProfile, Transcript?) {
        try await prepare(conversationID: conversationID, title: title, attachSelection: attachSelection) { _ in }
    }

    func prepare(conversationID: UUID?, title: String, attachSelection: Bool,
                 opened: (UUID) -> Void) async throws -> (AgentRunner, UUID, ModelProfile, Transcript?) {
        // Snapshot the host preference before suspending. Settings changes affect
        // the next request, never the authority of an already preparing/running one.
        let scope = capabilityScope
        guard let document else { throw AgentRunnerError.wrongDocument }
        guard !nativePreparationInFlight else { throw Self.nativePreparationError() }
        try document.flushPendingDocumentEdits()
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
        // An empty conversation is already durable if subsequent model
        // preparation fails. Keep that exact identity for recovery and deletion.
        guard acceptedIdentity?.id == id, acceptedIdentity?.incarnation == incarnation else {
            throw AgentRunnerError.wrongDocument
        }
        opened(conversation)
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
        // Existing native host-context producer supplies actual current selection/view.
        // No model-authored source/event_id is interpreted as a user constraint.
        try await document.synchronizeAgentContext(attachSelection: attachSelection)
        guard let synchronizedIdentity = acceptedIdentity, synchronizedIdentity.id == id,
              synchronizedIdentity.incarnation == incarnation else { throw AgentRunnerError.wrongDocument }
        guard !nativePreparationInFlight else { throw Self.nativePreparationError() }
        let controller = document.windowForSheet?.windowController as? MapWindowController
        let layout = LayoutTarget(pageID: attachSelection ? controller?.layoutWorkspace?.model.selectedPageID : nil,
                                  outputIntent: document.printReview.request.outputIntent)
        if let current, current.conversationID == conversation, current.incarnation == incarnation,
           current.scope == scope, current.layout == layout {
            return (current.runner, conversation, profile, try await current.runner.continuationTranscript())
        }
        current?.runner.stop()
        let adapter = try await document.prepareNativeAgentHost(expectedIncarnation: incarnation.uuidString.lowercased())
        let notices = document.sampleNotices.flatMap { $0.incarnation == incarnation ? $0.sources : nil } ?? [:]
        let runner = AgentRunner(documentID: id, host: adapter.router, coordinator: coordinator,
                                 store: store, conversationID: conversation, jobBridge: document.agentJobBridge,
                                 capabilityScope: scope, skillLibrary: library, sourceNotices: notices, layoutTarget: layout)
        current = (conversation, incarnation, scope, layout, runner)
        return (runner, conversation, profile, try await runner.continuationTranscript())
    }

    private static func nativePreparationError() -> NSError {
        NSError(domain: "BetterCartography.History", code: 1, userInfo: [NSLocalizedDescriptionKey:
            AgentNativePreparationActivity.holdMessage])
    }

    func proposalStaged(_ completion: AgentToolCompletion) {
        guard let current, current.incarnation == incarnation else { return }
        document?.proposalModel.accept(completion, expectedIncarnation: current.incarnation.uuidString.lowercased())
        document?.catalogPlanProposal.accept(completion, expectedIncarnation: current.incarnation.uuidString.lowercased())
    }

    func proposalStaged(_ completion: AgentToolCompletion, humanRequest: String, runID: UUID, requiredTargets: [String]?, widthDraftID: UUID?) {
        // #362: a verified catalog proposal of this run opens the catalog plan card.
        if let document, let current, current.incarnation == incarnation, completion.key.runID == runID {
            document.catalogPlanProposal.accept(completion, expectedIncarnation: current.incarnation.uuidString.lowercased())
        }
        guard let document, let current, current.incarnation == incarnation,
              completion.key.runID == runID, let record = AgentStagedProposal.decode(completion) else { return }
        let context = ProposalRequestContext(humanRequest: humanRequest, runID: runID, documentID: documentID,
            incarnation: current.incarnation.uuidString.lowercased(), targetLayerIDs: requiredTargets ?? record.targets.sorted(),
            widthDraftID: widthDraftID)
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

    func pageIsCurrent(_ id: String, revision: UInt64) -> Bool {
        guard let document, let current, current.incarnation == incarnation,
              UInt64(clamping: document.state.revision) == revision,
              document.engine.revision() == revision else { return false }
        let controller = document.windowForSheet?.windowController as? MapWindowController
        let selected = controller?.layoutWorkspace?.model.selectedPageID
        return current.layout.stillTargets(id, selection: selected)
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

extension NativeAgentChatBackend: MapBriefProviding {
    func suggestFormat(for brief: AgentMapBrief) async throws -> MapBriefRequest.Format {
        func checkOwner() throws {
            try Task.checkCancellation()
            guard let document, acceptedIdentity?.incarnation == brief.incarnation,
                  documentID == brief.context.documentId,
                  UInt64(clamping: document.state.revision) == brief.context.revision else {
                throw AgentMapBrief.BriefError.changed
            }
        }
        try checkOwner()
        let profile: ModelProfile
        if let prepareProfile { profile = try await prepareProfile(coordinator) }
        else { profile = try await management().prepareSelectedProviders(on: coordinator) }
        try checkOwner()
        let suggestion = try await MapFormatAdvisor.suggest(brief.request, profile: profile, coordinator: coordinator)
        try checkOwner()
        return suggestion
    }

    /// Refresh never records another user event, starts a model or replays an operation.
    func refreshBrief(_ brief: AgentMapBrief, attachSelection: Bool) async throws -> AgentMapBrief {
        guard brief.incarnation == incarnation, brief.context.documentId == documentID else {
            throw AgentRunnerError.wrongDocument
        }
        let (context, labels, evidence) = try await briefSnapshot(attachSelection: attachSelection, mapForm: brief.request.asksAboutForm)
        guard brief.pins.allSatisfy(labels.contains) else { throw AgentMapBrief.BriefError.missingPin }
        return AgentMapBrief(incarnation: brief.incarnation, conversationID: brief.conversationID,
                             originalEventID: brief.originalEventID, context: context, labels: labels,
                             evidence: evidence, request: brief.request, manualSteps: brief.manualSteps,
                             pins: brief.pins, corrections: brief.corrections)
    }

    private func briefSnapshot(attachSelection: Bool, mapForm: Bool) async throws
        -> (AgentMapBrief.Context, [AgentMapBrief.Label], AgentMapBrief.PlanEvidence) {
        guard let document, let owner = acceptedIdentity,
              capabilityScope.allows("agent.context.get"), capabilityScope.allows("agent.context.list") else {
            throw AgentRunnerError.wrongDocument
        }
        try await document.synchronizeAgentContext(attachSelection: attachSelection)
        try Task.checkCancellation()
        guard acceptedIdentity?.incarnation == owner.incarnation else { throw AgentRunnerError.wrongDocument }
        let engine = document.engine
        let scope = capabilityScope
        let canvas = (document.windowForSheet?.windowController as? MapWindowController)?.canvas
        let settled = canvas?.settledLabelFrame
        let result = try await Self.offMain {
            let (context, labels) = try AgentMapBrief.read(engine, documentID: owner.id)
            let evidence = try AgentMapBrief.PlanEvidence.read(context, from: engine, scope: scope, mapForm: mapForm)
            let info = engine.documentInfo()
            let current = engine.documentLifecycleControl()
            guard !current.isClosed(), current.incarnationId() == owner.incarnation.uuidString.lowercased(),
                  info.documentId == owner.id, info.revision == context.revision else { throw AgentMapBrief.BriefError.changed }
            return (context, labels, evidence)
        }
        guard acceptedIdentity?.incarnation == owner.incarnation,
              UInt64(clamping: document.state.revision) == result.0.revision else { throw AgentMapBrief.BriefError.changed }
        // placedLabels is the last drawing, which can lag a hide, pan or
        // resize. Never carry those identities into a refreshed brief.
        guard let settled, settled == canvas?.settledLabelFrame,
              settled.incarnation == owner.incarnation.uuidString.lowercased(),
              UInt64(clamping: settled.revision) == result.0.revision else {
            return (result.0, [], result.2)
        }
        let visible = Set(result.0.layers.filter(\.visible).map(\.id))
        return (result.0, result.1.filter { visible.contains($0.layerID) }, result.2)
    }

    func prepareBrief(_ request: MapBriefRequest, conversationID: UUID?, attachSelection: Bool)
        async throws -> (AgentMapBrief, ConversationStore) {
        guard let document, let owner = acceptedIdentity else { throw AgentRunnerError.wrongDocument }
        let (context, labels, evidence) = try await briefSnapshot(attachSelection: attachSelection, mapForm: request.asksAboutForm)
        let engine = document.engine
        let session = session
        let path = document.fileURL?.path
        let result = try await Self.offMain {
            let info = engine.documentInfo()
            let lifecycle = engine.documentLifecycleControl()
            guard !lifecycle.isClosed(), lifecycle.incarnationId() == owner.incarnation.uuidString.lowercased(),
                  info.documentId == owner.id, info.revision == context.revision else { throw AgentMapBrief.BriefError.changed }
            guard let store = try session.store(documentID: owner.id, parentDocumentID: info.parentDocumentId,
                                                currentRevision: context.revision, packagePath: path, create: true)
            else { throw AgentRunnerError.wrongDocument }
            let id = try conversationID ?? store.createConversation(title: String(request.original.prefix(160)))
            let original = try store.record(.init(conversationID: id, kind: .userPrompt,
                                                  revision: context.revision, text: request.original))
            let brief = AgentMapBrief(incarnation: owner.incarnation, conversationID: id, originalEventID: original,
                                      context: context, labels: labels, evidence: evidence, request: request)
            return (brief, store)
        }
        guard acceptedIdentity?.incarnation == owner.incarnation else { throw AgentRunnerError.wrongDocument }
        return result
    }
}
