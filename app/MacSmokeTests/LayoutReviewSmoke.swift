// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoAgent
import FoundationModels
import SwiftUI
import XCTest
@testable import BetterCartography

extension Journey {
    /// Exercise the full native chat, history and comparison. Only the SDK
    /// call choices are scripted. The engine owns the artwork IDs and pixels.
    func reviewLayout(_ goal: String, skill: String, script: [FakeTurn], targets: Set<String>,
                     document: MapDocument, controller: MapWindowController, window: NSWindow,
                     variant: String, captureName: String?) async throws {
        let engine = document.engine
        let revision = engine.revision(), snapshot = try engine.projectJson()
        let library = try BundledAgentSkills.load(manifest: CapabilityManifest(json: engine.capabilitiesJson()))
        let identity = ModelIdentity(reference: .init(kind: .mlx, repo: "smoke/layout", revision: "pinned"),
                                     runtime: "fake", weightsBytes: 0)
        let provider = FakeModelProvider(model: FakeLanguageModel(script: script, capabilities: [.toolCalling, .guidedGeneration]),
                                         identity: identity)
        let coordinator = ResourceCoordinator(profile: .higher, pressure: FakeMemoryPressureSource(),
                                              thermal: FakeThermalStateSource())
        let defaultsName = "LayoutSmoke-\(UUID())"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: defaultsName))
        defer { defaults.removePersistentDomain(forName: defaultsName) }
        let settings = AgentChatSettings(defaults: defaults)
        settings.mode = .full
        let backend = NativeAgentChatBackend(document: document, coordinator: coordinator, settings: settings,
            prepareProfile: { resources in
                try await resources.ensureProvider(provider, role: .text)
                return ModelProfile(id: "smoke", name: "Scripted smoke", text: identity.reference, vision: nil)
            }, skillLibrary: library)
        let chat = AgentChatModel(backend: backend)
        defer { chat.invalidate(closing: true) }
        let model = document.proposalModel
        chat.composer = goal
        chat.submitComposer()
        try await wait("Layout review · \(skill)", timeout: .seconds(180)) { !chat.busy && !model.isBusy }
        XCTAssertTrue(chat.rows.contains { $0.kind == .skill && $0.text.hasPrefix(skill + " v") })
        XCTAssertEqual(provider.model.turnsPlayed, script.count)
        XCTAssertEqual(engine.revision(), revision)
        XCTAssertEqual(try engine.projectJson(), snapshot)
        let proposal = try XCTUnwrap(model.canApply ? model.record : nil, model.message ?? "No comparison")
        XCTAssertEqual(proposal.targets, targets)
        model.selectedVariant = variant
        guard let captureName else { return }
        controller.showInspector(tab: .assistant)
        document.chatModel.reload(conversationID: try XCTUnwrap(chat.conversationID))
        try await wait("Open layout review history") { !document.chatModel.loadingHistory }
        try await Task.sleep(for: .milliseconds(350))
        try capture(window, captureName)
    }
}
