// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoAgent
import CartoEngine
import Testing

/// Exercise the production document and engine with independent template
/// copies. Only fixture setup changes the second document.
@MainActor @Suite(ConversationFixtureLifetime(), .serialized, .timeLimit(.minutes(2)))
struct AgentMapPlanTests {
    @Test func theSameVisitorPDFUsesRealSourcesAndStopsWhenTheElevationIsMissing() async throws {
        let scope = try #require(ConversationFixtureScope.current)
        let root = FileManager.default.temporaryDirectory.appendingPathComponent("Plan-\(UUID())")
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        scope.own(root)
        let defaults = try #require(UserDefaults(suiteName: "Plan-\(UUID())"))
        let settings = AgentChatSettings(defaults: defaults)
        settings.mode = .full
        let prompt = "Make an A4 visitor PDF for families"
        for withTerrain in [true, false] {
            let document = try await BundledSampleLoader.makeDocument(bundle: Bundle(for: MapDocument.self))
            defer { document.close() }
            let terrain = try #require(document.state.layers.first { $0.kind == "terrain" })
            if !withTerrain {
                try #require(document.performEngineEdit("Remove test terrain", onError: { Issue.record($0) }) {
                    try $0.removeLayer(id: terrain.id)
                    return true
                })
            }
            let layout = LayoutWorkspaceModel(document: document, defaults: defaults)
            let page = try #require(layout.addPage(.a4, landscape: false))
            let frame = try #require(layout.addMapFrame())
            try await document.synchronizeAgentContext()
            let before = try document.engine.projectJson()
            let revision = document.engine.revision()
            let undo = document.undoManager?.undoActionName
            let session = DocumentConversationSession(service: ConversationService(rootDirectory: root), jobs: NoJobOutcomes())
            scope.whenQuiescent { session.forget() }
            let backend = NativeAgentChatBackend(document: document, session: session, settings: settings,
                                                  prepareProfile: { _ in throw CocoaError(.fileReadNoSuchFile) })
            let chat = AgentChatModel(backend: backend)
            defer { chat.invalidate(closing: true) }
            chat.composer = prompt
            chat.submitComposer()
            try await settle(chat)
            let plan = try #require(chat.mapBrief?.plan)
            #expect(plan.origin.documentID == document.engine.documentId() && plan.origin.revision == revision)
            #expect(plan.origin.conversationID == chat.conversationID)
            #expect(plan.target == .pagePDF)
            if withTerrain {
                #expect(plan.stop == nil)
                let binding = try #require(plan.steps.first { $0.id == .elevation }?.binding)
                guard case .elevation(let layerID, let ids) = binding else {
                    Issue.record("No verified elevation source")
                    return
                }
                #expect(layerID == terrain.id && !ids.isEmpty)
                #expect(ids.allSatisfy { before.contains($0) })
                #expect(plan.steps.first { $0.id == .page }?.binding == .page(page.id))
                #expect(plan.steps.first { $0.id == .frame }?.binding == .frame(pageID: page.id, id: frame))
                #expect(!plan.steps.contains { $0.operationID == "art.frame.add" })
                let step = try #require(plan.steps.first { $0.id == .design })
                chat.toggleManualStep(step)
                chat.reload()
                try await settle(chat)
                let manual = try #require(chat.mapBrief?.plan?.steps.first { $0.id == .design })
                #expect(manual.mode == .manual && manual.binding == nil)
                let history = try await backend.history(conversationID: plan.origin.conversationID)
                #expect(history.runs.isEmpty)
                #expect(history.events.contains { $0.kind == .briefCorrection && $0.text?.contains("By hand") == true })
                chat.changeBriefOrientation("Landscape")
                #expect(chat.mapBrief?.plan?.steps.contains { $0.operationID == "page.tree.add" } == true)
                chat.reload()
                try await settle(chat)
            } else {
                #expect(plan.stop == .missing(.elevation))
                #expect(plan.steps.map(\.id) == [.map, .catalogProposal])
                let fetch = try #require(plan.steps.last)
                chat.toggleManualStep(fetch)
                chat.refreshBrief(plan.origin)
                try await settle(chat)
                let brief = try #require(chat.mapBrief)
                #expect(brief.plan?.stop == .missing(.elevation))
                #expect(brief.manualSteps == [.catalogProposal])
                #expect(brief.nextStep(at: Int(revision)).contains("declined"))
                #expect(brief.nextStep(at: Int(revision) + 1).contains("changed"))
                #expect(chat.workflow == nil)
                let history = try await backend.history(conversationID: plan.origin.conversationID)
                #expect(history.runs.isEmpty)
                #expect(history.events.filter { $0.kind == .userPrompt }.count == 1)

                // Retry from the same corrected brief with no model installed.
                chat.toggleManualStep(try #require(brief.plan?.steps.last))
                chat.changeBriefOrientation("Landscape")
                chat.reload()
                try await settle(chat)
                let corrected = try #require(chat.mapBrief)
                chat.composer = "Keep this unsent draft"
                chat.requestBriefData(corrected)
                let deadline = ContinuousClock.now + .seconds(20)
                while chat.busy && ContinuousClock.now < deadline { try await Task.sleep(for: .milliseconds(10)) }
                #expect(!chat.busy && chat.stage == .failed && chat.unavailable != nil)
                #expect(chat.mapBrief?.origin == corrected.origin)
                #expect(chat.mapBrief?.corrections == corrected.corrections)
                #expect(chat.mapBrief?.orientation == "Landscape")
                #expect(chat.composer == "Keep this unsent draft")
                #expect(chat.displayedWorkflow == nil)
                chat.changeBriefOrientation("Portrait")
                #expect(chat.mapBrief?.orientation == "Portrait")
                try await reloadHistory(chat)
                #expect(chat.rows.contains { $0.text.contains("Portrait") })
                #expect(chat.mapBrief?.orientation == "Portrait")
            }
            #expect(document.engine.revision() == revision)
            #expect(try document.engine.projectJson() == before)
            #expect(document.undoManager?.undoActionName == undo)
        }
    }

    @MainActor private final class VisitorPreparation {
        var interrupt: () -> Void = {}
        var entered = false
        func run() { entered = true; interrupt() }
    }

    @Test(arguments: [true, false])
    func visitorPreparationSettlesAfterStopOrMapChange(stop: Bool) async throws {
        let scope = try #require(ConversationFixtureScope.current)
        let root = FileManager.default.temporaryDirectory.appendingPathComponent("Plan-\(UUID())")
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        scope.own(root)
        let document = try await BundledSampleLoader.makeDocument(bundle: Bundle(for: MapDocument.self))
        defer { document.close() }
        let terrain = try #require(document.engine.listLayers().first { $0.kind == "terrain" })
        let settings = AgentChatSettings(defaults: try #require(UserDefaults(suiteName: "Plan-\(UUID())")))
        settings.mode = .full
        let session = DocumentConversationSession(service: ConversationService(rootDirectory: root), jobs: NoJobOutcomes())
        scope.whenQuiescent { session.forget() }
        let coordinator = ResourceCoordinator(profile: .higher, pressure: FakeMemoryPressureSource(),
                                              thermal: FakeThermalStateSource())
        let preparation = VisitorPreparation()
        // Interrupt the actual preparation boundary without racing a sleep or starting a provider.
        let backend = NativeAgentChatBackend(document: document, coordinator: coordinator, session: session,
                                              settings: settings, prepareProfile: { _ in
            await preparation.run()
            return ModelProfile(id: "visitor", name: "Fixture",
                                text: .init(kind: .mlx, repo: "test/visitor", revision: "pinned"), vision: nil)
        })
        let chat = AgentChatModel(backend: backend)
        defer { chat.invalidate(closing: true) }
        preparation.interrupt = { [weak chat] in
            if stop { chat?.stop() }
            else {
                #expect(document.performEngineEdit("Manual opacity") {
                    try $0.setLayerOpacity(id: terrain.id, opacity: terrain.opacity == 1 ? 0.5 : 1)
                })
            }
        }
        chat.composer = "Make an A4 visitor PDF for families"
        chat.submitComposer()
        try await settle(chat)
        let plan = try #require(chat.mapBrief?.plan)
        chat.startVisitor(plan, document: document)
        let id = try #require(chat.visitor?.id)
        chat.nextVisitor(id, document: document)
        try await settle(chat)
        #expect(preparation.entered)
        #expect(!chat.stopping && chat.stage == .cancelled && chat.activity == "Stopped before inference")
        guard case .held(let reason)? = chat.visitor?.phase else {
            Issue.record("Interrupted visitor review did not hold")
            return
        }
        #expect(reason.contains(stop ? "Stopped" : "changed during preparation"))
        let history = try await backend.history(conversationID: plan.origin.conversationID)
        #expect(history.runs.isEmpty)
    }

    @Test func failedDesignPreparationLeavesTheCorrectedPlanAndManualEditsAvailable() async throws {
        let root = FileManager.default.temporaryDirectory.appendingPathComponent("Plan-\(UUID())")
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        let scope = try #require(ConversationFixtureScope.current)
        scope.own(root)
        let document = try await BundledSampleLoader.makeDocument(bundle: Bundle(for: MapDocument.self))
        defer { document.close() }
        let settings = AgentChatSettings(defaults: try #require(UserDefaults(suiteName: "Plan-\(UUID())")))
        settings.mode = .full
        let session = DocumentConversationSession(service: ConversationService(rootDirectory: root), jobs: NoJobOutcomes())
        scope.whenQuiescent { session.forget() }
        let backend = NativeAgentChatBackend(document: document, session: session, settings: settings,
                                              prepareProfile: { _ in throw CocoaError(.fileReadNoSuchFile) })
        let chat = AgentChatModel(backend: backend)
        defer { chat.invalidate(closing: true) }
        chat.composer = "Make a visitor map without terrain as PNG"
        chat.requestBrief()
        try await settle(chat)
        chat.changeBriefOrientation("Landscape")
        let brief = try #require(chat.mapBrief)
        let plan = try #require(brief.plan)
        let review = try #require(MapWorkflowReview(plan: plan))
        #expect(!review.needsRecheck(at: Int(plan.origin.revision)))
        #expect(review.needsRecheck(at: Int(plan.origin.revision) + 1))
        let snapshot = try document.engine.projectJson()
        chat.startBriefDesign(plan, document: document)
        let deadline = ContinuousClock.now + .seconds(20)
        while chat.busy && ContinuousClock.now < deadline { try await Task.sleep(for: .milliseconds(10)) }
        let blocked = try #require(chat.workflow)
        #expect(blocked.phase == .blocked)
        #expect(chat.unavailable != nil)
        chat.dismissWorkflow(blocked.id)
        #expect(chat.mapBrief?.request == brief.request)
        #expect(chat.mapBrief?.plan == plan)
        #expect(chat.mapBrief?.corrections == brief.corrections)
        // Dismissal queues a checkpoint. Reload waits for that write and
        // the orientation correction before we release the history store.
        try await reloadHistory(chat)
        #expect(chat.displayedWorkflow == nil)
        #expect(chat.mapBrief?.request == brief.request)
        let history = try await backend.history(conversationID: brief.conversationID)
        #expect(history.events.contains { $0.kind == .briefCorrection })
        #expect(history.checkpoint == nil)
        #expect(try document.engine.projectJson() == snapshot)
        #expect(chat.mapBrief?.plan == plan)
    }

    // A quiet composer can still have queued brief corrections or workflow
    // checkpoints. Reload waits for both before the fixture releases SQLite.
    private func reloadHistory(_ chat: AgentChatModel) async throws {
        chat.reload()
        try #require(chat.loadingHistory)
        try await settle(chat)
    }

    @Test func changingTheSelectionRequiresFreshEvidenceAndConfirmation() async throws {
        let document = MapDocument()
        defer { document.close() }
        let file = URL(filePath: #filePath).deletingLastPathComponent()
            .appending(path: "../../evals/skills/data/district-rates.geojson").standardized
        let layer = try document.engine.importVector(path: file.path, name: "Districts").id
        document.consumeNativeHistory()
        document.state.refresh(from: document.engine)
        document.state.selectedLayerIDs = [layer]
        try await document.synchronizeAgentContext()
        let defaults = try #require(UserDefaults(suiteName: "Plan-\(UUID())"))
        let settings = AgentChatSettings(defaults: defaults)
        settings.mode = .full
        let chat = AgentChatModel(backend: NativeAgentChatBackend(document: document, settings: settings,
            prepareProfile: { _ in throw CocoaError(.fileReadNoSuchFile) }))
        defer { chat.invalidate(closing: true) }
        let snapshot = try document.engine.projectJson()
        let undo = document.undoManager?.undoActionName
        chat.composer = "What map type works for regional shares?"
        #expect(!chat.requiresInference)
        chat.submitComposer()
        try await settle(chat)
        let brief = try #require(chat.mapBrief)
        guard case .ready(let source) = brief.evidence.mapForm else {
            Issue.record("Expected schema and supported encodings for Districts")
            return
        }
        let choice = MapForm.Choice(measure: .share, value: "vacant", denominator: "units", units: "homes")
        #expect(brief.plan == nil && source.geometry == "POLYGON")
        document.state.selectedLayerIDs = []
        chat.confirmMapForm(choice, for: source, document: document)
        #expect(chat.mapBrief?.plan == nil)
        chat.refreshBrief(brief.origin)
        try await settle(chat)
        #expect(chat.mapBrief?.plan == nil)
        document.state.selectedLayerIDs = [layer]
        chat.refreshBrief(brief.origin)
        try await settle(chat)
        chat.confirmMapForm(choice, for: source, document: document)
        #expect(chat.mapBrief?.plan?.steps.last?.skill?.id == "thematic-fill")
        let confirmed = try #require(chat.mapBrief)
        let revision = document.state.revision
        #expect(confirmed.nextStep(at: revision, selection: [layer]) == "Review Choropleth")
        #expect(confirmed.nextStep(at: revision, selection: ["another"]).contains("Selection changed"))
        #expect(confirmed.nextStep(at: revision, selection: []).contains("Selection changed"))
        chat.closeBrief()
        #expect(chat.mapBrief == nil)
        #expect(try document.engine.projectJson() == snapshot)
        #expect(document.state.selectedLayerIDs == [layer])
        #expect(document.undoManager?.undoActionName == undo)
    }

    private func settle(_ chat: AgentChatModel) async throws {
        let deadline = ContinuousClock.now + .seconds(30)
        while (chat.busy || chat.loadingHistory), ContinuousClock.now < deadline {
            try await Task.sleep(for: .milliseconds(20))
        }
        try #require(!chat.busy && !chat.loadingHistory)
        try #require(chat.unavailable == nil, "\(chat.unavailable ?? "")")
    }
}
