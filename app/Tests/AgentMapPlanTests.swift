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
            let backend = NativeAgentChatBackend(document: document, session: session, settings: settings)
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
            }
            #expect(document.engine.revision() == revision)
            #expect(try document.engine.projectJson() == before)
            #expect(document.undoManager?.undoActionName == undo)
        }
    }

    @Test func hikingInputsNeedHumanChoicesAndTrackEditsIndependently() async throws {
        let scope = try #require(ConversationFixtureScope.current)
        let root = FileManager.default.temporaryDirectory.appendingPathComponent("Hike-\(UUID())")
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        scope.own(root)
        let defaults = try #require(UserDefaults(suiteName: "Hike-\(UUID())"))
        let settings = AgentChatSettings(defaults: defaults)
        settings.mode = .full
        let document = MapDocument()
        defer { document.close() }
        let session = DocumentConversationSession(service: ConversationService(rootDirectory: root), jobs: NoJobOutcomes())
        scope.whenQuiescent { session.forget() }
        let backend = NativeAgentChatBackend(document: document, session: session, settings: settings)
        let chat = AgentChatModel(backend: backend)
        try #require(document.installChatPresentationForTesting(chat))
        chat.composer = "Make a hiking map for this valley with trails, landmarks, contour lines and a key. I want a printable page."
        chat.submitComposer()
        try await settle(chat)
        let initial = try #require(chat.mapBrief)
        #expect(initial.offersHikingGuide && !initial.hikingReady)
        chat.startHike(initial, document: document)
        #expect(chat.hike == nil)
        var edited = initial.request
        edited.area = "Fictional Valley"
        edited.audience = "Cartography students"
        edited.chooseFormat(.pdf)
        chat.updateBrief(edited)
        chat.startHike(try #require(chat.mapBrief), document: document)
        let guide = try #require(chat.hike)
        #expect(!guide.complete && guide.inputs.isEmpty)
        await chat.hikingStep(.pdf, guide: guide, document: document)
        #expect(!chat.busy && guide.message != nil)
        let data = URL(filePath: #filePath).deletingLastPathComponent().appending(path: "../../evals/skills/data").standardized
        var ids: [String] = []
        for file in ["trails", "landmarks"] {
            let imported = document.performEngineEdit("Import", changesSchema: true, onError: { Issue.record($0) }) { engine in
                let layer = try engine.importVector(path: data.appending(path: "hiking-\(file).geojson").path, name: "Untrusted")
                ids.append(layer.id)
                return true
            }
            try #require(imported)
        }
        document.state.selectedLayerIDs = [ids[1]]
        await guide.check(.trails, document: document, chat: chat)
        #expect(guide.inputs.isEmpty && guide.message != nil)
        await guide.check(.sites, document: document, chat: chat)
        document.state.selectedLayerIDs = [ids[0]]
        await guide.check(.trails, document: document, chat: chat)
        #expect(guide.inputs[.trails]?.id == ids[0] && guide.inputs[.sites]?.id == ids[1])
        await guide.check(.contours, document: document, chat: chat)
        #expect(guide.inputs[.contours] == nil)
        let changed = document.performEngineEdit("Edit trail") { try $0.setLayerOpacity(id: ids[0], opacity: 0.65) }
        try #require(changed)
        await guide.check(document: document, chat: chat)
        #expect(guide.inputs[.trails] == nil && guide.inputs[.sites]?.id == ids[1])
        #expect(document.engine.jobList().isEmpty)
        chat.newConversation()
        #expect(chat.hike == nil)
        await chat.hikingStep(.catalog, guide: guide, document: document)
        #expect(!chat.busy && chat.workflow == nil)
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
