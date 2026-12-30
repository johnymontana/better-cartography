// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoAgent
import FoundationModels
import SwiftUI
import XCTest
@testable import BetterCartography

extension Journey {
    /// Exercise the full native chat, history and comparison. Only the SDK
    /// call choices are scripted. The engine owns the layer IDs and pixels.
    func reviewStyle(_ goal: String, skill: String, script: [FakeTurn], targets: Set<String>,
                     document: MapDocument, controller: MapWindowController, window: NSWindow,
                     captureName: String) async throws {
        let engine = document.engine
        let revision = engine.revision(), snapshot = try engine.projectJson()
        let library = try BundledAgentSkills.load(manifest: CapabilityManifest(json: engine.capabilitiesJson()))
        let identity = ModelIdentity(reference: .init(kind: .mlx, repo: "smoke/style", revision: "pinned"),
                                     runtime: "fake", weightsBytes: 0)
        let provider = FakeModelProvider(model: FakeLanguageModel(script: script, capabilities: [.toolCalling, .guidedGeneration]),
                                         identity: identity)
        let coordinator = ResourceCoordinator(profile: .higher, pressure: FakeMemoryPressureSource(),
                                              thermal: FakeThermalStateSource())
        let defaultsName = "StyleSmoke-\(UUID())"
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
        try await wait("Style review · \(skill)", timeout: .seconds(180)) { !chat.busy }
        try await wait("Render both style previews", timeout: .seconds(300)) { !model.isBusy }
        XCTAssertTrue(chat.rows.contains { $0.kind == .skill && $0.text.hasPrefix(skill + " v") })
        XCTAssertEqual(provider.model.turnsPlayed, script.count)
        XCTAssertEqual(engine.revision(), revision)
        XCTAssertEqual(try engine.projectJson(), snapshot)
        XCTAssertTrue(model.canApply, model.message ?? "No comparison")
        XCTAssertEqual(model.record?.targets, targets)
        controller.showInspector(tab: .assistant)
        document.chatModel.reload(conversationID: try XCTUnwrap(chat.conversationID))
        try await wait("Open style review history") { !document.chatModel.loadingHistory }
        try await Task.sleep(for: .milliseconds(350))
        try capture(window, captureName)
        let before = try XCTUnwrap(model.beforeImage)
        let after = try XCTUnwrap(model.afterImage)
        for (name, image) in [("before", before), ("after", after)] {
            let data = try XCTUnwrap(image.tiffRepresentation)
            try write(XCTUnwrap(NSBitmapImageRep(data: data)), captureName + "-" + name)
        }
    }

    func mapTypography(_ document: MapDocument, controller: MapWindowController, window: NSWindow) async throws {
        let engine = document.engine, revision = engine.revision()
        func id(_ name: String) throws -> String { try XCTUnwrap(document.state.layers.first { $0.name == name }).id }
        let towns = try id("Towns"), rivers = try id("Rivers"), lakes = try id("Lakes")
        let layers = [towns, rivers, lakes]
        let before = try layers.map { try engine.getStyle(layerId: $0) }
        let pin = try XCTUnwrap(engine.labelOverrides(layerId: towns).first { $0.labelOverride.position != nil })
        func placement() throws -> Int {
            let run = try engine.beginAgentRun(documentId: engine.documentId())
            defer { run.stop() }
            let outcome = Outcome.decode(try engine.invokeAgentControlled(control: run, operationId: "label.preview.render",
                argumentsJson: #"{"width":768,"height":1024}"#, expectedRevision: engine.revision(), idempotencyKey: nil))
            guard case .success(_, let result, _) = outcome else { throw CocoaError(.fileReadCorruptFile) }
            return try Int(XCTUnwrap(result["preview"]?["placed_count"]?.doubleValue))
        }
        // Compare the same viewport and pixel grid used to count placements.
        // The scaled inspector preview alone cannot establish legibility.
        func proof(_ stage: String) async throws {
            let copy = try await AgentColorProof.render(engine: engine, width: 768, height: 1024)
            XCTAssertEqual(copy.revision, engine.revision())
            for mode in [AgentColorProof.Mode.original, .gray] {
                let image = try XCTUnwrap(copy.images[mode])
                XCTAssertEqual(image.width, 768)
                XCTAssertEqual(image.height, 1024)
                try write(NSBitmapImageRep(cgImage: image), "map-type-\(stage)-\(mode.rawValue)")
            }
        }
        let placed = try placement()
        try await proof("before")
        var script = [
            FakeTurn(steps: [.toolCall(name: "read_skill", argumentsJSON: #"{"id":"map-typography"}"#)]),
            FakeTurn(steps: [.toolCall(name: "layer_tree_list", argumentsJSON: "{}")])
        ]
        for layer in layers {
            for tool in ["layer_style_get", "label_override_list", "data_layer_describe"] {
                script.append(.init(steps: [.toolCall(name: tool, argumentsJSON: #"{"layer_id":"\#(layer)"}"#)]))
            }
        }
        script.append(.init(steps: [.toolCall(name: "switch_phase", argumentsJSON: #"{"phase":"style_labels","reason":"label.preview.render"}"#)]))
        script.append(.init(steps: [.toolCall(name: "label_preview_render", argumentsJSON: #"{"width":768,"height":1024}"#)]))
        let proposal = ##"""
        {"title":"Type hierarchy","rationale":"Upright towns at 10 pt. Italic rivers at 9 pt and lakes at 10 pt. \##(placed) names placed before at 768 × 1024 px. Check local spelling and dense areas before accepting.","base_revision":\##(revision),"steps":[
          {"operation":"layer.style.set_patch","arguments":{"layer_id":"\##(towns)","patch":[
            {"op":"replace","path":"/rules/0/symbol/layers/1/size","value":10},
            {"op":"add","path":"/rules/0/symbol/layers/1/font","value":{"weight":600,"italic":false}}]}},
          {"operation":"layer.style.set_patch","arguments":{"layer_id":"\##(rivers)","patch":[
            {"op":"replace","path":"/rules/0/symbol/layers/1/size","value":9}]}},
          {"operation":"layer.style.set_patch","arguments":{"layer_id":"\##(lakes)","patch":[
            {"op":"add","path":"/rules/0/symbol/layers/-","value":{"type":"label","text":{"sql":"name"},"size":10,"color":"#203c58","font":{"weight":500,"italic":true}}}]}}
        ]}
        """##
        script.append(.init(steps: [.toolCall(name: "agent_proposal_begin", argumentsJSON: proposal)]))
        try await reviewStyle("Give the towns, rivers and lakes a consistent type system", skill: "map-typography",
                              script: script, targets: Set(layers), document: document, controller: controller,
                              window: window, captureName: "map-typography")
        await document.proposalModel.apply()
        XCTAssertEqual(engine.revision(), revision + 1)
        let after = try placement()
        try await proof("after")
        XCTAssertGreaterThan(placed, 0)
        XCTAssertGreaterThan(after, 0)
        try log("Type review at 768 × 1024 px. Before \(placed) labels, after \(after). Review individual names in both proofs.")
        let current = try XCTUnwrap(engine.labelOverrides(layerId: towns).first { $0.featureId == pin.featureId })
        XCTAssertEqual(current.labelOverride.position?.x, pin.labelOverride.position?.x)
        XCTAssertEqual(current.labelOverride.position?.y, pin.labelOverride.position?.y)
        document.undoManager?.undo()
        try await wait("Undo type hierarchy") { engine.revision() == revision + 2 }
        XCTAssertEqual(try layers.map { try engine.getStyle(layerId: $0) }, before)
        controller.showStyle(nil)
    }
}
