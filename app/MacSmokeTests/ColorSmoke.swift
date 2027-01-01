// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoAgent
import FoundationModels
import SwiftUI
import XCTest
@testable import BetterCartography

extension Journey {
    var skillTasks: URL {
        URL(filePath: #filePath).deletingLastPathComponent().appending(path: "../../evals/skills").standardized
    }

    /// Run the same scripted SDK calls as the CLI, with a fresh native
    /// Assistant conversation. Only the fixture layer ID differs between hosts.
    func colorConversation(_ task: String, document: MapDocument, aliases: [String: String],
                           artwork: [String: String] = [:], replies: [String] = [], approvingLayer: String? = nil,
                           review: (PendingQuestion) -> Void = { _ in }) async throws -> [AgentChatRow] {
        let input = try JSONValue.parse(String(contentsOf: skillTasks.appending(path: task + ".yaml"), encoding: .utf8))
        let prompt = try XCTUnwrap(input["turns"]?.arrayValue?.last?["text"]?.stringValue)
        var config = try String(contentsOf: skillTasks.appending(path: "mocks/\(task).mock.json"), encoding: .utf8)
        for (alias, id) in aliases {
            config = config.replacingOccurrences(of: "\"$layer:\(alias)\"", with: JSONValue.string(id).jsonText)
        }
        for (alias, id) in artwork {
            config = config.replacingOccurrences(of: "\"$art:\(alias)\"", with: JSONValue.string(id).jsonText)
        }
        let configuration = try HeadlessConfiguration.decode(Data(config.utf8))
        guard case .mock(let script) = configuration.provider else { throw CocoaError(.fileReadCorruptFile) }
        let library = try BundledAgentSkills.load(manifest: CapabilityManifest(json: document.engine.capabilitiesJson()))
        let identity = ModelIdentity(reference: .init(kind: .mlx, repo: "smoke/colors", revision: "pinned"),
                                     runtime: "fake", weightsBytes: 0)
        let provider = FakeModelProvider(model: FakeLanguageModel(script: script, capabilities: [.toolCalling, .guidedGeneration]),
                                         identity: identity)
        let coordinator = ResourceCoordinator(profile: .higher, pressure: FakeMemoryPressureSource(),
                                              thermal: FakeThermalStateSource())
        let defaultsName = "ColorSmoke-\(UUID())"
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
        chat.composer = prompt
        chat.submitComposer()
        for reply in replies {
            try await wait("Comparison review") { chat.question != nil || !chat.busy }
            let question = try XCTUnwrap(chat.question, chat.rows.last?.text ?? "Missing comparison review")
            XCTAssertTrue(question.options.contains(reply), question.question)
            review(question)
            AgentQuestionOptions(model: chat, question: question).choose(reply)
        }
        if let approvingLayer {
            let revision = document.engine.revision()
            try await wait("Exact approval") { chat.approval != nil || !chat.busy }
            let approval = try XCTUnwrap(chat.approval, chat.rows.last?.text ?? "No exact approval")
            XCTAssertEqual(approval.operationID, "style.thematic.apply")
            XCTAssertEqual(approval.arguments["layer_id"]?.stringValue, approvingLayer)
            XCTAssertEqual(approval.expectedRevision, revision)
            XCTAssertEqual(document.engine.revision(), revision, "Nothing may change before Allow")
            XCTAssertEqual(UInt64(clamping: document.state.revision), revision)
            try await captureColorReview("comparison-approval") {
                StudioPermissionDecision(document: document, model: chat, request: approval)
                    .padding().frame(width: 460)
            }
            chat.respond(to: approval, decision: .allow)
        }
        try await wait("Color preview") { !chat.busy }
        XCTAssertEqual(chat.stage, .completed, "\(task) · \(chat.rows.last?.text ?? "no result")")
        XCTAssertEqual(provider.model.turnsPlayed, script.count)
        let conversation = try XCTUnwrap(chat.conversationID)
        let keys = chat.rows.compactMap(\.thematicKey)
        chat.reload(conversationID: conversation)
        try await wait("Reopen color previews") { !chat.loadingHistory }
        XCTAssertEqual(chat.rows.compactMap(\.thematicKey), keys, "History must show the recorded key without a replay")
        XCTAssertEqual(provider.model.turnsPlayed, script.count)
        return chat.rows
    }

    func captureColorReview<Content: View>(_ name: String, @ViewBuilder content: () -> Content) async throws {
        let controller = NSHostingController(rootView: content())
        let window = NSWindow(contentViewController: controller)
        window.isReleasedWhenClosed = false
        defer { window.close() }
        window.setContentSize(controller.view.fittingSize)
        window.center()
        window.makeKeyAndOrderFront(nil)
        try await Task.sleep(for: .milliseconds(350))
        try capture(window, name)
    }

    func colorKeys() async throws {
        let document = MapDocument()
        defer { document.close() }
        let layer = try document.engine.importVector(path: skillTasks.appending(path: "data/districts.geojson").path,
                                                     name: "Districts")
        document.state.refresh(from: document.engine)
        let before = try document.engine.projectJson(), revision = document.engine.revision()
        var previews = [AgentThematicKey]()
        for task in ["sk10-land-cover", "sk11-fixed-rates", "sk12-change"] {
            let rows = try await colorConversation(task, document: document, aliases: ["Districts": layer.id])
            XCTAssertTrue(rows.contains { $0.kind == .skill && $0.text.hasPrefix("map-color v1") })
            previews.append(try XCTUnwrap(rows.compactMap(\.thematicKey).onlyElement))
        }
        XCTAssertEqual(document.engine.revision(), revision)
        XCTAssertEqual(try document.engine.projectJson(), before)
        XCTAssertEqual(previews.map(\.palette), ["Trail Signs", "Tidewater", "Ice and Rust"])
        XCTAssertEqual(previews[1].classes.map(\.count), [3, 0, 0, 0, 2])
        try await captureColorReview("map-color") {
            VStack(alignment: .leading, spacing: 14) {
                Text("Assistant · Districts").font(.title2.bold())
                Text("Recorded previews from three scripted conversations · fictional data")
                HStack(alignment: .top, spacing: 16) {
                    ForEach(previews.indices, id: \.self) { index in
                        AgentThematicKeyView(key: previews[index]).frame(width: 285)
                    }
                }
            }.padding(24).frame(width: 950)
        }
        try await compareDistrictMaps()
    }
}

private extension Array {
    var onlyElement: Element? { count == 1 ? first : nil }
}
