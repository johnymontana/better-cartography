// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoAgent
import CartoEngine
import FoundationModels
import XCTest
@testable import BetterCartography

extension StudioSmokeTests {
    /// Stage real proposals with scripted local SDK turns on an isolated document.
    /// No model selection or credentials in the developer's profile are read.
    @MainActor
    func testStudioReprepare() async throws {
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
        let revision = doc.engine.revision()
        let identity = ModelIdentity(reference: .init(kind: .mlx, repo: "smoke/reprepare", revision: "pinned"),
                                     runtime: "fake", weightsBytes: 0)
        func begin(_ id: String, _ revision: UInt64) -> FakeTurn {
            let fields: JSONValue = .object(["layer_id": .string(layer), "width": .number(1.2)])
            let step: JSONValue = .object(["operation": .string("style.simple.set"), "arguments": .string(fields.jsonText)])
            let payload: JSONValue = .object(["operation_id": .string(id), "base_revision": .integer(Int64(revision)),
                "title": .string("Refine the river stroke"), "rationale": .string("Bring Rivers to 1.2 pt."),
                "steps": .array([step])])
            return FakeTurn(steps: [.toolCall(name: "agent_proposal_begin", argumentsJSON: payload.jsonText)])
        }
        let script: [FakeTurn] = [
            .init(steps: [.toolCall(name: "layer_tree_list", argumentsJSON: "{}")]),
            begin("original-width", revision),
            .init(steps: [.toolCall(name: "switch_phase",
                argumentsJSON: #"{"phase":"style_labels","reason":"Read style.simple.get before proposing"}"#)]),
            .init(steps: [.toolCall(name: "style_simple_get", argumentsJSON: #"{"layer_id":"\#(layer)"}"#)]),
            begin("refreshed-width", revision + 2)
        ]
        let provider = FakeModelProvider(model: FakeLanguageModel(script: script,
            capabilities: [.toolCalling, .guidedGeneration]), identity: identity)
        let coordinator = ResourceCoordinator(profile: .higher, pressure: FakeMemoryPressureSource(),
                                              thermal: FakeThermalStateSource())
        let settings = AgentChatSettings(defaults: try XCTUnwrap(UserDefaults(suiteName: UUID().uuidString)))
        settings.mode = .full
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
        chat.composer = "Make this river easier to read"
        chat.send()
        let proposal = doc.proposalModel
        try await wait { !chat.busy && !proposal.isBusy }
        XCTAssertTrue(proposal.hasComparison)
        proposal.hideCard()
        history.beginUndoGrouping()
        XCTAssertTrue(doc.performEngineEdit("Change river ink") {
            try $0.setSimpleStyle(layerId: layer, style: .init(
                fill: nil, stroke: .init(r: 91, g: 155, b: 213, a: 255), strokeWidth: 1))
        })
        XCTAssertTrue(doc.performEngineEdit("Place river label") {
            try $0.setLabelOverride(layerId: layer, featureId: 0, labelOverride:
                .init(position: MapPoint(x: 0.4, y: 0.7), rotationDeg: nil, hidden: false, text: "River"))
        })
        history.endUndoGrouping()
        let labels = try doc.engine.labelOverrides(layerId: layer)
        let manual = try doc.engine.projectJson()
        try await wait { !proposal.isBusy }
        proposal.showCard()
        try await wait { !proposal.isBusy }
        XCTAssertTrue(proposal.isOutOfDate && !proposal.canApply)
        XCTAssertEqual(proposal.refreshReview?.requiresDecision, false)
        try await ui.settle()
        try await ui.capture("review-ink")
        await proposal.reprepare()
        try await wait { !chat.busy && !proposal.isBusy }
        XCTAssertEqual(proposal.record?.operationID, "refreshed-width")
        XCTAssertEqual(try doc.engine.projectJson(), manual)
        try await ui.settle()
        try await ui.capture("review-width")
        await proposal.apply()
        try await wait { !proposal.isBusy }
        let after = try XCTUnwrap(doc.engine.simpleStyle(layerId: layer))
        XCTAssertEqual(after.strokeWidth, 1.2)
        XCTAssertEqual(after.stroke?.r, 91)
        XCTAssertEqual(try doc.engine.labelOverrides(layerId: layer), labels)
        try await ui.settle()
        try await ui.capture("review-applied")
        doc.undoManager?.undo()
        try await ui.settle()
        let before = try XCTUnwrap(doc.engine.simpleStyle(layerId: layer))
        XCTAssertEqual(before.strokeWidth, 1)
        XCTAssertEqual(before.stroke?.r, 91)
        XCTAssertEqual(try doc.engine.labelOverrides(layerId: layer), labels)
        try await ui.capture("review-preserved")
    }
}
