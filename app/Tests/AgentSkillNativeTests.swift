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
        let library = try BundledSkillLibrary.packaged(directory: URL(filePath: #filePath).deletingLastPathComponent().appending(path: "../../skills").standardized,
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
        let expected = try #require(SkillCatalog.entries.first { $0.id == "projection-selection" })
        #expect(receipt.identity == expected.identity)
        let advice = try #require(ProjectionAdvice(summary: summary, run: receipt.key.runID))
        #expect(advice.display == engine.crs() && advice.region == "Iceland")
        #expect(ProjectionAdvice(summary: summary, run: UUID()) == nil)
        #expect(throws: (any Error).self) { _ = try AgentProjectionReview.inspect(advice, engine: engine, analysis: false) }
        #expect(summary.skillReads.count == 1 && receipt.observedByModel && receipt.delivery.status == .complete)
        #expect(summary.toolCompletions.map(\.operationID) == ["projection.crs.query", "projection.crs.get"])
        #expect(chat.rows.filter { $0.kind == .skill }.count == 1)
        #expect(chat.rows.contains { $0.kind == .skill && $0.text.contains("projection-selection v\(expected.identity.version)") && $0.text.contains(receipt.identity.sha256) })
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
            Untrusted(try #require(receipt.delivery.presentedJSON), origin: "skill projection-selection@\(receipt.identity.version)").text)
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
    /// #47: a real engine begin_labels report shows the ordinary proposal card,
    /// and Apply makes one native Undo step; a no_change report shows nothing.
    @Test func imageExportFailsClosedOnMissingTerrainAndUnknownPublication() throws {
        let engine = Engine()
        let d = AgentImageReview.Draft(mode: .custom, bounds: .init(minX: 0, minY: 0, maxX: 800, maxY: 800),
                                       width: 800, height: 1000, dpi: 144, physical: false)
        let canvas = CGSize(width: 900, height: 600)
        #expect(throws: (any Error).self) {
            _ = try AgentImageReview.inspect(d, canvas: canvas, engine: engine, terrain: true, format: .png)
        }
        let checked = try AgentImageReview.inspect(d, canvas: canvas, engine: engine, terrain: false, format: .png)
        #expect(checked.fit.minY == -100 && checked.fit.maxY == 900)
        #expect(checked.pixelsWide == 800 && checked.pixelsHigh == 1000)
        let run = UUID()
        let identity = try #require(SkillCatalog.entries.first { $0.id == "export" }?.identity)
        let read = SkillReadReceipt(key: .init(runID: run, index: 1), identity: identity,
                                    delivery: ResultDelivery(result: .bool(true)), observedByModel: true)
        let call = AgentToolCompletion(key: .init(runID: run, index: 2), operationID: "export.terrain.check",
                                       arguments: .object([:]), expectedRevision: nil,
                                       outcome: .success(revision: 0, result: .bool(false), summary: "No terrain"))
        let summary = AgentRunSummary(goal: "Save what I see as an 800 × 1000 PNG", stage: .completed,
            toolCompletions: [call], message: "", finalRevision: 0, presentationObservedKeys: [call.key], skillReads: [read])
        let request = try #require(GuidedMapExport(summary: summary, run: run))
        #expect(GuidedMapExport(summary: summary, run: UUID()) == nil)
        let card = try #require(AgentImageReview(request, conversation: UUID()))
        let unknown = AgentRunSummary(goal: "", stage: .cancelled, toolCompletions: [], message: "",
                                      finalRevision: 0, hasInFlightEffect: true)
        card.settle(unknown, run: run, approved: .init(runID: run, index: 3),
                    step: .mapImage(revision: 0, operation: "export.raster.run", arguments: .object([:])))
        #expect(card.jobID == nil && card.message?.contains("unconfirmed") == true)
        #expect(!engine.canUndo())
    }

    @Test func regionalProjectionRejectsUnknownOrCrossingExtents() throws {
        let crossing = ViewExtent(minX: -179, minY: -10, maxX: 179, maxY: 10)
        let local = ViewExtent(minX: -21, minY: 64, maxX: -17, maxY: 65)
        #expect(throws: (any Error).self) { _ = try AgentProjectionReview.localBounds(crossing, display: "EPSG:4326") }
        #expect(throws: (any Error).self) { _ = try AgentProjectionReview.localBounds(local, display: "unknown") }
        #expect(try AgentProjectionReview.localBounds(local, display: "EPSG:4326").centreLongitude == -19)
    }

    @Test func labelOverlapProposalReportShowsCardAndAppliesAsOneUndo() async throws {
        let scope = try #require(ConversationFixtureScope.current)
        let root = FileManager.default.temporaryDirectory.appending(path: "NativeLabels-\(UUID())")
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true); scope.own(root)
        let source = root.appending(path: "labels.geojson")
        try #"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{},"geometry":{"type":"Point","coordinates":[10,20]}},{"type":"Feature","properties":{},"geometry":{"type":"Point","coordinates":[20,20]}}]}"#.write(to: source, atomically: true, encoding: .utf8)
        let document = MapDocument(); defer { document.close() }
        let engine = document.engine
        let manager = try #require(document.undoManager); manager.groupsByEvent = false
        manager.beginUndoGrouping(); document.importFile(at: source); manager.endUndoGrouping()
        let layer = try #require(engine.listLayers().first).id
        let features = try engine.queryTable(layerId: layer, query: TableQuery(offset: 0, limit: 10, sort: nil, filter: nil)).rows.map(\.featureId)
        try #require(features.count == 2)
        manager.beginUndoGrouping()
        // A refused edit would present a modal error sheet; record it instead.
        try #require(document.performEngineEdit("Pin overlapping labels", onError: { Issue.record($0) }) { engine in
            _ = try engine.setCrs(crs: "EPSG:4326")
            _ = try engine.setStyle(layerId: layer, json: #"{"rules":[{"name":"default","symbol":{"layers":[{"type":"label","text":"X","size":12}]}}]}"#)
            try engine.setViewExtent(extent: ViewExtent(minX: 0, minY: 0, maxX: 100, maxY: 75))
            for feature in features {
                _ = try engine.setLabelOverride(layerId: layer, featureId: feature,
                    labelOverride: LabelOverride(position: MapPoint(x: 20, y: 20), rotationDeg: nil, hidden: false, text: nil))
            }
            return true
        })
        manager.endUndoGrouping()
        let control = try engine.beginAgentRun(documentId: engine.documentId()); defer { control.stop() }
        func invoke(_ id: String, _ arguments: JSONValue) throws -> Outcome {
            Outcome.decode(try engine.invokeAgentControlled(control: control, operationId: id, argumentsJson: arguments.jsonText,
                expectedRevision: engine.revision(), idempotencyKey: nil))
        }
        func previewID() throws -> String {
            guard case .success(_, let result, _) = try invoke("label.preview.render", .object(["width": .number(640), "height": .number(480)])) else {
                Issue.record("No label preview"); return ""
            }
            #expect(result["png_base64"] == nil, "The preview record carries no image bytes")
            return try #require(result["preview"]?["preview_id"]?.stringValue)
        }
        let before = try engine.projectJson(); let revision = engine.revision(); let oldUndo = manager.undoActionName
        let arguments: JSONValue = .object(["operation_id": .string("native-label-repair"), "preview_id": .string(try previewID()),
            "layer_ids": .array([.string(layer)])])
        let run = UUID()
        let staged = AgentToolCompletion(key: .init(runID: run, index: 1), operationID: "agent.proposal.begin_labels", arguments: arguments,
            expectedRevision: revision, outcome: try invoke("agent.proposal.begin_labels", arguments))
        let record = try #require(AgentStagedProposal.decode(staged))
        let model = document.proposalModel
        model.accept(staged)
        try await eventually { !model.isBusy }
        #expect(model.isCardVisible && model.canApply)
        #expect(model.record?.title == "Reduce overlapping labels" && model.record == record)
        #expect(model.record?.rationale.hasPrefix("Measured collision pairs: 1 → 0.") == true)
        #expect(model.beforeImage != nil && model.afterImage != nil)
        #expect(try engine.projectJson() == before && engine.revision() == revision && manager.undoActionName == oldUndo)
        await model.apply()
        #expect(engine.revision() == revision + 1)
        #expect(manager.undoActionName == "Assistant: Reduce overlapping labels")
        #expect(model.message?.contains("Measured glyph overlaps") == true)
        let after = try engine.projectJson()
        manager.undo(); #expect(try modelIgnoringRevision(engine) == modelIgnoringRevision(before))
        manager.redo(); #expect(try modelIgnoringRevision(engine) == modelIgnoringRevision(after))
        // Nothing overlaps now: the engine reports no_change and no card appears.
        let clear: JSONValue = .object(["operation_id": .string("native-label-clear"), "preview_id": .string(try previewID()),
            "layer_ids": .array([.string(layer)])])
        let noChange = AgentToolCompletion(key: .init(runID: run, index: 2), operationID: "agent.proposal.begin_labels", arguments: clear,
            expectedRevision: engine.revision(), outcome: try invoke("agent.proposal.begin_labels", clear))
        guard case .success(_, let report, _) = noChange.outcome else { Issue.record("No label report"); return }
        #expect(report["state"]?.stringValue == "no_change" && report["proposal"] == .null)
        #expect(AgentStagedProposal.decode(noChange) == nil)
        model.accept(noChange)
        #expect(!model.hasProposal && !model.canApply)
        #expect(try modelIgnoringRevision(engine) == modelIgnoringRevision(after))
    }

    private func modelIgnoringRevision(_ engine: Engine) throws -> JSONValue { try modelIgnoringRevision(engine.projectJson()) }
    private func modelIgnoringRevision(_ json: String) throws -> JSONValue {
        var object = try #require(JSONValue.parse(json).objectValue); object.removeValue(forKey: "revision"); return .object(object)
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
    func prepare(conversationID: UUID?, title: String, attachSelection: Bool) async throws -> (AgentRunner, UUID, ModelProfile, Transcript?) {
        guard !closed else { throw CancellationError() }
        let task = Task { try await backend.prepare(conversationID: conversationID, title: title, attachSelection: attachSelection) }
        scope.settle(task); let prepared = try await task.value
        runner = prepared.0; scope.track(prepared.0, coordinator: coordinator)
        if let store = try session.store(documentID: documentID, parentDocumentID: nil, currentRevision: 0, packagePath: nil) { scope.track(store) }
        return prepared
    }
    func hasNativeRequest(_ completion: AgentToolCompletion) -> Bool { backend.hasNativeRequest(completion) }
    func nativeHandler(_ completion: AgentToolCompletion) throws -> (@Sendable (NativeHostContinuation) async throws -> Outcome)? {
        try backend.nativeHandler(completion)
    }
    func proposalStaged(_ completion: AgentToolCompletion, humanRequest: String, runID: UUID, requiredTargets: [String]?, widthDraftID: UUID?) {
        backend.proposalStaged(completion, humanRequest: humanRequest, runID: runID, requiredTargets: requiredTargets, widthDraftID: widthDraftID)
    }
}
