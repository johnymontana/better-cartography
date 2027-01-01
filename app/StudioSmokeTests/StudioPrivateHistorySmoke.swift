// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoAgent
import CartoEngine
import FoundationModels
import XCTest
@testable import BetterCartography

extension StudioSmokeTests {
    /// A real context-budget refusal on an isolated conversation store.
    /// No model selection or credentials in the developer's profile are read.
    @MainActor
    func testStudioPrivateHistory() async throws {
        let output = URL(fileURLWithPath: try XCTUnwrap(Bundle.main.object(forInfoDictionaryKey: "CartoAgentQARoot") as? String))
        let doc = MapDocument()
        defer { doc.close() }
        // XCTest submits these edits without separate AppKit input events.
        let history = try XCTUnwrap(doc.undoManager)
        XCTAssertEqual(history.groupingLevel, 0)
        history.groupsByEvent = false
        defer {
            if history.groupingLevel > 0 { history.endUndoGrouping() }
            history.groupsByEvent = true
        }
        history.beginUndoGrouping()
        let source = try fixtureDirectory(in: output).appending(path: "WestFork.geojson")
        try #"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{"name":"West Fork"},"geometry":{"type":"LineString","coordinates":[[0,0],[0.4,0.24],[0.64,0.6],[1,1]]}}]}"#
            .write(to: source, atomically: true, encoding: .utf8)
        let river = try doc.engine.importVector(path: source.path, name: "Rivers")
        let layer = river.id
        try doc.engine.setViewExtent(extent: ViewExtent(minX: -0.25, minY: -0.2, maxX: 1.25, maxY: 1.2))
        _ = try doc.engine.setSimpleStyle(layerId: layer, style: .init(
            fill: nil, stroke: .init(r: 20, g: 97, b: 177, a: 255), strokeWidth: 1))
        doc.state.refresh(from: doc.engine)
        doc.state.selectedLayerIDs = [layer]
        doc.consumeNativeHistory()
        history.endUndoGrouping()
        let request = "Keep Riverview and place its label north of the bend."
        let identity = ModelIdentity(reference: .init(kind: .mlx, repo: "smoke/retention", revision: "pinned"),
                                     runtime: "fake", weightsBytes: 0)
        let provider = FakeModelProvider(model: FakeLanguageModel(script: [],
            capabilities: [.toolCalling, .guidedGeneration]), identity: identity)
        let coordinator = ResourceCoordinator(profile: .higher, pressure: FakeMemoryPressureSource(),
                                              thermal: FakeThermalStateSource())
        let settings = AgentChatSettings(defaults: try XCTUnwrap(UserDefaults(suiteName: UUID().uuidString)))
        settings.mode = .full
        let backend = NativeAgentChatBackend(document: doc, coordinator: coordinator, settings: settings,
                                             prepareProfile: { resources in
            let transcript = Transcript(entries: [
                .prompt(.init(id: "p", segments: [.text(.init(id: "request", content: request))]))
            ])
            _ = try ConversationHandoff.prepare(transcript: transcript, from: provider, to: provider,
                budget: .init(contextTokens: 2, reservedOutputTokens: 1), inFlight: nil)
            return ModelProfile(id: "smoke", name: "Scripted SDK test", text: identity.reference, vision: nil)
        })
        let chat = AgentChatModel(backend: backend)
        defer { chat.invalidate(closing: true) }
        XCTAssertTrue(doc.installChatPresentationForTesting(chat))
        NSDocumentController.shared.addDocument(doc)
        doc.makeWindowControllers()
        try await StudioSample.activateHost()
        doc.showWindows()
        let host = try XCTUnwrap(doc.windowControllers.first as? MapWindowController)
        let window = try XCTUnwrap(host.window)
        window.makeKeyAndOrderFront(nil)
        let ui = StudioSample(document: doc, window: window, controller: host, rivers: layer, output: output)
        try await ui.resize(1200, 780)
        func wait(_ ready: () -> Bool) async throws {
            let deadline = ContinuousClock.now + .seconds(35)
            while !ready(), ContinuousClock.now < deadline { try await ui.settle() }
            if !ready() { throw CocoaError(.userCancelled) }
        }
        host.showInspector(tab: .assistant)
        try await ui.settle()
        try await wait { !chat.loadingHistory }
        history.beginUndoGrouping()
        XCTAssertTrue(doc.performEngineEdit("Rename river") {
            try $0.renameLayer(id: layer, name: "Riverview")
        })
        history.endUndoGrouping()
        let undo = history.undoActionName
        let project = try doc.engine.projectJson()
        chat.composer = request
        chat.send()
        try await wait { !chat.busy }
        XCTAssertEqual(chat.composer, request)
        XCTAssertEqual(chat.failedDraft, request)
        XCTAssertTrue(chat.unavailable?.contains("context limit") == true)
        try await ui.settle()
        try await ui.capture("history-recover")
        let controller = ConversationHistoryController(session: doc.conversationSession, engine: doc.engine) { nil }
        controller.document = doc
        let model = ConversationHistoryModel(backend: controller)
        controller.model = model
        let conversation = try XCTUnwrap(model.rows.first)
        XCTAssertEqual(model.rows.count, 1)
        let reviewed = try XCTUnwrap(ConversationExportReview(scope: .selected(conversation.id), rows: model.rows))
        XCTAssertFalse(reviewed.includes.contains(request))
        XCTAssertEqual(chat.conversationID, conversation.id)
        chat.composer = "A newer draft"
        chat.reload()
        try await wait { !chat.loadingHistory }
        XCTAssertEqual(chat.failedDraft, request)
        XCTAssertEqual(chat.composer, "A newer draft")
        chat.composer = ""
        chat.restoreFailedDraft()
        XCTAssertEqual(chat.composer, request)
        let diagnostic = try XCTUnwrap(ConversationExportReview(scope: .diagnostics, rows: model.rows))
        let destination = output.appending(path: "history-diagnostics.jsonl")
        model.saveReviewed(diagnostic, to: destination)
        XCTAssertFalse(try String(contentsOf: destination, encoding: .utf8).contains(request))
        let historyFile = output.appending(path: "selected-history.json")
        model.saveReviewed(reviewed, to: historyFile)
        XCTAssertTrue(FileManager.default.fileExists(atPath: historyFile.path))
        model.delete(conversation)
        XCTAssertTrue(model.rows.isEmpty)
        XCTAssertTrue(chat.rows.isEmpty)
        XCTAssertNil(chat.conversationID)
        XCTAssertEqual(chat.composer, request)
        XCTAssertEqual(try doc.engine.projectJson(), project)
        XCTAssertEqual(history.undoActionName, undo)
        history.undo()
        XCTAssertEqual(doc.engine.listLayers().first?.name, "Rivers")
    }
}
