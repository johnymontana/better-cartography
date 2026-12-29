// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoAgent
import CartoEngine
import CryptoKit
import Darwin
import FoundationModels
import XCTest
@testable import BetterCartography

/// An isolated index. The smoke host cannot add its synthetic records to a map.
private struct ReplayClient: CatalogEngineClient, CatalogAcquisitionLauncher {
    let index: CatalogReplayIndex
    private var refusal: EngineError { .Failed(message: "Search replay is read-only.") }
    var availability: CatalogAcquisitionAvailability { .notInThisBuild("Search replay is read-only.") }
    func run(planJson: String, planId: String) throws -> String { throw refusal }
    func catalogSearch(requestJson: String) throws -> String {
        try index.catalogSearch(requestJson: requestJson)
    }
    func catalogDescribe(datasetId: String) throws -> String { throw refusal }
    func catalogPlan(requestJson: String) throws -> String { throw refusal }
    func catalogDescribeService(url: String, control: ServiceDescribeControl) throws -> String { throw refusal }
    func catalogSetServiceLicence(requestJson: String) throws -> String { throw refusal }
    func catalogStacSearch(requestJson: String, control: ServiceDescribeControl) throws -> String { throw refusal }
}

@MainActor
enum CatalogReplaySmoke {
    private static let prompt = "Get trails and elevation here"

    /// Install before making windows so the visible Assistant uses the scripted
    /// provider. The forbidden third turn must never run after a proposal.
    static func install(in document: MapDocument) throws -> FakeModelProvider {
        let library = try BundledAgentSkills.load(manifest: CapabilityManifest(json: document.engine.capabilitiesJson()))
        let identity = ModelIdentity(reference: .init(kind: .mlx, repo: "smoke/catalog", revision: "pinned"),
                                     runtime: "fake", weightsBytes: 0)
        let provider = FakeModelProvider(model: FakeLanguageModel(script: [
            .init(steps: [.toolCall(name: "read_skill", argumentsJSON: #"{"id":"catalog-plans"}"#)]),
            .init(steps: [.toolCall(name: "catalog_proposal_get", argumentsJSON:
                JSONValue.object(["text": .string(prompt), "area": .string("map_extent")]).jsonText)]),
            .init(steps: [.toolCall(name: "catalog_acquisition_run", argumentsJSON: #"{"plan_id":"x","plan":{}}"#)])
        ], capabilities: [.toolCalling, .guidedGeneration]), identity: identity)
        let coordinator = ResourceCoordinator(profile: .higher, pressure: FakeMemoryPressureSource(),
                                              thermal: FakeThermalStateSource())
        let backend = NativeAgentChatBackend(document: document, coordinator: coordinator, prepareProfile: { resources in
            try await resources.ensureProvider(provider, role: .text)
            return ModelProfile(id: "smoke", name: "Scripted smoke", text: identity.reference, vision: nil)
        }, skillLibrary: library)
        XCTAssertTrue(document.installChatPresentationForTesting(AgentChatModel(backend: backend)))
        return provider
    }

    static func review(_ document: MapDocument, provider: FakeModelProvider, root: URL) async throws -> [String: Bool] {
        let controller = try XCTUnwrap(document.windowControllers.first as? MapWindowController)
        let catalog = try XCTUnwrap(controller.catalogWorkspace?.model)
        catalog.interpreter = nil
        let window = try XCTUnwrap(controller.window)
        window.setContentSize(NSSize(width: 1024, height: 720))
        window.makeKeyAndOrderFront(nil)
        let chat = document.chatModel
        let before = try document.engine.projectJson()
        let deadline = ContinuousClock.now.advanced(by: .seconds(60))
        controller.showAssistant(nil)
        while chat.loadingHistory {
            guard ContinuousClock.now < deadline else { throw CancellationError() }
            try await Task.sleep(for: .milliseconds(100))
        }
        chat.composer = prompt
        chat.submitComposer()
        while chat.busy {
            guard ContinuousClock.now < deadline else { throw CancellationError() }
            try await Task.sleep(for: .milliseconds(100))
        }
        XCTAssertEqual(chat.stage, .completed)
        XCTAssertEqual(provider.model.turnsPlayed, 2)
        let card = document.catalogPlanProposal
        let proposal = try XCTUnwrap(card.proposal)
        XCTAssertEqual(proposal.text, prompt)
        XCTAssertTrue(card.isCardVisible)
        try await Task.sleep(for: .milliseconds(350))
        try capture(window, root: root, name: "catalog-assistant")
        let openExposed = exposes("Open in Catalog", in: window)
        XCTAssertTrue(controller.openCatalogPlan(card))
        await catalog.settleInterpretation()
        await catalog.settle()
        XCTAssertEqual(catalog.query, prompt)
        XCTAssertEqual(catalog.selectedDatasetId, proposal.candidates.first?.datasetId)
        XCTAssertEqual(catalog.plan?.planId, proposal.candidates.first?.planId)
        XCTAssertTrue(document.engine.jobList().isEmpty)
        XCTAssertEqual(try document.engine.projectJson(), before)
        try await Task.sleep(for: .milliseconds(500))
        try capture(window, root: root, name: "catalog-replay")
        // Exercise the real key-view loop, scoped to the smoke window. Record
        // what an assistive client can discover, without enabling VoiceOver.
        let beforeFocus = window.firstResponder
        window.selectNextKeyView(nil)
        let moved = window.firstResponder !== beforeFocus
        window.selectPreviousKeyView(nil)
        let searchExposed = exposes("Search the catalog", in: window)
        XCTAssertTrue(document.engine.jobList().isEmpty)
        controller.showMap()
        return ["open_button_visible_to_ax": openExposed, "search_visible_to_ax": searchExposed,
                "key_view_changed": moved]
    }

    private static func exposes(_ label: String, in window: NSWindow) -> Bool {
        var visited = Set<ObjectIdentifier>()
        func visible(_ item: Any, depth: Int) -> Bool {
            guard depth < 40, let object = item as? NSObject,
                  visited.insert(ObjectIdentifier(object)).inserted else { return false }
            let element = object as? any NSAccessibilityProtocol
            if let element, element.accessibilityLabel() == label || element.accessibilityTitle() == label,
               element.accessibilityFrame().intersects(window.frame) { return true }
            let native: [Any] = (object as? NSView)?.subviews ?? []
            return ((element?.accessibilityChildren() ?? []) + native).contains { visible($0, depth: depth + 1) }
        }
        guard let view = window.contentView else { return false }
        return visible(view, depth: 0)
    }

    static func capture(_ window: NSWindow, root: URL, name: String) throws {
        let view = try XCTUnwrap(window.contentView)
        view.layoutSubtreeIfNeeded()
        view.displayIfNeeded()
        let rep = try XCTUnwrap(view.bitmapImageRepForCachingDisplay(in: view.bounds))
        view.cacheDisplay(in: view.bounds, to: rep)
        let png = try XCTUnwrap(rep.representation(using: .png, properties: [:]))
        try png.write(to: root.appending(path: "evidence/\(name).png"), options: .withoutOverwriting)
    }

    private struct Question: Decodable {
        let id: String
        let text: String
    }

    /// Start the clock before the native search and stop after the observable
    /// model settles. This includes worker scheduling, UniFFI and JSON, not paint.
    static func measure(_ document: MapDocument, root: URL, rows: UInt32) async throws {
        func now() -> UInt64 { DispatchTime.now().uptimeNanoseconds }
        func elapsed(_ start: UInt64) -> Double { Double(now() - start) / 1_000_000 }
        let start = now()
        let client = ReplayClient(index: try CatalogReplayIndex(rows: rows))
        let model = CatalogSearchModel(document: document, client: client, launcher: client, pageSize: 20)
        let cold = elapsed(start)
        let corpus = Data(client.index.questionsJson().utf8)
        let questions = try JSONDecoder().decode([Question].self, from: corpus)
        let digest = SHA256.hash(data: corpus).map { String(format: "%02x", $0) }.joined()
        XCTAssertGreaterThanOrEqual(questions.count, 50)
        XCTAssertThrowsError(try client.catalogSearch(requestJson: #"{"limit":51}"#))
        func search(_ q: Question) async throws -> Double {
            let start = now()
            model.query = q.text
            model.search()
            await model.settle()
            let ms = elapsed(start)
            let page = try XCTUnwrap(model.page, model.searchError ?? "No search page")
            XCTAssertEqual(page.text, q.text)
            return ms
        }
        let first = try await search(XCTUnwrap(questions.first))
        var expected = [[[String: String]]]()
        var times = Array(repeating: [Double](), count: questions.count)
        func hits() -> [[String: String]] {
            model.visibleHits.prefix(3).map { ["id": $0.datasetId, "listing": $0.listing ?? "unknown"] }
        }
        for q in questions {
            _ = try await search(q)
            expected.append(hits())
        }
        let repetitions = 3
        for pass in 0..<repetitions {
            for j in questions.indices {
                let i = (j + pass * 17) % questions.count
                let ms = try await search(questions[i])
                times[i].append(ms)
                XCTAssertEqual(hits(), expected[i])
            }
        }
        // Compare the model's top three against the direct engine call only
        // after timing. Relevance changes are reported separately.
        for (i, q) in questions.enumerated() {
            let input = CatalogSearchRequest(text: q.text, area: .mapExtent, limit: 20)
            let json = try client.catalogSearch(requestJson: CatalogJSON.encodeText(input))
            let page = try CatalogJSON.decode(CatalogSearchPage.self, from: json)
            let direct = page.hits.prefix(3).map { ["id": $0.datasetId, "listing": $0.listing ?? "unknown"] }
            XCTAssertEqual(expected[i], direct)
        }
        let rejected = try client.index.rejectedRequests()
        XCTAssertEqual(rejected, 0)
        var usage = rusage()
        XCTAssertEqual(getrusage(RUSAGE_SELF, &usage), 0)
        let samples: [[String: Any]] = questions.indices.map { i in
            ["id": questions[i].id, "hits": expected[i], "times_ms": times[i]]
        }
        let run: [String: Any] = [
            "corpus_sha256": digest, "rows": rows, "path": "native_model", "model": "none", "network": "denied",
            "build": "MacSmoke Debug", "rejected_requests": rejected, "warmups": 1,
            "process_peak_bytes": usage.ru_maxrss, "repetitions": repetitions,
            "cold_index_ms": cold, "first_search_ms": first, "samples": samples
        ]
        try JSONSerialization.data(withJSONObject: run).write(
            to: root.appending(path: "evidence/catalog-replay-\(rows).json"), options: .withoutOverwriting)
    }
}
