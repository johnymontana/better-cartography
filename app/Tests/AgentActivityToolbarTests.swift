// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoAgent
import CartoEngine
import SwiftUI
import Testing

/// Actual mounted toolbar controls below stay in unshown windows. This is
/// deterministic host evidence, not visible-app, VoiceOver or model qualification.
@MainActor @Suite(.serialized)
struct AgentActivityToolbarTests {
    private func fixture() throws -> (MapDocument, ChatPresentationBackend, AgentChatModel) {
        _ = NSApplication.shared
        let document = MapDocument()
        let backend = ChatPresentationBackend()
        let lifecycle = document.engine.documentLifecycleControl()
        backend.documentID = lifecycle.documentId()
        backend.incarnation = UUID(uuidString: lifecycle.incarnationId())
        let model = AgentChatModel(backend: backend)
        #expect(document.installChatPresentationForTesting(model))
        return (document, backend, model)
    }
    private func send(_ value: AgentRunEvent.Value, to model: AgentChatModel, run: UUID) {
        model.consume(.init(runID: run, documentID: model.documentID, revision: 0, value: value))
    }

    @Test func actualModelStatesKeepStopAndUnsettledOutcomesTruthful() throws {
        let (document, _, model) = try fixture(); defer { document.close() }
        let run = UUID()
        #expect(AgentActivityPresentation(document: document).title == "Idle")
        send(.stage(.preparing), to: model, run: run)
        send(.loading(.loadingWeights), to: model, run: run)
        var value = AgentActivityPresentation(document: document)
        #expect(value.kind == .preparing && value.title == "Preparing" && value.progress == nil)
        #expect(value.detail == "Loading local model weights" && value.canStop && value.showsStop)
        send(.stage(.planning), to: model, run: run)
        send(.generation(.streaming), to: model, run: run)
        value = AgentActivityPresentation(document: document)
        #expect(value.kind == .working && value.detail == "Generating text")
        model.stop()
        send(.stage(.preparing), to: model, run: run)
        send(.generation(.streaming), to: model, run: run)
        send(.job(JobRecord(id: "issued-before-stop", kind: .export, operationId: "export.raster.run", idempotencyKey: nil,
                           label: "Already issued export", state: .running, cancelRequested: false, progress: nil, outputs: [],
                           resultJson: nil, diagnostic: nil, recoveryDirectory: nil)), to: model, run: run)
        value = AgentActivityPresentation(document: document)
        #expect(value.kind == .stopping && value.title == "Stopping")
        #expect(value.detail == "Stopping; waiting for actual in-flight results")
        #expect(!value.canStop && value.showsStop)
        send(.ended(.init(goal: "Inspect", stage: .cancelled, toolCompletions: [], message: "An issued result is unresolved.",
                          finalRevision: 0, hasInFlightEffect: true)), to: model, run: run)
        value = AgentActivityPresentation(document: document)
        #expect(value.kind == .unresolved && value.title == "Results pending")
        #expect(value.detail == "An issued effect is still in flight; inspect its actual result before retrying.")
        #expect(!value.canStop && !value.showsStop)
        #expect(model.rows.last?.text.contains(value.detail) == true)
    }

    /// #508: the pill names a protected layer's question and keeps the approval's Stop rules.
    @Test func protectionApprovalIsWaitingForYouAndNamesTheLayer() throws {
        let (document, backend, model) = try fixture(); defer { document.close() }
        let run = UUID()
        backend.approvalDetails = .init(reasonCode: "policy.protected_layer", targets: ["missing-layer"], summary: "")
        send(.stage(.waitingForApproval), to: model, run: run)
        let completion = AgentToolCompletion(key: .init(runID: run, index: 1), operationID: "layer.opacity.set",
            arguments: .object([:]), expectedRevision: 0,
            outcome: .needsApproval(approvalID: "approval", effect: "reversible_edit", scope: "layer.opacity.set"))
        send(.approval(completion), to: model, run: run)
        let value = AgentActivityPresentation(document: document)
        #expect(value.kind == .waitingForYou && value.title == "Waiting for you")
        #expect(value.detail.hasPrefix("Needs your permission: "))
        #expect(value.detail.contains("“missing-layer” is protected from the assistant"), "an unknown layer is named by id")
        #expect(value.canStop && !value.isBusy && value.progress == nil)
        model.hidePermissionQuestion()
        #expect(AgentActivityPresentation(document: document).detail == value.detail, "hiding the card keeps the pill")
    }

    @Test func questionApprovalAndNativeRequestsAreWaitingWithoutInventedAnswers() throws {
        for request in 0..<3 {
            let (document, backend, model) = try fixture(); defer { document.close() }
            let run = UUID()
            send(.stage(.waitingForInput), to: model, run: run)
            if request == 0 {
                send(.question(.init(question: "Which river?", field: "river")), to: model, run: run)
            } else {
                let completion = AgentToolCompletion(key: .init(runID: run, index: 1),
                    operationID: request == 1 ? "export.render" : "host.file.pick_import", arguments: .object([:]), expectedRevision: 0,
                    outcome: request == 1 ? .needsApproval(approvalID: "approval", effect: "Write file", scope: "One path")
                        : .needsInput(field: "files", question: "Choose files"))
                if request == 1 { send(.approval(completion), to: model, run: run) }
                else { backend.nativePending = true; send(.verified(completion), to: model, run: run) }
            }
            let value = AgentActivityPresentation(document: document)
            #expect(value.kind == .waitingForYou && value.title == "Waiting for you")
            #expect(value.canStop && !value.isBusy && value.progress == nil)
            #expect(value.detail.contains(request == 0 ? "Which river?" : request == 1 ? "Approval needed" : "Choose files"))
        }
    }

    @Test func loadingFailureAndActualTerminalActivityRemainDistinct() async throws {
        let (document, backend, model) = try fixture(); defer { document.close() }
        backend.holdHistory = true; model.reload()
        #expect(AgentActivityPresentation(document: document).kind == .history)
        for _ in 0..<1_000 where backend.heldHistory.isEmpty { await Task.yield() }
        try #require(backend.heldHistory.first).resume(returning: AgentChatHistory())
        for _ in 0..<1_000 where model.loadingHistory { await Task.yield() }
        model.composer = "Inspect"; model.send()
        for _ in 0..<1_000 where model.busy { await Task.yield() }
        let refused = AgentActivityPresentation(document: document)
        #expect(refused.kind == .unavailable && refused.detail == model.unavailable)
        let (other, _, terminal) = try fixture(); defer { other.close() }
        send(.ended(.init(goal: "Inspect", stage: .cancelled, toolCompletions: [], message: "Stopped before any effect.", finalRevision: 0)),
             to: terminal, run: UUID())
        let ended = AgentActivityPresentation(document: other)
        #expect(ended.kind == .idle && ended.title == "Stopped" && !ended.showsStop)
    }

    @Test func stopReportsTheRunnerReceiptWithoutTreatingTheLastAnswerAsEvidence() throws {
        for result in ["Stopped. No map or file changes were verified.", "Verified action results: layer.opacity.set applied."] {
            let (document, _, model) = try fixture()
            defer { document.close() }
            let run = UUID()
            send(.stage(.committing), to: model, run: run)
            send(.modelText("This is a generated claim."), to: model, run: run)
            model.stop()
            #expect(model.stopReceipt == nil)
            send(.ended(.init(goal: "Fade", stage: .cancelled, toolCompletions: [], message: result,
                              finalRevision: 3)), to: model, run: run)
            #expect(model.latestAskReply == result)
            let status = AgentActivityPresentation(document: document)
            #expect(status.detail == result)
            #expect(!status.spokenStatus.contains("Stopped. Stopped."))
            model.newConversation()
            #expect(model.stopReceipt == nil)
        }
    }

    @Test func unknownJobRequiresMatchingTerminalEvidenceAfterStop() throws {
        let (document, _, model) = try fixture()
        defer { document.close() }
        let run = UUID(), key = OperationKey(runID: run, index: 2)
        var job = JobRecord(id: "export", kind: .export, operationId: "export.raster.run",
                            idempotencyKey: key.description, label: "Atlas", state: .unknownEffect,
                            cancelRequested: true, progress: nil, outputs: [], resultJson: nil,
                            diagnostic: nil, recoveryDirectory: nil)
        send(.ended(.init(goal: "Export", stage: .cancelled, toolCompletions: [],
                          message: "Stopped. No map or file changes were verified.", finalRevision: 1,
                          jobs: [job])), to: model, run: run)
        #expect(model.hasInFlightEffect && !model.canResume && model.stopReceipt == nil)
        #expect(model.latestAskReply?.contains("Outcome unknown") == true)
        #expect(AgentActivityPresentation(document: document).kind == .unresolved)
        job.state = .completed
        var different = job
        different.idempotencyKey = OperationKey(runID: run, index: 3).description
        send(.job(different), to: model, run: run)
        #expect(model.hasInFlightEffect)
        send(.job(job), to: model, run: run)
        #expect(!model.hasInFlightEffect)
        #expect(model.latestAskReply?.contains("Atlas") == true)
        #expect(model.latestAskReply?.contains("completed") == true)
        let receipt = model.stopReceipt
        job.state = .cancelled
        send(.job(job), to: model, run: run)
        #expect(model.stopReceipt == receipt)
    }

    @Test func permissionNamesTheSpecificEditAndWarnsAboutUndoThroughRegistry() {
        let width = StudioPermissionDecision.action("style.simple.set", .object(["width": .number(0.25)]))
        #expect(width.contains("0.25 pt"))
        let undo = StudioPermissionDecision.action("capability.registry.run", .object([
            "id": .string("document.history.undo"), "arguments": .object([:])
        ]))
        #expect(undo.contains("Undo") && undo.contains("protection"))
    }

    @Test func announcementGateCoalescesSemanticChangesAndCancelsRetiredPendingSpeech() throws {
        let (document, _, model) = try fixture(); defer { document.close() }
        let run = UUID(); var gate = AgentActivityAnnouncementGate()
        #expect(gate.offer(.init(document: document), at: 0) == "Idle")
        send(.stage(.preparing), to: model, run: run)
        #expect(gate.offer(.init(document: document), at: 0.1) == nil)
        send(.stage(.waitingForInput), to: model, run: run)
        send(.question(.init(question: "Which river?", field: "river")), to: model, run: run)
        #expect(gate.offer(.init(document: document), at: 0.2) == nil)
        send(.question(.init(question: "Which route?", field: "route")), to: model, run: run)
        #expect(gate.offer(.init(document: document), at: 0.5) == nil)
        #expect(gate.takePending(at: 1.999) == nil)
        #expect(gate.takePending(at: 2) == "Waiting for you. Which route?")
        #expect(gate.offer(.init(document: document), at: 4) == nil)
        model.stop()
        send(.ended(.init(goal: "Inspect", stage: .cancelled, toolCompletions: [], message: "Stopped", finalRevision: 0)), to: model, run: run)
        let nextRun = UUID()
        send(.stage(.preparing), to: model, run: nextRun)
        send(.stage(.planning), to: model, run: nextRun)
        #expect(gate.offer(.init(document: document), at: 4)?.hasPrefix("Planning") == true)
        send(.generation(.streaming), to: model, run: nextRun)
        send(.modelText("Only unverified generated text"), to: model, run: nextRun)
        #expect(gate.offer(.init(document: document), at: 4.1) == nil, "Token/detail churn cannot announce a new semantic state")
        model.stop()
        #expect(gate.offer(.init(document: document), at: 4.2) == nil)
        #expect(model.stopping && !model.canStop, "Speech throttling cannot delay visual state or Stop admission")
        gate.reset()
        #expect(gate.takePending(at: 10) == nil)
        #expect(gate.offer(.init(document: document), at: 10)?.hasPrefix("Stopping") == true)
    }

    @Test func mountedShowKeepsUnansweredRequestComposerRetainedHostAndMapUnchanged() async throws {
        for request in 0..<3 {
            let (document, backend, model) = try fixture(); defer { document.close() }
            let run = UUID()
            send(.stage(.waitingForInput), to: model, run: run)
            if request == 0 { send(.question(.init(question: "Choose the river", field: "river")), to: model, run: run) }
            else {
                let completion = AgentToolCompletion(key: .init(runID: run, index: 1), operationID: "host.file.pick_import",
                    arguments: .object([:]), expectedRevision: 0, outcome: request == 1
                        ? .needsApproval(approvalID: "pending", effect: "Write", scope: "One file")
                        : .needsInput(field: "files", question: "Choose files"))
                if request == 1 { send(.approval(completion), to: model, run: run) }
                else { backend.nativePending = true; send(.verified(completion), to: model, run: run) }
            }
            model.composer = "My unfinished answer"
            let defaults = try #require(UserDefaults(suiteName: "727-\(UUID())"))
            let controller = MapWindowController(document: document, preferences: defaults)
            document.addWindowController(controller)
            let retainedAssistant = controller.inspector?.hosts[.assistant]
            controller.window?.setFrame(NSRect(x: 0, y: 0, width: 800, height: 500), display: false)
            controller.applyShellLayout()
            let question = model.question?.question; let approval = model.approval; let native = model.nativeInput
            let revision = document.engine.revision(); let project = try document.engine.projectJson()
            let rows = model.rows; let undo = document.undoManager?.undoActionName
            let host = try activityHost(controller)
            try await settleActivityToolbar(host)
            #expect(host.bounds.width >= 150 && host.bounds.width <= 260 && host.bounds.height == 32)
            let show = try activityButton("Show Assistant", in: host)
            let stop = try activityButton("Stop Assistant", in: host)
            let nativeShow = try activityNativeButton(show)
            let nativeStop = try activityNativeButton(stop)
            #expect(nativeShow.window === controller.window && nativeStop.window === controller.window)
            #expect(nativeShow.bounds.width > 24)
            #expect(nativeStop.bounds.width >= 24 && nativeStop.bounds.height >= 24)
            #expect(show.accessibilityRole() == .button && stop.accessibilityRole() == .button)
            #expect((show.accessibilityValue() as? String)?.contains("Waiting for you") == true)
            #expect(controller.inspector?.selectedTab == .style)
            try pressActivityButton(show)
            #expect(controller.inspector?.selectedTab == .style && controller.overlay == nil)
            #expect(controller.composerPresentation.isPresented)
            #expect(controller.inspector?.hosts[.assistant] === retainedAssistant)
            #expect(model.question?.question == question && model.approval == approval && model.nativeInput == native)
            #expect(model.composer == "My unfinished answer" && model.rows == rows)
            #expect(model.busy && !model.stopping && document.engine.revision() == revision)
            #expect(try document.engine.projectJson() == project)
            #expect(document.undoManager?.undoActionName == undo)
            try pressActivityButton(stop)
            #expect(model.stopping && !model.canStop)
            try await settleActivityToolbar(host)
            let disabledStop = try activityButton("Stop Assistant", in: host)
            #expect(!disabledStop.isAccessibilityEnabled())
            try pressActivityButton(disabledStop)
            #expect(model.stopping && model.rows == rows && document.engine.revision() == revision)
            #expect(controller.window?.isVisible == false)
        }
    }
}

@MainActor
func activityHost(_ controller: MapWindowController) throws -> AgentActivityToolbarHost {
    try #require(controller.window?.toolbar?.items.first { $0.itemIdentifier.rawValue == "ShowAssistant" }?.view as? AgentActivityToolbarHost)
}

@MainActor
func activityButton(_ label: String, in host: NSView) throws -> any NSAccessibilityProtocol {
    var visited = Set<ObjectIdentifier>()
    func walk(_ object: Any, depth: Int) -> [any NSAccessibilityProtocol] {
        guard depth < 30, let object = object as? NSObject,
              visited.insert(ObjectIdentifier(object)).inserted else { return [] }
        let element = object as? any NSAccessibilityProtocol
        // SwiftUI's virtual AX children are empty in an unshown window. Walk
        // actual mounted native views too; actions still go through the real
        // production NSButton accessibility implementation, never a test seam.
        let native: [Any] = (object as? NSView)?.subviews ?? []
        let children = ((element?.accessibilityChildren() ?? []) + native).flatMap { walk($0, depth: depth + 1) }
        return element.map { [$0] + children } ?? children
    }
    let elements = walk(host, depth: 0)
    if !elements.contains(where: { $0.accessibilityRole() == .button && $0.accessibilityLabel() == label }) {
        print("727 AX host window=\(String(describing: host.window)) superview=\(String(describing: host.superview)) bounds=\(host.bounds) children=\(String(describing: host.accessibilityChildren()))")
        for element in elements {
            print("727 AX element \(String(reflecting: type(of: element))) role=\(String(describing: element.accessibilityRole())) label=\(String(describing: element.accessibilityLabel())) children=\(String(describing: element.accessibilityChildren()))")
        }
    }
    return try #require(elements.first {
        $0.accessibilityRole() == .button && $0.accessibilityLabel() == label
    }, "The mounted production toolbar must expose the actual \(label) button")
}

@MainActor
func pressActivityButton(_ element: any NSAccessibilityProtocol) throws {
    let cell = try #require(element as? NSButtonCell)
    let label = cell.accessibilityLabel() ?? "Unnamed"
    let enabled = cell.isAccessibilityEnabled()
    // AppKit dispatches the real cell's action but reports false in these
    // unshown windows. Record that platform acknowledgement; callers require
    // actual presentation/run/store outcomes rather than inferring an effect.
    let acknowledged = cell.accessibilityPerformPress()
    print("727 real NSButtonCell press label=\(label) enabled=\(enabled) acknowledgement=\(acknowledged)")
}

@MainActor
func activityNativeButton(_ element: any NSAccessibilityProtocol) throws -> NSButton {
    if let button = element as? NSButton { return button }
    // The actual standard AppKit AX action element is its cell. Its controlView
    // must be the mounted production button; no substitute AX node is created.
    let cell = try #require(element as? NSButtonCell)
    return try #require(cell.controlView as? NSButton)
}

@MainActor
func settleActivityToolbar(_ host: NSView) async throws {
    for _ in 0..<4 { host.layoutSubtreeIfNeeded(); try await Task.sleep(for: .milliseconds(25)) }
}
