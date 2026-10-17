// Better Cartography — proprietary, see app/LICENSE.
import AppKit
@testable import CartoAgent
import CartoEngine
import FoundationModels
import SwiftUI
import Testing

/// Actual Engine + native router + Runner + SDK fake provider. These deterministic
/// boundary checks are not real-model or hardware qualification.
@MainActor @Suite(ConversationFixtureLifetime(), .serialized, .timeLimit(.minutes(1)))
struct NativeAgentChatTests {
    private func directory() throws -> URL {
        let url = FileManager.default.temporaryDirectory.appendingPathComponent("Chat45-\(UUID())")
        try FileManager.default.createDirectory(at: url, withIntermediateDirectories: true)
        try #require(ConversationFixtureScope.current).own(url)
        return url
    }
    private func eventually(model: AgentChatModel? = nil, _ check: @MainActor () -> Bool) async throws {
        let deadline = ContinuousClock.now + .seconds(10)
        while !check(), ContinuousClock.now < deadline { try await Task.sleep(for: .milliseconds(10)) }
        let rows = model?.rows.map { "\($0.kind): \($0.text.prefix(160))" }.joined(separator: " | ") ?? "no model"
        #expect(check(), "stage=\(String(describing: model?.stage)), activity=\(model?.activity ?? "none"), busy=\(String(describing: model?.busy)), stopping=\(String(describing: model?.stopping)), history=\(String(describing: model?.loadingHistory)), error=\(model?.unavailable ?? "none"), rows=\(rows)")
    }
    @MainActor private final class GenerationProbe {
        var provider: FakeModelProvider?
        // Actual SDK executor entry, rather than assuming a partial text fragment
        // is delivered before a delayed turn completes on this SDK version.
        var started: Bool { provider?.lastInstructions != nil && (provider?.model.turnsPlayed ?? 0) > 0 }
    }

    private func model(document: MapDocument, root: URL, script: [FakeTurn], probe: GenerationProbe? = nil,
                       settings: AgentChatSettings? = nil, preparationGate: ComposerPreparationGate? = nil,
                       preparationProbe: ComposerPreparationProbe? = nil,
                       skillLibrary: BundledSkillLibrary? = nil) async throws -> AgentChatModel {
        let identity = ModelIdentity(reference: .init(kind: .mlx, repo: "test/chat45", revision: "pinned"), runtime: "fake", weightsBytes: 0)
        let provider = FakeModelProvider(model: FakeLanguageModel(script: script, capabilities: [.toolCalling, .guidedGeneration]), identity: identity)
        probe?.provider = provider
        let coordinator = ResourceCoordinator(profile: .higher, pressure: FakeMemoryPressureSource(), thermal: FakeThermalStateSource())
        let profile = ModelProfile(id: "test-chat45", name: "Protocol test profile", text: identity.reference, vision: nil)
        let session = DocumentConversationSession(service: ConversationService(rootDirectory: root), jobs: NoJobOutcomes())
        // Existing preview regressions keep an explicit host-selected preview.
        // New beta tests inject their own full/default preference below.
        let defaultsName = "ChatScope-\(UUID())"
        let defaults = try #require(UserDefaults(suiteName: defaultsName))
        let selectedSettings = settings ?? AgentChatSettings(defaults: defaults)
        if settings == nil { selectedSettings.mode = .interactivePreview }
        defaults.removePersistentDomain(forName: defaultsName)
        let backend = NativeAgentChatBackend(document: document, coordinator: coordinator, session: session,
                                              settings: selectedSettings,
                                              prepareProfile: { coordinator in
            if let preparationGate { await preparationGate.wait() }
            try await coordinator.ensureProvider(provider, role: .text); return profile
        }, skillLibrary: skillLibrary)
        let scope = try #require(ConversationFixtureScope.current)
        if let preparationGate { scope.beforeStop { await preparationGate.release() } }
        let tracked = FixtureBackend(backend: backend, session: session, coordinator: coordinator, scope: scope,
            preparationProbe: preparationProbe)
        let model = AgentChatModel(backend: tracked)
        scope.beforeStop { await MainActor.run { tracked.closed = true; model.invalidate(closing: true) } }
        scope.whenQuiescent { session.forget() }
        return model
    }

    @Test func betaDefaultReachesHistoryAndScopeChangeReplacesCachedRunner() async throws {
        let root = try directory()
        let defaultsName = "BetaScope-\(UUID())"
        let defaults = try #require(UserDefaults(suiteName: defaultsName))
        defer { defaults.removePersistentDomain(forName: defaultsName) }
        let settings = AgentChatSettings(defaults: defaults)
        #expect(settings.capabilityScope == .full)
        let document = MapDocument(); defer { document.close() }
        let layer = try lineFixture(document: document, root: root)
        let revision = document.engine.revision()
        let chat = try await model(document: document, root: root.appendingPathComponent("history"), script: [
            FakeTurn(steps: [.toolCall(name: "document_history_undo", argumentsJSON: "{}")]),
            FakeTurn(steps: [.text("The engine undid the import.")]),
            FakeTurn(steps: [.toolCall(name: "layer_tree_list", argumentsJSON: "{}")]),
            FakeTurn(steps: [.text("The preview inspected the layers.")]),
            FakeTurn(steps: [.toolCall(name: "document_history_redo", argumentsJSON: "{}")]),
            FakeTurn(steps: [.text("The engine redid the import.")]),
        ], settings: settings)
        chat.composer = "Undo the import"; chat.send()
        try await eventually(model: chat) { !chat.busy }
        #expect(document.engine.listLayers().isEmpty)
        #expect(document.engine.revision() == revision + 1)
        #expect(chat.selectedCapabilityScopeName == AgentCapabilityScope.full.name)
        #expect(chat.rows.contains { $0.kind == .verified && $0.text.contains("document.history.undo") })
        let conversation = chat.conversationID
        settings.mode = .interactivePreview
        chat.composer = "List the layers"; chat.send()
        try await eventually(model: chat) { !chat.busy }
        #expect(chat.conversationID == conversation)
        #expect(chat.selectedCapabilityScopeName == AgentCapabilityScope.interactivePreview.name)
        #expect(document.engine.revision() == revision + 1)
        settings.mode = .full
        chat.composer = "Redo the import"; chat.send()
        try await eventually(model: chat) { !chat.busy }
        #expect(chat.conversationID == conversation)
        #expect(chat.selectedCapabilityScopeName == AgentCapabilityScope.full.name)
        #expect(document.engine.listLayers().contains { $0.id == layer })
        #expect(document.engine.revision() == revision + 2)
    }

    private func lineFixture(document: MapDocument, root: URL) throws -> String {
        let source = root.appendingPathComponent("river.geojson")
        try #"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{"name":"River"},"geometry":{"type":"LineString","coordinates":[[0,0],[1,1]]}}]}"#
            .write(to: source, atomically: true, encoding: .utf8)
        let layer = try document.engine.importVector(path: source.path, name: "River")
        document.state.refresh(from: document.engine)
        return layer.id
    }

    private func save(_ document: MapDocument, to destination: URL) async throws {
        document.fileType = "com.bettercartography.bcarto.project"
        try await withCheckedThrowingContinuation { (continuation: CheckedContinuation<Void, any Error>) in
            document.save(to: destination, ofType: "com.bettercartography.bcarto.project", for: .saveOperation) { error in
                if let error { continuation.resume(throwing: error) }
                else { continuation.resume() }
            }
        }
    }

    @Test func nativeHistoryImportStopsBothSameUUIDChatsBeforeRetainingConstraints() async throws {
        let root = try directory()
        let history = root.appendingPathComponent("history")
        let document = MapDocument(); let duplicate = MapDocument()
        let controller = NSDocumentController.shared
        controller.addDocument(document); controller.addDocument(duplicate)
        defer {
            document.close(); duplicate.close()
            controller.removeDocument(document); controller.removeDocument(duplicate)
        }
        _ = try lineFixture(document: document, root: root)
        let service = ConversationService(rootDirectory: history)
        let parent = document.engine.documentLifecycleControl().documentId()
        let (originalStore, _) = try service.store(for: parent, parentDocumentID: nil,
            currentRevision: document.engine.revision(), jobs: NoJobOutcomes(), packagePath: nil)
        ConversationFixtureScope.current?.track(originalStore)
        let originalConversation = try originalStore.createConversation(title: "Original constraints")
        let event = try originalStore.record(.init(conversationID: originalConversation, kind: .userPrompt, text: "Keep my labels"))
        _ = try originalStore.setConstraint(conversationID: originalConversation, text: "Keep my labels", sourceEventID: event)
        _ = document.engine.forkDocumentIdentity()
        let package = root.appendingPathComponent("same-history-copy.bcarto")
        try await save(document, to: package)
        try duplicate.read(from: package, ofType: "com.bettercartography.bcarto.project")
        let id = document.engine.documentLifecycleControl().documentId()
        #expect(duplicate.engine.documentLifecycleControl().documentId() == id && id != parent)
        let script = [
            FakeTurn(steps: [.delay(.seconds(30)), .text("Late result")]),
            FakeTurn(steps: [.toolCall(name: "layer_tree_list", argumentsJSON: "{}")]),
            FakeTurn(steps: [.text("The retained constraints allow inspection only.")]),
        ]
        let firstProbe = GenerationProbe(); let secondProbe = GenerationProbe()
        let firstChat = try await model(document: document, root: history, script: script, probe: firstProbe)
        let secondChat = try await model(document: duplicate, root: history, script: script, probe: secondProbe)
        #expect(document.installChatPresentationForTesting(firstChat))
        #expect(duplicate.installChatPresentationForTesting(secondChat))
        firstChat.composer = "Inspect this map"; firstChat.send()
        try await eventually(model: firstChat) { firstChat.busy && firstProbe.started }
        secondChat.composer = "Inspect this copy"; secondChat.send()
        try await eventually(model: secondChat) { secondChat.busy && secondProbe.started }
        let firstRevision = document.engine.revision(); let secondRevision = duplicate.engine.revision()
        let session = DocumentConversationSession(service: service, jobs: NoJobOutcomes())
        let historyController = ConversationHistoryController(session: session, engine: document.engine) { package.path }
        #expect(try await historyController.importFromParent() == 1)
        try await eventually(model: firstChat) { !firstChat.busy && !secondChat.busy }
        #expect(firstChat.stage == .cancelled && secondChat.stage == .cancelled)
        #expect(!AgentNativePreparationActivity.shared.isPreparing(documentID: id))
        #expect(document.engine.revision() == firstRevision && duplicate.engine.revision() == secondRevision)
        firstChat.newConversation(); secondChat.newConversation()
        firstChat.composer = "List this map's layers"; firstChat.send()
        secondChat.composer = "List this copy's layers"; secondChat.send()
        try await eventually(model: firstChat) { !firstChat.busy && !secondChat.busy }
        #expect(firstChat.retainedConstraints && secondChat.retainedConstraints)
        #expect(firstChat.capabilityScopeText.contains("inspection only") && secondChat.capabilityScopeText.contains("inspection only"))
        #expect(document.engine.revision() == firstRevision && duplicate.engine.revision() == secondRevision)
    }

    @Test func reprepareRunsTheTrustedGoalAgainAndReadsTheActualManualWidth() async throws {
        let root = try directory()
        let document = MapDocument(); defer { document.close() }
        let defaultsName = "ProposalReprepareScope-\(UUID())"
        let defaults = try #require(UserDefaults(suiteName: defaultsName))
        defer { defaults.removePersistentDomain(forName: defaultsName) }
        let settings = AgentChatSettings(defaults: defaults)
        settings.mode = .full // Proposal tools are outside the old preview-only fixture scope.
        let layer = try lineFixture(document: document, root: root)
        let laterSelection = try document.engine.importVector(path: root.appendingPathComponent("river.geojson").path, name: "Unrelated later selection")
        #expect(try document.engine.setSimpleStyle(layerId: layer, style: .init(
            fill: nil, stroke: .init(r: 0, g: 80, b: 180, a: 255), strokeWidth: 1)))
        document.state.refresh(from: document.engine)
        let originalRevision = document.engine.revision()
        func proposal(_ id: String, revision: UInt64) -> String {
            JSONValue.object(["operation_id": .string(id), "title": .string("Readable trail"),
                "rationale": .string("Compare a stronger stroke before applying."), "base_revision": .integer(Int64(revision)),
                // The real SDK schema represents this nested free-form value as JSON text;
                // ArgumentNormalizer still decodes it before the engine validates the step.
                "steps": .array([.object(["operation": .string("style.simple.set"), "arguments": .string(JSONValue.object([
                    "layer_id": .string(layer), "width": .number(2)]).jsonText)])])]).jsonText
        }
        let chat = try await model(document: document, root: root.appendingPathComponent("history"), script: [
            FakeTurn(steps: [.toolCall(name: "layer_tree_list", argumentsJSON: "{}")]),
            FakeTurn(steps: [.toolCall(name: "agent_proposal_begin", argumentsJSON: proposal("original-width", revision: originalRevision))]),
            FakeTurn(steps: [.toolCall(name: "finish", argumentsJSON: #"{"summary":"A proposal is staged; the map is unchanged.","outcome":"done"}"#)]),
            FakeTurn(steps: [.toolCall(name: "switch_phase", argumentsJSON: #"{"phase":"style_labels","reason":"Read style.simple.get for the original trail before proposing"}"#)]),
            FakeTurn(steps: [.toolCall(name: "style_simple_get", argumentsJSON: JSONValue.object(["layer_id": .string(layer)]).jsonText)]),
            FakeTurn(steps: [.toolCall(name: "agent_proposal_begin", argumentsJSON: proposal("current-width", revision: originalRevision + 1))]),
            FakeTurn(steps: [.toolCall(name: "finish", argumentsJSON: #"{"summary":"The fresh proposal uses the current width and still requires Apply.","outcome":"done"}"#)]),
        ], settings: settings)
        #expect(document.installChatPresentationForTesting(chat))
        let goal = "Make this trail easier to read"
        chat.composer = goal; chat.send()
        try await eventually(model: chat) { !chat.busy && document.proposalModel.hasComparison }
        let oldContext = try #require(document.proposalModel.requestContext)
        #expect(oldContext.humanRequest == goal && oldContext.targetLayerIDs == [layer])
        #expect(document.engine.revision() == originalRevision)
        document.undoManager?.beginUndoGrouping()
        #expect(document.performEngineEdit("Manual stroke width") {
            try $0.setSimpleStyle(layerId: layer, style: .init(
                fill: nil, stroke: .init(r: 0, g: 80, b: 180, a: 255), strokeWidth: 1.4))
        })
        document.undoManager?.endUndoGrouping()
        document.proposalModel.refreshStatus()
        try await eventually { !document.proposalModel.isBusy && document.proposalModel.isOutOfDate }
        let manualProject = try document.engine.projectJson()
        let style = Outcome.decode(try document.engine.invoke(operationId: "layer.style.get",
            argumentsJson: JSONValue.object(["layer_id": .string(layer)]).jsonText, expectedRevision: nil, idempotencyKey: nil))
        guard case .success(_, let actualStyle, _) = style else { Issue.record("Actual current style read failed"); return }
        chat.composer = "Unrelated latest composer text"
        document.state.selectedLayerIDs = [laterSelection.id]
        document.state.selectedFeatureLayerID = laterSelection.id; document.state.selectedFeatureIDs = [0]
        document.state.selectedLabel = SelectedLabel(layerID: laterSelection.id, featureID: 0)
        await document.proposalModel.reprepare()
        let attached = try #require(chat.activeSubmissionContext)
        #expect(attached.source == .proposalTargets([layer]) && attached.selectedLayerIDs == [layer])
        #expect(attached.selectedFeatureIDs.isEmpty && attached.selectedLabelIDs.isEmpty)
        try await eventually(model: chat) { !chat.busy && document.proposalModel.record?.operationID == "current-width" && document.proposalModel.hasComparison }
        let current = try #require(document.proposalModel.record)
        let context = try #require(document.proposalModel.requestContext)
        #expect(context.humanRequest == goal && context.targetLayerIDs == [layer] && context.runID != oldContext.runID)
        #expect(current.baseRevision == originalRevision + 1 && current.steps.first?.before == actualStyle)
        #expect(document.state.selectedLayerIDs == [laterSelection.id])
        #expect(chat.rows.contains { $0.kind == .verified && $0.runID == context.runID && $0.text.contains("style.simple.get") })
        #expect(try document.engine.simpleStyle(layerId: layer)?.strokeWidth == 1.4)
        #expect(try document.engine.projectJson() == manualProject, "both fresh runs stage without applying")
        #expect(document.undoManager?.undoActionName == "Manual stroke width")
        await document.proposalModel.discard()
    }

    /// #504 must deliver the actual Agent-origin commit to dirty/Undo state;
    /// Chat's verified-result reducer deliberately does not call changed/registerUndo.
    @Test func actualPreviewSimpleEditMirrorsNativeUndoAndSaveWithoutTouchingAnotherMap() async throws {
        let root = try directory()
        let document = MapDocument(); let other = MapDocument(); defer { document.close(); other.close() }
        let layer = try lineFixture(document: document, root: root)
        // Imported defaults may contain SQL. This constant-style edit/Undo check
        // starts from the actual constant-only representation that simpleStyle reads.
        #expect(try document.engine.setSimpleStyle(layerId: layer, style: .init(
            fill: nil, stroke: .init(r: 0, g: 80, b: 180, a: 255), strokeWidth: 1)))
        document.state.refresh(from: document.engine)
        let initial = try #require(try document.engine.simpleStyle(layerId: layer))
        let package = root.appendingPathComponent("preview-edited.bcarto")
        try await save(document, to: package)
        #expect(!document.isDocumentEdited)
        let baseline = document.engine.revision(); let otherRevision = other.engine.revision()
        let model = try await model(document: document, root: root.appendingPathComponent("history"), script: [
            FakeTurn(steps: [.toolCall(name: "style_simple_set", argumentsJSON: #"{"layer_id":"\#(layer)","width":0.25}"#)]),
            FakeTurn(steps: [.text("The engine changed this river's stroke width.")]),
        ])
        model.composer = "Make this river's stroke thinner"; model.send()
        try await eventually(model: model) { !model.busy }
        #expect(model.stage == .completed)
        #expect(try document.engine.simpleStyle(layerId: layer)?.strokeWidth == 0.25)
        #expect(document.engine.revision() == baseline + 1)
        #expect(model.rows.contains { $0.kind == .verified && $0.operationKey != nil && $0.text.contains("style.simple.set") })
        try await eventually(model: model) { document.isDocumentEdited && document.undoManager?.canUndo == true }
        #expect(other.engine.revision() == otherRevision && other.engine.listLayers().isEmpty)
        try await save(document, to: package)
        #expect(!document.isDocumentEdited)
        let reopened = Engine(); try reopened.openPackage(path: package.path)
        #expect(try reopened.simpleStyle(layerId: layer)?.strokeWidth == 0.25)
        #expect(reopened.documentId() == document.engine.documentId())
        document.undoManager?.undo()
        try await eventually(model: model) { document.engine.revision() == baseline + 2 }
        #expect(try document.engine.simpleStyle(layerId: layer) == initial)
        #expect(document.isDocumentEdited, "Chronological Undo away from the saved edit is dirty")
        #expect(other.engine.revision() == otherRevision)
    }

    @Test func firstNativeChatToolReadsTheFlushedActualSelection() async throws {
        let root = try directory()
        let document = MapDocument(); let other = MapDocument(); defer { document.close(); other.close() }
        let layer = try lineFixture(document: document, root: root)
        document.state.selectedLayerIDs = [layer]
        let revision = document.engine.revision()
        let historyRoot = root.appendingPathComponent("history")
        let model = try await model(document: document, root: historyRoot, script: [
            FakeTurn(steps: [.toolCall(name: "host_selection_get", argumentsJSON: "{}")]),
            FakeTurn(steps: [.text("The engine reported the actual selected river.")]),
        ])
        model.composer = "What is selected in this map?"; model.send()
        try await eventually { !model.busy }
        #expect(model.stage == .completed)
        let conversation = try #require(model.conversationID)
        let (store, _) = try ConversationService(rootDirectory: historyRoot).store(
            for: document.engine.documentLifecycleControl().documentId(), parentDocumentID: nil,
            currentRevision: revision, jobs: NoJobOutcomes(), packagePath: nil)
        ConversationFixtureScope.current?.track(store)
        let recorded = try #require(store.recentEvents(conversationID: conversation).first {
            $0.kind == .toolResult && $0.capabilityID == "host.selection.get"
        })
        let payload = try #require(recorded.payload)
        #expect(!payload.truncated)
        let outcome = try JSONDecoder().decode(Outcome.self, from: Data(payload.json.utf8))
        guard case .success(_, let result, _) = outcome else {
            Issue.record("The first actual selection tool did not succeed: \(outcome.tag)"); return
        }
        #expect(result["selected_layer_ids"] == .array([.string(layer)]))
        #expect(result["revision"] == .integer(Int64(revision)))
        #expect(result["stale"] == .array([]))
        #expect(document.engine.revision() == revision && other.engine.revision() == 0)
        #expect(other.engine.listLayers().isEmpty)
    }

    @Test func excludedModelWrapperCannotIssueAnEditThroughTheActualSDKCatalog() async throws {
        let root = try directory()
        let document = MapDocument(); defer { document.close() }
        let layer = try lineFixture(document: document, root: root)
        let before = try document.engine.projectJson(); let revision = document.engine.revision()
        let model = try await model(document: document, root: root.appendingPathComponent("history"), script: [
            FakeTurn(steps: [.toolCall(name: "capability_registry_run", argumentsJSON:
                #"{"id":"layer.style.set","arguments":{"layer_id":"\#(layer)","style":{}}}"#)]),
            FakeTurn(steps: [.text("Unsupported model claim")]),
        ])
        model.composer = "Use capability_registry_run to replace this layer's style"; model.send()
        try await eventually { !model.busy }
        #expect(document.engine.revision() == revision)
        #expect(try document.engine.projectJson() == before)
        #expect(!model.rows.contains { $0.kind == .verified && $0.text.contains("Style changed") })
        #expect(model.stage != .committing)
    }

    @Test func actualActiveConstraintKeepsPreviewChatReadOnly() async throws {
        let root = try directory()
        let document = MapDocument(); defer { document.close() }
        let layer = try lineFixture(document: document, root: root)
        // A deterministic trusted-host fixture event, never a model argument or
        // restored transcript. The normal exact #556 authorization path owns it.
        let request: JSONValue = .object([
            "operation_id": .string("agent.constraint.add"),
            "arguments": .object(["record": .object([
                "id": .string(""), "kind": .string("preserve_manual_labels"), "text": .string("Keep my labels"),
                "value": .null, "scope": .object([
                    "document_id": .string(document.engine.documentId()), "layer_ids": .array([]),
                    "region": .null, "stale_layer_ids": .array([]),
                ]),
                "provenance": .object([
                    "source": .string("user_explicit"), "event_id": .integer(9),
                    "stated_at_revision": .integer(Int64(document.engine.revision())),
                ]),
                "lifetime": .object(["kind": .string("document"), "expires_at_revision": .null]), "active": .bool(true),
            ])]),
            "expected_revision": .integer(Int64(document.engine.revision())), "idempotency_key": .string("fixture-user-event-9"),
        ])
        let receipt = try JSONValue.parse(document.engine.authorizeUserConstraintRequest(requestJson: request.jsonText, userEventId: 9))
        var authorized = try #require(request.objectValue)
        authorized["approval_id"] = try #require(receipt["approval_id"])
        #expect(Outcome.decode(try document.engine.invokeRequest(requestJson: JSONValue.object(authorized).jsonText)).tag == "success")
        let revision = document.engine.revision(); let before = try document.engine.projectJson()
        let model = try await model(document: document, root: root.appendingPathComponent("history"), script: [
            FakeTurn(steps: [.toolCall(name: "style_simple_set", argumentsJSON: #"{"layer_id":"\#(layer)","width":0.25}"#)]),
            FakeTurn(steps: [.text("The preview cannot edit a constrained map.")]),
            FakeTurn(steps: [.toolCall(name: "layer_tree_list", argumentsJSON: "{}")]),
            FakeTurn(steps: [.text("The constrained map still has its river layer.")]),
        ])
        model.composer = "Use style_simple_set to make this river's stroke thinner"; model.send()
        try await eventually { !model.busy }
        #expect(document.engine.revision() == revision)
        #expect(try document.engine.projectJson() == before)
        #expect(model.rows.contains { $0.kind == .verified && $0.text.contains("active constraints") && $0.text.contains("cannot edit") })
        #expect(!model.rows.contains { $0.kind == .verified && $0.text.contains("Style changed") })
        model.composer = "List this map's layers"; model.send()
        try await eventually { !model.busy }
        #expect(model.rows.contains { $0.kind == .verified && $0.text.contains("layer.tree.list") })
        #expect(document.engine.revision() == revision)
    }

    @Test func actualDocumentRunnerAndHostingPanelStreamVerifiedReadAndReopenHistoryWithoutRunning() async throws {
        let root = try directory()
        let first = MapDocument(); let other = MapDocument(); defer { first.close(); other.close() }
        try first.engine.newProject(name: "Same map"); try other.engine.newProject(name: "Same map")
        first.state.refresh(from: first.engine)
        let model = try await model(document: first, root: root, script: [
            FakeTurn(steps: [.toolCall(name: "layer_tree_list", argumentsJSON: "{}")]),
            FakeTurn(steps: [.text("The map has no layers.")])
        ])
        let _ = NSApplication.shared
        let host = NSHostingController(rootView: AgentChatPanel(model: model, document: first))
        host.loadView(); #expect(host.view.fittingSize.width >= 300)
        model.composer = "List this map's layers"; model.send()
        try await eventually { !model.busy }
        #expect(model.stage == .completed)
        #expect(model.rows.contains { $0.kind == .verified && $0.text.contains("layer.tree.list") && $0.operationKey != nil })
        #expect(model.rows.contains { $0.kind == .generated && $0.text.contains("no layers") })
        #expect(other.engine.revision() == 0 && other.engine.listLayers().isEmpty)
        let selected = try #require(model.conversationID)
        let revision = first.engine.revision()
        let reopened = try await self.model(document: first, root: root, script: [FakeTurn(steps: [.text("Must not automatically run")])])
        reopened.reload(conversationID: selected)
        try await eventually { !reopened.rows.isEmpty }
        #expect(reopened.stage == .idle && !reopened.busy)
        #expect(!reopened.rows.contains { $0.text.contains("Must not automatically run") })
        #expect(first.engine.revision() == revision)
    }

    @Test func stopDuringSDKGenerationKeepsTheRealCancelledRunAndManualEditsRemainIndependent() async throws {
        let root = try directory()
        let document = MapDocument(); defer { document.close() }
        let probe = GenerationProbe()
        let model = try await model(document: document, root: root,
            script: [FakeTurn(steps: [.delay(.seconds(30)), .text("Late text")])], probe: probe)
        model.composer = "Inspect this map"; model.send()
        try await eventually(model: model) { model.busy && probe.started }
        let revision = document.engine.revision()
        _ = try document.engine.setCrs(crs: "EPSG:4326")
        document.changed()
        model.stop()
        #expect(model.stage == .cancelling)
        try await eventually(model: model) { !model.busy }
        #expect(model.stage == .cancelled && !model.rows.contains { $0.text.contains("Late text") })
        #expect(document.engine.revision() == revision + 1)
        #expect(document.state.crs == "EPSG:4326")
    }

    @Test func productionToolbarShowsActualSDKQuestionWithoutAnsweringOrResuming() async throws {
        let root = try directory(); let document = MapDocument(); defer { document.close() }
        let probe = GenerationProbe()
        let model = try await model(document: document, root: root, script: [
            FakeTurn(steps: [.toolCall(name: "ask_user", argumentsJSON: #"{"question":"Which layer?","options":[]}"#)]),
            FakeTurn(steps: [.text("Must not resume from Show Assistant")]),
        ], probe: probe)
        #expect(document.installChatPresentationForTesting(model))
        let defaults = try #require(UserDefaults(suiteName: "727-sdk-question-\(UUID())"))
        let controller = MapWindowController(document: document, preferences: defaults)
        document.addWindowController(controller)
        let host = try activityHost(controller); try await settleActivityToolbar(host)
        try await eventually(model: model) { !model.loadingHistory }
        model.composer = "Choose a layer"; model.send()
        try await eventually(model: model) { model.question != nil }
        controller.toggleInspector(nil)
        model.composer = "Unsent answer"
        let question = model.question?.question; let rows = model.rows
        let turns = probe.provider?.model.turnsPlayed
        let revision = document.engine.revision()
        try await settleActivityToolbar(host)
        #expect(AgentActivityPresentation(document: document).kind == .waitingForYou)
        #expect(controller.inspector?.selectedTab == .style)
        try pressActivityButton(try activityButton("Show Assistant", in: host))
        try await settleActivityToolbar(host)
        #expect(controller.inspector?.selectedTab == .assistant)
        #expect(model.question?.question == question && model.composer == "Unsent answer" && model.rows == rows)
        #expect(probe.provider?.model.turnsPlayed == turns && model.stage == .waitingForInput)
        #expect(document.engine.revision() == revision && controller.window?.isVisible == false)
        model.stop(); try await eventually(model: model) { !model.busy }
    }

    @Test func productionToolbarStopCancelsOnlyItsActualSDKRunAndKeepsManualEdits() async throws {
        let root = try directory()
        let first = MapDocument(); let second = MapDocument()
        defer { first.close(); second.close() }
        try first.engine.newProject(name: "Same name"); try second.engine.newProject(name: "Same name")
        first.displayName = "Same name"; second.displayName = "Same name"
        let firstProbe = GenerationProbe(); let secondProbe = GenerationProbe()
        let script = [FakeTurn(steps: [.delay(.seconds(30)), .text("Late text must not appear")])]
        let firstRoot = root.appendingPathComponent("first")
        let a = try await model(document: first, root: firstRoot, script: script, probe: firstProbe)
        let b = try await model(document: second, root: root.appendingPathComponent("second"), script: script, probe: secondProbe)
        #expect(first.installChatPresentationForTesting(a) && second.installChatPresentationForTesting(b))
        #expect(a.documentName == b.documentName && a.documentID != b.documentID)
        let defaultsA = try #require(UserDefaults(suiteName: "727-a-\(UUID())"))
        let defaultsB = try #require(UserDefaults(suiteName: "727-b-\(UUID())"))
        let one = MapWindowController(document: first, preferences: defaultsA)
        let two = MapWindowController(document: second, preferences: defaultsB)
        first.addWindowController(one); second.addWindowController(two)
        let host = try activityHost(one)
        try await settleActivityToolbar(host)
        try await settleActivityToolbar(try activityHost(two))
        try await eventually { !a.loadingHistory && !b.loadingHistory }
        a.composer = "Inspect first"; a.send()
        b.composer = "Inspect second"; b.send()
        try await eventually { a.busy && b.busy && firstProbe.started && secondProbe.started }
        one.toggleInspector(nil) // The pill remains outside the hidden inspector.
        two.showAssistant(nil) // Selecting another controller never retargets A.
        let revisionB = second.engine.revision()
        _ = try first.engine.setCrs(crs: "EPSG:4326"); first.changed()
        let revisionA = first.engine.revision()
        try await settleActivityToolbar(host)
        let stop = try activityButton("Stop Assistant", in: host)
        #expect(stop.isAccessibilityEnabled())
        try pressActivityButton(stop)
        #expect(a.stopping && AgentActivityPresentation(document: first).kind == .stopping)
        #expect(!b.stopping && b.busy)
        try await eventually(model: a) { !a.busy }
        #expect(a.stage == .cancelled && !a.rows.contains { $0.text.contains("Late text must not appear") })
        #expect(b.busy && !b.stopping && second.engine.revision() == revisionB)
        #expect(first.engine.revision() == revisionA && first.state.crs == "EPSG:4326")
        let (store, _) = try ConversationService(rootDirectory: firstRoot).store(for: first.engine.documentId(), parentDocumentID: nil,
            currentRevision: first.engine.revision(), jobs: NoJobOutcomes(), packagePath: nil)
        ConversationFixtureScope.current?.track(store)
        let conversation = try #require(a.conversationID)
        #expect(store.runs(conversationID: conversation).last?.state == .cancelled)
        first.close()
        try pressActivityButton(stop) // A retained action cannot target B.
        #expect(b.busy && !b.stopping && second.engine.revision() == revisionB)
        b.stop(); try await eventually(model: b) { !b.busy }
        #expect(b.stage == .cancelled)
        #expect(one.window?.isVisible != true && two.window?.isVisible != true)
    }

    @Test func tenDeterministicTurnsRetainManualEditAndScopedSavedHistory() async throws {
        let root = try directory()
        let document = MapDocument(); let other = MapDocument(); defer { document.close(); other.close() }
        try document.engine.newProject(name: "Duplicate name"); try other.engine.newProject(name: "Duplicate name")
        var script: [FakeTurn] = []
        for index in 0..<10 {
            script.append(FakeTurn(steps: [.toolCall(name: "layer_tree_list", argumentsJSON: "{}")]))
            script.append(FakeTurn(steps: [.text("Turn \(index + 1) checked actual layers.")]))
        }
        let historyRoot = root.appendingPathComponent("history")
        let model = try await model(document: document, root: historyRoot, script: script)
        for index in 0..<10 {
            if index == 4 {
                _ = try document.engine.setCrs(crs: "EPSG:4326")
                document.registerEngineUndo(actionName: "Manual projection")
                document.changed()
            }
            model.composer = "List this map's layers, turn \(index + 1)"; model.send()
            try await eventually { !model.busy }
            #expect(model.stage == .completed)
        }
        let evidence = model.rows.filter { $0.kind == .verified }
        #expect(evidence.count == 10)
        #expect(Set(evidence.compactMap(\.operationKey)).count == 10)
        #expect(document.state.crs == "EPSG:4326" && document.engine.canUndo())
        #expect(other.engine.crs() == "EPSG:3857" && other.engine.revision() == 0)
        let package = root.appendingPathComponent("saved.bcarto")
        try document.engine.savePackage(path: package.path)
        let reopened = Engine(); try reopened.openPackage(path: package.path)
        #expect(reopened.documentId() == document.engine.documentId())
        #expect(reopened.crs() == "EPSG:4326")
        let service = ConversationService(rootDirectory: historyRoot)
        let (store, _) = try service.store(for: reopened.documentId(), parentDocumentID: reopened.parentDocumentId(),
                                          currentRevision: reopened.revision(), jobs: NoJobOutcomes(), packagePath: package.path)
        ConversationFixtureScope.current?.track(store)
        let conversation = try #require(model.conversationID)
        #expect(store.runs(conversationID: conversation).count == 10)
        #expect(store.runs(conversationID: conversation).allSatisfy { $0.state == .completed })
        #expect(store.recentEvents(conversationID: conversation).filter { $0.kind == .toolResult && $0.capabilityID == "layer.tree.list" }.count == 10)
    }

    @Test func revisedGoalUsesTheSameActualRunnerAfterQuiescingAPausedQuestion() async throws {
        let root = try directory()
        let document = MapDocument(); defer { document.close() }
        let model = try await model(document: document, root: root, script: [
            FakeTurn(steps: [.toolCall(name: "ask_user", argumentsJSON: #"{"question":"Which layer?","options":[]}"#)]),
            FakeTurn(steps: [.text("The explicit revised goal completed.")])
        ])
        model.composer = "Choose a layer"; model.send()
        try await eventually { model.question != nil }
        model.composer = "Use my revised goal"; model.steer()
        try await eventually { !model.busy }
        #expect(model.stage == .completed && model.question == nil)
        #expect(model.rows.contains { $0.kind == .user && $0.text == "Revise goal: Use my revised goal" })
        #expect(model.rows.contains { $0.kind == .generated && $0.text.contains("explicit revised goal") })
    }

    @Test func concurrentNativeHostPreparationReusesOneActualRouter() async throws {
        let document = MapDocument(); defer { document.close() }
        let incarnation = document.engine.documentLifecycleControl().incarnationId()
        let first = Task { try await document.prepareNativeAgentHost(expectedIncarnation: incarnation) }
        let second = Task { try await document.prepareNativeAgentHost(expectedIncarnation: incarnation) }
        let original = try await first.value; let concurrent = try await second.value
        #expect(original === concurrent && original.router === concurrent.router)
        #expect(try document.nativeAgentHost() === original)
        let id = document.engine.documentLifecycleControl().documentId()
        let revision = document.engine.revision()
        let project = try document.engine.projectJson()
        try document.engine.loadProjectJson(json: project)
        let reopened = document.engine.documentLifecycleControl()
        #expect(reopened.documentId() == id && reopened.incarnationId() != incarnation)
        #expect(document.engine.revision() == revision + 1)
        let fresh = try await document.prepareNativeAgentHost(expectedIncarnation: reopened.incarnationId())
        #expect(fresh !== original && fresh.router !== original.router)
        #expect(original.router.documentID().isEmpty)
        #expect(!reopened.isClosed(), "Retiring the original adapter must not invalidate the replacement")
    }

    @Test func actualSameUUIDPackageReadRetiresRunningChatWithoutAdoptingLateOutput() async throws {
        let root = try directory()
        let document = MapDocument(); defer { document.close() }
        _ = try lineFixture(document: document, root: root)
        let package = root.appendingPathComponent("same-identity.bcarto")
        try await save(document, to: package)
        let original = try document.nativeAgentHost()
        let lifecycle = document.engine.documentLifecycleControl()
        let documentID = lifecycle.documentId(); let incarnation = lifecycle.incarnationId()
        let probe = GenerationProbe()
        let model = try await model(document: document, root: root.appendingPathComponent("history"), script: [
            FakeTurn(steps: [.delay(.seconds(30)), .text("Late old answer")]),
        ], probe: probe)
        model.composer = "Inspect this map"; model.send()
        try await eventually(model: model) { model.busy && probe.started }
        try document.read(from: package, ofType: "com.bettercartography.bcarto.project")
        model.refreshBinding()
        #expect(document.engine.documentId() == documentID)
        #expect(document.engine.documentLifecycleControl().incarnationId() != incarnation)
        #expect(model.stage == .idle && !model.busy && model.rows.isEmpty)
        let replacement = try document.nativeAgentHost()
        #expect(replacement !== original && replacement.router !== original.router)
        #expect(original.router.documentID().isEmpty)
        // The actual cancelled SDK reader retains its old presentation session;
        // do not bypass that boundary by injecting values into consume directly.
        for _ in 0..<100 { await Task.yield() }
        try await eventually(model: model) { !model.loadingHistory }
        #expect(model.stage == .idle && !model.busy)
        #expect(!model.rows.contains { $0.text.contains("Late old answer") }, "Reopening may load recorded history, but cannot adopt a late old SDK response")
    }
}

/// Test-only wrapper: drain entered backend reads/preparations and record the
/// actual returned runner/store. It never fabricates a response or starts a run.
@MainActor
private final class FixtureBackend: AgentChatBackend {
    let backend: NativeAgentChatBackend
    let session: DocumentConversationSession
    let coordinator: ResourceCoordinator
    let scope: ConversationFixtureScope
    let preparationProbe: ComposerPreparationProbe?
    var closed = false
    init(backend: NativeAgentChatBackend, session: DocumentConversationSession,
         coordinator: ResourceCoordinator, scope: ConversationFixtureScope, preparationProbe: ComposerPreparationProbe? = nil) {
        self.backend = backend; self.session = session; self.coordinator = coordinator; self.scope = scope
        self.preparationProbe = preparationProbe
    }
    var documentID: String { backend.documentID }
    var documentName: String { backend.documentName }
    var incarnation: UUID? { backend.incarnation }
    var nativePreparationInFlight: Bool { backend.nativePreparationInFlight }
    func proposalStaged(_ completion: AgentToolCompletion) { backend.proposalStaged(completion) }
    func proposalStaged(_ completion: AgentToolCompletion, humanRequest: String, runID: UUID, requiredTargets: [String]?) {
        backend.proposalStaged(completion, humanRequest: humanRequest, runID: runID, requiredTargets: requiredTargets)
    }
    func history(conversationID: UUID?) async throws -> AgentChatHistory {
        guard !closed else { throw CancellationError() }
        let id = documentID
        let task = Task {
            let history = try await backend.history(conversationID: conversationID)
            try trackStore(id)
            return history
        }
        scope.settle(task)
        return try await task.value
    }
    func captureSubmissionContext(source: AgentChatContextSource) throws -> AgentChatSubmissionContext {
        try backend.captureSubmissionContext(source: source)
    }
    func releaseSubmissionContext(_ context: AgentChatSubmissionContext) { backend.releaseSubmissionContext(context) }
    func prepare(conversationID: UUID?, title: String, context: AgentChatSubmissionContext) async throws -> (AgentRunner, UUID, ModelProfile, Transcript?) {
        guard !closed else { throw CancellationError() }
        let id = documentID
        let task = Task {
            defer { preparationProbe?.completed.insert(context.requestID) }
            let prepared = try await backend.prepare(conversationID: conversationID, title: title, context: context)
            scope.track(prepared.0, coordinator: coordinator)
            try trackStore(id)
            return prepared
        }
        scope.settle(task)
        return try await task.value
    }
    private func trackStore(_ id: String) throws {
        if let store = try session.store(documentID: id, parentDocumentID: nil, currentRevision: 0, packagePath: nil) {
            scope.track(store)
        }
    }
    func hasNativeRequest(_ completion: AgentToolCompletion) -> Bool { backend.hasNativeRequest(completion) }
    func nativeHandler(_ completion: AgentToolCompletion) throws -> (@Sendable (NativeHostContinuation) async throws -> Outcome)? {
        try backend.nativeHandler(completion)
    }
}


/// Holds the real backend's provider-preparation await, without a Session lock,
/// native edit admission or fabricated publication acknowledgement.
private actor ComposerPreparationGate {
    private let entry = AsyncStream<Void>.makeStream()
    private var continuation: CheckedContinuation<Void, Never>?
    private var released = false
    func wait() async {
        entry.continuation.yield()
        if !released { await withCheckedContinuation { continuation = $0 } }
    }
    func entered() async { var iterator = entry.stream.makeAsyncIterator(); _ = await iterator.next() }
    func release() { released = true; continuation?.resume(); continuation = nil }
}

extension NativeAgentChatTests {
    /// The merged skill loader must use this same immutable submission binding,
    /// including an explicit opt-out, through SDK preflight and a real question.
    @Test(arguments: [false, true])
    func actualBundledSkillAndQuestionKeepComposerContextAndOriginalHistory(attachesSelection: Bool) async throws {
        let root = try directory(); let document = MapDocument(); defer { document.close() }
        let first = try lineFixture(document: document, root: root)
        let second = try document.engine.importVector(path: root.appendingPathComponent("river.geojson").path, name: "Later selection")
        document.state.refresh(from: document.engine); document.state.selectedLayerIDs = [first]
        document.state.selectedFeatureLayerID = first; document.state.selectedFeatureIDs = [0]
        document.state.selectedLabel = SelectedLabel(layerID: first, featureID: 0)
        let library = try BundledSkillLibrary(directory: URL(filePath: #filePath).deletingLastPathComponent()
            .appending(path: "../../skills").standardized, manifest: CapabilityManifest(json: document.engine.capabilitiesJson()))
        let skill = try library.read(id: "projection-selection")
        let defaultsName = "507-skill-context-\(UUID())"
        let defaults = try #require(UserDefaults(suiteName: defaultsName))
        defer { defaults.removePersistentDomain(forName: defaultsName) }
        let settings = AgentChatSettings(defaults: defaults); settings.mode = .full
        let historyRoot = root.appendingPathComponent("history")
        let chat = try await model(document: document, root: historyRoot, script: [
            .init(steps: [.toolCall(name: "read_skill", argumentsJSON: #"{"id":"projection-selection"}"#)]),
            .init(steps: [.toolCall(name: "ask_user", argumentsJSON: #"{"question":"Which area should I inspect?","options":["Iceland"]}"#)]),
            .init(steps: [.toolCall(name: "switch_phase", argumentsJSON: #"{"phase":"control","reason":"host.selection.get"}"#)]),
            .init(steps: [.toolCall(name: "host_selection_get", argumentsJSON: "{}")]),
            .init(steps: [.toolCall(name: "finish", argumentsJSON: #"{"summary":"Read the bundled projection guidance and inspected the submitted selection; no projection edit was requested or made.","outcome":"done"}"#)]),
        ], settings: settings, skillLibrary: library)
        chat.includesSelection = attachesSelection
        let goal = "Which projection for Iceland?"
        chat.composer = goal; chat.submitComposer()
        let captured = try #require(chat.activeSubmissionContext)
        #expect(chat.composer.isEmpty && captured.source == (attachesSelection ? .currentSelection : .noSelection))
        try await eventually(model: chat) { chat.question != nil }
        #expect(chat.activeSubmissionContext == captured && document.matchesAgentSubmissionContext(captured))
        #expect(chat.rows.filter { $0.kind == .skill }.count == 1)
        #expect(chat.rows.contains { $0.kind == .skill && $0.text.contains(skill.identity.sha256) })
        document.state.selectedLayerIDs = [second.id]
        document.state.selectedFeatureLayerID = second.id; document.state.selectedFeatureIDs = []
        document.state.selectedLabel = nil
        document.undoManager?.beginUndoGrouping()
        #expect(document.performEngineEdit("Manual later name") { try $0.renameLayer(id: second.id, name: "Manual later name") })
        document.undoManager?.endUndoGrouping()
        document.state.extent = ViewExtent(minX: -8, minY: -6, maxX: 9, maxY: 10)
        let projectAfterManualEdit = try document.engine.projectJson(), revision = document.engine.revision()
        try await document.synchronizeAgentContext()
        chat.composer = "Iceland"; chat.submitComposer()
        #expect(chat.activeSubmissionContext == captured)
        try await eventually(model: chat) { !chat.busy }
        #expect(chat.stage == .completed && chat.activeSubmissionContext == nil)
        #expect(!document.matchesAgentSubmissionContext(captured))
        let (store, _) = try ConversationService(rootDirectory: historyRoot).store(for: document.engine.documentId(),
            parentDocumentID: nil, currentRevision: revision, jobs: NoJobOutcomes(), packagePath: nil)
        ConversationFixtureScope.current?.track(store)
        let conversation = try #require(chat.conversationID)
        let events = store.recentEvents(conversationID: conversation)
        let skillEvent = try #require(events.first { $0.kind == .toolResult && $0.capabilityID == nil
            && $0.payload.flatMap { try? JSONValue.parse($0.json) }?["tool"] == .string("read_skill") })
        let skillMetadata = try JSONValue.parse(#require(skillEvent.payload).json)
        #expect(skillMetadata["identity"]?["id"] == .string(skill.identity.id))
        #expect(skillMetadata["identity"]?["version"] == .string(skill.identity.version))
        #expect(skillMetadata["identity"]?["sha256"] == .string(skill.identity.sha256))
        #expect(skillMetadata["observed_by_model"] == .bool(true))
        #expect(skillMetadata["result_delivery"]?["status"] == .string("complete"))
        let selectionEvent = try #require(events.first { $0.kind == .toolResult && $0.capabilityID == "host.selection.get" })
        guard case .success(_, let result, _) = try JSONDecoder().decode(Outcome.self,
            from: Data(#require(selectionEvent.payload).json.utf8)) else {
            Issue.record("The actual skill/question continuation must inspect its original context"); return
        }
        #expect(result["selected_layer_ids"] == .array(attachesSelection ? [.string(first)] : []))
        for key in ["selected_feature_ids", "selected_label_ids"] {
            #expect(result[key] == .array(attachesSelection ? [.array([.string(first), .integer(0)])] : []))
        }
        #expect(result["revision"] == .integer(Int64(revision)))
        let runID = try #require(skillEvent.runID)
        #expect(selectionEvent.runID == runID && skillEvent.operationKey?.runID == runID)
        #expect(events.contains { $0.kind == .userPrompt && $0.runID == runID && $0.text == goal })
        #expect(events.contains { $0.kind == .questionAnswered && $0.runID == runID && $0.text == "Iceland" })
        #expect(try document.engine.projectJson() == projectAfterManualEdit && document.engine.revision() == revision)
        #expect(document.state.selectedLayerIDs == [second.id] && document.state.selectedFeatureIDs.isEmpty && document.state.selectedLabel == nil)
        #expect(document.undoManager?.undoActionName == "Manual later name")
        chat.reload(conversationID: conversation); try await eventually(model: chat) { !chat.loadingHistory }
        #expect(chat.rows.filter { $0.kind == .skill }.count == 1)
        #expect(chat.rows.contains { $0.kind == .skill && $0.operationKey == skillEvent.operationKey?.description })
        #expect(chat.rows.contains { $0.kind == .user && $0.text == goal })
        #expect(try document.engine.projectJson() == projectAfterManualEdit && document.engine.revision() == revision)
    }

    @Test func composerCapturedSelectionSurvivesActualPreparationWhileRevisionAndViewStayCurrent() async throws {
        let root = try directory(); let document = MapDocument(); defer { document.close() }
        let first = try lineFixture(document: document, root: root)
        let other = try document.engine.importVector(path: root.appendingPathComponent("river.geojson").path, name: "Later selection")
        document.state.refresh(from: document.engine)
        document.state.selectedLayerIDs = [first]
        document.state.selectedFeatureLayerID = first; document.state.selectedFeatureIDs = [0]
        document.state.selectedLabel = SelectedLabel(layerID: first, featureID: 0)
        let gate = ComposerPreparationGate()
        let historyRoot = root.appendingPathComponent("history")
        let chat = try await model(document: document, root: historyRoot, script: [
            FakeTurn(steps: [.toolCall(name: "host_selection_get", argumentsJSON: "{}")]),
            FakeTurn(steps: [.text("Actual captured selection read.")]),
        ], preparationGate: gate)
        chat.composer = "Inspect this selection"; chat.submitComposer()
        let captured = try #require(chat.activeSubmissionContext)
        #expect(chat.composer.isEmpty && captured.selectedLayerIDs == [first])
        await gate.entered()
        #expect(document.matchesAgentSubmissionContext(captured))
        document.state.selectedLayerIDs = [other.id]
        document.state.selectedFeatureLayerID = other.id; document.state.selectedFeatureIDs = []
        document.state.selectedLabel = nil
        document.undoManager?.beginUndoGrouping()
        #expect(document.performEngineEdit("Manual later name") { try $0.renameLayer(id: other.id, name: "Manual later name") })
        document.undoManager?.endUndoGrouping()
        let revision = document.engine.revision()
        document.state.extent = ViewExtent(minX: -5, minY: -4, maxX: 8, maxY: 9)
        document.state.setCanvasSize(NSSize(width: 701, height: 333), engine: document.engine)
        #expect(chat.activeSubmissionContext == captured)
        await gate.release()
        try await eventually(model: chat) { !chat.busy }
        #expect(chat.stage == .completed && chat.activeSubmissionContext == nil)
        let (store, _) = try ConversationService(rootDirectory: historyRoot).store(for: document.engine.documentId(),
            parentDocumentID: nil, currentRevision: revision, jobs: NoJobOutcomes(), packagePath: nil)
        ConversationFixtureScope.current?.track(store)
        let event = try #require(store.recentEvents(conversationID: #require(chat.conversationID)).first {
            $0.kind == .toolResult && $0.capabilityID == "host.selection.get"
        })
        let payload = try #require(event.payload)
        guard case .success(_, let result, _) = try JSONDecoder().decode(Outcome.self, from: Data(payload.json.utf8)) else {
            Issue.record("Actual SDK selection inspection must succeed"); return
        }
        #expect(result["selected_layer_ids"] == .array([.string(first)]))
        #expect(result["selected_feature_ids"] == .array([.array([.string(first), .integer(0)])]))
        #expect(result["selected_label_ids"] == .array([.array([.string(first), .integer(0)])]))
        #expect(result["revision"] == .integer(Int64(revision)))
        #expect(document.state.selectedLayerIDs == [other.id] && document.engine.revision() == revision)
        #expect(document.undoManager?.undoActionName == "Manual later name")
        #expect(!document.matchesAgentSubmissionContext(captured))
    }

    @Test func stopDuringActualPreparationKeepsBindingUntilReturnAndFreshSendUsesNewSelection() async throws {
        let root = try directory(); let document = MapDocument(); defer { document.close() }
        let first = try lineFixture(document: document, root: root)
        let second = try document.engine.importVector(path: root.appendingPathComponent("river.geojson").path, name: "Second")
        document.state.refresh(from: document.engine); document.state.selectedLayerIDs = [first]
        let gate = ComposerPreparationGate()
        let chat = try await model(document: document, root: root.appendingPathComponent("history"), script: [
            FakeTurn(steps: [.toolCall(name: "host_selection_get", argumentsJSON: "{}")]),
            FakeTurn(steps: [.text("New selection inspected after Stop settled.")]),
        ], preparationGate: gate)
        chat.composer = "First request"; chat.send(); await gate.entered()
        let original = try #require(chat.activeSubmissionContext)
        chat.stop()
        #expect(chat.busy && chat.stopping && chat.activeSubmissionContext == original)
        document.state.selectedLayerIDs = [second.id]
        chat.includesSelection = false
        #expect(chat.includesSelection, "A busy Stop cannot edit the frozen attached context")
        chat.composer = "Too early"; chat.send()
        #expect(chat.activeSubmissionContext == original && chat.composer == "Too early")
        await gate.release()
        try await eventually(model: chat) { !chat.busy }
        #expect(chat.stage == .cancelled && chat.activeSubmissionContext == nil)
        #expect(!document.matchesAgentSubmissionContext(original))
        chat.composer = "Inspect the new selection"; chat.send()
        let fresh = try #require(chat.activeSubmissionContext)
        #expect(fresh.requestID != original.requestID && fresh.selectedLayerIDs == [second.id])
        try await eventually(model: chat) { !chat.busy }
        #expect(chat.stage == .completed && chat.activeSubmissionContext == nil)
    }

    @Test func actualQuestionAnswerAndExplicitSteerRetainOriginalSubmissionIDs() async throws {
        for steering in [false, true] {
            let root = try directory(); let document = MapDocument(); defer { document.close() }
            let first = try lineFixture(document: document, root: root)
            let second = try document.engine.importVector(path: root.appendingPathComponent("river.geojson").path, name: "Other")
            document.state.refresh(from: document.engine); document.state.selectedLayerIDs = [first]
            let probe = GenerationProbe()
            let chat = try await model(document: document, root: root.appendingPathComponent("history"), script: [
                FakeTurn(steps: [.toolCall(name: "ask_user", argumentsJSON: #"{"question":"Which appearance?","options":["Keep it","Change it"]}"#)]),
                FakeTurn(steps: [.delay(.milliseconds(150)), .toolCall(name: "host_selection_get", argumentsJSON: "{}")]),
                FakeTurn(steps: [.text("The original attached selection stayed authoritative.")]),
            ], probe: probe)
            chat.composer = "Inspect original selection"; chat.send()
            try await eventually(model: chat) { chat.question != nil }
            let original = try #require(chat.activeSubmissionContext)
            document.state.selectedLayerIDs = [second.id]
            if steering { chat.composer = "Revise the human goal"; chat.steer() }
            else { chat.composer = "Keep it"; chat.submitComposer() }
            #expect(chat.activeSubmissionContext == original)
            try await eventually(model: chat) { !chat.busy }
            #expect(chat.stage == .completed && chat.activeSubmissionContext == nil)
            #expect(document.state.selectedLayerIDs == [second.id])
            #expect(chat.rows.contains { $0.kind == .verified && $0.text.contains("host.selection.get") })
        }
    }

    @Test func composerAndAssistantNativeReturnProduceSameDurableEditAndOneUndo() async throws {
        let root = try directory(); let other = MapDocument(); defer { other.close() }
        let otherProject = try other.engine.projectJson()
        for floating in [false, true] {
            let document = MapDocument(); defer { document.close() }
            let folder = root.appendingPathComponent(floating ? "composer" : "panel")
            try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
            let layer = try lineFixture(document: document, root: folder)
            #expect(try document.engine.setSimpleStyle(layerId: layer,
                style: .init(fill: nil, stroke: .init(r: 0, g: 80, b: 180, a: 255), strokeWidth: 1)))
            document.state.refresh(from: document.engine)
            let chat = try await model(document: document, root: folder.appendingPathComponent("history"), script: [
                FakeTurn(steps: [.toolCall(name: "style_simple_set", argumentsJSON: #"{"layer_id":"\#(layer)","width":0.25}"#)]),
                FakeTurn(steps: [.text("Actual engine edit complete.")]),
            ])
            #expect(document.installChatPresentationForTesting(chat))
            let defaults = try #require(UserDefaults(suiteName: "507-parity-\(UUID())"))
            let controller = MapWindowController(document: document, preferences: defaults); document.addWindowController(controller)
            if floating { controller.askAssistant(nil) } else { controller.showAssistant(nil) }
            let host = try #require(floating ? controller.canvas?.assistantOverlay as NSView? : controller.inspector?.hosts[.assistant]?.view)
            try await settleActivityToolbar(host)
            try await eventually(model: chat) { !chat.loadingHistory }
            let field = try #require(composerFields(host).first)
            field.insertText("Make this river's stroke thinner", replacementRange: NSRange(location: 0, length: field.string.utf16.count))
            let baseline = document.engine.revision()
            field.keyDown(with: try composerKey(36, "\r", window: #require(controller.window)))
            try await eventually(model: chat) { !chat.busy }
            #expect(chat.stage == .completed && document.engine.revision() == baseline + 1)
            #expect(try document.engine.simpleStyle(layerId: layer)?.strokeWidth == 0.25)
            try await eventually { document.undoManager?.canUndo == true && document.isDocumentEdited }
            let package = folder.appendingPathComponent("parity.bcarto"); try await save(document, to: package)
            let reopened = Engine(); try reopened.openPackage(path: package.path)
            #expect(try reopened.simpleStyle(layerId: layer)?.strokeWidth == 0.25)
            document.undoManager?.undo()
            try await eventually { document.engine.revision() == baseline + 2 }
            #expect(try document.engine.simpleStyle(layerId: layer)?.strokeWidth == 1)
            document.undoManager?.redo()
            try await eventually { document.engine.revision() == baseline + 3 }
            #expect(try document.engine.simpleStyle(layerId: layer)?.strokeWidth == 0.25)
            #expect(try other.engine.projectJson() == otherProject && controller.window?.isVisible == false)
        }
    }
}

extension NativeAgentChatTests {
    @Test func staleActualPreparationCannotAcknowledgeOrReleaseANewerHostBinding() async throws {
        let root = try directory(); let document = MapDocument(); defer { document.close() }
        let layer = try lineFixture(document: document, root: root)
        document.state.selectedLayerIDs = [layer]
        let gate = ComposerPreparationGate(); let probe = GenerationProbe()
        let chat = try await model(document: document, root: root.appendingPathComponent("history"), script: [
            FakeTurn(steps: [.text("This stale preparation must never enter generation")]),
        ], probe: probe, preparationGate: gate)
        chat.composer = "Inspect captured layer"; chat.send(); await gate.entered()
        let old = try #require(chat.activeSubmissionContext)
        document.releaseAgentSubmissionContext(old)
        let newer = try document.captureAgentSubmissionContext(source: .noSelection)
        try document.bindAgentSubmissionContext(newer)
        #expect(document.matchesAgentSubmissionContext(newer) && !document.matchesAgentSubmissionContext(old))
        await gate.release()
        try await eventually(model: chat) { !chat.busy }
        #expect(chat.stage == .cancelled && chat.activeSubmissionContext == nil)
        #expect(probe.provider?.lastInstructions == nil)
        #expect(document.matchesAgentSubmissionContext(newer), "Retiring the stale prepare cannot clear the newer actual producer")
        try await document.synchronizeAgentContext()
        let payload = try JSONDecoder().decode(HostContextPayload.self, from: Data(try #require(document.engine.hostContextJson()).utf8))
        #expect(payload.selectedLayerIDs.isEmpty && payload.selectedFeatureIDs.isEmpty && payload.selectedLabelIDs.isEmpty)
        document.releaseAgentSubmissionContext(newer)
    }

    @Test func optOutUsesActualSDKEmptySelectionWithoutChangingNativeSelectionOrProject() async throws {
        let root = try directory(); let document = MapDocument(); defer { document.close() }
        let layer = try lineFixture(document: document, root: root)
        document.state.selectedLayerIDs = [layer]
        document.state.selectedFeatureLayerID = layer; document.state.selectedFeatureIDs = [0]
        document.state.selectedLabel = SelectedLabel(layerID: layer, featureID: 0)
        let project = try document.engine.projectJson(), revision = document.engine.revision()
        let historyRoot = root.appendingPathComponent("history")
        let chat = try await model(document: document, root: historyRoot, script: [
            FakeTurn(steps: [.toolCall(name: "host_selection_get", argumentsJSON: "{}")]),
            FakeTurn(steps: [.text("No active selection attached to this request.")]),
        ])
        chat.includesSelection = false; chat.composer = "Inspect this map without attaching my selection"; chat.send()
        let captured = try #require(chat.activeSubmissionContext)
        #expect(captured.source == .noSelection && captured.selectedLayerIDs.isEmpty)
        try await eventually(model: chat) { !chat.busy }
        let (store, _) = try ConversationService(rootDirectory: historyRoot).store(for: document.engine.documentId(),
            parentDocumentID: nil, currentRevision: revision, jobs: NoJobOutcomes(), packagePath: nil)
        ConversationFixtureScope.current?.track(store)
        let event = try #require(store.recentEvents(conversationID: #require(chat.conversationID)).first {
            $0.kind == .toolResult && $0.capabilityID == "host.selection.get"
        })
        guard case .success(_, let result, _) = try JSONDecoder().decode(Outcome.self, from: Data(#require(event.payload).json.utf8)) else {
            Issue.record("Actual SDK opt-out inspection must succeed"); return
        }
        for key in ["selected_layer_ids", "selected_feature_ids", "selected_label_ids"] { #expect(result[key] == .array([])) }
        #expect(document.state.selectedLayerIDs == [layer] && document.state.selectedFeatureIDs == [0])
        #expect(document.state.selectedLabel == SelectedLabel(layerID: layer, featureID: 0))
        #expect(try document.engine.projectJson() == project)
    }

    @Test func actualSDKQuestionOptionsStaySeparateAndHiddenComposerCannotAnswer() async throws {
        let root = try directory(); let document = MapDocument(); defer { document.close() }
        let probe = GenerationProbe()
        let chat = try await model(document: document, root: root.appendingPathComponent("history"), script: [
            FakeTurn(steps: [.toolCall(name: "ask_user", argumentsJSON: #"{"question":"Which appearance?","options":["Keep it","Change it"]}"#)]),
            FakeTurn(steps: [.text("The explicit chosen option resumed this run.")]),
        ], probe: probe)
        #expect(document.installChatPresentationForTesting(chat))
        let defaults = try #require(UserDefaults(suiteName: "507-options-\(UUID())"))
        let controller = MapWindowController(document: document, preferences: defaults); document.addWindowController(controller)
        let overlay = try #require(controller.canvas?.assistantOverlay)
        try await settleActivityToolbar(overlay)
        try await eventually(model: chat) { !chat.loadingHistory }
        chat.composer = "Choose appearance"; chat.send()
        try await eventually(model: chat) { chat.question != nil }
        let captured = try #require(chat.activeSubmissionContext), generation = chat.questionGeneration
        try await settleActivityToolbar(overlay)
        let keep = try activityButton("Keep it", in: overlay)
        let change = try activityButton("Change it", in: overlay)
        #expect(keep.accessibilityRole() == .button && change.accessibilityRole() == .button)
        let played = probe.provider?.model.turnsPlayed
        controller.askAssistant(nil); try await settleActivityToolbar(overlay)
        let focusedComposer = try #require(composerFields(overlay).first)
        #expect(controller.window?.firstResponder === focusedComposer)
        controller.cancelOperation(nil)
        let acknowledged = keep.accessibilityPerformPress()
        print("507 hidden actual option acknowledgement: \(acknowledged)")
        #expect(chat.questionGeneration == generation && chat.question != nil && chat.activeSubmissionContext == captured)
        #expect(probe.provider?.model.turnsPlayed == played)
        controller.askAssistant(nil); try await settleActivityToolbar(overlay)
        let actual = try activityButton("Keep it", in: overlay)
        let actualAcknowledged = actual.accessibilityPerformPress()
        print("507 shown-in-unshown-window actual option acknowledgement: \(actualAcknowledged)")
        try await eventually(model: chat) { !chat.busy }
        #expect(chat.stage == .completed && chat.question == nil && chat.activeSubmissionContext == nil)
        #expect(chat.rows.contains { $0.kind == .user && $0.text == "Keep it" })
        #expect(controller.window?.isVisible == false)
    }
}


@MainActor
private final class ComposerPreparationProbe { var completed: Set<UUID> = [] }

extension NativeAgentChatTests {
    @Test(arguments: [false, true])
    func realPreparationReturnAfterCloseOrSameUUIDReplacementCannotRetarget(closing: Bool) async throws {
        let root = try directory(); let document = MapDocument(); defer { document.close() }
        let layer = try lineFixture(document: document, root: root)
        document.state.selectedLayerIDs = [layer]
        let gate = ComposerPreparationGate(), completion = ComposerPreparationProbe()
        let probe = GenerationProbe()
        let chat = try await model(document: document, root: root.appendingPathComponent("history"), script: [
            FakeTurn(steps: [.text("Old preparation must not start a replacement run")]),
        ], probe: probe, preparationGate: gate, preparationProbe: completion)
        #expect(document.installChatPresentationForTesting(chat))
        chat.composer = "Inspect the original map"; chat.send(); await gate.entered()
        let original = try #require(chat.activeSubmissionContext)
        var newer: AgentChatSubmissionContext?
        if closing { document.close() }
        else {
            let project = try document.engine.projectJson()
            try document.engine.loadProjectJson(json: project); document.changed(); chat.refreshBinding()
            let current = try document.captureAgentSubmissionContext(source: .noSelection)
            #expect(current.documentID == original.documentID && current.incarnation != original.incarnation)
            try document.bindAgentSubmissionContext(current); newer = current
        }
        await gate.release()
        try await eventually { completion.completed.contains(original.requestID) }
        #expect(probe.provider?.lastInstructions == nil && !chat.busy && chat.activeSubmissionContext == nil)
        if let newer {
            #expect(document.matchesAgentSubmissionContext(newer))
            document.releaseAgentSubmissionContext(original)
            #expect(document.matchesAgentSubmissionContext(newer))
            try await document.synchronizeAgentContext()
            document.releaseAgentSubmissionContext(newer)
        }
    }
}

extension NativeAgentChatTests {
    @Test func focusedComposerEscapeRetainsActualSDKQuestionProposalAndRunBeforeShellDismissal() async throws {
        let root = try directory(), document = MapDocument()
        defer { document.close() }
        let layer = try lineFixture(document: document, root: root)
        let revision = document.engine.revision()
        let arguments: JSONValue = .object([
            "operation_id": .string("507-escape-preview"), "title": .string("Emphasize trail"),
            "rationale": .string("Compare opacity without changing the map."),
            "base_revision": .number(Double(revision)), "steps": .array([.object([
                "operation": .string("layer.opacity.set"),
                "arguments": .object(["layer_id": .string(layer), "opacity": .number(0.5)]),
            ])]),
        ])
        let staged = Outcome.decode(try document.engine.invoke(operationId: "agent.proposal.begin",
            argumentsJson: arguments.jsonText, expectedRevision: revision, idempotencyKey: nil))
        #expect(staged.tag == "success")
        document.proposalModel.accept(AgentToolCompletion(key: .init(runID: UUID(), index: 1),
            operationID: "agent.proposal.begin", arguments: arguments, expectedRevision: revision, outcome: staged))
        try await eventually { !document.proposalModel.isBusy && document.proposalModel.hasComparison }
        let probe = GenerationProbe()
        let chat = try await model(document: document, root: root.appendingPathComponent("history"), script: [
            FakeTurn(steps: [.toolCall(name: "ask_user", argumentsJSON: #"{"question":"Which trail?","options":["Keep it","Change it"]}"#)]),
            FakeTurn(steps: [.text("Escape must never resume this turn.")]),
        ], probe: probe)
        #expect(document.installChatPresentationForTesting(chat))
        let defaults = try #require(UserDefaults(suiteName: "507-focused-escape-\(UUID())"))
        let controller = MapWindowController(document: document, preferences: defaults)
        document.addWindowController(controller)
        let window = try #require(controller.window), overlay = try #require(controller.canvas?.assistantOverlay)
        window.setFrame(NSRect(x: 0, y: 0, width: 800, height: 500), display: false)
        controller.applyShellLayout(); controller.toggleLayersSidebar(nil)
        try await eventually(model: chat) { !chat.loadingHistory }
        chat.composer = "Choose the trail appearance"; chat.send()
        try await eventually(model: chat) { chat.question != nil }
        controller.askAssistant(nil); try await settleActivityToolbar(overlay)
        let field = try #require(composerFields(overlay).first)
        #expect(window.firstResponder === field && controller.overlay == .layers)
        let typing = field.typingUndo; typing.groupsByEvent = false
        typing.beginUndoGrouping()
        field.insertText("Unsent answer", replacementRange: NSRange(location: 0, length: field.string.utf16.count))
        field.breakUndoCoalescing(); typing.endUndoGrouping()
        field.setSelectedRange(NSRange(location: 2, length: 4))
        let question = chat.question?.question, generation = chat.questionGeneration
        let context = try #require(chat.activeSubmissionContext), rows = chat.rows
        let turns = probe.provider?.model.turnsPlayed, stage = chat.stage, busy = chat.busy
        let proposalID = document.proposalModel.record?.operationID
        let beforeImage = document.proposalModel.beforeImage, afterImage = document.proposalModel.afterImage
        let project = try document.engine.projectJson(), history = document.undoManager?.undoActionName
        let dirty = document.isDocumentEdited
        #expect(chat.canStop && document.proposalModel.isCardVisible && document.proposalModel.hasComparison)
        field.cancelOperation(nil)
        #expect(!controller.composerPresentation.isPresented && controller.overlay == .layers)
        #expect(field.string == "Unsent answer" && chat.composer == "Unsent answer")
        #expect(field.selectedRange() == NSRange(location: 2, length: 4) && typing.canUndo)
        #expect(chat.question?.question == question && chat.questionGeneration == generation)
        #expect(chat.activeSubmissionContext == context && chat.stage == stage && chat.busy == busy)
        #expect(chat.canStop && !chat.stopping && chat.rows == rows && probe.provider?.model.turnsPlayed == turns)
        #expect(document.proposalModel.record?.operationID == proposalID && document.proposalModel.isCardVisible)
        #expect(document.proposalModel.beforeImage === beforeImage && document.proposalModel.afterImage === afterImage)
        #expect(document.proposalModel.hasComparison && document.engine.revision() == revision)
        #expect(document.undoManager?.undoActionName == history && document.isDocumentEdited == dirty)
        #expect(try document.engine.projectJson() == project)
        // The next Escape belongs to the remaining shell overlay, not the
        // pending question or the still-published proposal underneath it.
        let canvas = try #require(controller.canvas?.view as? MapCanvasView)
        #expect(window.firstResponder === canvas)
        canvas.keyDown(with: try composerKey(53, "\u{1b}", window: window))
        #expect(controller.overlay == nil && document.proposalModel.isCardVisible)
        #expect(chat.question?.question == question && chat.activeSubmissionContext == context && !chat.stopping)
        controller.askAssistant(nil); try await settleActivityToolbar(overlay)
        #expect(composerFields(overlay).first === field && window.firstResponder === field)
        #expect(field.selectedRange() == NSRange(location: 2, length: 4) && field.typingUndo === typing)
        typing.undo()
        #expect(field.string.isEmpty && chat.composer.isEmpty)
        #expect(chat.question?.question == question && chat.activeSubmissionContext == context)
        #expect(document.proposalModel.record?.operationID == proposalID && document.proposalModel.hasComparison)
        #expect(try document.engine.projectJson() == project)
        #expect(!window.isVisible)
        chat.stop(); try await eventually(model: chat) { !chat.busy }
    }
}
