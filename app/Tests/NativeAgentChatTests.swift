// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoAgent
import CartoEngine
import FoundationModels
import SwiftUI
import Testing

/// Actual Engine + native router + Runner + SDK fake provider. These deterministic
/// boundary checks are not real-model or hardware qualification.
@MainActor @Suite(.serialized, .timeLimit(.minutes(1)))
struct NativeAgentChatTests {
    private func directory() throws -> URL {
        let url = FileManager.default.temporaryDirectory.appendingPathComponent("Chat45-\(UUID())")
        try FileManager.default.createDirectory(at: url, withIntermediateDirectories: true)
        return url
    }
    private func eventually(_ check: @MainActor () -> Bool) async throws {
        let deadline = ContinuousClock.now + .seconds(10)
        while !check(), ContinuousClock.now < deadline { try await Task.sleep(for: .milliseconds(10)) }
        #expect(check())
    }
    private func model(document: MapDocument, root: URL, script: [FakeTurn]) async throws -> AgentChatModel {
        let identity = ModelIdentity(reference: .init(kind: .mlx, repo: "test/chat45", revision: "pinned"), runtime: "fake", weightsBytes: 0)
        let provider = FakeModelProvider(model: FakeLanguageModel(script: script, capabilities: [.toolCalling, .guidedGeneration]), identity: identity)
        let coordinator = ResourceCoordinator(profile: .higher, pressure: FakeMemoryPressureSource(), thermal: FakeThermalStateSource())
        let profile = ModelProfile(id: "test-chat45", name: "Protocol test profile", text: identity.reference, vision: nil)
        let session = DocumentConversationSession(service: ConversationService(rootDirectory: root), jobs: NoJobOutcomes())
        let backend = NativeAgentChatBackend(document: document, coordinator: coordinator, session: session,
                                              prepareProfile: { coordinator in
            try await coordinator.ensureProvider(provider, role: .text); return profile
        })
        return AgentChatModel(backend: backend)
    }

    @Test func actualDocumentRunnerAndHostingPanelStreamVerifiedReadAndReopenHistoryWithoutRunning() async throws {
        let root = try directory(); defer { try? FileManager.default.removeItem(at: root) }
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

    @Test func stopDuringStreamingKeepsTheRealCancelledRunAndManualEditsRemainIndependent() async throws {
        let root = try directory(); defer { try? FileManager.default.removeItem(at: root) }
        let document = MapDocument(); defer { document.close() }
        let model = try await model(document: document, root: root, script: [FakeTurn(steps: [.text("Starting"), .delay(.seconds(30)), .text("Late text")])])
        model.composer = "Inspect this map"; model.send()
        try await eventually { model.busy && model.activity.contains("local model output") }
        let revision = document.engine.revision()
        _ = try document.engine.setCrs(crs: "EPSG:4326")
        document.changed()
        model.stop()
        #expect(model.stage == .cancelling)
        try await eventually { !model.busy }
        #expect(model.stage == .cancelled && !model.rows.contains { $0.text.contains("Late text") })
        #expect(document.engine.revision() == revision + 1)
        #expect(document.state.crs == "EPSG:4326")
    }

    @Test func tenDeterministicTurnsRetainManualEditAndScopedSavedHistory() async throws {
        let root = try directory(); defer { try? FileManager.default.removeItem(at: root) }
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
        let conversation = try #require(model.conversationID)
        #expect(store.runs(conversationID: conversation).count == 10)
        #expect(store.runs(conversationID: conversation).allSatisfy { $0.state == .completed })
        #expect(store.recentEvents(conversationID: conversation).filter { $0.kind == .toolResult && $0.capabilityID == "layer.tree.list" }.count == 10)
    }

    @Test func revisedGoalUsesTheSameActualRunnerAfterQuiescingAPausedQuestion() async throws {
        let root = try directory(); defer { try? FileManager.default.removeItem(at: root) }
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

    @Test func sameUUIDReadRefreshesActualNativeHostAndChat() throws {
        let document = MapDocument(); defer { document.close() }
        let original = try document.nativeAgentHost(); let id = document.engine.documentId()
        let incarnation = document.documentModelIncarnation
        let unchanged = try document.nativeAgentHost()
        #expect(unchanged === original)
        document.documentModelDidRead() // Same path called only after an accepted read.
        #expect(document.engine.documentId() == id && document.documentModelIncarnation != incarnation)
        let fresh = try document.nativeAgentHost()
        #expect(fresh !== original && fresh.router !== original.router)
        #expect(original.router.documentID().isEmpty)
    }
}
