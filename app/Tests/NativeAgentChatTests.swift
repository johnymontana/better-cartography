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
    // The deadline is an upper bound, not a budget: the loop returns as soon as the check
    // passes. At ten seconds one wait in the slowest test came close to the bound even on an
    // idle Mac and timed out whenever the CI runners and implementers shared it. It stays
    // under the suite's one-minute limit so a real failure still prints the model state.
    private func eventually(model: AgentChatModel? = nil, _ check: @MainActor () -> Bool) async throws {
        let deadline = ContinuousClock.now + .seconds(40)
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
                       settings: AgentChatSettings? = nil,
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
            try await coordinator.ensureProvider(provider, role: .text); return profile
        }, skillLibrary: skillLibrary)
        let scope = try #require(ConversationFixtureScope.current)
        let tracked = FixtureBackend(backend: backend, session: session, coordinator: coordinator, scope: scope)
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
            // #731: prose after a verified edit is nudged once to call finish.
            FakeTurn(steps: [.toolCall(name: "finish", argumentsJSON: #"{"summary":"Undid the import.","outcome":"done"}"#)]),
            FakeTurn(steps: [.toolCall(name: "layer_tree_list", argumentsJSON: "{}")]),
            FakeTurn(steps: [.text("The preview inspected the layers.")]),
            FakeTurn(steps: [.toolCall(name: "document_history_redo", argumentsJSON: "{}")]),
            FakeTurn(steps: [.text("The engine redid the import.")]),
            FakeTurn(steps: [.toolCall(name: "finish", argumentsJSON: #"{"summary":"Redid the import.","outcome":"done"}"#)]),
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

    @Test(arguments: ["allow", "deny", "discard", "change"])
    func workflowRequiresApplyReviewAndExactApproval(_ decision: String) async throws {
        let root = try directory()
        let document = MapDocument()
        defer { document.close() }
        let name = "Workflow-\(UUID())"
        let defaults = try #require(UserDefaults(suiteName: name))
        defer { defaults.removePersistentDomain(forName: name) }
        let settings = AgentChatSettings(defaults: defaults)
        settings.mode = .full
        let layer = try lineFixture(document: document, root: root)
        let revision = document.engine.revision()
        let path = root.appending(path: "reviewed.png")
        let proposal = JSONValue.object(["operation_id": .string("review-places"), "title": .string("Soften line"),
            "rationale": .string("Compare before applying."), "base_revision": .integer(Int64(revision)),
            "steps": .array([.object(["operation": .string("layer.opacity.set"), "arguments": .string(JSONValue.object([
                "layer_id": .string(layer), "opacity": .number(0.65)]).jsonText)])])]).jsonText
        let args = JSONValue.object(["path": .string(path.path), "format": .string("png"),
            "width": .integer(1600), "height": .integer(1200), "dpi": .integer(144)]).jsonText
        let probe = GenerationProbe()
        let chat = try await model(document: document, root: root.appending(path: "history"), script: [
            .init(steps: [.toolCall(name: "layer_tree_list", argumentsJSON: "{}")]),
            .init(steps: [.toolCall(name: "agent_proposal_begin", argumentsJSON: proposal)]),
            .init(steps: [.toolCall(name: "switch_phase", argumentsJSON: #"{"phase":"output","reason":"export_raster_run"}"#)]),
            .init(steps: [.toolCall(name: "export_raster_run", argumentsJSON: args)]),
            .init(steps: [.toolCall(name: "finish", argumentsJSON: #"{"outcome":"done","summary":"Finished the export."}"#)])
        ], probe: probe, settings: settings)
        #expect(document.installChatPresentationForTesting(chat))
        chat.composer = "Make this river easier to read"
        chat.send()
        try await eventually(model: chat) { !chat.busy && !document.proposalModel.isBusy }
        let review = try #require(chat.workflow)
        #expect(review.phase == .waitingForApply && review.layers == [layer])
        #expect(document.engine.revision() == revision)
        let run = try #require(review.runID)
        chat.workflowApplied("wrong", run: run, revision: revision + 1)
        chat.reviewWorkflow(review.id, document: document)
        chat.exportWorkflow(review.id, document: document, destination: path)
        #expect(chat.workflow == review && !chat.busy)
        if decision == "discard" {
            await document.proposalModel.discard()
            #expect(chat.workflow?.phase == .blocked)
            #expect(document.engine.revision() == revision)
            #expect(probe.provider?.model.turnsPlayed == 2)
            return
        }
        try #require(document.proposalModel.canApply)
        await document.proposalModel.apply()
        let applied = try #require(chat.workflow)
        #expect(applied.phase == .applied && applied.revision == document.engine.revision())
        chat.workflowApplied("review-places", run: run, revision: revision + 2)
        chat.exportWorkflow(review.id, document: document, destination: path)
        #expect(chat.workflow == applied && !chat.busy, "duplicate callback or missing proof review")
        if decision == "change" {
            try document.engine.removeLayer(id: layer)
            chat.reviewWorkflow(review.id, document: document)
            #expect(chat.workflow?.phase == .blocked)
            #expect(probe.provider?.model.turnsPlayed == 2)
            return
        }
        chat.reviewWorkflow(review.id, document: document)
        #expect(chat.workflow?.phase == .reviewed)
        chat.exportWorkflow(review.id, document: document, destination: path)
        try await eventually(model: chat) { chat.approval != nil || !chat.busy }
        let pending = try #require(chat.approval)
        #expect(pending.arguments["path"] == .string(path.path))
        #expect(!FileManager.default.fileExists(atPath: path.path))
        if decision == "deny" { chat.deny() } else { chat.allow() }
        try await eventually(model: chat) { !chat.busy }
        if decision == "deny" {
            #expect(chat.workflow?.phase == .blocked)
            #expect(!FileManager.default.fileExists(atPath: path.path))
        } else {
            #expect(chat.workflow?.phase == .exported)
            let job = try #require(document.engine.jobList().first(where: { $0.id == chat.workflow?.exportJobID }))
            #expect(job.state == .completed && job.idempotencyKey == pending.key.description)
            #expect(try Data(contentsOf: path).starts(with: [137, 80, 78, 71]))
        }
        chat.newConversation()
        #expect(chat.workflow == nil)
    }

    @Test(arguments: [false, true])
    func parkedNamePreviewKeepsTheCheckedExpressionAfterRecoloring(replaceDraft: Bool) async throws {
        let root = try directory()
        let document = MapDocument()
        defer { document.close() }
        let layer = try lineFixture(document: document, root: root)
        let engine = document.engine
        #expect(try engine.setSimpleStyle(layerId: layer, style: .init(
            fill: nil, stroke: .init(r: 0, g: 80, b: 180, a: 255), strokeWidth: 0.8)))
        document.state.refresh(from: engine)
        document.state.selectedLayerIDs = [layer]
        let review = StrokeWidthReview(document: document, layerID: layer, layerName: "River",
            style: try engine.styleRules(layerId: layer), rule: 0, pass: 0, width: .constant(0.8))
        review.input = .init(scope: .name, width: "1.2", name: "River")
        await review.check()
        let sql = try #require(review.preview?.expression)
        #expect(review.park())
        #expect(try engine.setSimpleStyle(layerId: layer, style: .init(
            fill: nil, stroke: .init(r: 10, g: 90, b: 140, a: 255), strokeWidth: 0.8)))
        document.state.refresh(from: engine)
        let revision = engine.revision()
        let original = try engine.styleRules(layerId: layer)
        let defaultsName = "WidthScope-\(UUID())"
        let defaults = try #require(UserDefaults(suiteName: defaultsName))
        defer { defaults.removePersistentDomain(forName: defaultsName) }
        let settings = AgentChatSettings(defaults: defaults)
        settings.mode = .full
        let args = #"{"operation_id":"width","title":"Width","rationale":"Named river","base_revision":\#(revision),"steps":[{"operation":"style.simple.set","arguments":{"layer_id":"\#(layer)","width":1.2}}]}"#
        let chat = try await model(document: document, root: root.appendingPathComponent("history"), script: [
            FakeTurn(steps: [.toolCall(name: "layer_tree_list", argumentsJSON: "{}")]),
            FakeTurn(steps: [.toolCall(name: "agent_proposal_begin", argumentsJSON: args)])
        ], settings: settings)
        #expect(document.installChatPresentationForTesting(chat))
        chat.includesSelection = false
        chat.composer = "Preview my parked width of 1.2 pt on the River layer."
        chat.send()
        let model = document.proposalModel
        try await eventually(model: chat) { !chat.busy && model.canApply }
        #expect(model.record?.steps.first?.operation == "layer.style.set_patch")
        #expect(engine.revision() == revision)
        let originalDraft = try #require(document.state.parkedWidth)
        #expect(model.requestContext?.widthDraftID == originalDraft.id)
        if replaceDraft {
            document.state.parkedWidth = nil
            let replacement = StrokeWidthReview(document: document, layerID: layer, layerName: "River",
                style: original, rule: 0, pass: 0, width: .constant(0.8))
            replacement.input = .init(scope: .name, width: "1.5", name: "River")
            await replacement.check()
            #expect(replacement.park())
        }
        let expectedDraft = replaceDraft ? document.state.parkedWidth?.id : nil
        await model.apply(review: try #require(model.review))
        #expect(document.state.parkedWidth?.id == expectedDraft)
        var expected = original
        guard case var .stroke(line) = expected.rules[0].layers[0] else { Issue.record("Missing line"); return }
        line.width = .sql(sql)
        expected.rules[0].layers[0] = .stroke(stroke: line)
        #expect(try engine.styleRules(layerId: layer) == expected)
    }

    @Test func reprepareRunsTheTrustedGoalAgainAndReadsTheActualManualWidth() async throws {
        try await repeatWidth(sameProperty: true)
    }

    @Test func reprepareKeepsOtherInkAndManualLabelThroughApplyAndUndo() async throws {
        try await repeatWidth(sameProperty: false)
    }

    private func repeatWidth(sameProperty: Bool) async throws {
        let root = try directory()
        let document = MapDocument(); defer { document.close() }
        let defaultsName = "ProposalReprepareScope-\(UUID())"
        let defaults = try #require(UserDefaults(suiteName: defaultsName))
        defer { defaults.removePersistentDomain(forName: defaultsName) }
        let settings = AgentChatSettings(defaults: defaults)
        settings.mode = .full // Proposal tools are outside the old preview-only fixture scope.
        let layer = try lineFixture(document: document, root: root)
        #expect(try document.engine.setSimpleStyle(layerId: layer, style: .init(
            fill: nil, stroke: .init(r: 0, g: 80, b: 180, a: 255), strokeWidth: 1)))
        document.state.refresh(from: document.engine)
        let originalRevision = document.engine.revision()
        func proposal(_ id: String, revision: UInt64) -> String {
            var fields: [String: JSONValue] = ["layer_id": .string(layer), "width": .number(2)]
            if !sameProperty && id == "original-width" { fields["stroke"] = .string("#0050b4") }
            return JSONValue.object(["operation_id": .string(id), "title": .string("Readable trail"),
                "rationale": .string("Compare a stronger stroke before applying."), "base_revision": .integer(Int64(revision)),
                // The real SDK schema represents this nested free-form value as JSON text;
                // ArgumentNormalizer still decodes it before the engine validates the step.
                "steps": .array([.object(["operation": .string("style.simple.set"), "arguments": .string(JSONValue.object(fields).jsonText)])])]).jsonText
        }
        let chat = try await model(document: document, root: root.appendingPathComponent("history"), script: [
            FakeTurn(steps: [.toolCall(name: "layer_tree_list", argumentsJSON: "{}")]),
            // #731: the host ends the turn at each staged proposal; no finish turn follows begin.
            FakeTurn(steps: [.toolCall(name: "agent_proposal_begin", argumentsJSON: proposal("original-width", revision: originalRevision))]),
            FakeTurn(steps: [.toolCall(name: "switch_phase", argumentsJSON: #"{"phase":"style_labels","reason":"Read style.simple.get for the original trail before proposing"}"#)]),
            FakeTurn(steps: [.toolCall(name: "style_simple_get", argumentsJSON: JSONValue.object(["layer_id": .string(layer)]).jsonText)]),
            FakeTurn(steps: [.toolCall(name: "agent_proposal_begin", argumentsJSON: proposal("current-width", revision: originalRevision + (sameProperty ? 1 : 2)))]),
        ], settings: settings)
        #expect(document.installChatPresentationForTesting(chat))
        let goal = "Make this trail easier to read"
        chat.composer = goal; chat.send()
        try await eventually(model: chat) { !chat.busy && document.proposalModel.hasComparison }
        let oldContext = try #require(document.proposalModel.requestContext)
        #expect(oldContext.humanRequest == goal && oldContext.targetLayerIDs == [layer])
        #expect(document.engine.revision() == originalRevision)
        document.proposalModel.hideCard()
        let ink = sameProperty ? UInt8(0) : 117
        let width = sameProperty ? 1.4 : 1.0
        document.undoManager?.beginUndoGrouping()
        #expect(document.performEngineEdit("Manual stroke") {
            try $0.setSimpleStyle(layerId: layer, style: .init(
                fill: nil, stroke: .init(r: ink, g: 80, b: 180, a: 255), strokeWidth: width))
        })
        if !sameProperty {
            #expect(document.performEngineEdit("Place label") {
                try $0.setLabelOverride(layerId: layer, featureId: 0, labelOverride:
                    LabelOverride(position: MapPoint(x: 0.4, y: 0.7), rotationDeg: nil, hidden: false, text: "River"))
            })
        }
        document.undoManager?.endUndoGrouping()
        document.proposalModel.showCard()
        document.proposalModel.refreshStatus()
        try await eventually { !document.proposalModel.isBusy && document.proposalModel.isOutOfDate }
        let manualProject = try document.engine.projectJson()
        let style = Outcome.decode(try document.engine.invoke(operationId: "layer.style.get",
            argumentsJson: JSONValue.object(["layer_id": .string(layer)]).jsonText, expectedRevision: nil, idempotencyKey: nil))
        guard case .success(_, let actualStyle, _) = style else { Issue.record("Actual current style read failed"); return }
        chat.composer = "Unrelated latest composer text"
        let prior = try #require(document.proposalModel.refreshReview)
        document.proposalModel.refreshStatus()
        try await eventually { !document.proposalModel.isBusy }
        await document.proposalModel.reprepare(confirming: prior)
        #expect(!chat.busy && document.proposalModel.record?.operationID == "original-width")
        let review = try #require(document.proposalModel.refreshReview)
        #expect(review.requiresDecision == sameProperty, "\(review.summary)")
        if sameProperty {
            await document.proposalModel.reprepare()
            #expect(document.proposalModel.record?.operationID == "original-width" && !chat.busy)
        }
        await document.proposalModel.reprepare(confirming: sameProperty ? review : nil)
        try await eventually(model: chat) { !chat.busy && document.proposalModel.record?.operationID == "current-width" && document.proposalModel.hasComparison }
        let current = try #require(document.proposalModel.record)
        let context = try #require(document.proposalModel.requestContext)
        #expect(context.humanRequest == goal && context.targetLayerIDs == [layer] && context.runID != oldContext.runID)
        #expect(current.baseRevision == review.revision && current.steps.first?.before == actualStyle)
        #expect(chat.rows.contains { $0.kind == .verified && $0.runID == context.runID && $0.text.contains("style.simple.get") })
        #expect(try document.engine.simpleStyle(layerId: layer)?.strokeWidth == width)
        #expect(try document.engine.projectJson() == manualProject, "both fresh runs stage without applying")
        if sameProperty {
            #expect(document.undoManager?.undoActionName == "Manual stroke")
            await document.proposalModel.discard()
        } else {
            let labels = try document.engine.labelOverrides(layerId: layer)
            #expect(labels.count == 1)
            await document.proposalModel.apply()
            let applied = try #require(try document.engine.simpleStyle(layerId: layer))
            #expect(applied.strokeWidth == 2 && applied.stroke?.r == ink)
            #expect(try document.engine.labelOverrides(layerId: layer) == labels)
            document.undoManager?.undo()
            let restored = try #require(try document.engine.simpleStyle(layerId: layer))
            #expect(restored.strokeWidth == 1 && restored.stroke?.r == ink)
            #expect(try document.engine.labelOverrides(layerId: layer) == labels)
        }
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
            FakeTurn(steps: [.toolCall(name: "finish", argumentsJSON: #"{"summary":"Set the river stroke width to 0.25 pt.","outcome":"done"}"#)]),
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

    @Test func generatedLakesAnswerCannotSupplyTheTargetForTheNextEdit() async throws {
        let root = try directory()
        let doc = MapDocument()
        defer { doc.close() }
        _ = try lineFixture(document: doc, root: root)
        let path = root.appendingPathComponent("river.geojson").path
        let rivers = try doc.engine.importVector(path: path, name: "Rivers")
        _ = try doc.engine.importVector(path: path, name: "Lakes")
        doc.state.refresh(from: doc.engine)
        doc.state.selectedLayerIDs = [rivers.id]
        let subject = StudioAskSubject(document: doc, layout: nil)
        #expect(subject.conflictingName(in: "Lakeside") == nil)
        #expect(subject.conflictingName(in: "Lakes is selected, not Rivers.") == "Lakes")
        let boundary = subject.boundary()
        subject.track(doc.state, for: boundary)
        #expect(boundary.allows(.object(["layer_id": .string(rivers.id)])))
        #expect(!boundary.allows(.object(["layer_id": .string("foreign")])))
        doc.state.selectedLayerIDs = []
        #expect(!boundary.isCurrent)
        doc.state.selectedLayerIDs = [rivers.id]
        let revision = doc.engine.revision()
        let chat = try await model(document: doc, root: root.appendingPathComponent("history"), script: [
            FakeTurn(steps: [.toolCall(name: "host_selection_get", argumentsJSON: "{}")]),
            FakeTurn(steps: [.text("The selected layer is Lakes.")]),
        ])
        chat.composer = "What is selected?"
        chat.send(subject: subject)
        try await eventually { !chat.busy }
        #expect(chat.targetWarning?.message.contains("Lakes") == true)
        #expect(chat.targetWarning?.message.contains("Rivers") == true)
        chat.composer = "Make it blue"
        chat.send(subject: subject)
        #expect(!chat.busy && chat.composer == "Make it blue")
        #expect(doc.engine.revision() == revision && doc.state.selectedLayerIDs == [rivers.id])
        chat.acknowledgeTargetWarning()
        #expect(chat.targetWarning == nil)
    }

    @Test func keepingAProtectedLayerDeclinesOnlyTheDisplayedRequest() async throws {
        let root = try directory()
        let doc = MapDocument()
        defer { doc.close() }
        let river = try lineFixture(document: doc, root: root)
        _ = try doc.engine.setLayerAssistantProtected(id: river, protected: true)
        doc.state.refresh(from: doc.engine)
        doc.state.selectedLayerIDs = [river]
        let subject = StudioAskSubject(document: doc, layout: nil)
        let before = try doc.engine.projectJson()
        let chat = try await model(document: doc, root: root.appendingPathComponent("history"), script: [
            FakeTurn(steps: [.toolCall(name: "style_simple_set", argumentsJSON: #"{"layer_id":"\#(river)","width":0.25}"#)]),
            FakeTurn(steps: [.text("Request complete")])
        ])
        chat.composer = "Give the selected river a stroke width of 0.25 pt."
        chat.send(subject: subject)
        try await eventually(model: chat) { chat.approval != nil || !chat.busy }
        let request = try #require(chat.approval)
        #expect(chat.protectionQuestion?.layerIDs == [river])
        chat.hidePermissionQuestion()
        #expect(chat.approval == request && chat.canStop)
        chat.showPermissionQuestion()
        #expect(chat.isPermissionQuestionVisible)
        chat.respond(to: request, decision: .keepProtected)
        chat.respond(to: request, decision: .allow)
        try await eventually(model: chat) { !chat.busy }
        #expect(chat.approval == nil)
        #expect(try doc.engine.projectJson() == before)
        #expect(chat.rows.contains { $0.text.contains("Kept protected") })
    }

    @Test func attachedSelectionRefusesADirectEditToAnotherLayer() async throws {
        let root = try directory()
        let doc = MapDocument()
        defer { doc.close() }
        let river = try lineFixture(document: doc, root: root)
        let lakes = try doc.engine.importVector(path: root.appendingPathComponent("river.geojson").path, name: "Lakes")
        doc.state.refresh(from: doc.engine)
        doc.state.selectedLayerIDs = [river]
        let subject = StudioAskSubject(document: doc, layout: nil)
        let before = try doc.engine.projectJson()
        let chat = try await model(document: doc, root: root.appendingPathComponent("history"), script: [
            FakeTurn(steps: [.toolCall(name: "style_simple_set", argumentsJSON: #"{"layer_id":"\#(lakes.id)","width":0.25}"#)]),
            FakeTurn(steps: [.text("Attempted wrong target")])
        ])
        chat.composer = "Make this river's stroke thinner"
        chat.send(subject: subject)
        try await eventually { !chat.busy }
        #expect(try doc.engine.projectJson() == before)
        #expect(chat.rows.contains { $0.text.contains("different target") || $0.text.contains("selection_mismatch") })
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

    /// #362's acceptance with a stub model (never a real one): "Get trails and huts for
    /// this valley" runs the actual runner, routes to the catalog plan tools, reads the
    /// catalog-plans playbook and calls catalog.proposal.get through the real engine.
    /// The host ends the turn at the engine's proposal; the card's Open in Catalog
    /// shows the catalog with the same chips and area and selects the first candidate,
    /// whose catalog plan has the proposal's plan id. No job starts and nothing commits;
    /// a scripted catalog_acquisition_run is never offered or played.
    @Test func catalogPlanCardOpensTheCatalogWithTheSameChipsAndAreaAndStartsNoJob() async throws {
        _ = NSApplication.shared
        let root = try directory(); let document = MapDocument(); defer { document.close() }
        let library = try BundledSkillLibrary(directory: URL(filePath: #filePath).deletingLastPathComponent()
            .appending(path: "../../skills").standardized, manifest: CapabilityManifest(json: document.engine.capabilitiesJson()))
        let defaultsName = "362-plan-\(UUID())"
        let defaults = try #require(UserDefaults(suiteName: defaultsName))
        defer { defaults.removePersistentDomain(forName: defaultsName) }
        let settings = AgentChatSettings(defaults: defaults); settings.mode = .full
        let goal = "Get trails and huts for this valley"
        let probe = GenerationProbe()
        let chat = try await model(document: document, root: root.appendingPathComponent("history"), script: [
            .init(steps: [.toolCall(name: "read_skill", argumentsJSON: #"{"id":"catalog-plans"}"#)]),
            .init(steps: [.toolCall(name: "catalog_proposal_get", argumentsJSON:
                JSONValue.object(["text": .string(goal), "area": .string("map_extent")]).jsonText)]),
            .init(steps: [.toolCall(name: "catalog_acquisition_run", argumentsJSON: #"{"plan_id":"x","plan":{}}"#)]),
        ], probe: probe, settings: settings, skillLibrary: library)
        #expect(document.installChatPresentationForTesting(chat))
        let controller = MapWindowController(document: document, preferences: defaults)
        document.addWindowController(controller)
        let catalog = try #require(controller.catalogWorkspace?.model)
        catalog.interpreter = nil
        let project = try document.engine.projectJson(), revision = document.engine.revision()
        try await eventually(model: chat) { !chat.loadingHistory }
        chat.composer = goal; chat.send()
        try await eventually(model: chat) { !chat.busy }
        #expect(chat.stage == .completed, "Catalog handoff failed: \(chat.rows.last?.text.prefix(200) ?? "no status")")
        let continuation = try #require(probe.provider?.lastInstructions)
        #expect(continuation.contains(goal) && !continuation.contains("style.simple.set"))
        #expect(probe.provider?.model.turnsPlayed == 2, "the host ends the turn at the proposal")
        let skill = try library.read(id: "catalog-plans").identity
        let expected = "\(skill.id) v\(skill.version) · \(skill.sha256)"
        #expect(chat.rows.contains { $0.kind == .skill && $0.text == expected })
        #expect(chat.rows.contains { $0.kind == .verified && $0.text.contains("catalog.proposal.get") })
        #expect(chat.rows.contains { $0.kind == .status && $0.text.contains("Nothing was downloaded or added") })

        // The card holds the engine's proposal, exactly what the session gives.
        let card = document.catalogPlanProposal
        let proposal = try #require(card.proposal)
        #expect(card.isCardVisible && card.hasCard && !card.isOutOfDate)
        #expect(proposal.candidates.map(\.datasetId) == ["overture.places", "overture.transportation"])
        #expect(proposal.unmatched == ["valley"] && proposal.areaRequest == .mapExtent)
        let direct = try CatalogJSON.decode(CatalogProposalValue.self, from: document.engine.catalogPropose(
            requestJson: #"{"text":"Get trails and huts for this valley","area":{"kind":"map_extent"}}"#))
        #expect(direct == proposal)

        // Open in Catalog: the chips and area of the proposal, the first candidate.
        #expect(controller.openCatalogPlan(card))
        #expect(controller.isCatalogVisible && !card.isCardVisible)
        await catalog.settleInterpretation(); await catalog.settle()
        #expect(catalog.query == goal)
        #expect(catalog.interpretation?.source == .model)
        #expect(catalog.categoryWords == "trails huts")
        #expect(catalog.areaKind == .mapExtent)
        #expect(catalog.collection == .suggested, "two collections, so the data chip stays Suggested")
        #expect(catalog.selectedDatasetId == "overture.places")
        #expect(catalog.plan?.planId == proposal.candidates[0].planId, "the catalog's own plan is the proposal's")
        #expect(catalog.visibleHits.map(\.datasetId).contains("overture.transportation"))
        // Nothing was fetched or committed: no job, the same project and revision.
        #expect(document.engine.jobList().isEmpty)
        #expect(document.catalogJobs.live == nil && document.catalogJobs.last == nil)
        #expect(try document.engine.projectJson() == project && document.engine.revision() == revision)
        #expect(!chat.rows.contains { $0.text.contains("catalog.acquisition.run") })
        controller.showMap()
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
        #expect(controller.inspector?.selectedTab == .style && controller.composerPresentation.isPresented)
        #expect(model.question?.question == question && model.composer == "Unsent answer" && model.rows == rows)
        #expect(probe.provider?.model.turnsPlayed == turns && model.stage == .waitingForInput)
        #expect(document.engine.revision() == revision && controller.window?.isVisible == false)
        // A pending question takes the answer: "Find …" is not a catalog route then (#777).
        model.composer = "Find rivers"
        #expect(controller.composerPresentation.catalogQuery(model) == nil)
        #expect(!controller.composerPresentation.submitCatalogRoute(model) && !controller.isCatalogVisible)
        #expect(model.composer == "Find rivers")
        model.composer = "Unsent answer"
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

    @Test func revisingAPendingVacancyJoinKeepsTheNewExportReview() async throws {
        let root = try directory()
        let document = MapDocument()
        defer { document.close() }
        let repo = URL(filePath: #filePath).deletingLastPathComponent().appending(path: "../..").standardized
        let library = try BundledSkillLibrary.packaged(directory: repo.appending(path: "skills"),
            manifest: CapabilityManifest(json: document.engine.capabilitiesJson()))
        let name = "VacancyRevision-\(UUID())"
        let defaults = try #require(UserDefaults(suiteName: name))
        defer { defaults.removePersistentDomain(forName: name) }
        let settings = AgentChatSettings(defaults: defaults)
        settings.mode = .full
        let probe = GenerationProbe()
        let finish = FakeTurn(steps: [.toolCall(name: "finish", argumentsJSON: #"{"summary":"Review in Assistant.","outcome":"done"}"#)])
        let chat = try await model(document: document, root: root.appending(path: "history"), script: [
            .init(steps: [.toolCall(name: "read_skill", argumentsJSON: #"{"id":"local-intake"}"#)]),
            .init(steps: [.toolCall(name: "layer_tree_list", argumentsJSON: "{}")]), finish,
            .init(steps: [.toolCall(name: "read_skill", argumentsJSON: #"{"id":"join-attributes"}"#)]),
            .init(steps: [.delay(.seconds(30)), .text("Superseded join")]),
            .init(steps: [.toolCall(name: "read_skill", argumentsJSON: #"{"id":"export"}"#)]),
            .init(steps: [.toolCall(name: "switch_phase", argumentsJSON: #"{"phase":"output","reason":"export.terrain.check"}"#)]),
            .init(steps: [.toolCall(name: "export_terrain_check", argumentsJSON: "{}")]), finish
        ], probe: probe, settings: settings, skillLibrary: library)
        try #require(document.installChatPresentationForTesting(chat))
        chat.composer = "Use these district boundaries and this vacancy table to show vacancy rates. Give me a PNG of just the map."
        chat.submitComposer()
        try await eventually(model: chat) { !chat.busy }
        let progress = try #require(chat.rateReview)
        let review = try #require(chat.importReview)
        let file = repo.appending(path: "evals/skills/data/vacancy/districts.geojson")
        let intake = try #require(review.present(file, document: document, chat: chat))
        await intake.inspect().value
        let draft = try #require(intake.drafts.first)
        draft.include = true
        draft.accepted = true
        let job = try #require(intake.add())
        await job.value
        try await eventually(model: chat) { !review.layers.isEmpty }
        try #require(progress.step == .key)
        let revision = document.engine.revision()
        chat.advanceRateMap(progress, document: document, key: "district_id")
        try await eventually(model: chat) { probe.provider?.model.turnsPlayed == 5 || !chat.busy }
        chat.composer = RateMapRequest.image
        try #require(chat.canSteer)
        chat.steer()
        try await eventually(model: chat) { !chat.busy }
        let image = try #require(chat.imageReview)
        #expect(chat.rateReview == nil && chat.joinReview == nil)
        #expect(chat.canReviewImage(image) && image.request.format == "png" && !image.submitted)
        #expect(document.engine.revision() == revision && document.state.selectedLayerID == progress.layer)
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
private final class FixtureBackend: AgentChatBackend, MapBriefProviding {
    let backend: NativeAgentChatBackend
    let session: DocumentConversationSession
    let coordinator: ResourceCoordinator
    let scope: ConversationFixtureScope
    var closed = false
    init(backend: NativeAgentChatBackend, session: DocumentConversationSession,
         coordinator: ResourceCoordinator, scope: ConversationFixtureScope) {
        self.backend = backend; self.session = session; self.coordinator = coordinator; self.scope = scope
    }
    var documentID: String { backend.documentID }
    var documentName: String { backend.documentName }
    func widthPreparation(for goal: String) -> WidthPreparation? { backend.widthPreparation(for: goal) }
    var capabilityScope: AgentCapabilityScope { backend.capabilityScope }
    var incarnation: UUID? { backend.incarnation }
    func approvalDetails(approvalID: String) -> AgentApprovalDetails? {
        backend.approvalDetails(approvalID: approvalID)
    }
    var nativePreparationInFlight: Bool { backend.nativePreparationInFlight }
    func proposalStaged(_ completion: AgentToolCompletion) { backend.proposalStaged(completion) }
    func proposalStaged(_ completion: AgentToolCompletion, humanRequest: String, runID: UUID, requiredTargets: [String]?, widthDraftID: UUID?) {
        backend.proposalStaged(completion, humanRequest: humanRequest, runID: runID, requiredTargets: requiredTargets, widthDraftID: widthDraftID)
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
    func prepare(conversationID: UUID?, title: String, attachSelection: Bool) async throws -> (AgentRunner, UUID, ModelProfile, Transcript?) {
        guard !closed else { throw CancellationError() }
        let id = documentID
        let task = Task {
            let prepared = try await backend.prepare(conversationID: conversationID, title: title, attachSelection: attachSelection)
            scope.track(prepared.0, coordinator: coordinator)
            try trackStore(id)
            return prepared
        }
        scope.settle(task)
        return try await task.value
    }
    func prepareBrief(_ request: MapBriefRequest, conversationID: UUID?, attachSelection: Bool)
        async throws -> (AgentMapBrief, ConversationStore) {
        guard !closed else { throw CancellationError() }
        let task = Task { try await backend.prepareBrief(request, conversationID: conversationID, attachSelection: attachSelection) }
        scope.settle(task)
        let result = try await task.value
        scope.track(result.1)
        return result
    }
    func refreshBrief(_ brief: AgentMapBrief, attachSelection: Bool) async throws -> AgentMapBrief {
        guard !closed else { throw CancellationError() }
        let task = Task { try await backend.refreshBrief(brief, attachSelection: attachSelection) }
        scope.settle(task)
        return try await task.value
    }
    func suggestFormat(for brief: AgentMapBrief) async throws -> MapBriefRequest.Format {
        guard !closed else { throw CancellationError() }
        return try await backend.suggestFormat(for: brief)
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


extension NativeAgentChatTests {
    @Test(arguments: ["join-attributes", "thematic-fill"])
    func mapBriefRetiresEarlierActionsOnTheSameLayer(_ skill: String) async throws {
        let root = try directory()
        let document = MapDocument()
        defer { document.close() }
        let repo = URL(filePath: #filePath).deletingLastPathComponent().appending(path: "../..").standardized
        let file = repo.appending(path: "evals/skills/data/district-rates.geojson")
        let layer = try document.engine.importVector(path: file.path, name: "Districts").id
        document.state.refresh(from: document.engine)
        document.state.selectedLayerIDs = [layer]
        let revision = document.engine.revision()
        let library = try BundledSkillLibrary.packaged(directory: repo.appending(path: "skills"),
            manifest: CapabilityManifest(json: document.engine.capabilitiesJson()))
        let name = "BriefHandoff-\(UUID())"
        let defaults = try #require(UserDefaults(suiteName: name))
        defer { defaults.removePersistentDomain(forName: name) }
        let settings = AgentChatSettings(defaults: defaults)
        settings.mode = .full
        let chat = try await model(document: document, root: root.appending(path: "history"), script: [
            .init(steps: [.toolCall(name: "read_skill", argumentsJSON: #"{"id":"\#(skill)"}"#)]),
            .init(steps: [.toolCall(name: "switch_phase", argumentsJSON: #"{"phase":"document_data","reason":"data.layer.describe"}"#)]),
            .init(steps: [.toolCall(name: "data_layer_describe", argumentsJSON: #"{"layer_id":"\#(layer)"}"#)]),
            .init(steps: [.toolCall(name: "finish", argumentsJSON: #"{"summary":"Review the district fields.","outcome":"done"}"#)])
        ], settings: settings, skillLibrary: library)
        chat.composer = skill == "join-attributes" ? "Join these figures by district_id" : "Shade these districts by vacancy rate"
        chat.submitComposer()
        try await eventually(model: chat) { !chat.busy }
        let join = chat.joinReview, measure = chat.thematicReview
        if skill == "join-attributes" {
            let review = try #require(join)
            try #require(chat.canReviewJoin(review))
        } else {
            let review = try #require(measure)
            try #require(chat.canReviewMeasure(review))
        }
        let conversation = try #require(chat.conversationID)

        chat.composer = "Make an A4 visitor map for families"
        chat.submitComposer()
        try await eventually(model: chat) { !chat.busy }
        let brief = try #require(chat.mapBrief)
        #expect(brief.conversationID == conversation)
        #expect(document.engine.revision() == revision && document.state.selectedLayerID == layer)
        #expect(chat.joinReview == nil && chat.thematicReview == nil)
        if let join { #expect(!chat.canReviewJoin(join)) }
        if let measure { #expect(!chat.canReviewMeasure(measure)) }
    }

    /// A composer request reads the bundled skill, asks a real question and,
    /// after the answer, inspects the live selection the host published.
    @Test func actualBundledSkillAndQuestionKeepComposerContextAndOriginalHistory() async throws {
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
        let goal = "Which projection for Iceland?"
        chat.composer = goal; chat.submitComposer()
        #expect(chat.composer.isEmpty && chat.busy)
        try await eventually(model: chat) { chat.question != nil }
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
        try await eventually(model: chat) { !chat.busy }
        #expect(chat.stage == .completed)
        let (store, _) = try ConversationService(rootDirectory: historyRoot).store(for: document.engine.documentId(),
            parentDocumentID: nil, currentRevision: revision, jobs: NoJobOutcomes(), packagePath: nil)
        ConversationFixtureScope.current?.track(store)
        let conversation = try #require(chat.conversationID)
        let events = store.recentEvents(conversationID: conversation)
        // The runner records a delivery receipt, then the observed one.
        let skillEvents = events.filter { $0.kind == .toolResult && $0.capabilityID == nil
            && $0.payload.flatMap { try? JSONValue.parse($0.json) }?["tool"] == .string("read_skill") }
        let skillEvent = try #require(skillEvents.last { $0.payload.flatMap { try? JSONValue.parse($0.json) }?["observed_by_model"] == .bool(true) })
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
        // The host context is the live selection, as on the Assistant tab.
        #expect(result["selected_layer_ids"] == .array([.string(second.id)]))
        for key in ["selected_feature_ids", "selected_label_ids"] { #expect(result[key] == .array([])) }
        #expect(result["revision"] == .integer(Int64(revision)))
        let runID = try #require(skillEvent.runID)
        #expect(selectionEvent.runID == runID && skillEvent.operationKey?.runID == runID)
        #expect(events.contains { $0.kind == .userPrompt && $0.runID == runID && $0.text == goal })
        let answer = try #require(events.first { $0.kind == .userPrompt && $0.runID == runID && $0.text == "Iceland" })
        // The store links the closed question to its answer event, not to a run.
        #expect(events.contains { $0.kind == .questionAnswered
            && $0.payload.flatMap { try? JSONValue.parse($0.json) }?["answer_event"] == .string(String(answer.id)) })
        #expect(try document.engine.projectJson() == projectAfterManualEdit && document.engine.revision() == revision)
        #expect(document.state.selectedLayerIDs == [second.id] && document.state.selectedFeatureIDs.isEmpty && document.state.selectedLabel == nil)
        #expect(document.undoManager?.undoActionName == "Manual later name")
        chat.reload(conversationID: conversation); try await eventually(model: chat) { !chat.loadingHistory }
        #expect(chat.rows.filter { $0.kind == .skill }.count == 1)
        #expect(chat.rows.contains { $0.kind == .skill && $0.operationKey == skillEvent.operationKey?.description })
        #expect(chat.rows.contains { $0.kind == .user && $0.text == goal })
        #expect(try document.engine.projectJson() == projectAfterManualEdit && document.engine.revision() == revision)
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
                FakeTurn(steps: [.toolCall(name: "finish", argumentsJSON: #"{"summary":"Set the river stroke width to 0.25 pt.","outcome":"done"}"#)]),
            ])
            #expect(document.installChatPresentationForTesting(chat))
            let defaults = try #require(UserDefaults(suiteName: "507-parity-\(UUID())"))
            let controller = MapWindowController(document: document, preferences: defaults); document.addWindowController(controller)
            if floating { controller.askAssistant(nil) } else { controller.showAssistant(nil) }
            let host = try #require(controller.canvas?.assistantOverlay)
            #expect(controller.composerPresentation.isPresented && controller.inspector?.selectedTab == .style)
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
        #expect(chat.busy && !chat.includesSelection)
        try await eventually(model: chat) { !chat.busy }
        let (store, _) = try ConversationService(rootDirectory: historyRoot).store(for: document.engine.documentId(),
            parentDocumentID: nil, currentRevision: revision, jobs: NoJobOutcomes(), packagePath: nil)
        ConversationFixtureScope.current?.track(store)
        let conversation = try #require(chat.conversationID)
        let event = try #require(store.recentEvents(conversationID: conversation).first {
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
        let generation = chat.questionGeneration
        try await settleActivityToolbar(overlay)
        let question = try #require(chat.question)
        #expect(question.options == ["Keep it", "Change it"])
        let played = probe.provider?.model.turnsPlayed
        // The canvas card's real option handler, bound to this window's presentation.
        let options = AgentQuestionOptions(model: chat, question: question,
            isPresented: { controller.composerPresentation.isPresented })
        controller.askAssistant(nil); try await settleActivityToolbar(overlay)
        let focusedComposer = try #require(composerFields(overlay).first)
        #expect(controller.window?.firstResponder === focusedComposer)
        controller.cancelOperation(nil)
        #expect(!controller.composerPresentation.isPresented)
        options.choose("Keep it")
        #expect(chat.questionGeneration == generation && chat.question != nil && chat.busy)
        #expect(probe.provider?.model.turnsPlayed == played)
        options.choose("Not an offered option")
        #expect(chat.question != nil)
        controller.askAssistant(nil); try await settleActivityToolbar(overlay)
        options.choose("Keep it")
        try await eventually(model: chat) { !chat.busy }
        #expect(chat.stage == .completed && chat.question == nil)
        #expect(chat.rows.contains { $0.kind == .user && $0.text == "Keep it" })
        #expect(controller.window?.isVisible == false)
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
        let rows = chat.rows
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
        #expect(chat.stage == stage && chat.busy == busy)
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
        #expect(chat.question?.question == question && !chat.stopping)
        controller.askAssistant(nil); try await settleActivityToolbar(overlay)
        #expect(composerFields(overlay).first === field && window.firstResponder === field)
        #expect(field.selectedRange() == NSRange(location: 2, length: 4) && field.typingUndo === typing)
        typing.undo()
        #expect(field.string.isEmpty && chat.composer.isEmpty)
        #expect(chat.question?.question == question && chat.busy)
        #expect(document.proposalModel.record?.operationID == proposalID && document.proposalModel.hasComparison)
        #expect(try document.engine.projectJson() == project)
        #expect(!window.isVisible)
        chat.stop(); try await eventually(model: chat) { !chat.busy }
    }
}
