// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoAgent
import CartoEngine
import FoundationModels
import XCTest
@testable import BetterCartography

extension StudioSmokeTests {
    /// Real engine and approval policy, scripted local SDK tool selection.
    /// No model selection or credentials in the developer's profile are read.
    @MainActor
    func testStudioPermission() async throws {
        let output = URL(fileURLWithPath: try XCTUnwrap(Bundle.main.object(forInfoDictionaryKey: "CartoAgentQARoot") as? String))
        let doc = MapDocument()
        defer { doc.close() }
        let source = try fixtureDirectory(in: output).appending(path: "WestFork.geojson")
        try #"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{"name":"West Fork"},"geometry":{"type":"LineString","coordinates":[[0,0],[0.4,0.24],[0.64,0.6],[1,1]]}}]}"#
            .write(to: source, atomically: true, encoding: .utf8)
        let river = try doc.engine.importVector(path: source.path, name: "Rivers")
        let layer = river.id
        try doc.engine.setViewExtent(extent: ViewExtent(minX: -0.25, minY: -0.2, maxX: 1.25, maxY: 1.2))
        _ = try doc.engine.setSimpleStyle(layerId: layer, style: .init(
            fill: nil, stroke: .init(r: 20, g: 97, b: 177, a: 255), strokeWidth: 1))
        _ = try doc.engine.setLayerAssistantProtected(id: layer, protected: true)
        doc.state.refresh(from: doc.engine)
        doc.state.selectedLayerIDs = [layer]
        let original = try doc.engine.projectJson()
        let identity = ModelIdentity(reference: .init(kind: .mlx, repo: "smoke/permission", revision: "pinned"),
                                     runtime: "fake", weightsBytes: 0)
        let attempt = FakeTurn(steps: [.toolCall(name: "style_simple_set",
            argumentsJSON: #"{"layer_id":"\#(layer)","width":0.25}"#)])
        let provider = FakeModelProvider(model: FakeLanguageModel(script: [attempt, attempt, attempt],
            capabilities: [.toolCalling, .guidedGeneration]), identity: identity)
        let coordinator = ResourceCoordinator(profile: .higher, pressure: FakeMemoryPressureSource(),
                                              thermal: FakeThermalStateSource())
        let settings = AgentChatSettings(defaults: try XCTUnwrap(UserDefaults(suiteName: UUID().uuidString)))
        settings.mode = .interactivePreview
        let backend = NativeAgentChatBackend(document: doc, coordinator: coordinator, settings: settings,
                                             prepareProfile: { resources in
            try await resources.ensureProvider(provider, role: .text)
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
        try await wait { !chat.loadingHistory }
        let prompt = "Give Rivers a stroke width of 0.25 pt."
        chat.composer = prompt
        chat.send(subject: StudioAskSubject(document: doc, layout: nil))
        try await wait { chat.approval != nil || !chat.busy }
        let pending = try XCTUnwrap(chat.approval)
        XCTAssertEqual(chat.protectionQuestion?.layerIDs, [layer])
        try await ui.settle()
        try await ui.capture("protected")
        host.cancelOperation(nil)
        XCTAssertFalse(chat.isPermissionQuestionVisible)
        XCTAssertEqual(chat.approval, pending)
        try await ui.settle()
        try await ui.capture("pending")
        chat.showPermissionQuestion()
        try await ui.resize(800, 550)
        try await ui.capture("permission-compact")
        chat.respond(to: pending, decision: .keepProtected)
        try await wait { !chat.busy }
        XCTAssertEqual(try doc.engine.projectJson(), original)
        XCTAssertTrue(chat.stopReceipt?.contains("Kept protected") == true)
        chat.composer = prompt
        chat.send(subject: StudioAskSubject(document: doc, layout: nil))
        try await wait { chat.approval != nil || !chat.busy }
        let second = try XCTUnwrap(chat.approval)
        XCTAssertNotEqual(second.key, pending.key)
        chat.respond(to: pending, decision: .allow)
        XCTAssertEqual(chat.approval, second)
        chat.stop()
        try await wait { !chat.busy }
        XCTAssertEqual(try doc.engine.projectJson(), original)
        XCTAssertTrue(chat.stopReceipt?.contains("No map or file changes were verified") == true)
        host.askAssistant(nil)
        try await ui.settle()
        try await ui.capture("stopped")
    }
}
