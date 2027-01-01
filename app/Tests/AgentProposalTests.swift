// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoAgent
import CartoEngine
import Testing

@Suite(.serialized)
@MainActor
struct AgentProposalTests {
    private func fixture() throws -> (MapDocument, String, URL) {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        let source = directory.appendingPathComponent("trail.geojson")
        try #"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{},"geometry":{"type":"LineString","coordinates":[[0,0],[1,1]]}}]}"#.write(to: source, atomically: true, encoding: .utf8)
        let document = MapDocument()
        let manager = try #require(document.undoManager)
        manager.groupsByEvent = false; manager.beginUndoGrouping()
        document.importFile(at: source); manager.endUndoGrouping()
        return (document, try #require(document.engine.listLayers().first).id, directory)
    }

    private func studioCanvas(_ document: MapDocument) throws -> (MapCanvasViewController, MapCanvasView) {
        let defaults = try #require(UserDefaults(suiteName: "proposal-canvas-\(UUID())"))
        let owner = MapWindowController(document: document, preferences: defaults)
        document.addWindowController(owner)
        let window = try #require(owner.window)
        window.contentView?.layoutSubtreeIfNeeded()
        let controller = try #require(owner.canvas)
        let canvas = try #require(controller.view as? MapCanvasView)
        try #require(canvas.window === window)
        #expect(!window.isVisible)
        return (controller, canvas)
    }

    private func stageCompletion(_ document: MapDocument, layer: String, id: String, opacity: Double = 0.5) throws -> AgentToolCompletion {
        let revision = document.engine.revision()
        let arguments: JSONValue = .object(["operation_id": .string(id), "title": .string("Emphasize trail"),
            "rationale": .string("A stronger trail stays visible in print."), "base_revision": .number(Double(revision)),
            "steps": .array([.object(["operation": .string("layer.opacity.set"), "arguments": .object(["layer_id": .string(layer), "opacity": .number(opacity)])])])])
        let outcome = Outcome.decode(try document.engine.invoke(operationId: "agent.proposal.begin", argumentsJson: arguments.jsonText, expectedRevision: revision, idempotencyKey: nil))
        #expect(outcome.tag == "success")
        return AgentToolCompletion(key: .init(runID: UUID(), index: 1), operationID: "agent.proposal.begin", arguments: arguments, expectedRevision: revision, outcome: outcome)
    }
    private func stage(_ document: MapDocument, layer: String, id: String) async throws {
        document.proposalModel.accept(try stageCompletion(document, layer: layer, id: id))
        let deadline = Date().addingTimeInterval(15)
        while document.proposalModel.isBusy, Date() < deadline { try await Task.sleep(for: .milliseconds(10)) }
        #expect(!document.proposalModel.isBusy)
        #expect(document.proposalModel.message == nil)
        #expect(document.proposalModel.beforeImage != nil && document.proposalModel.afterImage != nil)
    }
    @Test func proposalRowsShowTheSelectedTargetsAndRemovedOverride() throws {
        let removal = try JSONDecoder().decode(AgentProposalRecord.Step.self, from: Data(
            #"{"operation":"label.override.remove","path":"/labels/1","before":{"text":"North"},"after":null,"layer_id":"one"}"#.utf8))
        let other = AgentProposalRecord.Step(operation: "layer.opacity.set", path: "/opacity",
            before: .number(1), after: .number(0.8), layerID: "two")
        let record = AgentProposalRecord(operationID: "targets", title: "Targets", rationale: "",
            documentID: "map", baseRevision: 4, state: "previewing", steps: [removal],
            alternativeSteps: [removal, other], chosenVariant: nil)
        #expect(AgentProposalRecord.targets(of: record.displayedSteps("A")) == ["one"])
        #expect(AgentProposalRecord.targets(of: record.displayedSteps("B")) == ["one", "two"])
        #expect(record.targets == ["one", "two"])
        #expect(record.displayChanges.first?.after == "Removed")
    }

    @Test func refusedApplyKeepsTheDraftAndExplainsTheFailureAfterStatusRefresh() async throws {
        let (document, layer, directory) = try fixture()
        defer { document.close(); try? FileManager.default.removeItem(at: directory) }
        try await stage(document, layer: layer, id: "invalid-draft")
        let draft = PendingTerrainEdit()
        let original = try document.engine.projectJson()
        let error = PendingTerrainEditError.changedDuringFlush
        draft.set(in: document.inspectorEdits, validate: { throw error },
                  commit: { Issue.record("Invalid draft committed") }, discard: {})
        let proposal = document.proposalModel
        await proposal.apply()
        try await settle(proposal)
        #expect(proposal.message == error.localizedDescription)
        #expect(proposal.hasProposal && document.inspectorEdits.hasPendingEdits)
        #expect(try document.engine.projectJson() == original)
        document.inspectorEdits.cancelAll()
        await proposal.discard()
    }

    @Test func changeDetailReportsActualOmissionsForEachTreatment() {
        func step(_ count: Int) -> AgentProposalRecord.Step {
            .init(operation: "layer.style.set", path: "/style",
                  before: .array(Array(repeating: .number(1), count: count)),
                  after: .array(Array(repeating: .number(2), count: count)), layerID: "river")
        }
        let record = AgentProposalRecord(operationID: "river-width", title: "Widths", rationale: "",
            documentID: "map", baseRevision: 4, state: "previewing", steps: [step(64)],
            alternativeSteps: [step(69)], chosenVariant: nil)
        #expect(record.displayChanges.count == 64)
        #expect(record.displayChanges(variant: "B").last?.after == "5 omitted")
    }

    @Test func parkingAComparisonMakesTheCatalogPlanAvailableWithoutDiscardingEitherReview() async throws {
        let (document, layer, directory) = try fixture()
        defer { document.close(); try? FileManager.default.removeItem(at: directory) }
        try await stage(document, layer: layer, id: "park-with-catalog")
        let design = document.proposalModel
        let ask = AgentComposerPresentation()
        let overlay = AgentCanvasOverlay(document: document, presentation: ask)
        let revision = document.engine.revision()
        let jobs = document.engine.jobList().count
        let json = try document.engine.catalogPropose(
            requestJson: #"{"text":"Get trails and huts for this valley","area":{"kind":"map_extent"}}"#)
        let completion = AgentToolCompletion(
            key: .init(runID: UUID(), index: 1), operationID: "catalog.proposal.get",
            arguments: .object([:]), expectedRevision: nil,
            outcome: .success(revision: revision, result: try JSONValue.parse(json), summary: ""))
        let plan = document.catalogPlanProposal
        plan.accept(completion, expectedIncarnation: document.engine.documentLifecycleControl().incarnationId())
        #expect(plan.hasCard && !overlay.showsCatalogPlan)
        design.hideCard()
        #expect(overlay.showsCatalogPlan && design.hasProposal && !design.hasComparison)
        ask.isPage = true
        #expect(!overlay.showsCatalogPlan)
        ask.isPage = false
        design.showCard()
        #expect(!overlay.showsCatalogPlan && plan.hasCard)
        #expect(document.engine.revision() == revision && document.engine.jobList().count == jobs)
        await design.apply()
        #expect(design.hasAppliedCard && !overlay.showsCatalogPlan)
        design.hideCard()
        #expect(overlay.showsCatalogPlan && design.hasAppliedCard)
    }

    @Test func previewVisibilityAndDiscardLeaveMapHistoryAndDirtyStateAlone() async throws {
        let (document, layer, directory) = try fixture()
        defer { document.close(); try? FileManager.default.removeItem(at: directory) }
        let before = try document.engine.projectJson(); let revision = document.engine.revision()
        let undo = document.undoManager?.undoActionName; let dirty = document.isDocumentEdited
        try await stage(document, layer: layer, id: "discard-test")
        let model = document.proposalModel
        #expect(model.hasProposal && model.isCardVisible)
        model.showingAfter = false; #expect(model.image === model.beforeImage)
        model.showingAfter = true; #expect(model.image === model.afterImage)
        let displayed = try #require(model.review)
        model.hideCard(); #expect(!model.isCardVisible && model.hasProposal)
        #expect(model.presentation == .parked)
        #expect(!model.hasComparison && !model.canApply && model.image == nil)
        await model.apply()
        #expect(document.engine.revision() == revision && model.hasProposal)
        #expect(model.beforeImage != nil && model.afterImage != nil)
        model.showCard(); #expect(model.isCardVisible)
        #expect(model.presentation == .comparing && model.canApply && model.hasComparison)
        await model.apply(review: displayed)
        #expect(model.hasProposal)
        #expect(try document.engine.projectJson() == before)
        #expect(document.engine.revision() == revision)
        #expect(document.undoManager?.undoActionName == undo)
        #expect(document.isDocumentEdited == dirty)
        await model.discard()
        #expect(!model.hasProposal)
        #expect(try document.engine.projectJson() == before)
        #expect(document.undoManager?.undoActionName == undo)
    }
    @Test func activityUsesActualPreviewReadinessAndShowNeverChangesTheProposal() async throws {
        let (document, layer, directory) = try fixture()
        defer { document.close(); try? FileManager.default.removeItem(at: directory) }
        let proposal = document.proposalModel
        proposal.accept(try stageCompletion(document, layer: layer, id: "toolbar-preview"))
        let preparing = AgentActivityPresentation(document: document)
        #expect(preparing.title == "Preparing preview" && preparing.progress == nil && !preparing.canStop)
        let deadline = Date().addingTimeInterval(15)
        while proposal.isBusy, Date() < deadline { try await Task.sleep(for: .milliseconds(10)) }
        #expect(proposal.status?.validity == "current" && proposal.canApply)
        #expect(AgentActivityPresentation(document: document).kind == .proposalReady)
        proposal.showingAfter = false; proposal.hideCard()
        let defaults = try #require(UserDefaults(suiteName: "727-proposal-\(UUID())"))
        let controller = MapWindowController(document: document, preferences: defaults)
        document.addWindowController(controller)
        let host = try activityHost(controller); try await settleActivityToolbar(host)
        let project = try document.engine.projectJson(); let revision = document.engine.revision()
        let undo = document.undoManager?.undoActionName
        #expect(controller.inspector?.selectedTab == .style)
        try pressActivityButton(try activityButton("Show Assistant", in: host))
        #expect(proposal.record?.operationID == "toolbar-preview" && proposal.hasProposal)
        #expect(!proposal.showingAfter && !proposal.isCardVisible)
        #expect(try document.engine.projectJson() == project)
        #expect(document.engine.revision() == revision && document.undoManager?.undoActionName == undo)
        let ready = AgentActivityPresentation(document: document)
        #expect(ready.kind == .proposalReady && ready.title == "Proposal parked" && !ready.canStop && !ready.showsStop)
        let manager = try #require(document.undoManager); manager.beginUndoGrouping()
        document.performEngineEdit("Manual opacity") { try $0.setLayerOpacity(id: layer, opacity: 0.7) }
        manager.endUndoGrouping()
        #expect(AgentActivityPresentation(document: document).kind != .proposalReady)
        proposal.refreshStatus(); try await settle(proposal)
        #expect(proposal.isOutOfDate && !proposal.canApply && !proposal.hasComparison)
        #expect(AgentActivityPresentation(document: document).kind == .proposalNeedsReview)
        await proposal.discard()
        #expect(!proposal.hasProposal)
        #expect(AgentActivityPresentation(document: document).kind != .proposalReady)
    }

    @Test func activityWaitsForActualRefreshedComparisonAndNeverCallsAppliedChangesReady() async throws {
        let (document, layer, directory) = try fixture()
        defer { document.close(); try? FileManager.default.removeItem(at: directory) }
        let manager = try #require(document.undoManager)
        manager.beginUndoGrouping(); document.importFile(at: directory.appendingPathComponent("trail.geojson")); manager.endUndoGrouping()
        let other = try #require(document.engine.listLayers().first { $0.id != layer }).id
        try await stage(document, layer: layer, id: "toolbar-refresh")
        let proposal = document.proposalModel
        #expect(proposal.canApply && AgentActivityPresentation(document: document).kind == .proposalReady)
        manager.beginUndoGrouping()
        #expect(document.performEngineEdit("Other layer opacity") { try $0.setLayerOpacity(id: other, opacity: 0.2) })
        manager.endUndoGrouping()
        let project = try document.engine.projectJson(); let revision = document.engine.revision()
        let undo = manager.undoActionName; let dirty = document.isDocumentEdited
        proposal.refreshStatus()
        let pending = AgentActivityPresentation(document: document)
        #expect(proposal.isBusy && !proposal.canApply)
        #expect(pending.title == "Preparing preview" && !pending.canStop && !pending.showsStop)
        try await settle(proposal)
        #expect(proposal.record?.operationID != "toolbar-refresh")
        #expect(proposal.status?.validity == "current" && proposal.status?.currentRevision == revision)
        #expect(proposal.hasComparison && proposal.canApply)
        #expect(AgentActivityPresentation(document: document).kind == .proposalReady)
        #expect(try document.engine.projectJson() == project && document.engine.revision() == revision)
        #expect(manager.undoActionName == undo && document.isDocumentEdited == dirty)
        await proposal.apply()
        #expect(proposal.hasAppliedCard && !proposal.hasProposal)
        let applied = AgentActivityPresentation(document: document)
        #expect(applied.kind != .proposalReady && !applied.canStop && !applied.showsStop)
    }

    @Test func explicitApplyCreatesOneNativeAssistantUndoAndStaleApplyKeepsManualEdit() async throws {
        let (document, layer, directory) = try fixture()
        defer { document.close(); try? FileManager.default.removeItem(at: directory) }
        let revision = document.engine.revision()
        try await stage(document, layer: layer, id: "apply-test")
        await document.proposalModel.apply()
        #expect(!document.proposalModel.hasProposal)
        #expect(document.engine.revision() == revision + 1)
        #expect(document.undoManager?.undoActionName == "Assistant: Emphasize trail")
        document.undoManager?.undo()
        #expect(document.engine.listLayers().first?.opacity == 1)
        document.undoManager?.redo()
        #expect(document.engine.listLayers().first?.opacity == 0.5)
        try await stage(document, layer: layer, id: "stale-test")
        document.undoManager?.beginUndoGrouping()
        #expect(document.performEngineEdit("Manual name") { try $0.renameLayer(id: layer, name: "Manual trail") })
        document.undoManager?.endUndoGrouping()
        let before = try document.engine.projectJson()
        await document.proposalModel.apply()
        #expect(document.proposalModel.hasProposal)
        #expect(document.proposalModel.message?.contains("map changed") == true)
        #expect(try document.engine.projectJson() == before)
    }
    @Test func sameUUIDReplacementRetiresTheOldCardBeforeAnyNewAction() async throws {
        let (document, layer, directory) = try fixture()
        defer { document.close(); try? FileManager.default.removeItem(at: directory) }
        try await stage(document, layer: layer, id: "old-incarnation")
        let json = try document.engine.projectJson()
        try document.engine.loadProjectJson(json: json)
        let replacement = try document.engine.projectJson()
        document.proposalModel.refreshBinding()
        #expect(!document.proposalModel.hasProposal)
        await document.proposalModel.apply()
        await document.proposalModel.discard()
        #expect(try document.engine.projectJson() == replacement)
        try await stage(document, layer: layer, id: "fresh-after-replacement")
        #expect(document.proposalModel.hasProposal)
        await document.proposalModel.discard()
    }

    @Test func saveAsIdentityRetiresTheOldSlotAndAcceptsANewProposal() async throws {
        let (document, layer, directory) = try fixture()
        defer { document.close(); try? FileManager.default.removeItem(at: directory) }
        try await stage(document, layer: layer, id: "before-save-as")
        let oldLifecycle = document.engine.documentLifecycleControl()
        let oldProof = try oldLifecycle.beginNativeEdit()
        let contents = try document.engine.preparePackageWrite().withNewDocumentIdentity()
        try DocumentPackageIO.write(contents: contents, to: directory.appendingPathComponent("copy.bcarto"), original: nil)
        #expect(document.engine.adoptDocumentIdentity(contents: contents))
        document.consumeNativeHistory()
        document.proposalModel.refreshBinding()
        #expect(oldLifecycle.isClosed())
        #expect(!document.proposalModel.hasProposal)
        let before = try document.engine.projectJson()
        #expect(throws: (any Error).self) { try document.engine.applyProposal(admission: oldProof, operationId: "before-save-as") }
        #expect(try document.engine.projectJson() == before)
        try await stage(document, layer: layer, id: "after-save-as")
        #expect(document.proposalModel.hasProposal)
        await document.proposalModel.discard()
    }

    @Test func actualToolDiscardClearsOnlyItsMatchingIncarnationAndProposal() async throws {
        let (document, layer, directory) = try fixture()
        defer { document.close(); try? FileManager.default.removeItem(at: directory) }
        let before = try document.engine.projectJson()
        let undo = document.undoManager?.undoActionName
        try await stage(document, layer: layer, id: "tool-discard")
        let incarnation = document.engine.documentLifecycleControl().incarnationId()
        func cancel(_ id: String, index: Int) throws -> AgentToolCompletion {
            let arguments: JSONValue = .object(["operation_id": .string(id)])
            let outcome = Outcome.decode(try document.engine.invoke(operationId: "agent.proposal.cancel",
                argumentsJson: arguments.jsonText, expectedRevision: nil, idempotencyKey: nil))
            return AgentToolCompletion(key: .init(runID: UUID(), index: index), operationID: "agent.proposal.cancel",
                arguments: arguments, expectedRevision: nil, outcome: outcome)
        }
        let discarded = try cancel("tool-discard", index: 1)
        #expect(discarded.outcome.tag == "success")
        document.proposalModel.accept(discarded, expectedIncarnation: UUID().uuidString)
        #expect(document.proposalModel.hasProposal, "A foreign incarnation cannot clear the card")
        document.proposalModel.accept(discarded, expectedIncarnation: incarnation)
        #expect(!document.proposalModel.hasProposal)
        #expect(try document.engine.projectJson() == before)
        #expect(document.undoManager?.undoActionName == undo)
        try await stage(document, layer: layer, id: "keep-active")
        document.proposalModel.accept(try cancel("tool-discard", index: 2), expectedIncarnation: incarnation)
        #expect(document.proposalModel.record?.operationID == "keep-active")
        let refused = try cancel("unknown-proposal", index: 3)
        #expect(refused.outcome.tag != "success")
        document.proposalModel.accept(refused, expectedIncarnation: incarnation)
        #expect(document.proposalModel.record?.operationID == "keep-active")
        // A terminal Applied cancel retry is a receipt, never a Discard.
        let admission = try document.beginNativeEngineEdit()
        let applied = Outcome.decode(try document.engine.applyProposal(admission: admission, operationId: "keep-active"))
        #expect(applied.tag == "success")
        document.consumeNativeHistory()
        let terminal = try cancel("keep-active", index: 4)
        if case .success(_, let payload, _) = terminal.outcome {
            #expect(payload["state"]?.stringValue == "applied")
        } else { Issue.record("Expected the real terminal Applied receipt") }
        document.proposalModel.accept(terminal, expectedIncarnation: incarnation)
        #expect(document.proposalModel.record?.operationID == "keep-active")
        document.proposalModel.invalidate()
    }

    @Test func detachedCanvasCannotRouteToolsZoomOrProposalEscape() async throws {
        let (document, layer, directory) = try fixture()
        defer { document.close(); try? FileManager.default.removeItem(at: directory) }
        let (controller, canvas) = try studioCanvas(document)
        let zoom = NSMenuItem(title: "Zoom In", action: #selector(MapCanvasViewController.zoomIn(_:)), keyEquivalent: "+")
        let other = NSMenuItem(title: "Copy", action: #selector(NSText.copy(_:)), keyEquivalent: "c")
        try #require(canvas.window?.makeFirstResponder(canvas) == true)
        #expect(controller.validateMenuItem(zoom))
        #expect(controller.validateMenuItem(other))
        let revision = document.engine.revision(), extent = controller.extent
        canvas.removeFromSuperview()
        try #require(canvas.window == nil)
        #expect(!controller.validateMenuItem(zoom))
        #expect(canvas.permitsInput?() == false)
        canvas.onToggleLabels?()
        #expect(!controller.labelsMode)
        canvas.onPan?(30, 10)
        #expect(!controller.hasActiveCanvasGesture && controller.extent == extent)
        document.undoManager?.beginUndoGrouping()
        controller.zoomIn(nil)
        document.undoManager?.endUndoGrouping()
        #expect(document.engine.revision() == revision && controller.extent == extent)

        try await stage(document, layer: layer, id: "detached-canvas")
        #expect(canvas.onProposalEscape?() == false)
        #expect(document.proposalModel.isCardVisible)
        await document.proposalModel.discard()
    }

    @Test func comparisonRetiresAnInflightGestureAndRestoresNormalCanvasCallbacks() async throws {
        let (document, layer, directory) = try fixture()
        defer { document.close(); try? FileManager.default.removeItem(at: directory) }
        let (controller, canvas) = try studioCanvas(document)
        let base = document.engine.viewExtent()
        canvas.onPan?(30, 10)
        #expect(controller.extent != base)
        let revision = document.engine.revision()
        try await stage(document, layer: layer, id: "inflight-gesture")
        #expect(controller.extent == base)
        canvas.onPan?(40, 20)
        canvas.onMagnify?(0.2, CGPoint(x: 100, y: 100))
        canvas.onGestureEnd?()
        controller.zoomIn(nil)
        #expect(controller.extent == base)
        #expect(document.engine.viewExtent() == base)
        #expect(document.engine.revision() == revision)
        document.proposalModel.hideCard()
        await Task.yield()
        #expect(document.proposalModel.hasProposal && !document.proposalModel.hasComparison)
        #expect(controller.extent == base)
        canvas.onPan?(30, 10)
        #expect(controller.extent != base)
        document.undoManager?.beginUndoGrouping()
        canvas.onGestureEnd?()
        document.undoManager?.endUndoGrouping()
        #expect(document.engine.revision() == revision + 1)
        #expect(document.engine.viewExtent() == controller.extent)
        document.proposalModel.showCard()
        #expect(!document.proposalModel.canApply && document.proposalModel.image == nil)
        try await settle(document.proposalModel)
        await document.proposalModel.discard()
    }

    @Test func applyFlushesTheRealPendingDraftThenRefusesItsMovedBase() async throws {
        let (document, layer, directory) = try fixture()
        defer { document.close(); try? FileManager.default.removeItem(at: directory) }
        try await stage(document, layer: layer, id: "pending-draft")
        let revision = document.engine.revision()
        let draft = PendingDocumentEdit()
        var commits = 0
        draft.set(in: document.pendingEdits, phase: .text) {
            document.undoManager?.beginUndoGrouping()
            defer { document.undoManager?.endUndoGrouping() }
            #expect(document.performEngineEdit("Manual draft name") {
                try $0.renameLayer(id: layer, name: "Draft trail")
            })
            commits += 1
        }
        await document.proposalModel.apply()
        #expect(commits == 1)
        #expect(document.engine.revision() == revision + 1)
        #expect(document.engine.listLayers().first?.name == "Draft trail")
        #expect(document.engine.listLayers().first?.opacity == 1)
        #expect(document.proposalModel.hasProposal)
        #expect(document.proposalModel.message?.contains("map changed") == true)
        #expect(document.undoManager?.undoActionName == "Manual draft name")
    }

    @Test func publishedSuccessDeliveredAfterStopRemainsDiscardableAndCancelledStageCannotOpenCard() async throws {
        let (document, layer, directory) = try fixture()
        defer { document.close(); try? FileManager.default.removeItem(at: directory) }
        let before = try document.engine.projectJson()
        let revision = document.engine.revision()
        // Real engine staging wins publication before the chat receives Stop.
        let completion = try stageCompletion(document, layer: layer, id: "published-before-stop")
        let backend = ChatPresentationBackend()
        backend.documentID = document.engine.documentId()
        let incarnation = document.engine.documentLifecycleControl().incarnationId()
        backend.incarnation = UUID(uuidString: incarnation)
        backend.onProposal = { [weak document] receipt in
            document?.proposalModel.accept(receipt, expectedIncarnation: incarnation)
        }
        let chat = AgentChatModel(backend: backend)
        let run = completion.key.runID
        chat.consume(.init(runID: run, documentID: backend.documentID, revision: revision, value: .stage(.planning)))
        chat.stop()
        chat.consume(.init(runID: run, documentID: backend.documentID, revision: revision, value: .verified(completion)))
        let deadline = Date().addingTimeInterval(15)
        while document.proposalModel.isBusy, Date() < deadline { try await Task.sleep(for: .milliseconds(10)) }
        #expect(chat.stopping)
        #expect(document.proposalModel.hasProposal && document.proposalModel.isCardVisible)
        #expect(document.proposalModel.afterImage != nil)
        #expect(try document.engine.projectJson() == before)
        await document.proposalModel.discard()
        #expect(!document.proposalModel.hasProposal)
        // Actual controlled cancellation wins before publication: no pending
        // slot and no card can be manufactured by the delivered completion.
        var arguments = try #require(completion.arguments.objectValue)
        arguments["operation_id"] = .string("cancelled-before-publication")
        let control = try document.engine.beginAgentRun(documentId: backend.documentID)
        control.stop()
        let outcome = Outcome.decode(try document.engine.invokeAgentControlled(control: control,
            operationId: "agent.proposal.begin", argumentsJson: JSONValue.object(arguments).jsonText,
            expectedRevision: revision, idempotencyKey: nil))
        #expect(outcome.tag == "cancelled")
        let cancelled = AgentToolCompletion(key: .init(runID: run, index: 2), operationID: "agent.proposal.begin",
            arguments: .object(arguments), expectedRevision: revision, outcome: outcome)
        chat.consume(.init(runID: run, documentID: backend.documentID, revision: revision, value: .verified(cancelled)))
        #expect(!document.proposalModel.hasProposal)
        #expect(try document.engine.projectJson() == before)
    }

}

extension AgentProposalTests {
    @Test(arguments: [false, true])
    func verifiedBeginRetiresPendingRefreshAndSettlesItsActualCurrentCandidate(replace: Bool) async throws {
        let (document, layer, directory) = try fixture()
        defer { document.close(); try? FileManager.default.removeItem(at: directory) }
        let model = document.proposalModel
        let engine = document.engine
        let before = try engine.projectJson(); let revision = engine.revision()
        let undo = document.undoManager?.undoActionName; let dirty = document.isDocumentEdited
        let incarnation = engine.documentLifecycleControl().incarnationId()
        let first = try stageCompletion(document, layer: layer, id: "pending-refresh")
        let originalContext = ProposalRequestContext(humanRequest: "Make this trail easier to read",
            runID: first.key.runID, documentID: engine.documentId(), incarnation: incarnation, targetLayerIDs: [layer])
        model.accept(first, expectedIncarnation: incarnation, context: originalContext)
        let oldCompletion = try #require(model.pendingRefreshCompletionForTesting())
        #expect(model.isBusy && model.status == nil && model.beforeImage == nil && model.afterImage == nil)

        // No MainActor suspension has occurred: the real first refresh Task is
        // pending, so its completion can only arrive after the next adoption.
        // Both receipts below come from actual Engine operations, not invented
        // records or a mutable busy-state seam.
        if replace {
            let cancelled = Outcome.decode(try engine.invoke(operationId: "agent.proposal.cancel",
                argumentsJson: #"{"operation_id":"pending-refresh"}"#, expectedRevision: nil, idempotencyKey: nil))
            #expect(cancelled.tag == "success")
        }
        let nextID = replace ? "replacement-refresh" : "pending-refresh"
        let nextOpacity = replace ? 0.25 : 0.5
        let next = try stageCompletion(document, layer: layer, id: nextID, opacity: nextOpacity)
        let currentContext = ProposalRequestContext(humanRequest: originalContext.humanRequest,
            runID: next.key.runID, documentID: originalContext.documentID, incarnation: incarnation, targetLayerIDs: [layer])
        model.accept(next, expectedIncarnation: incarnation, context: currentContext)
        let currentCompletion = try #require(model.pendingRefreshCompletionForTesting())
        #expect(model.record?.operationID == nextID && model.requestContext == currentContext)
        await oldCompletion()
        await currentCompletion()

        #expect(!model.isBusy && model.message == nil)
        #expect(model.record?.operationID == nextID && model.status?.record.operationID == nextID)
        #expect(model.status?.validity == "current" && model.status?.currentRevision == revision)
        #expect(model.record?.steps.first?.after == .number(nextOpacity))
        #expect(model.requestContext == currentContext && model.requestContext != originalContext)
        #expect(model.beforeImage != nil && model.afterImage != nil && model.hasComparison && model.canApply)
        #expect(model.status?.rows.first?.revertState == "not_applied")
        #expect(try engine.projectJson() == before && engine.revision() == revision)
        #expect(document.undoManager?.undoActionName == undo && document.isDocumentEdited == dirty)
        await model.discard()
    }
    private func settle(_ model: AgentProposalModel) async throws {
        let deadline = Date().addingTimeInterval(20)
        while model.isBusy, Date() < deadline { try await Task.sleep(for: .milliseconds(10)) }
        #expect(!model.isBusy)
    }
    @Test func oldReceiptLeavesTheParkedCandidateInPlace() async throws {
        let (document, layer, directory) = try fixture()
        defer { document.close(); try? FileManager.default.removeItem(at: directory) }
        try await stage(document, layer: layer, id: "old-receipt")
        let model = document.proposalModel
        await model.apply()
        let entry = try #require(document.inspectorHistory.rows.last)
        try #require(entry.proposalTargets != nil)
        try await stage(document, layer: layer, id: "pending-change")
        model.hideCard()
        let archived = AgentProposalModel(document: document)
        await archived.openEarlier(entry)
        let earlier = try #require(archived.revertReview(rowID: 0))
        #expect(model.hasProposal && !model.isCardVisible && model.record?.operationID == "pending-change")
        await archived.revert(review: earlier)
        #expect(document.engine.listLayers().first?.opacity == 1)
        try await settle(model)
        #expect(model.hasProposal && !model.isCardVisible && model.record?.operationID == "pending-change")
        await model.discard()
    }

    @Test func historyNamesClearedFillsLabelIDsAndOnlyCountsExecutedEdits() throws {
        func row(_ path: String, _ operation: String, _ state: String, _ before: JSONValue,
                 _ after: JSONValue? = nil, conflicts: [JSONValue] = []) -> AgentProposalStatus.Row {
            .init(rowID: 0, operation: operation, layerID: nil, path: path, before: before,
                  after: after, revertState: state, conflicts: conflicts)
        }
        let fill = row("/pages/art/title/fill", "art.node.set", "available", .string("#111122"))
        #expect(fill.changes.first?.label.contains("Fill") == true && fill.changes.first?.after == "Removed")
        let label = row("/labels/29", "label.override.remove", "available", .object([:]))
        #expect(label.changes.first?.label.contains("29") == true)
        let noop = row("/visible", "layer.visibility.set", "not_applied", .bool(true), .bool(true))
        #expect(AppliedProposalGroup(id: "1", name: "Rivers", rows: [label, noop]).editCount == 1)
        let opacity = row("/opacity", "layer.opacity.set", "conflict", .number(0.6), .number(0.60001),
                          conflicts: [.object(["kind": .string("target_removed")])])
        #expect(opacity.explanation.contains("removed"))
        #expect(opacity.changes.first?.before != opacity.changes.first?.after)
    }

    @Test func lockedLayerAndForeignDocumentRefuseRowRevert() async throws {
        let (doc, layer, directory) = try fixture()
        let (other, otherLayer, otherDirectory) = try fixture()
        defer {
            doc.close()
            other.close()
            try? FileManager.default.removeItem(at: directory)
            try? FileManager.default.removeItem(at: otherDirectory)
        }
        try await stage(doc, layer: layer, id: "shared-name")
        try await stage(other, layer: otherLayer, id: "shared-name")
        await doc.proposalModel.apply()
        await other.proposalModel.apply()
        let review = try #require(doc.proposalModel.revertReview(rowID: 0))
        let otherJSON = try other.engine.projectJson()
        await other.proposalModel.revert(review: review)
        #expect(try other.engine.projectJson() == otherJSON)
        doc.undoManager?.beginUndoGrouping()
        #expect(doc.performEngineEdit("Lock") { try $0.setLayerLocked(id: layer, locked: true) })
        doc.undoManager?.endUndoGrouping()
        doc.proposalModel.refreshStatus()
        try await settle(doc.proposalModel)
        #expect(doc.proposalModel.revertReview(rowID: 0) == nil)
        let locked = try doc.engine.projectJson()
        await doc.proposalModel.revert(review: review)
        await doc.proposalModel.revert(rowID: 0)
        #expect(try doc.engine.projectJson() == locked)
    }

    @Test func historyGroupsTheOriginalTargetAndRevertsOnlyTheReviewedEdit() async throws {
        let (document, layer, directory) = try fixture()
        defer { document.close(); try? FileManager.default.removeItem(at: directory) }
        let engine = document.engine
        let original = try #require(engine.listLayers().first)
        let revision = engine.revision()
        let args = try JSONValue.parse("""
            {"operation_id":"review-both","base_revision":\(revision),"title":"Trail","rationale":"Emphasize trail",
             "steps":[{"operation":"layer.opacity.set","arguments":{"layer_id":"\(layer)","opacity":0.6}},
                      {"operation":"style.simple.set","arguments":{"layer_id":"\(layer)","width":2.25}}]}
            """)
        let outcome = Outcome.decode(try engine.invoke(operationId: "agent.proposal.begin",
            argumentsJson: args.jsonText, expectedRevision: revision, idempotencyKey: nil))
        let model = document.proposalModel
        model.accept(.init(key: .init(runID: UUID(), index: 1), operationID: "agent.proposal.begin",
                           arguments: args, expectedRevision: revision, outcome: outcome))
        try await settle(model)
        try #require(model.canApply)
        await model.apply()
        let first = try #require(model.revertReview(rowID: 0))
        let receipt = try #require(document.inspectorHistory.rows.last)
        #expect(receipt.operationID == "review-both")
        model.hideCard()
        #expect(model.revertReview(rowID: 0) == nil)
        let history = try #require(document.undoManager)
        history.beginUndoGrouping()
        #expect(document.performEngineEdit("Rename") { try $0.renameLayer(id: layer, name: "New name") })
        history.endUndoGrouping()
        model.showCard()
        try await settle(model)
        let groups = try #require(model.status?.groups(originalNames: model.originalNames))
        let group = try #require(groups.first)
        #expect(groups.count == 1 && group.name == original.name && group.id == layer && group.rows.count == 2)
        #expect(group.rows.flatMap(\.changes).contains { $0.after == "2.25 pt" })
        let edited = try engine.projectJson()
        await model.revert(review: first)
        #expect(try engine.projectJson() == edited)
        await model.revert(rowID: 0)
        #expect(engine.listLayers().first?.opacity == original.opacity)
        #expect(engine.listLayers().first?.name == "New name")
        #expect(try engine.simpleStyle(layerId: layer)?.strokeWidth == 2.25)
        #expect(history.undoActionName == "Assistant: Revert proposal change")
        history.undo()
        #expect(engine.listLayers().first?.opacity == 0.6)
        #expect(engine.listLayers().first?.name == "New name")
        history.beginUndoGrouping()
        #expect(document.performEngineEdit("Manual width") {
            try $0.setSimpleStyle(layerId: layer, style: .init(fill: nil, stroke: nil, strokeWidth: 4))
        })
        history.endUndoGrouping()
        try await settle(model)
        model.refreshStatus()
        try await settle(model)
        #expect(model.status?.rows.last?.revertState == "conflict")
        #expect(model.revertReview(rowID: 1) == nil)
        await model.revert(rowID: 1)
        #expect(try engine.simpleStyle(layerId: layer)?.strokeWidth == 4)
    }

    @Test func automaticEventGroupingKeepsApplyAndRevertSeparateFromRename() async throws {
        let (document, layer, directory) = try fixture()
        defer { document.close(); try? FileManager.default.removeItem(at: directory) }
        let manager = try #require(document.undoManager)
        manager.groupsByEvent = true
        try await stage(document, layer: layer, id: "event-history")
        let model = document.proposalModel
        await model.apply()
        #expect(manager.groupsByEvent && manager.groupingLevel == 0)
        manager.groupsByEvent = false
        manager.beginUndoGrouping()
        #expect(document.performEngineEdit("Rename") { try $0.renameLayer(id: layer, name: "West Fork") })
        manager.endUndoGrouping()
        manager.groupsByEvent = true
        #expect(manager.groupingLevel == 0)
        model.refreshStatus()
        try await settle(model)
        await model.revert(rowID: 0)
        #expect(manager.groupsByEvent && manager.groupingLevel == 0)
        #expect(document.engine.listLayers().first?.opacity == 1)
        let revision = document.engine.revision()
        manager.undo()
        #expect(document.engine.revision() == revision + 1)
        #expect(document.engine.listLayers().first?.name == "West Fork")
        #expect(document.engine.listLayers().first?.opacity == 0.5)
    }

    @Test func appliedEngineRowCompensationPreservesManualNameAndOwnsOneNativeUndo() async throws {
        let (document, layer, directory) = try fixture()
        defer { document.close(); try? FileManager.default.removeItem(at: directory) }
        try await stage(document, layer: layer, id: "row-card")
        let model = document.proposalModel
        await model.apply()
        #expect(!model.hasProposal && model.hasAppliedCard && !model.hasComparison)
        let (_, canvas) = try studioCanvas(document)
        let applied = try document.engine.projectJson()
        #expect(canvas.onProposalEscape?() == true)
        #expect(!model.isCardVisible && model.hasAppliedCard)
        #expect(try document.engine.projectJson() == applied)
        model.showCard()
        document.undoManager?.beginUndoGrouping()
        #expect(document.performEngineEdit("Manual name") { try $0.renameLayer(id: layer, name: "Manual trail") })
        document.undoManager?.endUndoGrouping()
        model.refreshStatus(); try await settle(model)
        let row = try #require(model.status?.rows.first)
        #expect(row.rowID == 0 && row.path == "/opacity" && row.revertState == "available")
        let revision = document.engine.revision()
        await model.revert(rowID: row.rowID)
        #expect(document.engine.revision() == revision + 1)
        #expect(document.engine.listLayers().first?.name == "Manual trail")
        #expect(document.engine.listLayers().first?.opacity == 1)
        #expect(model.status?.rows.first?.revertState == "reverted")
        #expect(document.undoManager?.undoActionName == "Assistant: Revert proposal change")
        document.undoManager?.undo()
        model.refreshStatus(); try await settle(model)
        #expect(document.engine.listLayers().first?.opacity == 0.5)
        #expect(document.engine.listLayers().first?.name == "Manual trail")
        #expect(model.status?.rows.first?.revertState == "conflict")
        document.undoManager?.redo()
        model.refreshStatus(); try await settle(model)
        #expect(model.status?.rows.first?.revertState == "reverted")
    }
    /// #508 / D2: Escape hides the permission question first, then the proposal
    /// card; neither answers anything or changes the map.
    @Test func escapeHidesThePermissionQuestionBeforeTheProposalCard() async throws {
        let (document, layer, directory) = try fixture()
        defer { document.close(); try? FileManager.default.removeItem(at: directory) }
        try await stage(document, layer: layer, id: "escape-card")
        let backend = ChatPresentationBackend()
        let lifecycle = document.engine.documentLifecycleControl()
        backend.documentID = lifecycle.documentId()
        backend.incarnation = UUID(uuidString: lifecycle.incarnationId())
        backend.approvalDetails = .init(reasonCode: "policy.protected_layer", targets: [layer], summary: "")
        let chat = AgentChatModel(backend: backend)
        #expect(document.installChatPresentationForTesting(chat))
        let run = UUID()
        chat.consume(.init(runID: run, documentID: chat.documentID, revision: 0, value: .stage(.waitingForApproval)))
        chat.consume(.init(runID: run, documentID: chat.documentID, revision: 0, value: .approval(AgentToolCompletion(
            key: .init(runID: run, index: 1), operationID: "layer.opacity.set", arguments: .object([:]), expectedRevision: nil,
            outcome: .needsApproval(approvalID: "a1", effect: "reversible_edit", scope: "layer.opacity.set")))))
        let (_, canvas) = try studioCanvas(document)
        #expect(canvas.subviews.contains { $0 is AgentPermissionHostingView })
        let model = document.proposalModel
        let before = try document.engine.projectJson()
        #expect(chat.protectionQuestion != nil && chat.isPermissionQuestionVisible && model.isCardVisible)
        #expect(canvas.onProposalEscape?() == true)
        #expect(!chat.isPermissionQuestionVisible && chat.protectionQuestion != nil && model.isCardVisible)
        #expect(chat.stage == .waitingForApproval, "Escape never denies")
        #expect(canvas.onProposalEscape?() == true)
        #expect(!model.isCardVisible && model.hasProposal)
        #expect(try document.engine.projectJson() == before)
        await model.discard()
    }
    /// #508: the floating permission card takes the clicks on it, through the
    /// unflipped canvas's own hit-testing, and nowhere else (not its mirror image).
    @Test func permissionCardTakesClicksOnlyWhereItIsDrawn() throws {
        let (document, layer, directory) = try fixture()
        defer { document.close(); try? FileManager.default.removeItem(at: directory) }
        let backend = ChatPresentationBackend()
        let lifecycle = document.engine.documentLifecycleControl()
        backend.documentID = lifecycle.documentId()
        backend.incarnation = UUID(uuidString: lifecycle.incarnationId())
        backend.approvalDetails = .init(reasonCode: "policy.protected_layer", targets: [layer], summary: "")
        let chat = AgentChatModel(backend: backend)
        #expect(document.installChatPresentationForTesting(chat))
        let run = UUID()
        chat.consume(.init(runID: run, documentID: chat.documentID, revision: 0, value: .stage(.waitingForApproval)))
        chat.consume(.init(runID: run, documentID: chat.documentID, revision: 0, value: .approval(AgentToolCompletion(
            key: .init(runID: run, index: 1), operationID: "layer.opacity.set", arguments: .object([:]), expectedRevision: nil,
            outcome: .needsApproval(approvalID: "a1", effect: "reversible_edit", scope: "layer.opacity.set")))))
        let (_, canvas) = try studioCanvas(document)
        let surface = try #require(canvas.superview)
        #expect(!canvas.isFlipped)
        let overlay = try #require(canvas.subviews.first { $0 is AgentPermissionHostingView } as? AgentPermissionHostingView)
        #expect(overlay.isFlipped)
        // Supply the card's geometry in the overlay's top-left-origin space.
        let card = CGRect(x: overlay.bounds.width - 132, y: 12, width: 120, height: 60)
        chat.permissionCardBounds = card
        // The card sits at the top right: in the canvas's unflipped space, the
        // coordinates AppKit hit-tests in, its centre is near the top edge.
        let onCard = canvas.convert(NSPoint(x: card.midX, y: card.midY), from: overlay)
        #expect(onCard.y > canvas.bounds.midY, "the card is drawn at the top")
        #expect(overlay.takesClick(at: onCard), "a click on the card reaches it")
        let mirrored = NSPoint(x: onCard.x, y: canvas.bounds.height - onCard.y)
        #expect(!overlay.takesClick(at: mirrored))
        #expect(canvas.hitTest(surface.convert(mirrored, from: canvas)) === canvas, "the mirrored spot reaches the map")
        let middle = NSPoint(x: canvas.bounds.midX, y: canvas.bounds.midY)
        #expect(canvas.hitTest(surface.convert(middle, from: canvas)) === canvas)
        // Hidden, the card takes no clicks at all.
        chat.hidePermissionQuestion()
        #expect(!overlay.takesClick(at: onCard))
        #expect(canvas.hitTest(surface.convert(onCard, from: canvas)) === canvas)
    }
    @Test func affectedEditShowsOutOfDateAndMissingHumanContextCannotReprepare() async throws {
        let (document, layer, directory) = try fixture()
        defer { document.close(); try? FileManager.default.removeItem(at: directory) }
        try await stage(document, layer: layer, id: "affected-card")
        document.undoManager?.beginUndoGrouping()
        #expect(document.performEngineEdit("Manual opacity") { try $0.setLayerOpacity(id: layer, opacity: 0.7) })
        document.undoManager?.endUndoGrouping()
        let model = document.proposalModel
        model.refreshStatus(); try await settle(model)
        #expect(model.isOutOfDate && model.hasProposal && !model.hasComparison && !model.canApply)
        let (_, canvas) = try studioCanvas(document)
        let before = try document.engine.projectJson()
        #expect(canvas.onProposalEscape?() == true)
        #expect(!model.isCardVisible && model.hasProposal)
        #expect(try document.engine.projectJson() == before)
        model.showCard()
        await model.reprepare()
        #expect(model.message?.contains("original human request") == true)
        #expect(try document.engine.projectJson() == before)
        #expect(model.record?.operationID == "affected-card")
        await model.discard()
    }
    @Test func retiredEngineReceiptCannotKeepAdvertisingAvailableRows() async throws {
        let (document, layer, directory) = try fixture()
        defer { document.close(); try? FileManager.default.removeItem(at: directory) }
        try await stage(document, layer: layer, id: "retired-applied-card")
        let model = document.proposalModel
        await model.apply()
        #expect(model.status?.rows.first?.revertState == "available")
        let before = try document.engine.projectJson()
        let revision = document.engine.revision()
        let undo = document.undoManager?.undoActionName
        let engine = document.engine
        // Actual bounded ledger retirement, without a document replacement or
        // a new history edit. No fabricated status/error enters the adapter.
        try await Task.detached {
            for index in 0..<64 {
                let id = "retire-old-receipt-\(index)"
                let arguments: JSONValue = .object(["operation_id": .string(id), "title": .string("Unapplied"),
                    "rationale": .string("Retire an old receipt"), "base_revision": .number(Double(revision)),
                    "steps": .array([.object(["operation": .string("layer.opacity.set"), "arguments": .object([
                        "layer_id": .string(layer), "opacity": .number(0.6)])])])])
                let staged = Outcome.decode(try engine.invoke(operationId: "agent.proposal.begin",
                    argumentsJson: arguments.jsonText, expectedRevision: revision, idempotencyKey: nil))
                #expect(staged.tag == "success")
                let discarded = Outcome.decode(try engine.invoke(operationId: "agent.proposal.cancel",
                    argumentsJson: JSONValue.object(["operation_id": .string(id)]).jsonText, expectedRevision: nil, idempotencyKey: nil))
                #expect(discarded.tag == "success")
            }
        }.value
        model.refreshStatus(); try await settle(model)
        #expect(model.hasAppliedCard && model.status == nil)
        #expect(model.message?.contains("Unknown proposal") == true)
        await model.revert(rowID: 0)
        #expect(try engine.projectJson() == before && engine.revision() == revision)
        #expect(document.undoManager?.undoActionName == undo)
    }
    @Test func unrelatedEditCreatesFreshRenderedCandidateAndKeepsTheOldBaseImmutable() async throws {
        let (document, layer, directory) = try fixture()
        defer { document.close(); try? FileManager.default.removeItem(at: directory) }
        document.undoManager?.beginUndoGrouping()
        document.importFile(at: directory.appendingPathComponent("trail.geojson"))
        document.undoManager?.endUndoGrouping()
        let other = try #require(document.engine.listLayers().first { $0.id != layer }).id
        try await stage(document, layer: layer, id: "unrelated-card")
        let oldBase = try #require(document.proposalModel.record).baseRevision
        document.undoManager?.beginUndoGrouping()
        #expect(document.performEngineEdit("Other layer opacity") { try $0.setLayerOpacity(id: other, opacity: 0.2) })
        document.undoManager?.endUndoGrouping()
        let revision = document.engine.revision()
        let model = document.proposalModel
        model.refreshStatus()
        #expect(!model.canApply && model.image == nil)
        try await settle(model)
        #expect(model.record?.operationID != "unrelated-card")
        #expect(model.record?.baseRevision == revision)
        #expect(model.hasComparison && model.canApply)
        let old = Outcome.decode(try document.engine.invoke(operationId: "agent.proposal.get", argumentsJson: #"{"operation_id":"unrelated-card"}"#, expectedRevision: nil, idempotencyKey: nil))
        if case .success(_, let record, _) = old {
            #expect(record["state"]?.stringValue == "discarded")
            #expect(record["base_revision"] == .integer(Int64(oldBase)))
        } else { Issue.record("Actual old immutable record must remain inspectable") }
        await model.apply()
        #expect(document.engine.listLayers().first { $0.id == other }?.opacity == 0.2)
        #expect(document.engine.listLayers().first { $0.id == layer }?.opacity == 0.5)
    }
    @Test func riversQuestionCannotAuthorizeLakesProposal() async throws {
        let (document, rivers, directory) = try fixture()
        defer { document.close(); try? FileManager.default.removeItem(at: directory) }
        let manager = try #require(document.undoManager)
        manager.beginUndoGrouping()
        document.importFile(at: directory.appendingPathComponent("trail.geojson"))
        manager.endUndoGrouping()
        let lakes = try #require(document.engine.listLayers().first { $0.id != rivers }).id
        document.state.selectedLayerIDs = [rivers]
        let subject = StudioAskSubject(document: document, layout: nil)
        #expect(subject.matches(document) && subject.targets == [rivers])
        let before = try document.engine.projectJson()
        let reply = try stageCompletion(document, layer: lakes, id: "lakes-instead")
        let request = ProposalRequestContext(humanRequest: "What is selected?", runID: reply.key.runID,
            documentID: subject.payload.documentID, incarnation: subject.incarnation, targetLayerIDs: try #require(subject.targets))
        let model = document.proposalModel
        model.accept(reply, expectedIncarnation: subject.incarnation, context: request)
        try await settle(model)
        #expect(model.requiredTargetsMismatch && !model.canApply && model.isOutOfDate)
        await model.apply()
        #expect(try document.engine.projectJson() == before)
        #expect(document.state.selectedLayerIDs == [rivers])
        await model.discard()
        #expect(!model.requiredTargetsMismatch)
    }

    @Test func refreshRequiresTheSameRuleAndOnlyTheReviewedWidth() throws {
        func style(_ width: Double, filter: String = "kind = 1", ink: String = "#112233") throws -> JSONValue {
            try JSONValue.parse("""
                {"rules":[{"filter":"\(filter)","symbol":{"layers":[{"type":"stroke","width":\(width),"color":"\(ink)"}]}}]}
                """)
        }
        let before = try style(1), after = try style(1.2)
        let newInk = try style(1, ink: "#224466")
        #expect(ProposalRefreshReview.widths(before: before, after: after, current: newInk)?.target == 1.2)
        let changed = try style(1, filter: "kind = 2")
        #expect(ProposalRefreshReview.widths(before: before, after: after, current: changed) == nil)
        let missing = try JSONValue.parse(#"{"rules":[{"symbol":{"layers":[]}}]}"#)
        #expect(ProposalRefreshReview.widths(before: before, after: after, current: missing) == nil)
        let mixed = try style(1.2, ink: "#224466")
        #expect(ProposalRefreshReview.widths(before: before, after: mixed, current: newInk) == nil)
    }

    @Test func reprepareKeepsPrivateFirmsStepsOutOfChatWithoutDiscardingTheReview() async throws {
        let (document, layer, directory) = try fixture()
        defer { document.close(); try? FileManager.default.removeItem(at: directory) }
        let backend = ChatPresentationBackend()
        let incarnation = document.engine.documentLifecycleControl().incarnationId()
        backend.documentID = document.engine.documentId()
        backend.incarnation = UUID(uuidString: incarnation)
        let chat = AgentChatModel(backend: backend)
        #expect(document.installChatPresentationForTesting(chat))
        chat.composer = "Unrelated draft"
        let revision = document.engine.revision()
        func rename(_ name: String) -> JSONValue {
            .object(["operation": .string("layer.name.set"),
                     "arguments": .object(["layer_id": .string(layer), "name": .string(name)])])
        }
        let name = "https://firms.modaps.eosdis.nasa.gov/api/area/csv/test-only/VIIRS/world/1"
        let arguments: JSONValue = .object([
            "operation_id": .string("private-rename"), "base_revision": .number(Double(revision)),
            "title": .string("Rename trail"), "rationale": .string("Use the source name."),
            "steps": .array([rename(name)])
        ])
        let outcome = Outcome.decode(try document.engine.invoke(operationId: "agent.proposal.begin",
            argumentsJson: arguments.jsonText, expectedRevision: revision, idempotencyKey: nil))
        let completion = AgentToolCompletion(key: .init(runID: UUID(), index: 1), operationID: "agent.proposal.begin",
            arguments: arguments, expectedRevision: revision, outcome: outcome)
        let context = ProposalRequestContext(humanRequest: "Use the source name", runID: completion.key.runID,
            documentID: backend.documentID, incarnation: incarnation, targetLayerIDs: [layer])
        let model = document.proposalModel
        model.accept(completion, expectedIncarnation: incarnation, context: context)
        try await settle(model)
        let review = try #require(model.review)
        let replay = try #require(model.record?.replay)
        await model.reprepare()
        #expect(model.message == CatalogFirmsReport.keyHint && model.review == review)
        #expect(chat.rows.isEmpty && !chat.busy && backend.prepareCalls == 0)
        #expect(chat.composer == "Unrelated draft" && document.engine.revision() == revision)

        let safe = ProposalReplay(previousID: replay.previousID, steps: [rename("Trail")], alternative: nil)
        #expect(AgentChatModel.ReprepareRequest(context, revision: revision, replay: safe) != nil)
        let alternate = ProposalReplay(previousID: replay.previousID, steps: safe.steps, alternative: replay.steps)
        #expect(AgentChatModel.ReprepareRequest(context, revision: revision, replay: alternate) == nil)
        await model.discard()
    }

    @Test func removingTheOriginalLayerCannotReprepareAgainstItsReplacement() async throws {
        let (document, layer, directory) = try fixture()
        defer { document.close(); try? FileManager.default.removeItem(at: directory) }
        let completion = try stageCompletion(document, layer: layer, id: "removed-target")
        let incarnation = document.engine.documentLifecycleControl().incarnationId()
        let request = ProposalRequestContext(humanRequest: "Make this trail lighter", runID: completion.key.runID,
            documentID: document.engine.documentId(), incarnation: incarnation, targetLayerIDs: [layer])
        let model = document.proposalModel
        model.accept(completion, expectedIncarnation: incarnation, context: request)
        try await settle(model)
        model.hideCard()
        let undo = try #require(document.undoManager)
        undo.beginUndoGrouping()
        defer { undo.endUndoGrouping() }
        try document.engine.removeLayer(id: layer)
        let other = try document.engine.importVector(path: directory.appendingPathComponent("trail.geojson").path,
                                                      name: "trail")
        #expect(other.id != layer)
        document.state.refresh(from: document.engine)
        document.state.selectedLayerIDs = [other.id]
        let project = try document.engine.projectJson()
        model.showCard()
        try await settle(model)
        await model.reprepare(confirming: model.refreshReview)
        #expect(model.message?.contains("deleted") == true)
        #expect(!model.canApply && model.record?.operationID == "removed-target")
        #expect(try document.engine.projectJson() == project && !document.chatModel.busy)
        await model.discard()
    }

    @Test func capturedHumanContextKeepsStableTargetsAndRejectsForeignRunAndIncarnation() async throws {
        let (document, layer, directory) = try fixture()
        defer { document.close(); try? FileManager.default.removeItem(at: directory) }
        let completion = try stageCompletion(document, layer: layer, id: "trusted-context")
        let incarnation = document.engine.documentLifecycleControl().incarnationId()
        let goal = "Make this map easier to read"
        let context = ProposalRequestContext(humanRequest: goal, runID: completion.key.runID, documentID: document.engine.documentId(), incarnation: incarnation, targetLayerIDs: [layer])
        document.proposalModel.accept(completion, expectedIncarnation: incarnation, context: context)
        try await settle(document.proposalModel)
        #expect(document.proposalModel.requestContext == context)
        document.chatModel.composer = "Unrelated latest text"
        #expect(document.proposalModel.requestContext?.humanRequest == goal)
        #expect(document.proposalModel.requestContext?.targetLayerIDs == [layer])
        let foreign = ProposalRequestContext(humanRequest: "Forged goal", runID: UUID(), documentID: context.documentID, incarnation: incarnation, targetLayerIDs: [layer])
        document.proposalModel.accept(completion, expectedIncarnation: incarnation, context: foreign)
        try await settle(document.proposalModel)
        #expect(document.proposalModel.requestContext == nil)
        await document.proposalModel.discard()
    }
}

extension AgentProposalTests {
    @Test func guardedMenuApplyCompareAndEscapeKeepActualProposalAndOneNativeUndo() async throws {
        let (document, layer, directory) = try fixture()
        defer { document.close(); try? FileManager.default.removeItem(at: directory) }
        try await stage(document, layer: layer, id: "507-shortcuts")
        let defaults = try #require(UserDefaults(suiteName: "507-proposal-\(UUID())"))
        let controller = MapWindowController(document: document, preferences: defaults)
        document.addWindowController(controller)
        let window = try #require(controller.window)
        window.makeFirstResponder(controller.canvas?.view)
        let proposal = document.proposalModel
        let original = try document.engine.projectJson(), revision = document.engine.revision()
        let before = proposal.showingAfter
        controller.toggleAssistantComparison(nil)
        #expect(proposal.showingAfter != before && document.engine.revision() == revision)
        controller.askAssistant(nil)
        let focusedOverlay = try #require(controller.canvas?.assistantOverlay)
        try await settleActivityToolbar(focusedOverlay)
        #expect(window.firstResponder === composerFields(focusedOverlay).first)
        controller.cancelOperation(nil) // hides composer only
        controller.cancelOperation(nil) // hides card only
        #expect(proposal.hasProposal && !proposal.isCardVisible && !controller.composerPresentation.isPresented)
        #expect(proposal.image == nil && !proposal.hasComparison && !proposal.canApply)
        #expect(!controller.acceptsAssistantProposalShortcut)
        controller.applyAssistantProposal(nil)
        await Task.yield()
        #expect(try document.engine.projectJson() == original)
        controller.askAssistant(nil)
        try await settleActivityToolbar(try #require(controller.canvas?.assistantOverlay))
        let assistantOverlay = try #require(controller.canvas?.assistantOverlay)
        let field = try #require(composerFields(assistantOverlay).first)
        window.makeFirstResponder(field)
        let comparison = proposal.showingAfter
        controller.toggleAssistantComparison(nil); controller.applyAssistantProposal(nil)
        #expect(proposal.showingAfter == comparison && document.engine.revision() == revision && proposal.hasProposal)
        // No Cmd-Return handler remains on the canvas/card to bypass this text owner.
        field.keyDown(with: try composerKey(36, "\r", modifiers: [.command], window: window))
        #expect(document.engine.revision() == revision && proposal.hasProposal)
        window.makeFirstResponder(controller.canvas?.view)
        // A retained proposal is not necessarily visible. Escape leaves it
        // recoverable without granting a hidden comparison shortcut authority.
        let apply = NSMenuItem(title: "Apply", action: #selector(MapWindowController.applyAssistantProposal(_:)), keyEquivalent: "")
        #expect(!controller.validateMenuItem(apply))
        controller.toggleAssistantComparison(nil)
        #expect(proposal.showingAfter == comparison)
        controller.applyAssistantProposal(nil)
        await Task.yield()
        #expect(proposal.hasProposal && !proposal.isBusy && document.engine.revision() == revision)
        proposal.showCard()
        #expect(controller.validateMenuItem(apply))
        controller.applyAssistantProposal(nil)
        let deadline = ContinuousClock.now + .seconds(15)
        while (proposal.isBusy || !proposal.hasAppliedCard), ContinuousClock.now < deadline { try await Task.sleep(for: .milliseconds(10)) }
        #expect(proposal.hasAppliedCard && document.engine.revision() == revision + 1)
        #expect(document.engine.listLayers().first { $0.id == layer }?.opacity == 0.5)
        document.undoManager?.undo()
        #expect(document.engine.listLayers().first { $0.id == layer }?.opacity == 1)
        #expect(document.engine.revision() == revision + 2)
        #expect(window.isVisible == false)
    }
}

extension AgentProposalTests {
    @Test(arguments: [false, true], [false, true])
    func actualCanvasEscapeKeepsProposalUnderEachCompactPanelOrItsPendingRefusal(showingInspector: Bool, pendingDraft: Bool) async throws {
        let (document, layer, directory) = try fixture()
        defer { document.close(); try? FileManager.default.removeItem(at: directory) }
        document.state.selectedLayerIDs = [layer]
        try await stage(document, layer: layer, id: "507-canvas-escape")
        let defaults = try #require(UserDefaults(suiteName: "507-canvas-escape-\(UUID())"))
        let controller = MapWindowController(document: document, preferences: defaults,
            initialRenameID: showingInspector ? nil : layer)
        document.addWindowController(controller)
        let window = try #require(controller.window)
        let canvas = try #require(controller.canvas?.view as? MapCanvasView)
        let assistant = try #require(controller.canvas?.assistantOverlay)
        let shell = try #require(window.contentViewController as? MapShellContainer)
        window.setFrame(NSRect(x: 0, y: 0, width: 800, height: 500), display: false)
        controller.applyShellLayout()
        if showingInspector { controller.showInspector(tab: .style) }
        else { controller.toggleLayersSidebar(nil) }
        let target: MapShellOverlay = showingInspector ? .inspector : .layers
        controller.askAssistant(nil); try await settleActivityToolbar(assistant)
        let composer = try #require(composerFields(assistant).first)
        #expect(window.firstResponder === composer && controller.overlay == target)
        let composerUndo = composer.typingUndo; composerUndo.groupsByEvent = false
        composerUndo.beginUndoGrouping()
        composer.insertText("Unsent map request", replacementRange: NSRange(location: 0, length: composer.string.utf16.count))
        composer.breakUndoCoalescing(); composerUndo.endUndoGrouping()
        composer.setSelectedRange(NSRange(location: 3, length: 4))
        var rawField: NSTextView?
        var rawValue: String?, rawSelection: NSRange?, rawUndo: UndoManager?
        if pendingDraft {
            func fields(_ view: NSView) -> [NSTextView] {
                (view as? NSTextView).map { [$0] } ?? view.subviews.flatMap(fields)
            }
            let label = showingInspector ? "Zoomed in" : "Layer name"
            let field = try #require(fields(shell.view).first { $0.accessibilityLabel() == label })
            #expect(window.makeFirstResponder(field))
            let undo = try #require(field.undoManager); undo.groupsByEvent = false
            undo.beginUndoGrouping()
            field.insertText(showingInspector ? "-" : "Unaccepted Layers draft",
                replacementRange: NSRange(location: 0, length: field.string.utf16.count))
            field.breakUndoCoalescing(); undo.endUndoGrouping()
            field.setSelectedRange(NSRange(location: 1, length: 0))
            rawField = field; rawValue = field.string; rawSelection = field.selectedRange(); rawUndo = undo
            #expect(document.inspectorEdits.hasPendingEdits && undo.canUndo)
            // Existing focus-move guards retain the raw owner; do not yield to
            // observation/reparenting before the real canvas Escape admission.
            controller.askAssistant(nil)
        }
        #expect(window.makeFirstResponder(canvas))
        #expect(window.firstResponder === canvas && controller.overlay == target)
        let proposal = document.proposalModel
        let id = proposal.record?.operationID, beforeImage = proposal.beforeImage, afterImage = proposal.afterImage
        let revision = document.engine.revision(), project = try document.engine.projectJson()
        let history = document.undoManager?.undoActionName, dirty = document.isDocumentEdited
        let chat = document.chatModel
        let rows = chat.rows, stage = chat.stage
        let question = chat.question?.question, questionGeneration = chat.questionGeneration
        let busy = chat.busy, stopping = chat.stopping
        #expect(proposal.isCardVisible && proposal.hasComparison && controller.composerPresentation.isPresented)
        canvas.keyDown(with: try composerKey(53, "\u{1b}", window: window))
        if pendingDraft {
            #expect(controller.overlay == target && controller.transitionRefusal != nil)
            #expect(document.inspectorEdits.hasPendingEdits)
            let field = try #require(rawField), undo = try #require(rawUndo)
            #expect(field.string == rawValue && field.selectedRange() == rawSelection)
            #expect(field.undoManager === undo && undo.canUndo)
        } else {
            #expect(controller.overlay == nil && controller.transitionRefusal == nil)
        }
        #expect(window.firstResponder === canvas && controller.composerPresentation.isPresented)
        #expect(composer.string == "Unsent map request" && chat.composer == "Unsent map request")
        #expect(composer.selectedRange() == NSRange(location: 3, length: 4))
        #expect(composer.typingUndo === composerUndo && composerUndo.canUndo)
        #expect(proposal.record?.operationID == id && proposal.hasProposal && proposal.isCardVisible)
        #expect(proposal.beforeImage === beforeImage && proposal.afterImage === afterImage && proposal.hasComparison)
        #expect(chat.rows == rows && chat.stage == stage)
        #expect(chat.question?.question == question && chat.questionGeneration == questionGeneration)
        #expect(chat.busy == busy && chat.stopping == stopping)
        #expect(document.engine.revision() == revision && document.undoManager?.undoActionName == history)
        #expect(document.isDocumentEdited == dirty && document.undoManager?.groupingLevel == 0)
        #expect(try document.engine.projectJson() == project)
        if !pendingDraft {
            // With no shell transient left, the same actual canvas delivery
            // retains the existing card-only hide, without discarding its slot.
            canvas.keyDown(with: try composerKey(53, "\u{1b}", window: window))
            #expect(!proposal.isCardVisible && proposal.hasProposal && !proposal.hasComparison && proposal.hasPreparedComparison)
            #expect(controller.composerPresentation.isPresented && chat.composer == "Unsent map request")
            #expect(chat.question?.question == question && chat.stopping == stopping)
            #expect(document.engine.revision() == revision && document.undoManager?.undoActionName == history)
            #expect(try document.engine.projectJson() == project)
        }
        #expect(!window.isVisible)
    }
}
