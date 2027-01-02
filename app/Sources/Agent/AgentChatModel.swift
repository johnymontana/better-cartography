// Better Cartography — proprietary, see app/LICENSE.
import CartoAgent
import CartoEngine
import Foundation
import FoundationModels
import Observation

/// Presentation only. Engine outcomes remain authoritative; model text and proposed
/// tool calls never become verified changes. A panel owns one explicit document.
struct AgentChatRow: Identifiable, Equatable {
    enum Kind: String { case skill = "Skill", user = "You", generated = "Generated text", proposed = "Proposed action", verified = "Engine result", status = "Run status" }
    let id: UUID
    let kind: Kind
    var text: String
    let runID: UUID?
    let operationKey: String?
    let thematicKey: AgentThematicKey?
    let skillID: String?
    init(kind: Kind, text: String, runID: UUID? = nil, operationKey: String? = nil, thematicKey: AgentThematicKey? = nil,
         skillID: String? = nil) {
        id = UUID(); self.kind = kind; self.text = text; self.runID = runID; self.operationKey = operationKey
        self.thematicKey = thematicKey
        self.skillID = skillID
    }
}

struct AgentChatHistory: Sendable {
    var conversations: [ConversationSummary] = []
    var selected: UUID?
    var events: [ConversationEvent] = []
    var runs: [RunRecord] = []
    var checkpoint: WorkflowCheckpoint?
}

/// The engine's staged record of one pending approval (`Engine.pendingApprovalsJson`):
/// why it asks and which targets it names. Presentation only; the engine decides.
struct AgentApprovalDetails: Equatable, Sendable {
    let reasonCode: String
    let targets: [String]
    let summary: String
}

/// A pending approval the engine staged because the call would change a layer the
/// user protected from the assistant (#508, `policy.protected_layer`).
struct AgentProtectionQuestion: Equatable {
    let approvalID: String
    let operationID: String
    let layerIDs: [String]
}

typealias WidthPreparation = @MainActor () async throws -> (draftID: UUID, scope: ReviewedStrokeWidth)

@MainActor
protocol AgentChatBackend: AnyObject, Sendable {
    var documentID: String { get }
    var documentName: String { get }
    var incarnation: UUID? { get }
    var nativePreparationInFlight: Bool { get }
    var capabilityScope: AgentCapabilityScope { get }
    var skillFocus: Set<SkillFocus> { get }
    var workflowHost: WorkflowHost? { get }
    func styleTargets(for goal: String, attachSelection: Bool) -> [String]?
    func widthPreparation(for goal: String) -> WidthPreparation?
    func pageIsCurrent(_ id: String, revision: UInt64) -> Bool
    var checksProfileBeforeSend: Bool { get }
    func validateForAsk(_ subject: StudioAskSubject, tracking: AgentRequestSelection?) throws
    func blockConflictingReply(run: UUID)
    func history(conversationID: UUID?) async throws -> AgentChatHistory
    /// `attachSelection: false` publishes the live view and revision with no
    /// selection for this request; the map's own selection never changes.
    func prepare(conversationID: UUID?, title: String, attachSelection: Bool) async throws -> (AgentRunner, UUID, ModelProfile, Transcript?)
    func prepare(conversationID: UUID?, title: String, attachSelection: Bool,
                 opened: (UUID) -> Void) async throws -> (AgentRunner, UUID, ModelProfile, Transcript?)
    func proposalStaged(_ completion: AgentToolCompletion)
    func proposalStaged(_ completion: AgentToolCompletion, humanRequest: String, runID: UUID, requiredTargets: [String]?, widthDraftID: UUID?)
    func hasNativeRequest(_ completion: AgentToolCompletion) -> Bool
    func nativeHandler(_ completion: AgentToolCompletion) throws -> (@Sendable (NativeHostContinuation) async throws -> Outcome)?
    /// The engine's staged record of `approvalID`, when it is still pending.
    func approvalDetails(approvalID: String) -> AgentApprovalDetails?
}

extension AgentChatBackend {
    func prepare(conversationID: UUID?, title: String, attachSelection: Bool,
                 opened: (UUID) -> Void) async throws -> (AgentRunner, UUID, ModelProfile, Transcript?) {
        try await prepare(conversationID: conversationID, title: title, attachSelection: attachSelection)
    }
    func proposalStaged(_ completion: AgentToolCompletion) {}
    func proposalStaged(_ completion: AgentToolCompletion, humanRequest: String, runID: UUID, requiredTargets: [String]?, widthDraftID: UUID?) { proposalStaged(completion) }
    var nativePreparationInFlight: Bool { false }
    var capabilityScope: AgentCapabilityScope { .interactivePreview }
    var skillFocus: Set<SkillFocus> { [] }
    func pageIsCurrent(_ id: String, revision: UInt64) -> Bool { false }
    var workflowHost: WorkflowHost? { nil }
    func styleTargets(for goal: String, attachSelection: Bool) -> [String]? { nil }
    func widthPreparation(for goal: String) -> WidthPreparation? { nil }
    var checksProfileBeforeSend: Bool { false }
    func validateForAsk(_ subject: StudioAskSubject, tracking: AgentRequestSelection?) throws { }
    func blockConflictingReply(run: UUID) { }
    func approvalDetails(approvalID: String) -> AgentApprovalDetails? { nil }
}

@MainActor @Observable
final class AgentChatModel {
    static let rowLimit = 200
    static let textLimit = 16_384
    private(set) var rows: [AgentChatRow] = []
    /// Only an actual terminal event supplies a receipt. Brief work has its
    /// own cancellation path and must not reuse an earlier run's evidence.
    private(set) var stopReceipt: String?
    private var effects = AgentTerminalEffects()
    var pendingResult: String? { effects.warning }
    var latestAskReply: String? {
        if let pendingResult { return pendingResult }
        if let stopReceipt { return stopReceipt }
        guard stage != .cancelled else { return nil }
        guard !busy, let currentRunID, let row = rows.last(where: {
            $0.runID == currentRunID && ($0.kind == .generated || $0.kind == .verified)
        }) else { return nil }
        return row.kind.rawValue + " · " + String(row.text.prefix(480))
    }
    private(set) var pageResult: AgentPageResult?
    private(set) var mapDescription: MapDescriptionDraft?
    private(set) var targetWarning: (run: UUID, message: String)?
    @ObservationIgnored private var requestSubject: StudioAskSubject?
    @ObservationIgnored private var originalDraft: String?
    private(set) var failedDraft: String?

    /// Do not replace an intervening edit or send anything from recovery.
    func restoreFailedDraft() {
        guard !busy, !loadingHistory, bindingIsCurrent, let failedDraft,
              composer.isEmpty || composer == failedDraft else { return }
        composer = failedDraft
        self.failedDraft = nil
    }

    func historyRemoved(_ id: UUID?) {
        guard !busy, !hasInFlightEffect else { return }
        conversations.removeAll { id == nil || $0.id == id }
        if id == nil || conversationID == id {
            newConversation()
        }
    }
    @ObservationIgnored private var selectionBoundary: AgentRequestSelection?

    func acknowledgeTargetWarning() {
        guard !busy else { return }
        targetWarning = nil
        requestSubject = nil
    }

    private func checkReply(_ run: UUID) {
        guard let subject = requestSubject, targetWarning == nil else { return }
        let generated = rows.suffix(20).filter { $0.runID == run && $0.kind == .generated }
        for row in generated.reversed() {
            if let name = subject.conflictingName(in: row.text) {
                selectionBoundary?.invalidate()
                backend.blockConflictingReply(run: run)
                targetWarning = (run, "The reply names \(String(name.prefix(80))). Your selection was \(subject.title).")
                return
            }
        }
    }
    private(set) var stage: AgentRunStage = .idle {
        didSet { if stage != .cancelled { stopReceipt = nil } }
    }
    private(set) var activity = "Idle"
    private(set) var modelName = "Local assistant"
    private(set) var unavailable: String?
    private(set) var conversations: [ConversationSummary] = []
    private(set) var conversationID: UUID?
    private(set) var recoveryRuns: [RunRecord] = []
    /// Changes with every new question, so a retained option button cannot
    /// answer a later question that happens to have the same text.
    private(set) var questionGeneration = UUID()
    private(set) var question: PendingQuestion?
    private(set) var approval: AgentToolCompletion? {
        didSet { if approval == nil { approvalDetails = nil } }
    }
    /// The engine's record of `approval`, read when it was staged.
    private(set) var approvalDetails: AgentApprovalDetails?
    /// Escape hides the floating permission card without answering it (D2); the
    /// approval stays pending and the toolbar pill shows it again.
    private(set) var isPermissionQuestionVisible = true
    /// The floating card's frame in its overlay, for hit-testing only.
    @ObservationIgnored var permissionCardBounds: CGRect = .zero
    private(set) var nativeInput: AgentToolCompletion?
    private(set) var busy = false
    private(set) var stopping = false
    var hasInFlightEffect: Bool { pendingResult != nil }
    private(set) var loadingHistory = false
    private(set) var selectedCapabilityScopeName: String?
    private(set) var retainedConstraints = false
    private(set) var rateReview: AgentRateReview?
    private(set) var classReview: AgentClassReview?
    private(set) var contourReview: AgentContourReview?
    private(set) var toolReview: GuidedMapTool?
    private(set) var imageReview: AgentImageReview?
    private(set) var spatialReview: SpatialReview?
    private var spatialSelection = false
    private(set) var projectionReview: AgentProjectionReview?
    private(set) var joinReview: AttributeJoin?
    private(set) var thematicReview: ThematicGoal?
    private var joinIncludesSelection = false
    private(set) var importReview: AgentImportReview?
    private(set) var mapBrief: AgentMapBrief?
    private(set) var hike: AgentHikingGuide?
    private(set) var visitor: VisitorPageReview?
    private(set) var areaQuestion: WorkflowData.Request?
    private(set) var sourceBrief: AgentMapBrief?
    @ObservationIgnored private var pendingData: WorkflowData?
    private(set) var workflow: MapWorkflowReview? {
        didSet {
            if let workflow, workflow != oldValue { checkpoint(workflow) }
        }
    }
    private(set) var pausedWorkflow: MapWorkflowReview?
    // A restored checkpoint may be inspected, but only a live workflow can authorize a step.
    var displayedWorkflow: MapWorkflowReview? { workflow ?? pausedWorkflow }
    @ObservationIgnored private var checkpointWrite: Task<Void, Never>?
    @ObservationIgnored private var workflowStep: WorkflowRunStep?
    @ObservationIgnored private var approvedExport: OperationKey?
    @ObservationIgnored private var briefStore: ConversationStore?
    @ObservationIgnored private var formatTask: Task<Void, Never>?
    @ObservationIgnored private var briefWrite: Task<Void, Never>?
    var composer = "" {
        didSet {
            containsPrivateFeedKey = CatalogFirmsReport.containsKeyPath(composer)
            if composer != oldValue, areaQuestion != nil { areaQuestion = nil; unavailable = nil }
        }
    }
    private(set) var containsPrivateFeedKey = false
    private var hasSendableDraft: Bool {
        !containsPrivateFeedKey && !composer.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }
    private var attachesSelection = true
    /// The composer's removable selection chip (#507): read once when a
    /// request starts; it cannot change while a request is in flight.
    var includesSelection: Bool {
        get { attachesSelection }
        set { if !busy && !transitioning && !hasInFlightEffect { attachesSelection = newValue } }
    }
    var canChangeIncludesSelection: Bool { !closed && !busy && !transitioning && !hasInFlightEffect }
    /// Return in the shared composer answers a pending question or sends.
    var checksProfileBeforeSend: Bool { backend.checksProfileBeforeSend }
    var requiresInference: Bool {
        question == nil && mapBrief == nil && !(supportsMapBrief && MapBriefRequest.recognizes(composer))
    }

    var canSubmitComposer: Bool {
        question != nil
            ? question?.pageDestination == nil && stage == .waitingForInput && !stopping && hasSendableDraft
            : canSend
    }
    func submitComposer() {
        if question != nil { answer() }
        else if canSend { send() }
    }
    @ObservationIgnored private let backend: any AgentChatBackend
    @ObservationIgnored private var runner: AgentRunner?
    @ObservationIgnored private var eventsTask: Task<Void, Never>?
    @ObservationIgnored private var actionTask: Task<Void, Never>?
    @ObservationIgnored private var sessionID = UUID()
    @ObservationIgnored private var historyGeneration = UUID()
    @ObservationIgnored private var boundDocumentID: String
    @ObservationIgnored private var pendingProposalRequest = ""
    @ObservationIgnored private var pendingProposalTargets: [String]?
    @ObservationIgnored private var pendingWidthDraftID: UUID?
    @ObservationIgnored private var proposalRequests: [UUID: (human: String, targets: [String]?, widthDraftID: UUID?)] = [:]
    @ObservationIgnored private var proposalRequestOrder: [UUID] = []
    @ObservationIgnored private var currentRunID: UUID?
    @ObservationIgnored private var boundIncarnation: UUID?
    @ObservationIgnored private var streamingRowID: UUID?
    @ObservationIgnored private var endedRunIDs: [UUID] = []
    @ObservationIgnored private var closed = false
    @ObservationIgnored private var transitioning = false
    @ObservationIgnored private var runReadyForCorrections = false

    init(backend: any AgentChatBackend) {
        self.backend = backend
        boundDocumentID = backend.documentID; boundIncarnation = backend.incarnation
    }
    var documentName: String {
        access(keyPath: \.documentName)
        return backend.documentName
    }
    /// The native backend reads AppKit's live name but is not observable.
    /// Publish that derived value after a successful save without resetting Chat.
    func refreshDocumentName() {
        withMutation(keyPath: \.documentName) {}
    }
    var documentID: String { boundDocumentID }
    private var bindingIsCurrent: Bool {
        !closed && backend.documentID == boundDocumentID && backend.incarnation == boundIncarnation
    }
    var preparationHoldMessage: String? {
        backend.nativePreparationInFlight ? AgentNativePreparationActivity.holdMessage : nil
    }
    var capabilityScopeText: String {
        if fullCapabilityScope { return "Full beta · implemented operations with controlled dispatch" }
        return retainedConstraints ? "Interactive preview · inspection only" : "Interactive preview · layer appearance and view edits"
    }
    private var fullCapabilityScope: Bool {
        (selectedCapabilityScopeName ?? backend.capabilityScope.name) == AgentCapabilityScope.full.name
    }
    var capabilityScopeHelp: String {
        if fullCapabilityScope {
            return "Ask for style, label, view, terrain inspection or export operations. Operations without a controlled path are reported as unavailable. Check Engine results; use Edit > Undo/Redo and File > Save."
        }
        return retainedConstraints
            ? "Ask about the map and its recorded facts. Native editing, Save and chronological Undo remain in their ordinary menus."
            : "Change layer names, visibility, opacity, blend, scale range, fill or stroke. Use the File menu to save and Edit > Undo for chronological undo. Label editing, SQL styles, data/terrain edits and agent export are unavailable in this preview."
    }
    static let protectedLayerReason = "policy.protected_layer"
    /// The focused Allow Once / Keep Protected question, when the pending approval
    /// was staged because the call would change a protected layer.
    var protectionQuestion: AgentProtectionQuestion? {
        guard let approval, case .needsApproval(let id, _, _) = approval.outcome,
              let details = approvalDetails, details.reasonCode == Self.protectedLayerReason else { return nil }
        return AgentProtectionQuestion(approvalID: id, operationID: approval.operationID, layerIDs: details.targets)
    }
    var canSend: Bool { targetWarning == nil && !closed && !busy && !loadingHistory && !hasInFlightEffect && !backend.nativePreparationInFlight && hasSendableDraft }
    var canStop: Bool { busy && !stopping }
    var canResume: Bool { !closed && !busy && !loadingHistory && !hasInFlightEffect && !backend.nativePreparationInFlight }
    var canContinueNative: Bool { nativeInput != nil && stage == .waitingForInput && !stopping }
    var canSteer: Bool { targetWarning == nil && visitor == nil && workflowStep == nil && pendingWidthDraftID == nil && busy && runReadyForCorrections && runner != nil && !stopping && !transitioning && !backend.nativePreparationInFlight && hasSendableDraft }

    func reload(conversationID selected: UUID? = nil) {
        guard !busy, !closed, !hasInFlightEffect else { return }
        spatialReview = nil
        refreshBinding()
        let session = sessionID
        rateReview = nil
        joinReview = nil
        thematicReview = nil
        mapDescription = nil
        let request = UUID(); historyGeneration = request
        loadingHistory = true
        actionTask = Task { [weak self] in
            guard let self else { return }
            defer { if session == sessionID, historyGeneration == request { loadingHistory = false } }
            do {
                await briefWrite?.value
                await checkpointWrite?.value
                guard session == sessionID, historyGeneration == request else { return }
                let history = try await backend.history(conversationID: selected ?? conversationID)
                guard session == sessionID, historyGeneration == request, !closed, !busy else { return }
                if history.selected != conversationID { failedDraft = nil; acknowledgeTargetWarning(); closeBrief(); clearWorkflow(); hike = nil }
                conversations = history.conversations; conversationID = history.selected
                if workflow == nil { pausedWorkflow = history.checkpoint?.review }
                recoveryRuns = history.runs.filter { $0.state == .interrupted }
                rows = Self.historyRows(history.events)
                unavailable = nil
            } catch { if session == sessionID, historyGeneration == request { unavailable = Self.errorText(error) } }
        }
    }

    func newConversation() {
        guard !busy, !hasInFlightEffect else { return }
        sessionID = UUID(); historyGeneration = UUID(); currentRunID = nil; streamingRowID = nil
        loadingHistory = false
        acknowledgeTargetWarning()
        failedDraft = nil; originalDraft = nil
        closeBrief(); clearWorkflow(); hike = nil; detachRunner(); conversationID = nil; rows = []; recoveryRuns = []
        runReadyForCorrections = false
        selectedCapabilityScopeName = nil; retainedConstraints = false
        question = nil; approval = nil; nativeInput = nil; unavailable = nil; activity = "New conversation"; stage = .idle
    }

    func send(subject: StudioAskSubject? = nil) {
        guard canSend else { return }
        guard bindingIsCurrent else { refreshBinding(); return }
        let goal = composer.trimmingCharacters(in: .whitespacesAndNewlines)
        if mapBrief == nil, let request = WorkflowData.Request(goal), request.area == .clarify {
            hike = nil
            areaQuestion = request
            unavailable = WorkflowData.AreaError.unknown.errorDescription
            return
        }
        if backend is any MapBriefProviding, MapBriefRequest.recognizes(goal) {
            requestBrief()
        } else if let brief = mapBrief {
            guard displayedWorkflow == nil else {
                unavailable = "Finish or close the current workflow before correcting the brief."
                return
            }
            // A correction in planning mode must never start an editing run.
            if brief.request.concernsPopulation, let answer = MapBriefRequest.Measure.answer(goal) {
                chooseBriefMeasure(answer)
            } else if ["portrait", "landscape"].contains(goal.lowercased()) {
                changeBriefOrientation(goal.capitalized)
            } else {
                unavailable = "Use Edit to revise this brief, or close the brief to send a new request."
                return
            }
            unavailable = nil
            composer = ""
        } else {
            let draft = composer
            composer = ""
            beginAction(goal: goal, recovery: nil, attachSelection: includesSelection, subject: subject, draft: draft)
        }
    }

    /// A legacy request can contain a private URL even if today's composer
    /// would reject it. Never use it as a button label or a new prompt.
    static func recoveryGoal(for run: RunRecord) -> String? {
        let goal = run.goal ?? "Resume interrupted run"
        return CatalogFirmsReport.containsKeyPath(goal) ? nil : goal
    }

    func useCurrentArea() {
        guard canResume, let areaQuestion else { return }
        composer = areaQuestion.confirmedGoal
        send()
    }

    func startHike(_ brief: AgentMapBrief, document: MapDocument) {
        guard let current = mapBrief, current.origin == brief.origin, current.request == brief.request,
              current.hikingReady, document.engine.revision() == current.context.revision else { return }
        let guide = AgentHikingGuide(current)
        hike = guide
        guard ownsHike(guide, document: document) else {
            hike = nil
            unavailable = "Use Full Agent in the current document to open the hiking guide."
            return
        }
        closeBrief()
    }

    func ownsHike(_ guide: AgentHikingGuide, document: MapDocument) -> Bool {
        canResume && !retainedConstraints && backend.capabilityScope.isFull && fullCapabilityScope &&
            hike === guide && document.activeChat === self && !document.isLocked &&
            backend.documentID == guide.origin.documentID && backend.incarnation == guide.origin.incarnation &&
            conversationID == guide.origin.conversationID
    }

    func hikingStep(_ action: AgentHikingGuide.Action, guide: AgentHikingGuide, document: MapDocument) async {
        guard ownsHike(guide, document: document), !guide.reading else { return }
        do {
            try await document.synchronizeAgentContext(attachSelection: includesSelection)
            guard ownsHike(guide, document: document), !Task.isCancelled else { return }
            let goal = try guide.goal(action, document: document, chat: self)
            if let proof = guide.deliveryProof,
               !currentPageDelivery(proof.pageID, revision: proof.revision, format: "pdf") {
                throw AgentMapBrief.BriefError.changed
            }
            guide.message = nil
            beginAction(goal: goal, recovery: nil, attachSelection: includesSelection && action != .catalog,
                        hikingGuide: guide)
            if action == .design {
                pendingProposalTargets = [guide.inputs[.trails]?.id, guide.inputs[.sites]?.id].compactMap { $0 }
            }
        } catch { guide.message = tableErrorMessage(error) }
    }

    func endHike(_ guide: AgentHikingGuide) {
        guard canResume, hike === guide else { return }
        hike = nil
    }

    private func currentPageDelivery(_ id: String, revision: UInt64, format: String?) -> Bool {
        let current = backend.pageIsCurrent(id, revision: revision)
        guard let hike else { return current }
        guard current, let proof = hike.deliveryProof,
              proof.matches(confirmation: hike.proofRun, page: id, revision: revision, format: format) else {
            hike.proofRun = nil
            hike.message = "The page changed. Check the hiking proof again before exporting."
            return false
        }
        return true
    }

    func requestBriefData(_ brief: AgentMapBrief) {
        guard canResume, bindingIsCurrent, displayedWorkflow == nil, let store = briefStore,
              let current = mapBrief, current.origin == brief.origin, let plan = current.plan,
              plan.stop == .missing(.elevation), plan.steps.last?.id == .catalogProposal,
              plan.steps.last?.mode != .manual else { return }
        beginAction(goal: "Get elevation for this map", recovery: nil, attachSelection: false)
        // Data preparation belongs to this brief. A cancelled run, failed
        // profile or discarded suggestion must leave its corrections editable.
        sourceBrief = current
        mapBrief = current
        briefStore = store
    }

    func refreshBrief(_ id: UUID, document: MapDocument) {
        guard ready(id, phase: .dataReady, document: document), let sourceBrief,
              sourceBrief.conversationID == conversationID, sourceBrief.incarnation == backend.incarnation else { return }
        // Refresh the original event. Keep the draft, corrections and pinned labels
        // available even if the new canvas has not yet drawn one of those labels.
        guard mapBrief?.origin == sourceBrief.origin else { return }
        dismissWorkflow(id)
        refreshBrief(sourceBrief.origin)
    }

    func resume(_ run: RunRecord) {
        guard canResume, let saved = recoveryRuns.first(where: { $0.id == run.id }) else { return }
        guard let goal = Self.recoveryGoal(for: saved) else {
            unavailable = CatalogFirmsReport.keyHint
            return
        }
        beginAction(goal: goal, recovery: saved.id)
    }

    var canReprepareProposal: Bool { !closed && !busy && !loadingHistory && !hasInFlightEffect && !backend.nativePreparationInFlight }
    func reportReprepareChange() {
        unavailable = "The map changed again. Check the current selection and request a fresh preview."
    }

    /// Check the original draft and both stored treatments before retiring
    /// the proposal. Only this checked request can enter Chat history.
    @MainActor
    struct ReprepareRequest {
        let context: ProposalRequestContext
        let revision: UInt64
        let replay: ProposalReplay
        let goal: String

        init?(_ context: ProposalRequestContext, revision: UInt64, replay: ProposalReplay) {
            let layout = context.targetLayerIDs.contains { $0.hasPrefix("art:") || $0.hasPrefix("setup:") }
            let kind = layout ? "artwork or page IDs (prefix before the colon identifies the type)" : "layer IDs"
            let values = JSONValue.array(replay.steps).jsonText
            let other = replay.alternative.map { " Alternative steps: " + JSONValue.array($0).jsonText } ?? ""
            guard ![context.humanRequest, replay.previousID, values, other].contains(where: {
                CatalogFirmsReport.containsKeyPath($0)
            }) else { return nil }
            self.context = context
            self.revision = revision
            self.replay = replay
            self.goal = "Re-prepare this original user request using current reads and ONLY these original \(kind): \(context.targetLayerIDs.joined(separator: ", ")). If any target is unavailable or ambiguous, ask the user. Use a new operation_id distinct from \(replay.previousID) and base_revision \(revision). Stage a fresh unapplied proposal with exactly these operations, targets and values. Steps: \(values)\(other) Original user request: \(context.humanRequest)"
        }
    }

    func reprepareProposal(_ request: ReprepareRequest) {
        let context = request.context
        guard canReprepareProposal, backend.documentID == context.documentID,
              backend.incarnation?.uuidString.lowercased() == context.incarnation else { return }
        beginAction(goal: request.goal, recovery: nil, attachSelection: false, proposalContext: context,
                    replay: .design(revision: request.revision, replay: request.replay))
    }

    func advanceRateMap(_ progress: AgentRateReview, document: MapDocument, key: String? = nil) {
        guard canResume, progress === rateReview, document.activeChat === self,
              includesSelection, !retainedConstraints, fullCapabilityScope, backend.capabilityScope.isFull,
              backend.incarnation == boundIncarnation, backend.documentID == boundDocumentID,
              conversationID == progress.conversation, document.engine.revision() == progress.revision,
              document.state.selectedLayerIDs == [progress.layer], !document.isLocked,
              !document.state.isLocked(progress.layer), !document.state.isProtectedFromAssistant(progress.layer) else {
            unavailable = "Check the selection, document revision and editing permissions before continuing with this map."
            return
        }
        guard let goal = progress.next(key: key) else { return }
        beginAction(goal: goal, recovery: nil, rate: progress)
    }

    private func beginAction(goal: String, recovery: UUID?, attachSelection: Bool = true, rate: AgentRateReview? = nil,
                             proposalContext: ProposalRequestContext? = nil, step: WorkflowRunStep? = nil,
                             continuingVisitor: Bool = false, hikingGuide: AgentHikingGuide? = nil,
                             subject: StudioAskSubject? = nil, draft: String? = nil,
                             replay: WorkflowRunStep? = nil) {
        guard bindingIsCurrent else { refreshBinding(); return }
        // Only a click in this guide continues it. A new request in the
        // same conversation must retire the old inputs and proof.
        hike = hikingGuide
        if !continuingVisitor { visitor = nil }
        if let step {
            workflow?.begin(step)
            workflowStep = step
            approvedExport = nil
        } else if !continuingVisitor {
            clearWorkflow()
            rateReview = rate
            closeBrief()
        }
        // A design or export is a continuation. Even if the model cannot
        // start, closing that workflow must reveal the same corrected brief.
        selectionBoundary?.invalidate()
        requestSubject = subject
        let prepareWidth = draft == nil ? nil : backend.widthPreparation(for: goal)
        pendingWidthDraftID = nil
        originalDraft = draft
        failedDraft = nil
        selectionBoundary = subject?.boundary()
        targetWarning = nil
        joinIncludesSelection = step == nil && attachSelection && recovery == nil && proposalContext == nil
        spatialReview = nil
        spatialSelection = step == nil && attachSelection && recovery == nil && proposalContext == nil
        pendingProposalRequest = proposalContext?.humanRequest ?? goal
        pendingProposalTargets = proposalContext?.targetLayerIDs ?? subject?.targets
            ?? backend.styleTargets(for: goal, attachSelection: attachSelection)
        if case .design = step { pendingProposalTargets = workflow?.layers }
        historyGeneration = UUID()
        loadingHistory = false
        currentRunID = nil; streamingRowID = nil
        runReadyForCorrections = false
        selectedCapabilityScopeName = nil; retainedConstraints = false
        question = nil; approval = nil; nativeInput = nil
        busy = true; stopping = false; unavailable = nil; stage = .preparing; activity = "Checking selected local models"
        append(.init(kind: step == nil ? .user : .status, text: recovery == nil ? goal : "Resume interrupted run: \(goal)"))
        let session = sessionID
        actionTask = Task { [weak self] in
            // Preparation can flush drafts and open a history store. Verify
            // the original session before its first side effect, too.
            guard let self, session == sessionID, !closed else { return }
            guard bindingIsCurrent else { refreshBinding(); return }
            do {
                if let subject { try backend.validateForAsk(subject, tracking: selectionBoundary) }
                let (prepared, conversation, profile, history) = try await backend.prepare(
                    conversationID: conversationID, title: goal, attachSelection: attachSelection
                ) { id in
                    guard session == sessionID, bindingIsCurrent, !closed, conversationID == nil else { return }
                    conversationID = id
                }
                // A late preparation cannot reset a newer session or reopen a closed one.
                guard session == sessionID, !closed else {
                    if runner !== prepared { prepared.stop() }
                    return
                }
                guard bindingIsCurrent else {
                    prepared.stop()
                    invalidate()
                    return
                }
                if let rate, rate.conversation != conversation { prepared.stop(); invalidate(); return }
                if case .mapImage = step {
                    guard conversation == imageReview?.conversation else {
                        prepared.stop()
                        invalidate()
                        return
                    }
                } else if step != nil, conversation != workflow?.origin.conversationID {
                    prepared.stop()
                    invalidate()
                    return
                }
                if let hikingGuide {
                    guard hike === hikingGuide, conversation == hikingGuide.origin.conversationID,
                          backend.capabilityScope.isFull else { prepared.stop(); invalidate(); return }
                    if let proof = hikingGuide.deliveryProof,
                       !currentPageDelivery(proof.pageID, revision: proof.revision, format: "pdf") {
                        prepared.stop()
                        throw AgentMapBrief.BriefError.changed
                    }
                }
                if continuingVisitor {
                    guard let chain = visitor, chain.phase == .working, backend.capabilityScope.isFull,
                          conversation == chain.origin.conversationID, backend.incarnation == chain.origin.incarnation,
                          backend.workflowHost?.engine.revision() == chain.revision,
                          chain.pageID.map({ backend.pageIsCurrent($0, revision: chain.revision) }) ?? true else {
                        prepared.stop()
                        if !stopping { visitor?.hold("The map or review changed during preparation. Review the brief again.") }
                        throw CancellationError()
                    }
                }
                if let subject {
                    do {
                        guard selectionBoundary?.isCurrent != false else {
                            throw EngineError.Failed(message: "Selection changed during preparation. Review it before you send.")
                        }
                        try backend.validateForAsk(subject, tracking: nil)
                    }
                    catch { prepared.stop(); throw error }
                }
                let width = try await prepareWidth?()
                guard session == sessionID, bindingIsCurrent, !closed, !stopping else {
                    prepared.stop()
                    throw CancellationError()
                }
                pendingWidthDraftID = width?.draftID
                conversationID = conversation; modelName = profile.name
                if let request = WorkflowData.Request(goal), let host = backend.workflowHost {
                    let scope = backend.capabilityScope
                    let documentID = boundDocumentID
                    let data = try await Task.detached {
                        try WorkflowData.inspect(request, engine: host.engine, documentID: documentID, scope: scope)
                    }.value
                    guard session == sessionID, !closed else {
                        if runner !== prepared { prepared.stop() }
                        return
                    }
                    guard bindingIsCurrent else { prepared.stop(); invalidate(); return }
                    if let sourceBrief, data.revision != sourceBrief.context.revision { throw AgentMapBrief.BriefError.changed }
                    pendingData = data
                }
                if runner !== prepared {
                    eventsTask?.cancel(); runner = prepared
                    let events = prepared.subscribe() // Subscribe before start: no first-stage gap.
                    eventsTask = Task { [weak self] in
                        for await event in events {
                            guard let self, session == self.sessionID else { return }
                            self.consume(event)
                        }
                    }
                }
                guard !stopping else { prepared.stop(); throw CancellationError() }
                if let recovery { _ = try await prepared.resume(interruptedRunID: recovery, profile: profile, explicitlyRequested: true) }
                else {
                    _ = try await prepared.start(goal: goal, profile: profile, history: history,
                                                 skillFocus: attachSelection ? backend.skillFocus : [], workflowStep: replay ?? step,
                                                 requestSelection: selectionBoundary, reviewedWidth: width?.scope)
                }
            } catch {
                guard session == sessionID else { return }
                busy = false
                if let draft {
                    if composer.isEmpty { composer = draft }
                    if !stopping && !(error is CancellationError) { failedDraft = draft }
                }
                rate?.stop(stopping || error is CancellationError
                    ? "Stopped before inspection. Ask for a fresh review to continue."
                    : "Could not start the inspection. Check the map and ask for a fresh review.")
                if step != nil {
                    workflow?.block("Could not start this step. Check the current map and model.")
                    workflowStep = nil
                }
                if continuingVisitor, visitor?.phase == .working {
                    visitor?.hold("Could not start this step. Check the map and model.")
                }
                if stopping || error is CancellationError {
                    stopping = false; stage = .cancelled; activity = "Stopped before inference"; unavailable = nil
                    append(.init(kind: .status, text: "Stopped before inference."))
                } else {
                    stage = .failed; activity = "Run could not start"; unavailable = Self.errorText(error)
                    append(.init(kind: .status, text: unavailable ?? "Run could not start"))
                }
            }
        }
    }

    /// Immediate, synchronous call to core cancellation. Do not cancel the event
    /// reader: actual already-issued callbacks must still update the evidence.
    func stop() {
        guard busy else { return }
        workflow?.requestStop()
        visitor?.hold("Stopped. Verify any outstanding file request in History before restarting.")
        stopping = true; stage = .cancelling; activity = "Stopping; waiting for actual in-flight results"
        if let formatTask { formatTask.cancel() }
        else { runner?.stop() }
        question = nil; approval = nil; nativeInput = nil
    }

    func steer() {
        guard canSteer, let runner else { return }
        let goal = composer.trimmingCharacters(in: .whitespacesAndNewlines)
        guard backend.widthPreparation(for: goal) == nil else {
            unavailable = "Stop this request first, then send the width preview so its scope can be checked."
            return
        }
        composer = ""
        visitor = nil
        hike = nil
        rateReview = nil
        pendingProposalRequest = goal; pendingProposalTargets = requestSubject?.targets
        originalDraft = goal
        append(.init(kind: .user, text: "Revise goal: \(goal)"))
        transitioning = true
        perform(transition: true) { try await runner.steer(goal: goal) }
    }
    func answer(_ text: String? = nil) {
        let answer = (text ?? composer).trimmingCharacters(in: .whitespacesAndNewlines)
        guard !answer.isEmpty, !CatalogFirmsReport.containsKeyPath(answer),
              let current = question, current.pageDestination == nil || answer == "Cancel",
              stage == .waitingForInput, !stopping, let runner else { return }
        if visitor?.step == .credits, answer == "Keep page unchanged" {
            visitor?.hold("The credits were declined. Check attribution before exporting.")
        }
        composer = ""; question = nil; append(.init(kind: .user, text: answer))
        perform { try await runner.answer(answer) }
    }
    func acceptPageDestination(_ url: URL?, for request: PageDestination) {
        guard question?.pageDestination == request, stage == .waitingForInput, !stopping,
              currentRunID == request.runID, let runner else { return }
        guard let url else { answer("Cancel"); return }
        guard currentPageDelivery(request.pageID, revision: request.revision, format: request.format) else {
            unavailable = "The selected page changed. Request a new export."
            answer("Cancel")
            return
        }
        composer = ""
        question = nil
        append(.init(kind: .user, text: "Selected \(request.format.uppercased()) destination"))
        perform { try await runner.selectPageDestination(url, for: request) }
    }

    enum RequestDecision { case allow, deny, keepProtected }

    /// Never apply a retained button's decision to the next outstanding
    /// request, even when that request names exactly the same operation.
    func respond(to displayed: AgentToolCompletion, decision: RequestDecision) {
        guard bindingIsCurrent, approval == displayed, currentRunID == displayed.key.runID,
              case .needsApproval = displayed.outcome, !stopping, stage == .waitingForApproval else { return }
        switch decision {
        case .allow: allow()
        case .deny: deny()
        case .keepProtected: keepProtected()
        }
    }

    func allow() {
        guard bindingIsCurrent, !stopping, stage == .waitingForApproval, let approval, case .needsApproval(let id, _, _) = approval.outcome, let runner else { return }
        guard selectionBoundary?.isCurrent != false, targetWarning == nil else {
            stop()
            return
        }
        if approval.operationID == "export.page.run" {
            guard let revision = approval.expectedRevision, let id = approval.arguments["page_id"]?.stringValue,
                  currentPageDelivery(id, revision: revision, format: approval.arguments["format"]?.stringValue) else {
                self.approval = nil
                perform { try await runner.denyApproval(message: "The page changed. Review it again before exporting.") }
                return
            }
        }
        if visitor != nil, approval.operationID == "export.page.run",
           approval.key.runID != currentRunID || visitor?.accept(approval) != true {
            visitor?.hold("This approval no longer matches the reviewed page.")
            self.approval = nil
            perform { try await runner.denyApproval(message: "Review the current page again.") }
            return
        }
        if case .mapImage(let revision, _, _) = workflowStep {
            guard currentRunID == approval.key.runID, approval.expectedRevision == revision,
                  workflowStep?.admits(approval.operationID, arguments: approval.arguments.jsonText, revision: revision) == true else { return }
            approvedExport = approval.key
        }
        if case .png(_, let path) = workflowStep {
            guard approval.key.runID == workflow?.runID, approval.operationID == "export.raster.run",
                  approval.arguments["path"] == .string(path) else { return }
            approvedExport = approval.key
        }
        self.approval = nil
        perform { try await runner.approve(approvalID: id) }
    }
    func deny() {
        guard !stopping, stage == .waitingForApproval, approval != nil, let runner else { return }
        workflow?.block("Permission was declined. No dependent step will run.")
        approval = nil
        perform { try await runner.denyApproval() }
    }
    static let keptProtectedMessage = "Kept protected; the assistant did not change the layer."
    /// Keep Protected (#508): decline the staged call; nothing runs and the protection stays.
    func keepProtected() {
        guard !stopping, stage == .waitingForApproval, protectionQuestion != nil, let runner else { return }
        workflow?.block("Permission was declined. No dependent step will run.")
        approval = nil
        perform { try await runner.denyApproval(message: Self.keptProtectedMessage) }
    }
    /// Escape: hide the floating card only. Nothing is denied or allowed.
    func hidePermissionQuestion() { isPermissionQuestionVisible = false }
    func showPermissionQuestion() { isPermissionQuestionVisible = true }
    /// The question's text, naming the protected layers (their ids when a name is unknown).
    static func protectionQuestionText(layerNames: [String]) -> String {
        let quoted = layerNames.map { "“\($0)”" }
        switch quoted.count {
        case 0: return "This request would change a layer protected from the assistant. Allow it once?"
        case 1: return "\(quoted[0]) is protected from the assistant. Allow this request to change it once?"
        default:
            let list = quoted.dropLast().joined(separator: ", ") + " and " + (quoted.last ?? "")
            return "\(list) are protected from the assistant. Allow this request to change them once?"
        }
    }
    func continueNative() {
        guard canContinueNative, let pending = nativeInput, let runner else { return }
        do {
            guard let handler = try backend.nativeHandler(pending) else { return }
            nativeInput = nil; question = nil
            perform { try await runner.resumeHostInputAsync(handler: handler) }
        } catch { unavailable = Self.errorText(error) }
    }
    private func perform(transition: Bool = false, _ work: @escaping @MainActor () async throws -> Void) {
        let session = sessionID
        actionTask = Task { [weak self] in
            do {
                try await work()
                if transition, let self, session == self.sessionID { self.transitioning = false }
            } catch {
                guard let self, session == self.sessionID else { return }
                if transition {
                    self.transitioning = false; self.busy = false
                    self.stage = self.stopping || error is CancellationError ? .cancelled : .failed
                    self.stopping = false; self.activity = Self.stageText(self.stage)
                }
                self.unavailable = error is CancellationError ? nil : Self.errorText(error)
            }
        }
    }

    /// Called on close/replacement, even when the replacement preserves the UUID.
    /// Stop remains core-owned; this prevents stale UI callbacks adopting a new map.
    func invalidate(closing: Bool = false) {
        let hadConversation = busy || conversationID != nil || !rows.isEmpty
        closeBrief()
        clearWorkflow()
        hike = nil
        runner?.stop(); detachRunner(); sessionID = UUID(); closed = closing
        historyGeneration = UUID()
        loadingHistory = false
        busy = false; stopping = false; transitioning = false; currentRunID = nil; question = nil; approval = nil; nativeInput = nil
        effects = AgentTerminalEffects(); conversationID = nil; conversations = []; rows = []; recoveryRuns = []; stage = .idle
        selectionBoundary?.invalidate(); selectionBoundary = nil; originalDraft = nil; failedDraft = nil
        requestSubject = nil; targetWarning = nil
        pendingProposalRequest = ""; pendingProposalTargets = nil; pendingWidthDraftID = nil
        proposalRequests.removeAll(); proposalRequestOrder.removeAll()
        streamingRowID = nil; endedRunIDs.removeAll()
        runReadyForCorrections = false
        selectedCapabilityScopeName = nil; retainedConstraints = false
        modelName = "Local assistant"; unavailable = nil
        activity = closing ? "Map closed" : hadConversation ? "Map changed. Start a new request." : "Idle"
        boundDocumentID = backend.documentID; boundIncarnation = backend.incarnation
        if !closing { reload() }
    }
    func refreshBinding() {
        guard !closed else { return }
        if !bindingIsCurrent { invalidate() }
    }
    private func detachRunner() { eventsTask?.cancel(); eventsTask = nil; runner = nil }

    func consume(_ event: AgentRunEvent) {
        guard !closed else { return }
        guard backend.documentID == boundDocumentID, backend.incarnation == boundIncarnation else { invalidate(); return }
        guard event.documentID == boundDocumentID else { return }
        if endedRunIDs.contains(event.runID) {
            // Real late effects can still supply evidence. A queued answer or a
            // repeated terminal event must not revive or duplicate the old turn.
            switch event.value {
            case .verified, .job: break
            default: return
            }
        }
        if case .stage(.preparing) = event.value, currentRunID != event.runID {
            currentRunID = event.runID; streamingRowID = nil; runReadyForCorrections = false
            workflow?.bind(run: event.runID)
            proposalRequests[event.runID] = (pendingProposalRequest, pendingProposalTargets, pendingWidthDraftID)
            proposalRequestOrder.append(event.runID)
            if proposalRequestOrder.count > 64 { proposalRequests.removeValue(forKey: proposalRequestOrder.removeFirst()) }
        }
        if currentRunID == nil { currentRunID = event.runID }
        guard currentRunID == event.runID else { return }
        switch event.value {
        case .stage(let value):
            if !stopping { stage = value; activity = Self.stageText(value) }
            if [.planning, .inspecting, .preparing, .committing, .observing, .waitingForInput, .waitingForApproval, .cancelling].contains(value) { busy = true }
        case .loading(let value): if !stopping { activity = Self.loadingText(value) }
        case .model(let identity):
            modelName = identity.reference.kind == .system ? "Apple's on-device model" : identity.reference.repo
        case .capabilityScopeSelected(let name, let retained):
            // The actual runner binding selected this scope. It is presentation
            // evidence only; UI state never grants or filters invocation rights.
            selectedCapabilityScopeName = Self.bounded(name)
            retainedConstraints = retained
        case .generationStarted:
            streamingRowID = nil
            if !stopping { activity = "Generating locally" }
        case .generation(let value):
            if !stopping { activity = Self.generationText(value) }
            if case .waitingForFirstOutput = value { streamingRowID = nil }
        case .modelText(let text):
            guard !stopping else { return }
            if let streamingRowID, let index = rows.firstIndex(where: { $0.id == streamingRowID }) {
                rows[index].text = Self.bounded(text)
            } else {
                let row = AgentChatRow(kind: .generated, text: text, runID: event.runID)
                streamingRowID = row.id; append(row)
            }
        case .proposed(_, let name, _): append(.init(kind: .proposed, text: name, runID: event.runID))
        case .correlated, .generationMeasured: break
        case .skillRead(let receipt):
            guard !stopping, receipt.observedByModel, receipt.delivery.status == .complete,
                  receipt.key.runID == event.runID, AgentSkillRow.valid(receipt.identity) else { break }
            append(.init(kind: .skill, text: "\(receipt.identity.id) v\(receipt.identity.version) · \(receipt.identity.sha256)",
                         runID: event.runID, operationKey: receipt.key.description, skillID: receipt.identity.id))
        case .verified(let completion):
            if completion.operationID.hasPrefix("agent.proposal.begin") { checkReply(event.runID) }
            // A stage published before Stop remains a pending proposal. The
            // document adapter accepts only an actual Success/Previewing receipt
            // for its exact incarnation; Stop never implicitly discards it.
            if let result = CatalogPlanProposal.decode(completion),
               !trustedCatalog(result.proposal, runID: event.runID, revision: result.revision) {
                unavailable = "The suggested request or area differs from yours. Check the map and ask for data again."
                break
            }
            if let source = proposalRequests[event.runID], !source.human.isEmpty {
                backend.proposalStaged(completion, humanRequest: source.human, runID: event.runID,
                                       requiredTargets: source.targets, widthDraftID: source.widthDraftID)
            } else { backend.proposalStaged(completion) }
            if targetWarning?.run == event.runID { backend.blockConflictingReply(run: event.runID) }
            append(.init(kind: .verified, text: Self.outcomeText(completion), runID: event.runID, operationKey: completion.key.description,
                         thematicKey: AgentThematicKey(operation: completion.operationID, outcome: completion.outcome)))
            if !stopping, case .needsInput = completion.outcome, backend.hasNativeRequest(completion) { nativeInput = completion }
        case .job(let job):
            if workflow?.runID == event.runID { workflow?.observeExport(job) }
            if endedRunIDs.contains(event.runID) {
                guard let result = effects.receive(job, run: event.runID) else { return }
                append(.init(kind: .verified, text: result, runID: event.runID, operationKey: job.idempotencyKey))
                if stage == .cancelled && !hasInFlightEffect { stopReceipt = effects.receipt }
                return
            }
            activity = "\(job.label): \(job.state)"
            if let progress = job.progress { activity += " · \(progress.stage): \(progress.done)\(progress.total.map { " of \($0)" } ?? "")" }
        case .compacted: append(.init(kind: .status, text: "Earlier context summarized; recorded changes remain in history.", runID: event.runID))
        case .question(let pending):
            if !stopping, nativeInput == nil {
                if hike != nil, let request = pending.pageDestination,
                   !currentPageDelivery(request.pageID, revision: request.revision, format: request.format) {
                    stop()
                    return
                }
                questionGeneration = UUID()
                question = pending
            }
        case .approval(let completion):
            workflow?.trackExport(completion)
            if !stopping {
                approval = completion
                if case .needsApproval(let id, _, _) = completion.outcome {
                    approvalDetails = backend.approvalDetails(approvalID: id)
                } else { approvalDetails = nil }
                isPermissionQuestionVisible = true
            }
        case .limits:
            // The runner publishes limits after its actual Context is installed.
            // A cached runner from an older turn cannot revise backend preflight.
            if !stopping { runReadyForCorrections = true }
        case .ended(let summary):
            spatialReview = !stopping && !transitioning && spatialSelection && fullCapabilityScope
                ? SpatialReview(summary: summary, run: event.runID) : nil
            joinReview = !stopping && !transitioning && joinIncludesSelection && fullCapabilityScope && !retainedConstraints
                ? AttributeJoin(summary: summary, run: event.runID) : nil
            thematicReview = !stopping && !transitioning && joinIncludesSelection && fullCapabilityScope && !retainedConstraints
                ? ThematicGoal(summary: summary, run: event.runID) : nil
            mapDescription = !stopping && !transitioning && fullCapabilityScope && summary.stage == .completed
                && summary.mapDescription?.id == event.runID && summary.mapDescription?.revision == summary.finalRevision
                ? summary.mapDescription : nil
            pageResult = AgentPageResult(summary, runID: event.runID, incarnation: boundIncarnation)
            if visitor != nil {
                if stopping { visitor?.hold("Stopped. Check History before restarting.") }
                else { visitor?.finish(summary, run: event.runID, result: pageResult) }
            } else { finishWorkflowRun(summary, runID: event.runID) }
            endedRunIDs.append(event.runID)
            if endedRunIDs.count > Self.rowLimit { endedRunIDs.removeFirst() }
            if summary.stage == .completed, !stopping, let text = summary.finishSummary,
               !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                append(.init(kind: .generated, text: text, runID: event.runID))
            }
            checkReply(event.runID)
            if summary.stage == .failed || summary.stage == .interrupted,
               !transitioning, let originalDraft {
                failedDraft = originalDraft
                if composer.isEmpty { composer = originalDraft }
            }
            runReadyForCorrections = false
            stage = summary.stage; activity = transitioning ? "Finishing the previous run for the revised goal" : Self.stageText(summary.stage)
            busy = transitioning; if !transitioning { stopping = false }
            effects = AgentTerminalEffects(summary)
            question = nil; approval = nil; nativeInput = nil
            stopReceipt = stage == .cancelled && !hasInFlightEffect ? summary.message : nil
            append(.init(kind: .status, text: summary.message + (pendingResult.map { " " + $0 } ?? ""), runID: event.runID))
            refreshConversationList()
        }
    }

    func canReviewSpatial(_ review: SpatialReview) -> Bool {
        !closed && !busy && !loadingHistory && !hasInFlightEffect && !transitioning &&
            fullCapabilityScope && backend.capabilityScope.isFull && backend.incarnation == boundIncarnation &&
            backend.documentID == boundDocumentID && review.id == currentRunID && spatialReview == review
    }

    func canReviewDescription(_ draft: MapDescriptionDraft) -> Bool {
        !closed && !busy && !loadingHistory && !hasInFlightEffect &&
            fullCapabilityScope && backend.capabilityScope.isFull && backend.incarnation == boundIncarnation &&
            backend.documentID == boundDocumentID && draft.id == currentRunID && mapDescription == draft
    }

    func canReviewMeasure(_ review: ThematicGoal) -> Bool {
        !closed && !busy && !loadingHistory && !hasInFlightEffect && !retainedConstraints &&
            fullCapabilityScope && backend.capabilityScope.isFull && backend.incarnation == boundIncarnation &&
            backend.documentID == boundDocumentID && review.id == currentRunID && thematicReview == review
    }

    func canReviewJoin(_ review: AttributeJoin) -> Bool {
        !closed && !busy && !loadingHistory && !hasInFlightEffect && !retainedConstraints &&
            fullCapabilityScope && backend.capabilityScope.isFull && backend.incarnation == boundIncarnation &&
            backend.documentID == boundDocumentID && review.id == currentRunID && joinReview == review
    }

    private func refreshConversationList() {
        let session = sessionID
        let request = historyGeneration
        Task { [weak self] in
            guard let self else { return }
            guard let history = try? await backend.history(conversationID: conversationID), session == sessionID,
                  request == historyGeneration, !closed else { return }
            conversations = history.conversations
            recoveryRuns = history.runs.filter { $0.state == .interrupted }
        }
    }

    private func append(_ row: AgentChatRow) {
        var row = row; row.text = Self.bounded(row.text); rows.append(row)
        if rows.count > Self.rowLimit { rows.removeFirst(rows.count - Self.rowLimit) }
    }
    static func bounded(_ text: String) -> String { text.count <= textLimit ? text : String(text.prefix(textLimit)) + "\n… See Conversation History for the recorded text." }
    /// Reopened history. A run's `goal.set` stands in for its prompt only when no
    /// `user.prompt` was recorded (runs stopped during preparation before #540);
    /// conversation-level goals (steer, setGoal) are never shown as prompts.
    static func historyRows(_ events: [ConversationEvent]) -> [AgentChatRow] {
        // A host step owns its own history row. Even if preparation stopped
        // before that row was saved, its restricted goal was never user text.
        let prompted = Set(events.filter {
            $0.kind == .userPrompt || $0.kind == .workflowStep || ($0.kind == .runStarted && $0.text != nil)
        }.compactMap(\.runID))
        return Array(events.lazy.filter { event in
            guard event.kind == .goalSet else { return true }
            guard let run = event.runID else { return false }
            return !prompted.contains(run)
        }.compactMap(historyRow).suffix(rowLimit))
    }
    /// The recorded terminal state of a `run.ended` event, as Chat labels it.
    static func terminalLabel(_ event: ConversationEvent) -> String? {
        guard let payload = event.payload, !payload.truncated,
              let detail = try? JSONDecoder().decode([String: String].self, from: Data(payload.json.utf8)),
              let state = detail["state"].flatMap(RunState.init(rawValue:)) else { return nil }
        switch state {
        case .cancelled: return "Stopped"
        case .failed: return "Failed"
        case .interrupted: return "Interrupted"
        case .completed, .running: return nil
        }
    }
    static func historyRow(_ event: ConversationEvent) -> AgentChatRow? {
        switch event.kind {
        case .workflowStep:
            return .init(kind: .status, text: bounded(event.text ?? "Workflow step"), runID: event.runID)
        case .briefCorrection:
            return .init(kind: .user, text: bounded(event.text ?? "Updated map brief"))
        case .userPrompt, .questionAnswered:
            return .init(kind: .user, text: bounded(event.text ?? ""), runID: event.runID)
        case .goalSet:
            guard let text = event.text, !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { return nil }
            return .init(kind: .user, text: bounded(text), runID: event.runID)
        case .agentResponse, .agentRationale:
            guard let text = event.text, !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { return nil }
            return .init(kind: .generated, text: bounded(text), runID: event.runID)
        case .toolResult:
            if let row = AgentSkillRow.history(event) { return row }
            guard let payload = event.payload, let operation = event.capabilityID else { return nil }
            let details: String
            var thematicKey: AgentThematicKey?
            if payload.truncated { details = "Recorded result details were truncated; inspect History and the map. No outcome is inferred from partial JSON." }
            else if let outcome = try? JSONDecoder().decode(Outcome.self, from: Data(payload.json.utf8)) {
                details = outcome.tag
                if let run = event.runID, event.operationKey?.runID == run {
                    thematicKey = AgentThematicKey(operation: operation, outcome: outcome)
                }
            }
            else { details = "The recorded result format cannot be read by this runtime; inspect History and the map." }
            return .init(kind: .verified, text: bounded(operation + ": " + details), runID: event.runID,
                         operationKey: event.operationKey?.description, thematicKey: thematicKey)
        case .runInterrupted, .effectUnknown:
            return .init(kind: .status, text: "Interrupted work requires inspection before an explicit resume.", runID: event.runID)
        case .runEnded:
            let text = (event.text ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
            guard let label = terminalLabel(event) else {
                guard !text.isEmpty else { return nil }
                return .init(kind: .status, text: bounded(text), runID: event.runID)
            }
            let shown = text.isEmpty ? label : text.lowercased().hasPrefix(label.lowercased()) ? text : label + ": " + text
            return .init(kind: .status, text: bounded(shown), runID: event.runID)
        default: return nil
        }
    }
    static func outcomeText(_ completion: AgentToolCompletion) -> String {
        let prefix = completion.operationID + ": "
        let details = switch completion.outcome {
        case .success(let revision, _, let summary): "\(summary.isEmpty ? "Succeeded" : summary) (revision \(revision))"
        case .unchanged: "No change"
        case .validationError(let problems): problems.map { "\($0.path): \($0.message)" }.joined(separator: "; ")
        case .staleRevision(let expected, let actual): "Map changed (expected revision \(expected), current \(actual)); inspect before retrying"
        case .denied(let reason, _, let diagnostic): diagnostic ?? denialText(reason)
        case .needsInput(_, let question): question
        case .needsApproval(_, let effect, let scope): "Approval needed: \(effect) · \(scope)"
        case .unavailable(let state, let owner, _):
            if state == "outside-interactive-preview" {
                if completion.operationID == "document.history.undo" || completion.operationID == "document.history.redo" {
                    "Model Undo and Redo are unavailable in this preview. Use the Edit menu for chronological undo."
                } else if completion.operationID == "document.package.save" {
                    "Agent Save is unavailable in this preview. Save this map with the File menu."
                } else {
                    "Unavailable in this interactive preview."
                }
            } else if state == "preview-active-constraints" {
                "This map has active constraints. The preview can inspect it but cannot edit it."
            } else if state == "preview-retained-constraints" {
                "This map has retained constraint records. The preview can inspect it but cannot edit it. Starting a new chat keeps that restriction."
            } else {
                "Unavailable: \(state)\(owner.map { " · \($0)" } ?? "")"
            }
        case .cancelled: "Cancelled"
        case .jobStarted(let id, let kind): "\(kind) job started: \(id)"
        case .jobProgress(_, let stage, let done, let total): "\(stage): \(done)\(total.map { " of \($0)" } ?? "")"
        case .failed(let message): "Failed: \(message)"
        }
        return prefix + details
    }
    static func denialText(_ reason: String) -> String {
        switch reason {
        case "prerequisite.unlocked": "The layer is locked. Unlock it in the layer inspector before editing it."
        case "prerequisite.vector_layer": "This edit needs a vector layer."
        case "prerequisite.raster_layer": "This operation needs a raster layer."
        case "prerequisite.database": "This map has no imported layer data."
        case "host.document_closed_or_replaced", "runner.document_changed": "The map was closed or replaced. Start a fresh run for the current map."
        case "policy.approval_unknown": "The approval no longer matches this request."
        default: "Refused: \(reason)"
        }
    }
    static func errorText(_ error: Error) -> String {
        if let provider = error as? ProviderError, case .contextExceeded = provider {
            return ProviderError.contextRecovery
        }
        if let refusal = error as? ResourceRefusal {
            return refusal.localizedDescription + " Open Models to inspect or explicitly change the selected local profile."
        }
        if let error = error as? AgentRunnerError {
            switch error {
            case .recoveryRequiresInspection: return "This run needs a fresh review and nothing was replayed. Inspect the map and Conversation History before continuing."
            case .wrongDocument: return "The map was replaced. Start a fresh run for the current map."
            case .busy: return "The previous run is still finishing. Wait for its actual result before starting another."
            default: return "The run cannot continue in its current state. Inspect its activity and try a fresh run."
            }
        }
        return error.localizedDescription
    }
    static func stageText(_ stage: AgentRunStage) -> String {
        switch stage {
        case .idle: "Idle"
        case .planning: "Planning"
        case .inspecting: "Inspecting the map"
        case .preparing: "Preparing tools"
        case .committing: "Applying an engine command"
        case .observing: "Checking actual results"
        case .waitingForInput: "Waiting for your answer"
        case .waitingForApproval: "Waiting for approval"
        case .cancelling: "Stopping"
        case .interrupted: "Interrupted"
        case .completed: "Finished"
        case .cancelled: "Stopped"
        case .failed: "Failed"
        }
    }
    static func loadingText(_ stage: LoadProgress.Stage) -> String {
        switch stage {
        case .resolvingAssets: "Checking local model files"
        case .loadingWeights: "Loading local model weights"
        case .compilingShaders: "Preparing local model shaders"
        case .ready: "Model ready"
        }
    }
    static func generationText(_ stage: GenerationStage) -> String {
        switch stage {
        case .waitingForFirstOutput: "Waiting for local model output; this provider may report stages without streaming text"
        case .streaming: "Generating text"
        case .callingTool(let name): "Calling \(name)"
        case .finishing: "Finishing generation"
        }
    }
}

// MARK: - Read-only map brief (#1093)

extension AgentChatModel {
    var supportsMapBrief: Bool { backend is any MapBriefProviding }

    func requestBrief() {
        guard canSend, let provider = backend as? any MapBriefProviding else { return }
        guard backend.documentID == boundDocumentID, backend.incarnation == boundIncarnation else { invalidate(); return }
        clearWorkflow()
        let goal = composer
        guard goal.count <= Self.textLimit else {
            unavailable = "Shorten your request to prepare a map brief."
            return
        }
        let session = sessionID
        let selection = includesSelection
        historyGeneration = UUID()
        runReadyForCorrections = false
        busy = true; stopping = false; unavailable = nil
        stage = .inspecting; activity = "Reading the map for your brief"
        composer = ""
        actionTask = Task { [weak self] in
            guard let self else { return }
            defer {
                if session == sessionID {
                    busy = false; stopping = false
                }
            }
            do {
                await briefWrite?.value
                guard session == sessionID, !closed else { return }
                guard !stopping else { throw CancellationError() }
                let (brief, store) = try await provider.prepareBrief(.init(humanRequest: goal),
                    conversationID: conversationID, attachSelection: selection)
                guard session == sessionID, !closed else { return }
                guard backend.incarnation == brief.incarnation, boundIncarnation == brief.incarnation,
                      backend.documentID == brief.context.documentId else { invalidate(); return }
                conversationID = brief.conversationID
                append(.init(kind: .user, text: goal))
                refreshConversationList()
                guard !stopping else { stage = .cancelled; activity = "Stopped before showing the brief"; return }
                hike = nil
                failedDraft = nil
                originalDraft = nil
                mapBrief = brief
                briefStore = store
                stage = .idle; activity = "Review map brief"
            } catch {
                guard session == sessionID else { return }
                if composer.isEmpty { composer = goal }
                stage = stopping ? .cancelled : .failed
                activity = stopping ? "Stopped reading the map" : "Could not prepare the brief"
                if !stopping { unavailable = Self.errorText(error) }
            }
        }
    }

    func refreshBrief(_ origin: MapWorkflowPlan.Origin) {
        guard canResume, bindingIsCurrent, displayedWorkflow == nil, let brief = mapBrief, brief.origin == origin,
              conversationID == origin.conversationID, let provider = backend as? any MapBriefProviding else { return }
        let session = sessionID
        let selection = includesSelection
        busy = true
        stopping = false
        unavailable = nil
        stage = .inspecting
        activity = "Checking map sources"
        actionTask = Task { [weak self] in
            guard let self else { return }
            defer {
                if session == sessionID {
                    busy = false
                    stopping = false
                }
            }
            do {
                let updated = try await provider.refreshBrief(brief, attachSelection: selection)
                guard !closed, sessionID == session else { return }
                guard !stopping, !Task.isCancelled else { throw CancellationError() }
                guard bindingIsCurrent, mapBrief?.origin == origin, conversationID == updated.conversationID,
                      updated.originalEventID == origin.originalEventID, updated.incarnation == boundIncarnation,
                      updated.context.documentId == boundDocumentID else { throw AgentMapBrief.BriefError.changed }
                mapBrief = updated
                stage = .idle
                activity = "Review map brief"
            } catch {
                guard !closed, session == sessionID else { return }
                stage = stopping ? .cancelled : .failed
                activity = stopping ? "Stopped checking the map" : "Could not refresh the brief"
                if !stopping { unavailable = Self.errorText(error) }
            }
        }
    }

    func closeBrief() {
        guard mapBrief != nil else { return }
        formatTask?.cancel(); formatTask = nil
        mapBrief = nil; briefStore = nil
        unavailable = nil
        activity = "Idle"
    }

    func suggestBriefFormat() {
        guard let provider = backend as? any MapBriefProviding, let brief = mapBrief,
              canResume, brief.request.planTarget == nil, brief.question == nil else { return }
        let session = sessionID
        busy = true; stopping = false; unavailable = nil
        stage = .planning; activity = "Asking the local model about file formats"
        formatTask = Task { [weak self] in
            guard let self else { return }
            defer {
                if session == sessionID {
                    busy = false; stopping = false; formatTask = nil
                    stage = .idle; activity = "Review map brief"
                }
            }
            do {
                let suggestion = try await provider.suggestFormat(for: brief)
                guard !Task.isCancelled, session == sessionID, mapBrief?.origin == brief.origin else { return }
                mapBrief?.suggestedFormat = suggestion
            } catch {
                guard !Task.isCancelled, session == sessionID, mapBrief?.origin == brief.origin else { return }
                unavailable = "No local suggestion available. Choose a format below or check Models."
            }
        }
    }

    func chooseBriefFormat(_ format: MapBriefRequest.Format) {
        guard var request = mapBrief?.request else { return }
        request.chooseFormat(format)
        updateBrief(request)
    }

    func changeBriefOrientation(_ orientation: String) {
        guard var request = mapBrief?.request, ["Portrait", "Landscape"].contains(orientation) else { return }
        request.orientation = orientation
        updateBrief(request)
    }

    func confirmMapForm(_ choice: MapForm.Choice, for source: MapForm.Source, document: MapDocument) {
        guard var brief = mapBrief, brief.request.asksAboutForm, includesSelection,
              bindingIsCurrent, backend.capabilityScope == brief.evidence.scope,
              brief.evidence.mapForm == .ready(source),
              brief.context.documentId == document.engine.documentId(),
              brief.context.revision == source.revision,
              document.state.selectedLayerIDs == [source.layerID],
              UInt64(clamping: document.state.revision) == source.revision,
              case .success(let recommendation) = source.review(choice, request: brief.request.original) else {
            unavailable = "Check the selected layer and measure again."
            return
        }
        brief.form = recommendation
        brief.manualSteps = []
        saveBrief(brief, correction: "Confirmed \(choice.measure?.rawValue ?? "measure") · \(recommendation.skillID) · layer \(source.layerID)")
    }

    func clearMapForm() {
        guard mapBrief?.form != nil else { return }
        mapBrief?.form = nil
    }

    func chooseBriefMeasure(_ measure: MapBriefRequest.Measure) {
        guard var request = mapBrief?.request, request.concernsPopulation else { return }
        request.measure = measure
        updateBrief(request)
    }

    func updateBrief(_ request: MapBriefRequest) {
        guard var brief = mapBrief, request.original == brief.request.original else { return }
        let old = brief.request
        let fields: [(String, String, String)] = [
            ("Purpose", old.purpose, request.purpose), ("Audience", old.audience, request.audience),
            ("Area", old.area, request.area), ("Medium", old.medium, request.medium),
            ("Orientation", old.orientation ?? "", request.orientation ?? ""),
            ("Measure", old.measure?.rawValue ?? "", request.measure?.rawValue ?? ""),
            ("Constraints", old.constraints, request.constraints)
        ]
        guard !fields.contains(where: { _, before, after in
            before != after && CatalogFirmsReport.containsKeyPath(after)
        }) else { return }
        let changes: [String] = fields.compactMap { field, before, after in
            before == after ? nil : "\(field) → \(after.isEmpty ? "unspecified" : after)"
        }
        guard !changes.isEmpty else { return }
        brief.request = request
        brief.form = nil
        brief.suggestedFormat = nil
        saveBrief(brief, correction: changes.joined(separator: "\n"))
    }

    func toggleManualStep(_ step: MapWorkflowPlan.Step) {
        guard var brief = mapBrief, step.mode != .reuse,
              brief.plan?.steps.contains(step) == true else { return }
        let manual = step.mode != .manual
        if manual { brief.manualSteps.insert(step.id) }
        else { brief.manualSteps.remove(step.id) }
        saveBrief(brief, correction: "\(manual ? "By hand" : "In the plan") → \(step.title)")
    }

    func toggleBriefPin(_ label: AgentMapBrief.Label) {
        guard var brief = mapBrief, brief.labels.contains(label) else { return }
        let pinned = brief.pins.contains(label)
        if pinned { brief.pins.removeAll { $0.id == label.id } }
        else { brief.pins.append(label) }
        // Store stable IDs only. A label's text may contain instructions.
        saveBrief(brief, correction: "\(pinned ? "Unpinned" : "Pinned") label \(label.featureID) on layer \(label.layerID)")
    }

    private func saveBrief(_ draft: AgentMapBrief, correction: String) {
        guard !closed, !busy, !loadingHistory, displayedWorkflow == nil, let store = briefStore,
              conversationID == draft.conversationID, backend.incarnation == draft.incarnation,
              backend.documentID == draft.context.documentId else { return }
        var brief = draft
        brief.corrections.append(correction)
        mapBrief = brief
        unavailable = nil
        let text = "Map brief · " + correction
        append(.init(kind: .user, text: text))
        let event = ConversationEvent(conversationID: draft.conversationID, kind: .briefCorrection,
                                      revision: draft.context.revision, text: text,
                                      payload: .bounded("{\"source_event_id\":\(draft.originalEventID)}", limit: 128))
        // Maintain order during rapid corrections without taking SQLite's
        // lock on MainActor. Reload waits for the accepted edits.
        let previous = briefWrite
        let session = sessionID
        briefWrite = Task { [weak self] in
            await previous?.value
            do { _ = try await Task.detached { try store.record(event) }.value }
            catch {
                guard let self, self.sessionID == session, self.conversationID == event.conversationID else { return }
                self.unavailable = "The brief changed here, but the correction could not be saved in history."
            }
        }
    }
}

// MARK: - Native workflow review and continuation

extension AgentChatModel {
    private func trustedCatalog(_ proposal: CatalogProposalValue, runID: UUID, revision: UInt64) -> Bool {
        guard let human = proposalRequests[runID]?.human,
              PhaseRouter.isCatalogDataRequest(.init(text: human)), proposal.text == human else { return false }
        if let data = pendingData {
            return data.revision == revision && revision == proposal.area.frozenAtRevision && data.covers(proposal.area)
        }
        return WorkflowData.Request(human) == nil
    }

    func canReviewTool(_ review: GuidedMapTool, document: MapDocument) -> Bool {
        canResume && !retainedConstraints && fullCapabilityScope && backend.capabilityScope.isFull &&
            backend.incarnation == boundIncarnation && backend.documentID == boundDocumentID &&
            review.id == currentRunID && toolReview == review && document.activeChat === self &&
            document.engine.revision() == review.revision && !document.isLocked
    }

    func canReviewImage(_ review: AgentImageReview) -> Bool {
        canResume && !retainedConstraints && fullCapabilityScope && backend.capabilityScope.isFull &&
            backend.incarnation == boundIncarnation && backend.documentID == boundDocumentID &&
            review.request.id == currentRunID && imageReview === review && conversationID == review.conversation
    }

    func startImage(_ review: AgentImageReview, operation: String, arguments: JSONValue) {
        guard canReviewImage(review), review.submitted, backend.capabilityScope.allows(operation) else { return }
        let step = WorkflowRunStep.mapImage(revision: review.request.revision, operation: operation, arguments: arguments)
        let goal = "Request \(operation) once with these exact arguments. Stop if denied. " + arguments.jsonText
        beginAction(goal: goal, recovery: nil, attachSelection: false, step: step)
    }

    func canReviewProjection(_ review: AgentProjectionReview) -> Bool {
        canResume && !retainedConstraints && fullCapabilityScope && backend.capabilityScope.isFull &&
            backend.incarnation == boundIncarnation && backend.documentID == boundDocumentID &&
            review.request.id == currentRunID && projectionReview === review
    }

    func canReviewImport(_ review: AgentImportReview) -> Bool {
        canResume && !retainedConstraints && fullCapabilityScope && backend.capabilityScope.isFull &&
            backend.incarnation == boundIncarnation && backend.documentID == boundDocumentID &&
            review.request.id == currentRunID && importReview === review
    }

    func startVisitor(_ plan: MapWorkflowPlan, document: MapDocument) {
        guard canResume, displayedWorkflow == nil, let brief = mapBrief, brief.plan == plan, backend.capabilityScope.isFull,
              let chain = VisitorPageReview(brief: brief, plan: plan) else { return }
        clearWorkflow()
        visitor = chain
        closeBrief()
        if !currentVisitor(chain.id, document) { visitor?.hold("The map changed. Request a fresh brief.") }
    }

    func closeVisitor(_ id: UUID) {
        if !busy, visitor?.id == id { visitor = nil }
    }

    private func currentVisitor(_ id: UUID, _ document: MapDocument) -> Bool {
        guard canResume, let chain = visitor, chain.id == id, backend.capabilityScope.isFull,
              backend.incarnation == chain.origin.incarnation, conversationID == chain.origin.conversationID,
              backend.documentID == chain.origin.documentID else { return false }
        let owner = document.engine.documentLifecycleControl()
        return !owner.isClosed() && UUID(uuidString: owner.incarnationId()) == chain.origin.incarnation &&
            document.engine.revision() == chain.revision && UInt64(clamping: document.state.revision) == chain.revision &&
            chain.layers.isSubset(of: Set(document.state.layers.map(\.id)))
    }

    func nextVisitor(_ id: UUID, document: MapDocument) {
        guard currentVisitor(id, document), let chain = visitor, chain.phase == .ready else { return }
        if let page = chain.pageID, let selected = document.state.activePageID, selected != page {
            visitor?.hold("Select the original page in Layout and check the brief again.")
            return
        }
        if chain.step == .pdf {
            guard let frame = chain.frameID, let page = chain.pageID,
                  (try? LayoutFrameOverrides.deliveryFrame(frame, pageID: page, engine: document.engine,
                                                          requiring: chain.layers, labels: Set(chain.pins.map(\.layerID)))) != nil else {
                visitor?.hold("Check the frame CRS, layer visibility and pinned names in Layout. Then review a new proof.")
                return
            }
        }
        visitor?.begin(project: chain.step == .proof ? try? document.engine.projectJson() : nil)
        beginAction(goal: chain.prompt, recovery: nil, attachSelection: false, continuingVisitor: true)
    }

    func recheckVisitorTitle(_ id: UUID, document: MapDocument) {
        guard canResume, let chain = visitor, chain.id == id, chain.step == .pdf,
              chain.phase == .ready || chain.phase == .inspect,
              backend.incarnation == chain.origin.incarnation, backend.capabilityScope.isFull,
              conversationID == chain.origin.conversationID, document.activeChat === self,
              let project = try? document.engine.projectJson() else { return }
        visitor?.recheckTitle(project, revision: document.engine.revision())
        nextVisitor(id, document: document)
    }

    func confirmVisitorProof(_ id: UUID, document: MapDocument) {
        if currentVisitor(id, document) { visitor?.inspect() }
    }

    func keepVisitorDesign(_ id: UUID, document: MapDocument) {
        if currentVisitor(id, document) { visitor?.keepDesign() }
    }

    private func clearWorkflow() {
        rateReview = nil
        visitor = nil
        // A brief has no runner of its own. Retire the previous run's
        // actions even when the document and selection haven't changed.
        spatialReview = nil
        joinReview = nil
        thematicReview = nil
        mapDescription = nil
        pageResult = nil
        classReview = nil
        contourReview?.discard()
        contourReview = nil
        toolReview = nil
        imageReview = nil
        projectionReview = nil
        importReview = nil
        areaQuestion = nil
        pendingData = nil
        sourceBrief = nil
        pausedWorkflow = nil
        workflow = nil
        workflowStep = nil
        approvedExport = nil
    }

    private func finishWorkflowRun(_ summary: AgentRunSummary, runID: UUID) {
        defer { workflowStep = nil; approvedExport = nil }
        if let step = workflowStep, case .mapImage = step {
            imageReview?.settle(summary, run: runID, approved: approvedExport, step: step)
            return
        }
        if stopping { rateReview?.stop("Inspection stopped. Check the saved map before asking for another review.") }
        if stopping, workflow?.phase == .exporting {
            for job in summary.jobs { workflow?.observeExport(job) }
            if workflow?.phase == .exporting {
                if approvedExport == nil { workflow?.cancel() }
                else if !summary.hasInFlightEffect { workflow?.unknownExport() }
            }
        }
        guard !stopping, let conversationID, let boundIncarnation else { return }
        if let step = workflowStep {
            workflow?.ended(summary, run: runID, step: step, approved: approvedExport)
        } else {
            if !transitioning, fullCapabilityScope, !retainedConstraints,
               proposalRequests[runID]?.human == summary.goal, let request = GuidedImport(summary: summary, run: runID) {
                importReview = AgentImportReview(request)
                if RateMapRequest.recognizes(summary.goal) {
                    rateReview = AgentRateReview(importing: request, conversation: conversationID)
                }
            }
            if !transitioning, fullCapabilityScope, !retainedConstraints,
               proposalRequests[runID]?.human == summary.goal, let request = ProjectionAdvice(summary: summary, run: runID) {
                projectionReview = AgentProjectionReview(request)
            }
            if !transitioning, fullCapabilityScope, !retainedConstraints,
               proposalRequests[runID]?.human == summary.goal, let request = GuidedMapTool(summary: summary, run: runID) {
                toolReview = request
                if request.kind == .classes { classReview = AgentClassReview(request) }
                if request.kind == .contours { contourReview = AgentContourReview(request) }
            }
            if !transitioning, fullCapabilityScope, !retainedConstraints,
               proposalRequests[runID]?.human == summary.goal, let request = GuidedMapExport(summary: summary, run: runID) {
                imageReview = AgentImageReview(request, conversation: conversationID)
            }
            if let rateReview {
                guard !transitioning, fullCapabilityScope, !retainedConstraints,
                      rateReview.accepts(summary, run: runID, chat: self) else {
                    joinReview = nil
                    thematicReview = nil
                    imageReview = nil
                    rateReview.stop("Could not verify this step against the saved map. Check the selected layer and request a new review.")
                    return
                }
                return
            }
            // Hiking uses the ordinary Catalog handoff. Its design proposal
            // already has a PDF guide and must not start a second PNG workflow.
            if hike != nil, summary.catalogPlan == nil { return }
            if summary.catalogPlan != nil {
                guard let result = summary.toolCompletions.compactMap({ CatalogPlanProposal.decode($0) }).last,
                      trustedCatalog(result.proposal, runID: runID, revision: result.revision) else { return }
            }
            workflow = MapWorkflowReview(summary: summary, runID: runID, documentID: boundDocumentID,
                                         incarnation: boundIncarnation, conversationID: conversationID, data: pendingData)
        }
    }

    func ownsWorkflow(_ id: UUID) -> Bool {
        guard !closed, let workflow, workflow.id == id else { return false }
        return workflow.origin.documentID == backend.documentID &&
            workflow.origin.incarnation == backend.incarnation &&
            workflow.origin.conversationID == conversationID
    }

    func dismissWorkflow(_ id: UUID) {
        guard !busy, let review = workflow ?? pausedWorkflow, review.id == id else { return }
        checkpoint(review, dismiss: true)
        clearWorkflow()
    }

    func workflowAdded(_ id: UUID, proposalID: String, plan: CatalogAcquisitionPlan, jobID: String,
                       document: MapDocument) {
        guard ownsWorkflow(id) else { return }
        workflow?.added(proposalID: proposalID, plan: plan, jobID: jobID)
        guard workflow?.acquisitionJobID == jobID else { return }
        document.catalogJobs.attach()
        // The job may have finished before Add returned, including a registry
        // replay. Read that exact record once after subscribing.
        if let actual = document.engine.jobRecord(jobId: jobID) {
            workflowJob(actual, document: document)
        }
    }

    func workflowJob(_ job: JobRecord, document: MapDocument) {
        guard let review = workflow, ownsWorkflow(review.id), review.phase == .adding,
              job.id == review.acquisitionJobID else { return }
        let engine = document.engine
        guard review.data != nil, job.state == .completed else { workflow?.acquired(job, engine: engine); return }
        Task { [weak self] in
            let checked = await Task.detached {
                var next = review
                next.acquired(job, engine: engine)
                return next
            }.value
            guard let self, workflow == review, ownsWorkflow(review.id) else { return }
            workflow = checked
        }
    }

    func workflowApplied(_ proposalID: String, run: UUID, revision: UInt64) {
        visitor?.apply(proposalID, run: run, revision: revision)
        guard let id = workflow?.id, ownsWorkflow(id) else { return }
        workflow?.applied(proposalID: proposalID, run: run, updatedRevision: revision)
    }

    func workflowDeclined(_ proposalID: String, run: UUID) {
        if visitor?.phase == .proposal(run, proposalID) { visitor?.hold("Design discarded. No dependent step will run.") }
        guard let review = workflow, ownsWorkflow(review.id), review.runID == run,
              (review.phase == .waitingForApply && review.designProposalID == proposalID) ||
              (review.phase == .suggested && review.catalogProposalID == proposalID) else { return }
        workflow?.block("The suggestion was discarded. No dependent step will run.")
    }

    private func ready(_ id: UUID, phase: MapWorkflowReview.Phase, document: MapDocument) -> Bool {
        guard canResume, ownsWorkflow(id), let review = workflow, review.phase == phase else { return false }
        let lifecycle = document.engine.documentLifecycleControl()
        guard !lifecycle.isClosed(), lifecycle.documentId() == review.origin.documentID,
              UUID(uuidString: lifecycle.incarnationId()) == review.origin.incarnation,
              document.engine.revision() == review.revision, !review.layers.isEmpty,
              Set(review.layers).isSubset(of: Set(document.engine.listLayers().map(\.id))) else {
            workflow?.block("The map changed. Review its current layers and request a fresh design.")
            return false
        }
        return true
    }

    func startBriefDesign(_ plan: MapWorkflowPlan, document: MapDocument) {
        guard canResume, displayedWorkflow == nil, let brief = mapBrief, brief.plan == plan, let review = MapWorkflowReview(plan: plan) else { return }
        workflow = review
        let purpose = String(brief.request.purpose.prefix(120))
        let context = AgentMapBrief.designPrompt("Purpose: \(purpose).", pins: brief.pins)
        designWorkflow(review.id, document: document, context: context)
    }

    func designWorkflow(_ id: UUID, document: MapDocument, context: String = "") {
        guard ready(id, phase: .dataReady, document: document), let review = workflow else { return }
        guard backend.capabilityScope.allows("agent.proposal.begin") else {
            workflow?.block("Design proposals require Full Agent. You can style the layer in the inspector.")
            return
        }
        let goal = "Make this map easier to read. Inspect and propose a design for exactly these layer IDs: " +
            review.layers.joined(separator: ", ") + ". \(context) Stage agent.proposal.begin for review. Do not apply."
        beginAction(goal: goal, recovery: nil, attachSelection: false, step: .design(revision: review.revision))
    }

    func reviewWorkflow(_ id: UUID, document: MapDocument) {
        guard ready(id, phase: .applied, document: document) else { return }
        workflow?.reviewed()
    }

    func exportWorkflow(_ id: UUID, document: MapDocument, destination: URL) {
        guard ready(id, phase: .reviewed, document: document), let review = workflow,
              destination.isFileURL, destination.pathExtension.lowercased() == "png" else { return }
        guard backend.capabilityScope.allows("export.raster.run") else {
            workflow?.block("Agent export requires Full Agent. Use File > Export Map to choose a destination by hand.")
            return
        }
        let path = destination.path
        let goal = "Request export.raster.run for the current view as a single PNG. Use width 1600, height 1200, " +
            "dpi 144, no world file. The path is this JSON string: " + JSONValue.string(path).jsonText
        beginAction(goal: goal, recovery: nil, attachSelection: false, step: .png(revision: review.revision, path: path))
    }
}

// MARK: - Local checkpoints and explicit continuation

extension AgentChatModel {
    private func checkpoint(_ review: MapWorkflowReview, dismiss: Bool = false) {
        guard let host = backend.workflowHost else { return }
        let previous = checkpointWrite
        let scope = backend.capabilityScope.name
        checkpointWrite = Task { [weak self] in
            await previous?.value
            do {
                try await Task.detached(priority: .utility) {
                    try host.save(review, scope: scope, dismiss: dismiss)
                }.value
            } catch {
                guard let self, workflow?.id == review.id else { return }
                unavailable = "This step could not be saved in local History. No automatic recovery is available."
            }
        }
    }

    func settleCheckpoint() async { await checkpointWrite?.value }

    func stopWorkflow(_ id: UUID, document: MapDocument) {
        guard ownsWorkflow(id), let review = workflow, !review.stopped else { return }
        if busy { stop(); return }
        workflow?.requestStop()
        if review.phase == .adding, let job = review.acquisitionJobID {
            _ = try? document.engine.cancelJob(jobId: job)
            if let record = document.engine.jobRecord(jobId: job) { workflowJob(record, document: document) }
        }
    }

    func changeWorkflowTitle(_ id: UUID, title: String) {
        guard ownsWorkflow(id), canResume else { return }
        guard !CatalogFirmsReport.containsKeyPath(title) else {
            unavailable = CatalogFirmsReport.keyHint
            return
        }
        if unavailable == CatalogFirmsReport.keyHint { unavailable = nil }
        workflow?.changeTitle(title.trimmingCharacters(in: .whitespacesAndNewlines))
    }

    func keepWorkflowDesign(_ id: UUID, document: MapDocument) {
        guard ready(id, phase: .currentDesign, document: document), !document.proposalModel.hasProposal else { return }
        workflow?.keepCurrentDesign()
    }

    /// A Continue checks existing facts only. It cannot launch a run,
    /// resurrect a proposal, press Add, issue a file write or grant access.
    func continueWorkflow(_ id: UUID, document: MapDocument) {
        guard canResume, let review = workflow ?? pausedWorkflow, review.id == id,
              review.origin.conversationID == conversationID, review.origin.documentID == backend.documentID,
              let incarnation = boundIncarnation, backend.incarnation == incarnation,
              let host = backend.workflowHost else { return }
        let session = sessionID
        busy = true; stopping = false; unavailable = nil
        activity = "Checking current layers and job results"
        actionTask = Task { [weak self] in
            guard let self else { return }
            defer { if sessionID == session { busy = false; stopping = false; activity = "Review workflow" } }
            await checkpointWrite?.value
            guard sessionID == session, !stopping else { return }
            do {
                try document.flushPendingDocumentEdits()
                let live = document.proposalModel.hasProposal &&
                    document.proposalModel.record?.operationID == review.designProposalID
                let next = try await Task.detached {
                    try host.check(review, incarnation: incarnation, hasLiveProposal: live)
                }.value
                guard session == sessionID, !stopping, backend.incarnation == incarnation,
                      (workflow ?? pausedWorkflow) == review else { return }
                if next.phase == .exported || next.phase == .blocked || next.phase == .cancelled {
                    pausedWorkflow = next
                    workflow = nil
                    checkpoint(next)
                    return
                }
                guard next.origin.incarnation == incarnation, next.revision == document.engine.revision(),
                      next.phase != .adding else {
                    unavailable = next.reason ?? "This step belongs to an earlier map. Inspect History and request a fresh plan."
                    return
                }
                pausedWorkflow = nil
                workflow = next
            } catch {
                if session == sessionID, !stopping {
                    unavailable = "This workflow or its source is no longer current. Check History and request a fresh plan."
                }
            }
        }
    }

    func historyDeleted(_ id: UUID?) {
        guard id == nil || id == conversationID else { return }
        invalidate()
    }
}
