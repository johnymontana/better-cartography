// Better Cartography — proprietary, see app/LICENSE.
import CartoAgent
import Foundation
import FoundationModels
import Testing

@MainActor
final class ChatPresentationBackend: AgentChatBackend {
    var documentID = UUID().uuidString.lowercased()
    var documentName = "Same map"
    var incarnation: UUID? = UUID()
    var onProposal: ((AgentToolCompletion) -> Void)?
    func proposalStaged(_ completion: AgentToolCompletion) { onProposal?(completion) }
    var nativePending = false
    var nativePreparationInFlight = false
    var holdHistory = false
    var heldHistory: [CheckedContinuation<AgentChatHistory, any Error>] = []
    var immediateHistory = AgentChatHistory()
    func history(conversationID: UUID?) async throws -> AgentChatHistory {
        if holdHistory { return try await withCheckedThrowingContinuation { heldHistory.append($0) } }
        return immediateHistory
    }
    var preparedAttachSelection: [Bool] = []
    var holdPrepare = false
    var heldPrepare: [CheckedContinuation<Void, Never>] = []
    var prepareCalls = 0
    var exceedsContext = false
    func prepare(conversationID: UUID?, title: String, attachSelection: Bool) async throws -> (AgentRunner, UUID, ModelProfile, Transcript?) {
        prepareCalls += 1
        preparedAttachSelection.append(attachSelection)
        if holdPrepare { await withCheckedContinuation { heldPrepare.append($0) } }
        if exceedsContext { throw ProviderError.contextExceeded }
        throw AgentRunnerError.noRun
    }
    func hasNativeRequest(_ completion: AgentToolCompletion) -> Bool { nativePending }
    func nativeHandler(_ completion: AgentToolCompletion) throws -> (@Sendable (NativeHostContinuation) async throws -> Outcome)? { nil }
    /// What the engine's staged record would say; `nil` like a lookup that found nothing.
    var approvalDetails: AgentApprovalDetails?
    func approvalDetails(approvalID: String) -> AgentApprovalDetails? { approvalDetails }
}

/// A real conversation store in a temporary root, so reopened history has the
/// production event and payload shape (#540).
@MainActor
struct ReopenedChatStore {
    let root = FileManager.default.temporaryDirectory.appending(path: "Reopen540-\(UUID())", directoryHint: .isDirectory)
    let backend = ChatPresentationBackend()
    let store: ConversationStore
    let conversation: UUID
    init() throws {
        let (store, _) = try ConversationService(rootDirectory: root).store(for: backend.documentID, parentDocumentID: nil,
            currentRevision: 0, jobs: NoJobOutcomes(), packagePath: nil)
        self.store = store
        conversation = try store.createConversation(title: "Reopened turns")
    }
    func beginRun(_ goal: String) throws -> UUID {
        try store.beginRun(conversationID: conversation,
            model: .init(reference: .init(kind: .system, repo: "apple.system.default"), runtime: "fixture"), goal: goal, baseRevision: 0)
    }
    func reopen() async -> AgentChatModel {
        backend.immediateHistory = AgentChatHistory(conversations: store.conversations(), selected: conversation,
            events: store.recentEvents(conversationID: conversation), runs: store.runs(conversationID: conversation))
        let model = AgentChatModel(backend: backend); model.reload()
        for _ in 0..<1_000 where model.loadingHistory { await Task.yield() }
        return model
    }
    func remove() { try? FileManager.default.removeItem(at: root) }
}

@MainActor
struct AgentChatModelTests {
    @Test func earlyStoppedTurnReappearsAsPromptAndStoppedAfterReload() async throws {
        let fixture = try ReopenedChatStore(); defer { fixture.remove() }
        let goal = "List the current layer names."
        // A store written before #540: the run was stopped during preparation and
        // has its goal.set but no user.prompt.
        let run = try fixture.beginRun(goal)
        try fixture.store.endRun(run, state: .cancelled, finalRevision: 0, transcript: nil,
            terminalStatus: "Stopped. The run ended before inference; no map or file changes were made.")
        let model = await fixture.reopen()
        #expect(model.rows.map(\.kind) == [.user, .status])
        #expect(model.rows.first?.text == goal)
        #expect(model.rows.last?.text.hasPrefix("Stopped") == true)
        #expect(model.rows.allSatisfy { $0.runID == run })
        #expect(model.stage == .idle && !model.busy && model.activity == "Idle")
        model.composer = "Another question"
        #expect(model.canSend)
        #expect(fixture.backend.prepareCalls == 0, "Reopening history must not start or resume a run")
        #expect(model.recoveryRuns.isEmpty)
    }

    @Test func failedTurnShowsFailedWithoutDuplicatingThePrompt() async throws {
        let fixture = try ReopenedChatStore(); defer { fixture.remove() }
        let goal = "Describe the rivers layer."
        let run = try fixture.beginRun(goal)
        _ = try fixture.store.record(ConversationEvent(conversationID: fixture.conversation, runID: run, kind: .userPrompt,
                                                       revision: 0, text: goal))
        let reason = "The run could not continue: malformed_syntax. No map or file changes were verified."
        try fixture.store.endRun(run, state: .failed, finalRevision: 0, transcript: nil, terminalStatus: reason)
        let model = await fixture.reopen()
        #expect(model.rows.map(\.kind) == [.user, .status])
        #expect(model.rows.filter { $0.kind == .user }.map(\.text) == [goal])
        #expect(model.rows.last?.text == "Failed: " + reason)
        #expect(fixture.backend.prepareCalls == 0 && !model.busy)
    }

    @Test func terminalStateWithoutTextStillShowsItsRecordedState() async throws {
        let fixture = try ReopenedChatStore(); defer { fixture.remove() }
        let stopped = try fixture.beginRun("Stopped long ago")
        try fixture.store.endRun(stopped, state: .cancelled, finalRevision: 0, transcript: nil)
        let failed = try fixture.beginRun("Failed long ago")
        try fixture.store.endRun(failed, state: .failed, finalRevision: 0, transcript: nil)
        let done = try fixture.beginRun("Completed long ago")
        try fixture.store.endRun(done, state: .completed, finalRevision: 0, transcript: nil)
        let model = await fixture.reopen()
        #expect(model.rows.filter { $0.kind == .status }.map(\.text) == ["Stopped", "Failed"])
        #expect(model.rows.filter { $0.kind == .user }.count == 3)
        #expect(AgentChatModel.historyRow(.init(conversationID: fixture.conversation, runID: UUID(), kind: .runEnded)) == nil,
                "A terminal row with neither text nor a recorded state cannot acquire invented text")
    }

    @Test func conversationLevelGoalSetIsNotAPromptRow() async throws {
        let fixture = try ReopenedChatStore(); defer { fixture.remove() }
        try fixture.store.setGoal(conversationID: fixture.conversation, text: "A revised goal")
        let run = try fixture.beginRun("A revised goal")
        _ = try fixture.store.record(ConversationEvent(conversationID: fixture.conversation, runID: run, kind: .userPrompt,
                                                       revision: 0, text: "A revised goal"))
        let model = await fixture.reopen()
        #expect(model.rows.map(\.kind) == [.user])
        #expect(model.rows.first?.runID == run)
    }

    /// #731: a host-ended staged proposal shows the engine's canonical status and no
    /// model-authored generated row.
    @Test func hostEndedStagedProposalShowsOnlyTheCanonicalStatus() async throws {
        let backend = ChatPresentationBackend(); let model = AgentChatModel(backend: backend); let run = UUID()
        let message = #"Proposal "Deeper blue lakes" is staged for review at base revision 9. Nothing has been applied; choose Apply or Discard in Assistant."#
        model.consume(.init(runID: run, documentID: backend.documentID, revision: 9,
            value: .ended(.init(goal: "Make the Lakes layer stand out", stage: .completed, toolCompletions: [],
                                message: message, finalRevision: 9))))
        #expect(model.rows.filter { $0.kind == .generated }.isEmpty)
        #expect(model.rows.filter { $0.kind == .status }.map(\.text) == [message])
    }

    @Test func completedTurnTextIsUnchanged() async throws {
        let fixture = try ReopenedChatStore(); defer { fixture.remove() }
        let run = try fixture.beginRun("Inspect")
        _ = try fixture.store.record(ConversationEvent(conversationID: fixture.conversation, runID: run, kind: .userPrompt,
                                                       revision: 0, text: "Inspect"))
        try fixture.store.endRun(run, state: .completed, finalRevision: 0, transcript: nil,
                                 finishSummary: "The map has one layer.", terminalStatus: "Recorded results retained.")
        let model = await fixture.reopen()
        #expect(model.rows.map(\.kind) == [.user, .generated, .status])
        #expect(model.rows.last?.text == "Recorded results retained.")
    }

    @Test func finishOnlyAnswerIsGeneratedInTheOriginalTurnAndReopenedHistoryOnce() async throws {
        let backend = ChatPresentationBackend(); let model = AgentChatModel(backend: backend); let run = UUID()
        let answer = "The selected layer is MLX Rivers. Its current stroke color is #1D4ED8, stroke width is 2 points, and opacity is 60 percent."
        let terminal = AgentRunEvent(runID: run, documentID: backend.documentID, revision: 27,
            value: .ended(.init(goal: "Inspect", stage: .completed, toolCompletions: [], message: "Recorded results retained.",
                                finalRevision: 27, completion: .done, finishSummary: answer)))
        model.consume(terminal); model.consume(terminal)
        #expect(model.rows.filter { $0.kind == .generated }.map(\.text) == [answer])
        #expect(model.rows.filter { $0.kind == .verified }.isEmpty)
        #expect(model.rows.filter { $0.kind == .status }.count == 1)
        model.consume(.init(runID: run, documentID: backend.documentID, revision: 27, value: .modelText("Late duplicate")))
        #expect(model.rows.filter { $0.kind == .generated }.map(\.text) == [answer])
        let conversation = UUID()
        backend.immediateHistory = .init(selected: conversation, events: [
            .init(conversationID: conversation, runID: run, kind: .agentResponse, text: answer),
            .init(conversationID: conversation, runID: run, kind: .runEnded, text: "Recorded results retained.")
        ])
        let reopened = AgentChatModel(backend: backend); reopened.reload()
        for _ in 0..<1_000 where reopened.loadingHistory { await Task.yield() }
        #expect(reopened.rows.map(\.kind) == [.generated, .status])
        #expect(reopened.rows.map(\.text) == [answer, "Recorded results retained."])
        #expect(AgentChatModel.historyRow(.init(conversationID: conversation, runID: UUID(), kind: .runEnded)) == nil,
                "Old terminal rows without host status cannot acquire invented completion text")
    }

    @Test func stoppedFailedAndForeignFinishCannotBecomeAVisibleSuccessfulAnswer() {
        for stage in [AgentRunStage.cancelled, .failed, .interrupted] {
            let backend = ChatPresentationBackend(); let model = AgentChatModel(backend: backend); let run = UUID()
            model.consume(.init(runID: run, documentID: backend.documentID, revision: 0,
                value: .ended(.init(goal: "Edit", stage: stage, toolCompletions: [], message: "Actual partial outcomes retained.",
                                    finalRevision: 0, completion: .done, finishSummary: "Done successfully."))))
            #expect(model.rows.map(\.kind) == [.status] && model.stage == stage)
        }
        let backend = ChatPresentationBackend(); let model = AgentChatModel(backend: backend); let run = UUID()
        model.consume(.init(runID: run, documentID: backend.documentID, revision: 0, value: .stage(.planning)))
        model.consume(.init(runID: run, documentID: backend.documentID, revision: 0, value: .modelText("Accepted partial prose")))
        model.stop()
        model.consume(.init(runID: run, documentID: backend.documentID, revision: 0, value: .modelText("Late after Stop")))
        model.consume(.init(runID: UUID(), documentID: UUID().uuidString, revision: 0,
            value: .ended(.init(goal: "Foreign", stage: .completed, toolCompletions: [], message: "Foreign status", finalRevision: 0,
                                completion: .done, finishSummary: "Foreign answer"))))
        #expect(model.rows.map(\.text) == ["Accepted partial prose"] && model.stopping)
        model.consume(.init(runID: run, documentID: backend.documentID, revision: 0,
            value: .ended(.init(goal: "Edit", stage: .cancelled, toolCompletions: [], message: "Stopped", finalRevision: 0,
                                completion: .done, finishSummary: "Done successfully."))))
        #expect(model.rows.filter { $0.kind == .generated }.map(\.text) == ["Accepted partial prose"])
    }

    @Test func legacyFirmsGoalCannotAppearInResumeOrStartPreparation() async throws {
        let backend = ChatPresentationBackend()
        let model = AgentChatModel(backend: backend)
        let root = FileManager.default.temporaryDirectory.appending(path: "FirmsResume-\(UUID())", directoryHint: .isDirectory)
        defer { try? FileManager.default.removeItem(at: root) }
        let service = ConversationService(rootDirectory: root)
        let (store, _) = try service.store(for: backend.documentID, parentDocumentID: nil,
                                          currentRevision: 0, jobs: NoJobOutcomes(), packagePath: nil)
        let conversation = try store.createConversation(title: "Legacy")
        let run = try store.beginRun(conversationID: conversation,
            model: .init(reference: .init(kind: .system, repo: "apple.system.default"), runtime: "fixture"),
            goal: "Show roads", baseRevision: 0)
        try store.endRun(run, state: .interrupted, finalRevision: nil, transcript: nil)
        let safe = try #require(store.runs(conversationID: conversation).first)
        #expect(AgentChatModel.recoveryGoal(for: safe) == "Show roads")
        var legacy = safe
        legacy.goal = "Show /api/area/csv/fixture-only/VIIRS_NOAA20_NRT/world/1"
        #expect(AgentChatModel.recoveryGoal(for: legacy) == nil)
        backend.immediateHistory = AgentChatHistory(selected: conversation, runs: [legacy])
        model.reload()
        for _ in 0..<1_000 where model.loadingHistory { await Task.yield() }
        model.composer = "Keep this draft"
        model.resume(safe)  // Same ID, stale caller. The saved record decides.
        await Task.yield()
        #expect(model.unavailable == CatalogFirmsReport.keyHint)
        #expect(!model.busy && model.rows.isEmpty && backend.prepareCalls == 0)
        #expect(model.composer == "Keep this draft")
        model.invalidate(closing: true)
    }

    @Test func heldHistorySelectionCannotResumeThePreviousConversation() async throws {
        let backend = ChatPresentationBackend(); let model = AgentChatModel(backend: backend)
        let root = FileManager.default.temporaryDirectory.appending(path: "Resume45-\(UUID())", directoryHint: .isDirectory)
        defer { try? FileManager.default.removeItem(at: root) }
        let service = ConversationService(rootDirectory: root)
        let (store, _) = try service.store(for: backend.documentID, parentDocumentID: nil,
                                          currentRevision: 0, jobs: NoJobOutcomes(), packagePath: nil)
        let conversation = try store.createConversation(title: "Previous conversation")
        let run = try store.beginRun(conversationID: conversation,
            model: .init(reference: .init(kind: .system, repo: "apple.system.default"), runtime: "fixture"), goal: "Previous goal", baseRevision: 0)
        try store.endRun(run, state: .interrupted, finalRevision: nil, transcript: nil)
        let interrupted = try #require(store.runs(conversationID: conversation).first)
        backend.immediateHistory = AgentChatHistory(selected: conversation, runs: [interrupted])
        model.reload()
        for _ in 0..<1_000 where model.loadingHistory { await Task.yield() }
        #expect(model.canResume && model.recoveryRuns.count == 1)
        backend.holdHistory = true
        model.reload(conversationID: UUID())
        for _ in 0..<1_000 where backend.heldHistory.isEmpty { await Task.yield() }
        let pending = try #require(backend.heldHistory.first)
        #expect(model.loadingHistory && !model.canResume)
        model.resume(interrupted)
        #expect(!model.busy && model.rows.isEmpty)
        pending.resume(returning: AgentChatHistory(selected: UUID()))
        for _ in 0..<1_000 where model.loadingHistory { await Task.yield() }
        #expect(model.recoveryRuns.isEmpty)
        model.invalidate(closing: true)
        #expect(!model.canResume)
    }
    @Test func queuedSendCannotPrepareAgainstTheNextMap() async {
        let backend = ChatPresentationBackend()
        let model = AgentChatModel(backend: backend)
        model.composer = "For the original only"
        model.send()
        #expect(model.busy)
        backend.documentID = UUID().uuidString
        backend.incarnation = UUID()
        model.refreshBinding()
        for _ in 0..<100 where model.loadingHistory { await Task.yield() }
        #expect(!model.loadingHistory && !model.busy && backend.prepareCalls == 0)
        #expect(model.conversationID == nil && model.rows.isEmpty)
    }

    @Test func forkClearsOldChoicesAndLateHistoryCannotReopenAClosedMap() async throws {
        let fixture = try ReopenedChatStore()
        defer { fixture.remove() }
        let model = await fixture.reopen()
        #expect(model.conversations.map(\.id) == [fixture.conversation])
        let backend = fixture.backend
        backend.holdHistory = true
        model.reload()
        for _ in 0..<1_000 where backend.heldHistory.isEmpty { await Task.yield() }
        let old = try #require(backend.heldHistory.first)
        backend.documentID = UUID().uuidString
        backend.incarnation = UUID()
        model.composer = "Keep the draft"
        model.refreshBinding()
        #expect(model.conversations.isEmpty && model.conversationID == nil && model.rows.isEmpty)
        for _ in 0..<1_000 where backend.heldHistory.count < 2 { await Task.yield() }
        let fresh = try #require(backend.heldHistory.dropFirst().first)
        old.resume(returning: backend.immediateHistory)
        fresh.resume(returning: AgentChatHistory())
        for _ in 0..<1_000 where model.loadingHistory { await Task.yield() }
        #expect(model.conversations.isEmpty && model.composer == "Keep the draft")
        model.invalidate(closing: true)
        backend.holdHistory = false
        backend.incarnation = UUID()
        model.refreshBinding()
        #expect(!model.loadingHistory && !model.canSend && model.activity == "Map closed")
    }

    @Test func lateHistoryReadCannotRetargetANewChat() async throws {
        let backend = ChatPresentationBackend(); backend.holdHistory = true
        let model = AgentChatModel(backend: backend); let previous = UUID()
        model.composer = "A fresh question"
        model.reload(conversationID: previous)
        #expect(model.loadingHistory && !model.canSend)
        for _ in 0..<1_000 where backend.heldHistory.isEmpty { await Task.yield() }
        let pending = try #require(backend.heldHistory.first)
        model.newConversation()
        #expect(!model.loadingHistory && model.canSend)
        pending.resume(returning: AgentChatHistory(selected: previous, events: [
            .init(conversationID: previous, kind: .userPrompt, text: "Old conversation")
        ]))
        for _ in 0..<100 { await Task.yield() }
        #expect(model.conversationID == nil && model.rows.isEmpty)
    }

    @Test func olderHistorySelectionCannotOverrideTheLatestSelection() async throws {
        let backend = ChatPresentationBackend(); backend.holdHistory = true
        let model = AgentChatModel(backend: backend); let older = UUID(); let newest = UUID()
        model.composer = "Send to the selected conversation"
        model.reload(conversationID: older)
        for _ in 0..<1_000 where backend.heldHistory.count < 1 { await Task.yield() }
        let first = try #require(backend.heldHistory.first)
        model.reload(conversationID: newest)
        #expect(!model.canSend, "A pending selection cannot send through the previous conversation")
        for _ in 0..<1_000 where backend.heldHistory.count < 2 { await Task.yield() }
        try #require(backend.heldHistory.count == 2)
        let second = try #require(backend.heldHistory.last)
        second.resume(returning: AgentChatHistory(selected: newest))
        for _ in 0..<1_000 where model.conversationID != newest { await Task.yield() }
        first.resume(returning: AgentChatHistory(selected: older, events: [
            .init(conversationID: older, kind: .userPrompt, text: "Late old selection")
        ]))
        for _ in 0..<100 { await Task.yield() }
        #expect(model.conversationID == newest && model.rows.isEmpty && model.canSend && !model.loadingHistory)
    }

    @Test func anActualNativeHistoryImportHoldsNewUIStarts() {
        let backend = ChatPresentationBackend(); let model = AgentChatModel(backend: backend)
        model.composer = "Inspect this map"
        #expect(model.canSend)
        backend.nativePreparationInFlight = true
        #expect(!model.canSend)
        model.send()
        #expect(!model.busy && model.rows.isEmpty)
        backend.nativePreparationInFlight = false
        #expect(model.canSend)
    }
    @Test func stopBeforePreparationReturnsShowsStoppedAndCannotBecomeAStartFailure() async {
        let backend = ChatPresentationBackend(); let model = AgentChatModel(backend: backend)
        model.composer = "Start a run"; model.send(); model.stop()
        #expect(model.stage == .cancelling)
        for _ in 0..<100 where model.busy { await Task.yield() }
        #expect(!model.busy && model.stage == .cancelled)
        #expect(model.unavailable == nil && model.activity == "Stopped before inference")
    }

    @Test func backendPreflightCannotReviseAnOlderRunnerOrStartThroughAnInvalidTransition() async {
        let backend = ChatPresentationBackend(); let model = AgentChatModel(backend: backend)
        model.composer = "Initial goal"; model.send()
        model.composer = "Revised goal before a bound run exists"
        #expect(!model.canSteer && model.canStop)
        model.steer()
        #expect(model.composer == "Revised goal before a bound run exists")
        model.stop()
        for _ in 0..<100 where model.busy { await Task.yield() }
        #expect(model.stage == .cancelled && !model.busy)
    }

    /// #508: a protected layer's approval is the focused question; Escape (hide)
    /// leaves it pending, and only a protection reason makes it that question.
    @Test func protectedLayerApprovalIsAFocusedQuestionThatEscapeHidesWithoutDenying() {
        let backend = ChatPresentationBackend(); let model = AgentChatModel(backend: backend); let run = UUID()
        func send(_ value: AgentRunEvent.Value) { model.consume(.init(runID: run, documentID: backend.documentID, revision: 3, value: value)) }
        backend.approvalDetails = .init(reasonCode: "policy.protected_layer", targets: ["layer-1"],
                                        summary: "layer.opacity.set on “Towns” (layer-1): protected from the assistant; …")
        let completion = AgentToolCompletion(key: .init(runID: run, index: 1), operationID: "layer.opacity.set",
            arguments: .object(["layer_id": .string("layer-1"), "opacity": .number(0.5)]), expectedRevision: 3,
            outcome: .needsApproval(approvalID: "a1", effect: "reversible_edit", scope: "layer.opacity.set"))
        send(.stage(.waitingForApproval)); send(.approval(completion))
        #expect(model.protectionQuestion == AgentProtectionQuestion(approvalID: "a1", operationID: "layer.opacity.set", layerIDs: ["layer-1"]))
        #expect(model.isPermissionQuestionVisible)
        #expect(model.protectionQuestionText(layers: [("layer-1", "Towns")])
                == "“Towns” is protected from the assistant. Allow this request to change it once?")
        model.hidePermissionQuestion()
        #expect(!model.isPermissionQuestionVisible)
        #expect(model.approval != nil && model.stage == .waitingForApproval && model.protectionQuestion != nil, "hiding is not denying")
        model.showPermissionQuestion()
        #expect(model.isPermissionQuestionVisible)
        // A new approval shows the card again even after it was hidden.
        model.hidePermissionQuestion(); send(.approval(completion))
        #expect(model.isPermissionQuestionVisible)
        send(.ended(.init(goal: "Fade", stage: .cancelled, toolCompletions: [], message: Self.kept, finalRevision: 3)))
        #expect(model.approval == nil && model.approvalDetails == nil && model.protectionQuestion == nil)

        // Another reason stays the generic approval.
        let other = UUID()
        backend.approvalDetails = .init(reasonCode: "policy.staged_destructive_edit", targets: ["layer-1"], summary: "")
        model.consume(.init(runID: other, documentID: backend.documentID, revision: 3, value: .stage(.preparing)))
        model.consume(.init(runID: other, documentID: backend.documentID, revision: 3, value: .stage(.waitingForApproval)))
        model.consume(.init(runID: other, documentID: backend.documentID, revision: 3, value: .approval(completion)))
        #expect(model.approval != nil && model.protectionQuestion == nil)
        #expect(model.protectionQuestionText(layers: [("layer-1", "Towns")]) == nil)
        // No engine record (stale or unreadable): the generic approval too.
        backend.approvalDetails = nil
        model.consume(.init(runID: other, documentID: backend.documentID, revision: 3, value: .approval(completion)))
        #expect(model.approval != nil && model.protectionQuestion == nil)

        #expect(AgentChatModel.protectionQuestionText(layerNames: ["Towns", "Rivers"])
                == "“Towns” and “Rivers” are protected from the assistant. Allow this request to change them once?")
        #expect(AgentChatModel.protectionQuestionText(layerNames: ["A", "B", "C"]).hasPrefix("“A”, “B” and “C” are protected"))
        #expect(AgentChatModel.keptProtectedMessage == Self.kept)
    }
    private static let kept = "Kept protected; the assistant did not change the layer."

    @Test func queuedProgressCannotVisuallyUndoStopOrRestoreAnOldApproval() {
        let backend = ChatPresentationBackend(); let model = AgentChatModel(backend: backend); let run = UUID()
        func send(_ value: AgentRunEvent.Value) { model.consume(.init(runID: run, documentID: backend.documentID, revision: 0, value: value)) }
        send(.stage(.planning)); model.stop()
        send(.stage(.preparing)); send(.loading(.loadingWeights)); send(.generationStarted); send(.generation(.streaming))
        let old = AgentToolCompletion(key: .init(runID: run, index: 1), operationID: "document.package.save", arguments: .object([:]), expectedRevision: 0,
                                      outcome: .needsApproval(approvalID: "expired", effect: "external", scope: "saved file"))
        send(.approval(old))
        #expect(model.stage == .cancelling && model.stopping && model.approval == nil)
        send(.ended(.init(goal: "Save", stage: .cancelled, toolCompletions: [], message: "Stopped", finalRevision: 0)))
        #expect(model.stage == .cancelled && !model.busy)
    }

    @Test func cumulativeStreamingAndSeparateTurnsNeverBecomeVerifiedEffects() {
        let backend = ChatPresentationBackend(); let model = AgentChatModel(backend: backend); let run = UUID()
        func send(_ value: AgentRunEvent.Value) { model.consume(.init(runID: run, documentID: backend.documentID, revision: 4, value: value)) }
        send(.stage(.planning)); send(.generation(.waitingForFirstOutput)); send(.modelText("I changed")); send(.modelText("I changed the map"))
        #expect(model.rows.count == 1 && model.rows[0].text == "I changed the map")
        #expect(model.rows.allSatisfy { $0.kind == .generated })
        send(.generation(.waitingForFirstOutput)); send(.modelText("A separate turn"))
        #expect(model.rows.count == 2 && model.rows[0].text == "I changed the map")
        let completion = AgentToolCompletion(key: .init(runID: run, index: 1), operationID: "layer.opacity.set", arguments: .object([:]), expectedRevision: 4,
                                            outcome: .staleRevision(expected: 4, actual: 5))
        send(.verified(completion))
        #expect(model.rows.last?.kind == .verified)
        #expect(model.rows.last?.operationKey == completion.key.description)
        #expect(model.rows.last?.text.contains("Map changed") == true)
    }

    @Test func actualGenerationStartedShowsProgressWithoutInventingAnEffect() {
        let backend = ChatPresentationBackend(); let model = AgentChatModel(backend: backend); let run = UUID()
        func send(_ value: AgentRunEvent.Value) { model.consume(.init(runID: run, documentID: backend.documentID, revision: 4, value: value)) }
        send(.stage(.planning)); send(.generationStarted)
        #expect(model.activity == "Generating locally" && model.rows.isEmpty)
        send(.modelText("First response")); send(.generationStarted); send(.modelText("Another response"))
        #expect(model.rows.map(\.text) == ["First response", "Another response"])
        #expect(model.rows.allSatisfy { $0.kind == .generated })
    }

    @Test func actualModelIdentityKeepsSystemAndInstalledProfilesRecognizable() {
        let backend = ChatPresentationBackend(); let model = AgentChatModel(backend: backend); let run = UUID()
        model.consume(.init(runID: run, documentID: backend.documentID, revision: 0,
                            value: .model(.init(reference: .init(kind: .system, repo: "apple.system.default"), runtime: "FoundationModels"))))
        #expect(model.modelName == "Apple's on-device model")
        model.consume(.init(runID: run, documentID: backend.documentID, revision: 0,
                            value: .model(.init(reference: .init(kind: .mlx, repo: "installed/pinned-model"), runtime: "MLX"))))
        #expect(model.modelName == "installed/pinned-model")
        #expect(model.rows.isEmpty, "An identity event is not a model answer or engine result")
    }

    @Test func actualSelectedScopeShowsInspectionOnlyWithoutInventingAResult() {
        let backend = ChatPresentationBackend(); let model = AgentChatModel(backend: backend); let run = UUID()
        model.consume(.init(runID: run, documentID: backend.documentID, revision: 4,
                            value: .capabilityScopeSelected(name: "Read-only Interactive Agent Preview", retainedConstraints: true)))
        #expect(model.retainedConstraints && model.capabilityScopeText.contains("inspection only"))
        #expect(model.selectedCapabilityScopeName == "Read-only Interactive Agent Preview")
        #expect(model.rows.isEmpty && !model.busy, "A scope event is neither a model answer nor an engine mutation")
        model.newConversation()
        #expect(model.selectedCapabilityScopeName == nil, "The next run must receive its own actual scope selection")
        let next = UUID()
        model.consume(.init(runID: next, documentID: backend.documentID, revision: 4, value: .stage(.preparing)))
        model.consume(.init(runID: next, documentID: backend.documentID, revision: 4,
                            value: .capabilityScopeSelected(name: "Interactive Agent Preview", retainedConstraints: false)))
        #expect(!model.retainedConstraints && model.selectedCapabilityScopeName == "Interactive Agent Preview")
        model.consume(.init(runID: next, documentID: backend.documentID, revision: 4,
                            value: .capabilityScopeSelected(name: AgentCapabilityScope.full.name, retainedConstraints: false)))
        #expect(model.capabilityScopeText.contains("Full beta"))
        #expect(model.capabilityScopeHelp.contains("reported as unavailable"))
        #expect(!model.capabilityScopeHelp.contains("unavailable in this preview"))
    }

    @Test func previewUnavailableAnswersExplainActualScopeWithoutDebugCodes() {
        let run = UUID()
        let excluded = AgentToolCompletion(key: .init(runID: run, index: 1), operationID: "document.history.undo",
                                           arguments: .object([:]), expectedRevision: 4,
                                           outcome: .unavailable(state: "outside-interactive-preview", owner: nil, milestone: "M3.1 Full Agent"))
        let scopeText = AgentChatModel.outcomeText(excluded)
        #expect(scopeText.contains("preview") && scopeText.contains("chronological undo"))
        #expect(!scopeText.contains("outside-interactive-preview"))
        let constrained = AgentToolCompletion(key: .init(runID: run, index: 2), operationID: "style.simple.set",
                                              arguments: .object([:]), expectedRevision: 4,
                                              outcome: .unavailable(state: "preview-active-constraints", owner: "#602", milestone: "M3.1 Full Agent"))
        let constraintText = AgentChatModel.outcomeText(constrained)
        #expect(constraintText.contains("active constraints") && constraintText.contains("cannot edit"))
        #expect(!constraintText.contains("preview-active-constraints") && !constraintText.contains("#602"))
        let retained = AgentToolCompletion(key: .init(runID: run, index: 3), operationID: "style.simple.set",
                                          arguments: .object([:]), expectedRevision: 4,
                                          outcome: .unavailable(state: "preview-retained-constraints", owner: "#554", milestone: "M3.1 Full Agent"))
        let retainedText = AgentChatModel.outcomeText(retained)
        #expect(retainedText.contains("retained constraint records") && retainedText.contains("new chat"))
        #expect(!retainedText.contains("preview-retained-constraints") && !retainedText.contains("#554"))
    }

    @Test func constraintRefusalDisplaysActionableDiagnosticWithoutApprovalAuthority() {
        let diagnostic = "Constraint c on layer l: region CRS is missing. Explicitly rebind or revoke before retrying."
        let completion = AgentToolCompletion(key: .init(runID: UUID(), index: 1), operationID: "label.override.set",
            arguments: .object([:]), expectedRevision: 4,
            outcome: .denied(reasonCode: "policy.constraint", scope: "label.override.set", diagnostic: diagnostic))
        #expect(AgentChatModel.outcomeText(completion).contains(diagnostic))
    }

    @Test func actualLockedAndReplacedRefusalsDescribeRecoveryWithoutChangingPolicy() {
        let run = UUID()
        let completion = AgentToolCompletion(key: .init(runID: run, index: 1), operationID: "style.simple.set",
                                             arguments: .object([:]), expectedRevision: 4,
                                             outcome: .denied(reasonCode: "prerequisite.unlocked", scope: "style.simple.set"))
        let text = AgentChatModel.outcomeText(completion)
        #expect(text.contains("layer is locked") && text.contains("layer inspector"))
        #expect(!text.contains("prerequisite.unlocked"))
        #expect(AgentChatModel.denialText("host.document_closed_or_replaced").contains("fresh run"))
    }
    @Test func duplicateNamesAndSameUUIDReplacementRejectStaleEventsAndRefreshHostPresentation() {
        let first = ChatPresentationBackend(); let second = ChatPresentationBackend()
        let model = AgentChatModel(backend: first); let run = UUID()
        model.consume(.init(runID: run, documentID: second.documentID, revision: 0, value: .modelText("Other map")))
        #expect(model.rows.isEmpty)
        model.consume(.init(runID: run, documentID: first.documentID, revision: 0, value: .modelText("Original map")))
        #expect(model.rows.count == 1)
        first.incarnation = UUID() // Successful reread preserves UUID but replaces model.
        model.consume(.init(runID: run, documentID: first.documentID, revision: 0, value: .modelText("Late old answer")))
        #expect(model.rows.isEmpty && model.stage == .idle)
        model.invalidate(closing: true)
        model.consume(.init(runID: UUID(), documentID: first.documentID, revision: 0, value: .modelText("After close")))
        #expect(model.rows.isEmpty && !model.canSend)
    }
    @Test func nativeRequestOffersOnlyActualPickerContinuationAndBoundsVisibleEvidence() {
        let backend = ChatPresentationBackend(); backend.nativePending = true
        let model = AgentChatModel(backend: backend); let run = UUID()
        let completion = AgentToolCompletion(key: .init(runID: run, index: 1), operationID: "host.file.pick_import", arguments: .object([:]), expectedRevision: 0,
                                            outcome: .needsInput(field: "files", question: "Choose files"))
        model.consume(.init(runID: run, documentID: backend.documentID, revision: 0, value: .verified(completion)))
        model.consume(.init(runID: run, documentID: backend.documentID, revision: 0, value: .question(.init(question: "Choose files", field: "files"))))
        #expect(model.nativeInput == completion && model.question == nil)
        for _ in 0..<250 { model.consume(.init(runID: run, documentID: backend.documentID, revision: 0, value: .proposed(callID: "call", toolName: "query", arguments: .object([:])))) }
        #expect(model.rows.count == AgentChatModel.rowLimit)
        model.consume(.init(runID: run, documentID: backend.documentID, revision: 0, value: .modelText(String(repeating: "é", count: AgentChatModel.textLimit + 100))))
        #expect(model.rows.last?.text.hasSuffix("See Conversation History for the recorded text.") == true)
    }
    @Test func truncatedHistoricalOutcomeIsNotMisreportedAsAnEngineFailure() throws {
        let event = ConversationEvent(conversationID: UUID(), kind: .toolResult, capabilityID: "data.query.read",
                                      payload: .bounded(#"{"outcome":"success","result":"large"}"#, limit: 8))
        let row = try #require(AgentChatModel.historyRow(event))
        #expect(row.kind == .verified && row.text.contains("truncated"))
        #expect(!row.text.contains("failed") && !row.text.contains("success"))
    }

    @Test func localResourceRefusalsAreActionableWithoutDebugDataOrAutomaticFallback() {
        let missing = ResourceRefusal(reason: .providerUnavailable(.assetsMissing(repo: "local/model", expectedPath: "/private/hidden/path")), choices: [.retry])
        let text = AgentChatModel.errorText(missing)
        #expect(text.contains("missing") && text.contains("Models"))
        #expect(!text.contains("/private/hidden/path") && !text.contains("ResourceRefusal("))
        let busy = ResourceRefusal(reason: .busy(holder: .userRequest, role: .text), choices: [.retry])
        #expect(AgentChatModel.errorText(busy).contains("its work was preserved"))
    }
    @Test func contextFailurePreservesBothDraftsAndDoesNotResend() async throws {
        let backend = ChatPresentationBackend()
        backend.holdPrepare = true
        backend.exceedsContext = true
        let model = AgentChatModel(backend: backend)
        let original = "  Keep my original wording.  "
        model.composer = original
        model.send()
        let deadline = ContinuousClock.now + .seconds(5)
        while backend.heldPrepare.isEmpty && ContinuousClock.now < deadline { await Task.yield() }
        let pending = try #require(backend.heldPrepare.first)
        model.composer = "A newer draft"
        pending.resume()
        while model.busy && ContinuousClock.now < deadline { await Task.yield() }
        #expect(model.unavailable?.contains("context limit") == true)
        model.restoreFailedDraft()
        #expect(model.composer == "A newer draft" && model.failedDraft == original)
        model.composer = ""
        model.restoreFailedDraft()
        #expect(model.composer == original && backend.prepareCalls == 1 && !model.busy)
    }

    @Test func unknownEffectSummaryNeverClaimsRollbackOrCompletedSuccess() {
        let backend = ChatPresentationBackend(); let model = AgentChatModel(backend: backend); let run = UUID()
        let summary = AgentRunSummary(goal: "Save", stage: .cancelled, toolCompletions: [], message: "Stopped by the user.", finalRevision: 12, hasInFlightEffect: true)
        model.consume(.init(runID: run, documentID: backend.documentID, revision: 12, value: .ended(summary)))
        #expect(model.stage == .cancelled && model.hasInFlightEffect)
        #expect(model.rows.last?.text.contains("still in flight") == true)
        #expect(model.rows.last?.kind == .status)
        #expect(AgentChatModel.errorText(AgentRunnerError.recoveryRequiresInspection).contains("nothing was replayed"))
    }
}
