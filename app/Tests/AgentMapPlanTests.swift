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

    @Test func hikingDeliveryRequiresTheConfirmedProofEvenWhenAnotherPageIsCurrent() throws {
        let document = MapDocument()
        defer { document.close() }
        let defaults = try #require(UserDefaults(suiteName: "HikePages-\(UUID())"))
        let layout = LayoutWorkspaceModel(document: document, defaults: defaults)
        let first = try #require(layout.addPage(.a4, landscape: false))
        let other = try #require(layout.addPage(.a4, landscape: true))
        layout.select(first.id)
        let confirmation = UUID()
        let revision = document.engine.revision()
        let proof = AgentHikingGuide.PDFProof(runID: confirmation, pageID: first.id, revision: revision)
        #expect(proof.matches(confirmation: confirmation, page: first.id, revision: revision, format: "pdf"))
        #expect(!proof.matches(confirmation: nil, page: first.id, revision: revision, format: "pdf"))
        #expect(!proof.matches(confirmation: UUID(), page: first.id, revision: revision, format: "pdf"))
        #expect(!proof.matches(confirmation: confirmation, page: first.id, revision: revision, format: "png"))

        // Preparation can observe a different page without a revision change.
        layout.select(other.id)
        let target = LayoutTarget(pageID: layout.selectedPageID)
        #expect(target.stillTargets(other.id, selection: layout.selectedPageID))
        #expect(document.engine.revision() == revision)
        #expect(!proof.matches(confirmation: confirmation, page: other.id, revision: revision, format: "pdf"))

        // A new preflight can also resolve the original page after an edit.
        layout.select(first.id)
        try #require(layout.apply(.rename("Revised hiking page"), to: first.id, actionName: "Rename Page"))
        let edited = document.engine.revision()
        #expect(edited > revision)
        #expect(!proof.matches(confirmation: confirmation, page: first.id, revision: edited, format: "pdf"))
    }

    @Test(arguments: [false, true])
    func hikingInputsNeedHumanChoicesAndTrackEditsIndependently(westShore: Bool) async throws {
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
        var explicit = initial
        let request = "Make a hiking map of Jenny Lake for students with trails, landmarks, contours and a legend"
        explicit.request = MapBriefRequest(humanRequest: request + " as a PDF")
        #expect(explicit.hikingReady)
        explicit.request = MapBriefRequest(humanRequest: request + " as an A4 landscape PDF")
        #expect(explicit.hikingReady)
        for output in ["A3 PDF", "A5 printable PDF", "A4 or A3 PDF", "printable PNG", "SVG"] {
            explicit.request = MapBriefRequest(humanRequest: request + " as an " + output)
            #expect(!explicit.offersHikingGuide)
        }
        chat.startHike(initial, document: document)
        #expect(chat.hike == nil)
        var edited = initial.request
        edited.area = westShore ? "Jenny Lake west shore" : "Fictional Valley"
        edited.audience = "Cartography students"
        edited.chooseFormat(.pdf)
        chat.updateBrief(edited)
        chat.startHike(try #require(chat.mapBrief), document: document)
        let guide = try #require(chat.hike)
        #expect(!guide.complete && guide.inputs.isEmpty)
        await chat.hikingStep(.pdf, guide: guide, document: document)
        #expect(!chat.busy && guide.message != nil)
        #expect(document.engine.jobList().isEmpty, "Requesting a PDF before checking inputs must start no job")
        let repo = URL(filePath: #filePath).deletingLastPathComponent().appending(path: "../..").standardized
        let prefix = westShore ? "testdata/hiking/" : "evals/skills/data/hiking-"
        if westShore {
            try #require(document.performEngineEdit("Choose UTM 12N") { try $0.setCrs(crs: "EPSG:26912") })
        }
        var ids: [String] = []
        for file in ["trails", "landmarks"] {
            let imported = document.performEngineEdit("Import", changesSchema: true, onError: { Issue.record($0) }) { engine in
                let layer = try engine.importVector(path: repo.appending(path: "\(prefix)\(file).geojson").path, name: "Untrusted")
                ids.append(layer.id)
                return true
            }
            try #require(imported)
        }
        // Engine.importVector records even synchronous fixture imports.
        // The subsequent guide checks must neither import again nor export.
        let imports = document.engine.jobList()
        let importIDs = Set(imports.map(\.id))
        #expect(imports.count == 2 && importIDs.count == 2)
        #expect(imports.allSatisfy { $0.operationId == "data.vector.import" && $0.state == .completed })
        let trailCount: Int64 = westShore ? 11 : 2
        #expect(try document.engine.describeLayer(layerId: ids[0]).rowCount == trailCount)
        #expect(try document.engine.describeLayer(layerId: ids[1]).rowCount == 3)
        document.state.selectedLayerIDs = [ids[1]]
        await guide.check(.trails, document: document, chat: chat)
        #expect(guide.inputs.isEmpty && guide.message != nil)
        await guide.check(.sites, document: document, chat: chat)
        document.state.selectedLayerIDs = [ids[0]]
        await guide.check(.trails, document: document, chat: chat)
        #expect(guide.inputs[.trails]?.id == ids[0] && guide.inputs[.sites]?.id == ids[1])
        await guide.check(.contours, document: document, chat: chat)
        #expect(guide.inputs[.contours] == nil)
        #expect(Set(document.engine.jobList().map(\.id)) == importIDs)
        if westShore {
            try await checkWestShoreElevation(repo, document: document, guide: guide, chat: chat)
        }
        let changed = document.performEngineEdit("Edit trail") { try $0.setLayerOpacity(id: ids[0], opacity: 0.65) }
        try #require(changed)
        await guide.check(document: document, chat: chat)
        #expect(guide.inputs[.trails] == nil && guide.inputs[.sites]?.id == ids[1])
        if westShore {
            #expect(!guide.complete && guide.inputs[.elevation] != nil && guide.inputs[.contours] != nil)
            try await checkReplacedElevation(repo, document: document, guide: guide, chat: chat)
        }
        chat.newConversation()
        #expect(chat.hike == nil)
        await chat.hikingStep(.catalog, guide: guide, document: document)
        #expect(!chat.busy && chat.workflow == nil)
    }

    private func checkWestShoreElevation(_ repo: URL, document: MapDocument,
                                         guide: AgentHikingGuide, chat: AgentChatModel) async throws {
        let dem = GuidedTerrainReview(document: document, file: repo.appending(path: "testdata/hiking/elevation.tif"))
        dem.unit = "metres" // The 3DEP source declares NAVD88 metres outside the TIFF.
        await dem.inspect()?.value
        let info = try #require(dem.inspection?.info)
        #expect(info.width == 96 && info.height == 72 && info.verticalUnit == .metres)
        #expect(info.horizontalCrs?.contains("4269") == true)
        dem.processingCRS = "EPSG:26912"
        dem.resolution = "30"
        dem.confirmed = true
        await dem.prepare()?.value
        try #require(dem.prepared != nil, "\(dem.problem ?? "Missing west shore grid")")
        await dem.add()?.value
        await guide.check(.elevation, document: document, chat: chat)
        let source = try #require(guide.inputs[.elevation]?.id)
        let plan = try #require(ContourPlan("Add 20 m contours with each fifth line emphasized"))
        let run = TerrainVectorRecipeRun()
        await run.run(.contours(plan.options(source)), in: document)?.value
        let count = try #require(run.featureCount)
        try #require(run.add(to: document, name: "Contours", action: "Generate Contours"))
        await guide.check(.contours, document: document, chat: chat)
        let lines = try #require(guide.inputs[.contours]?.id)
        _ = try AgentContourReview.verify(document.engine, layer: lines, source: source, plan: plan, count: count)
        let index = try document.engine.queryTable(layerId: lines, query: .init(offset: 0, limit: 1,
            sort: nil, filter: "is_index AND elevation_m = 2200"))
        #expect(index.total > 0 && guide.complete)
    }

    private func checkReplacedElevation(_ repo: URL, document: MapDocument,
                                        guide: AgentHikingGuide, chat: AgentChatModel) async throws {
        let engine = document.engine
        let source = try #require(guide.inputs[.elevation]?.id)
        let lines = try #require(guide.inputs[.contours]?.id)
        let sites = try #require(guide.inputs[.sites])
        // Change the test interpretation of the untagged TIFF, keeping the
        // grid and layer ID identical. The old lines still record metre heights.
        let replacement = TerrainSourceSpec(location: .linkedFile(path: repo.appending(path: "testdata/hiking/elevation.tif").path),
            band: 1, assumeHorizontalCrs: nil, assumeVerticalUnit: .internationalFeet, attribution: "")
        let report = try CatalogJSON.decode(TerrainSourceConflicts.self,
            from: engine.terrainSourceConflictsForSpecs(layerId: source, sources: [replacement]))
        #expect(report.currentDerivedLayerIDs.contains(lines))
        let options = TerrainReplacementOptions(sources: [replacement], fromLayerId: nil, copyIntoMap: false,
            accept: report.conflicts.filter(\.blocking).map(\.code))
        let operation = try engine.beginTerrainSourceReplacement(layerId: source, options: options, control: TerrainOperationControl())
        let prepared = try await Task.detached { try operation.prepare() }.value
        let replaced = document.performEngineEdit("Replace DEM", onError: { Issue.record($0) }) { engine in
            let layer = try engine.commitPreparedTerrainSource(prepared: prepared)
            #expect(layer.id == source)
            return true
        }
        try #require(replaced)
        document.state.selectedLayerIDs = [source]
        await guide.check(.elevation, document: document, chat: chat)
        try #require(guide.inputs[.elevation]?.id == source)
        #expect(guide.inputs[.sites] == sites && guide.inputs[.contours] == nil)
        document.state.selectedLayerIDs = [lines]
        #expect(try engine.terrainVectorLineage(layerId: lines)?.sourceLayerId == source)
        await guide.check(.contours, document: document, chat: chat)
        #expect(guide.inputs[.contours] == nil && guide.message?.contains("earlier DEM") == true)
        let plan = try #require(ContourPlan("Add 20 m contours with each fifth line emphasized"))
        #expect(throws: (any Error).self) { _ = try AgentContourReview.evidence(source, plan: plan, engine: engine) }
        let hidden = document.performEngineEdit("Keep old contours hidden", onError: { Issue.record($0) }) { engine in
            try engine.setLayerVisibility(id: lines, visible: false)
            return true
        }
        try #require(hidden)
        _ = try AgentContourReview.evidence(source, plan: plan, engine: engine)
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
