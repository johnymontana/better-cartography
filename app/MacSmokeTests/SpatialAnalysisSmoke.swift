// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoAgent
import FoundationModels
import SwiftUI
import XCTest
@testable import BetterCartography

extension Journey {
    func analysisTurn(_ tool: String, _ arguments: String = "{}") -> FakeTurn {
        .init(steps: [.toolCall(name: tool, argumentsJSON: arguments)])
    }

    /// Only tool choices are scripted. Capture the live panel before closing
    /// this run, because historic transcripts must never restore an offer.
    func inspectSpatial(_ document: MapDocument, goal: String, skill: String, calls: [FakeTurn],
                        captureName: String, open: Bool = false, replies: [String] = []) async throws -> SpatialReview {
        let engine = document.engine
        let revision = engine.revision(), before = try engine.projectJson()
        let library = try BundledAgentSkills.load(manifest: CapabilityManifest(json: engine.capabilitiesJson()))
        let identity = ModelIdentity(reference: .init(kind: .mlx, repo: "smoke/analysis", revision: "pinned"),
                                     runtime: "fake", weightsBytes: 0)
        var script = [analysisTurn("read_skill", #"{"id":"\#(skill)"}"#)] + calls
        if replies.isEmpty {
            script.append(analysisTurn("finish", #"{"summary":"Review the engine results. The original features are unchanged.","outcome":"done"}"#))
        }
        let provider = FakeModelProvider(model: FakeLanguageModel(script: script, capabilities: [.toolCalling, .guidedGeneration]),
                                         identity: identity)
        let coordinator = ResourceCoordinator(profile: .higher, pressure: FakeMemoryPressureSource(),
                                              thermal: FakeThermalStateSource())
        let suite = "AnalysisSmoke-\(UUID())"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let settings = AgentChatSettings(defaults: defaults)
        settings.mode = .full
        let backend = NativeAgentChatBackend(document: document, coordinator: coordinator, settings: settings,
            prepareProfile: { resources in
                try await resources.ensureProvider(provider, role: .text)
                return ModelProfile(id: "analysis", name: "Scripted analysis", text: identity.reference, vision: nil)
            }, skillLibrary: library)
        let chat = AgentChatModel(backend: backend)
        defer { chat.invalidate(closing: true) }
        chat.composer = goal
        chat.submitComposer()
        for reply in replies {
            try await wait("Review comparison") { chat.question != nil || !chat.busy }
            let question = try XCTUnwrap(chat.question, chat.rows.last?.text ?? "Missing comparison")
            XCTAssertTrue(question.options.contains(reply))
            AgentQuestionOptions(model: chat, question: question).choose(reply)
        }
        try await wait("Assistant · \(skill)") { !chat.busy }
        let review = try XCTUnwrap(chat.spatialReview, chat.rows.last?.text ?? "No analysis receipt")
        let offer = AgentSpatialReview(document: document, model: chat, review: review)
        XCTAssertTrue(offer.current)
        XCTAssertTrue(chat.rows.contains { $0.kind == .skill && $0.text.hasPrefix(skill + " v") })
        XCTAssertEqual(provider.model.turnsPlayed, script.count)
        XCTAssertEqual(engine.revision(), revision)
        XCTAssertEqual(try engine.projectJson(), before)
        let panel = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 620, height: 980),
                             styleMask: .borderless, backing: .buffered, defer: false)
        panel.isReleasedWhenClosed = false
        defer { panel.close() }
        // Mount the already-running conversation as a returning inspector.
        // A first presentation reloads history and retires live spatial offers.
        let presentation = InspectorPresentationContext(document: document)
        _ = presentation.claimInitialLoad()
        panel.contentView = NSHostingView(rootView: AgentChatPanel(model: chat, document: document)
            .environment(\.inspectorPresentationContext, presentation)
            .padding().background(Color(nsColor: .windowBackgroundColor)))
        panel.orderFront(nil)
        try await Task.sleep(for: .milliseconds(300))
        try capture(panel, captureName)
        let live = try XCTUnwrap(offer.current ? chat.spatialReview : nil, "\(skill) lost its live review during presentation")
        guard open else { return live }
        return try XCTUnwrap(offer.open() ? live : nil, "Could not open the \(skill) review in Geoprocessing")
    }

    func measureFeatures() async throws {
        let document = MapDocument()
        NSDocumentController.shared.addDocument(document)
        defer { document.close() }
        let engine = document.engine
        let policy = try engine.measurementPolicy()
        for (name, geometry, goal, suffix) in [
            ("trail", #"{"type":"LineString","coordinates":[[10,0],[11,0]]}"#, "How long is this in miles?", " mi"),
            ("parcel", #"{"type":"Polygon","coordinates":[[[10,0],[10.01,0],[10.01,0.01],[10,0.01],[10,0]]]}"#,
             "What is the area of this parcel in hectares?", " ha")
        ] {
            let file = root.appending(path: "measure-\(name).geojson")
            let json = #"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{},"geometry":\#(geometry)}]}"#
            try Data(json.utf8).write(to: file, options: .withoutOverwriting)
            let layer = try engine.importVector(path: file.path, name: name).id
            document.consumeNativeHistory()
            document.state.refresh(from: engine)
            document.state.selectedLayerIDs = [layer]
            document.state.selectedFeatureLayerID = layer
            document.state.selectedFeatureIDs = [0]
            let input = #"{"source":{"type":"feature","layer_id":"\#(layer)","feature_id":0}}"#
            let review = try await inspectSpatial(document, goal: goal, skill: "measure-feature", calls: [
                analysisTurn("host_selection_get"), analysisTurn("projection_measurement_policy_get"),
                analysisTurn("projection_measurement_get", #"{"request":\#(input)}"#)
            ], captureName: "measure-" + name)
            XCTAssertEqual(review.source, layer)
            XCTAssertEqual(review.feature, 0)
            XCTAssertTrue(review.title.hasSuffix(suffix))
            let record = try JSONValue.parse(engine.inspectMeasurement(requestJson: input))
            if name == "trail" {
                XCTAssertEqual(try XCTUnwrap(record["length_m"]?.doubleValue), 111_319.49079, accuracy: 0.001)
            } else {
                XCTAssertGreaterThan(try XCTUnwrap(record["area_m2"]?.doubleValue), 1_200_000)
            }
        }
        XCTAssertEqual(try JSONValue.parse(engine.measurementPolicy())["policy"], try JSONValue.parse(policy)["policy"])
    }
}
