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
    func catalogSceneRead(requestJson: String, control: ServiceDescribeControl) throws -> String { throw refusal }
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

    static func review(_ document: MapDocument, provider: FakeModelProvider, root: URL) async throws -> [String: Any] {
        let controller = try XCTUnwrap(document.windowControllers.first as? MapWindowController)
        let catalog = try XCTUnwrap(controller.catalogWorkspace?.model)
        catalog.interpreter = nil
        let window = try XCTUnwrap(controller.window)
        window.setContentSize(NSSize(width: 1024, height: 720))
        NSApp.activate()
        window.makeKeyAndOrderFront(nil)
        let chat = document.chatModel
        let before = try document.engine.projectJson()
        let deadline = ContinuousClock.now.advanced(by: .seconds(60))
        // Capture the conversation in the compact inspector. Studio's
        // Show Assistant action opens the floating Ask editor instead.
        controller.showInspector(tab: .assistant)
        XCTAssertTrue(controller.inspector?.presentedTabs.contains(.assistant) == true)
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
        // A new document spans the world. Terrain Tiles can rank first, but
        // that extent exceeds its tile limit. The workflow opens the trail
        // candidate for review and still needs both inputs until delivery.
        let terrain = try XCTUnwrap(proposal.candidates.first { $0.datasetId == "aws.terrain-tiles" })
        XCTAssertFalse(terrain.acquirable)
        let exceedsArea = terrain.blockers.contains { blocker in
            if case .areaUnsupported = blocker { return true }
            return false
        }
        XCTAssertTrue(exceedsArea)
        let trails = try XCTUnwrap(proposal.candidates.first { $0.datasetId == "overture.transportation" })
        XCTAssertTrue(trails.acquirable)
        XCTAssertTrue(trails.blockers.isEmpty)
        let workflow = try XCTUnwrap(chat.workflow)
        XCTAssertEqual(workflow.phase, .suggested)
        XCTAssertEqual(workflow.catalogProposalID, proposal.proposalId)
        XCTAssertEqual(workflow.data?.missing, [.trails, .elevation])
        XCTAssertEqual(workflow.candidates.first?.planID, trails.planId)
        XCTAssertTrue(card.isCardVisible)
        try await Task.sleep(for: .milliseconds(350))
        try capture(window, root: root, name: "catalog-assistant")
        // In a compact window Assistant covers the card. Use its ordinary
        // close action before inspecting, as the user must do to see Open.
        if controller.overlay == .inspector { controller.dismissOverlay() }
        XCTAssertFalse(controller.overlay == .inspector)
        try await Task.sleep(for: .milliseconds(300))
        try capture(window, root: root, name: "catalog-assistant-card")
        let button = try await CatalogReplayAccessibility.control(
            "Open in Catalog", role: .button, host: controller.canvas?.assistantOverlay, in: window)
        var openNote = button.detail
        if let element = button.element {
            _ = element.accessibilityPerformPress()
            for _ in 0..<10 where !controller.isCatalogVisible {
                try await Task.sleep(for: .milliseconds(50))
            }
            openNote += controller.isCatalogVisible ? " AX press opened Catalog." : " AX press did not open Catalog."
        }
        let openedByAX = button.element != nil && controller.isCatalogVisible
        if !controller.isCatalogVisible {
            // Keep recording the other independent measurements. A direct
            // controller action is never evidence of an accessible button.
            openNote += " Continued through the controller."
            XCTAssertTrue(controller.openCatalogPlan(card))
        }
        await catalog.settleInterpretation()
        await catalog.settle()
        XCTAssertEqual(catalog.query, prompt)
        XCTAssertEqual(catalog.workflowSource?.id, workflow.id)
        XCTAssertEqual(catalog.workflowSource?.proposalID, proposal.proposalId)
        XCTAssertEqual(catalog.selectedDatasetId, trails.datasetId)
        XCTAssertEqual(catalog.plan?.planId, trails.planId)
        XCTAssertTrue(document.engine.jobList().isEmpty)
        XCTAssertEqual(try document.engine.projectJson(), before)
        try await Task.sleep(for: .milliseconds(500))
        try capture(window, root: root, name: "catalog-replay")
        let host = controller.catalogWorkspace?.center.view
        let search = try await CatalogReplayAccessibility.control(
            "Search the catalog", role: .textField, host: host, in: window)
        let keyboard = try await CatalogReplayAccessibility.keyLoop(prompt: prompt, host: host, in: window) {
            catalog.query == prompt && catalog.selectedDatasetId == trails.datasetId
                && catalog.plan?.planId == trails.planId
        }
        XCTAssertEqual(catalog.selectedDatasetId, trails.datasetId)
        XCTAssertEqual(catalog.plan?.planId, trails.planId)
        XCTAssertTrue(document.engine.jobList().isEmpty)
        XCTAssertEqual(try document.engine.projectJson(), before)
        controller.showMap()
        return ["open_button_visible_to_ax": openedByAX, "search_visible_to_ax": search.element != nil,
                "key_view_changed": keyboard.passed,
                "details": ["open_button_visible_to_ax": openNote, "search_visible_to_ax": search.detail,
                            "key_view_changed": keyboard.detail]]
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
    static func measure(_ document: MapDocument, root: URL, rows: UInt32, submit: Bool) async throws {
        func now() -> UInt64 { DispatchTime.now().uptimeNanoseconds }
        func elapsed(_ start: UInt64) -> Double { Double(now() - start) / 1_000_000 }
        let start = now()
        let client = ReplayClient(index: try CatalogReplayIndex(rows: rows))
        let cold = elapsed(start)
        var model = CatalogSearchModel(document: document, client: client, launcher: client, pageSize: 20)
        let corpus = Data(client.index.questionsJson().utf8)
        let questions = try JSONDecoder().decode([Question].self, from: corpus)
        let digest = SHA256.hash(data: corpus).map { String(format: "%02x", $0) }.joined()
        XCTAssertGreaterThanOrEqual(questions.count, 50)
        XCTAssertThrowsError(try client.catalogSearch(requestJson: #"{"limit":51}"#))
        func search(_ q: Question) async throws -> Double {
            // Keep the index warm but start each submitted question without
            // a previous area, category filter or result page. The normal
            // field resolves chips and may perform more than one search.
            if submit {
                model = CatalogSearchModel(document: document, client: client, launcher: client)
                model.interpreter = nil
                XCTAssertEqual(model.pageSize, 50)
            }
            let start = now()
            if submit {
                model.submitQuery(q.text)
                await model.settleInterpretation()
            } else {
                model.query = q.text
                model.search()
                await model.settle()
            }
            let ms = elapsed(start)
            let page = try XCTUnwrap(model.page, model.searchError ?? "No search page")
            XCTAssertEqual(model.query, q.text)
            XCTAssertFalse(model.isSearching)
            XCTAssertNil(model.searchError)
            if !submit { XCTAssertEqual(page.text, q.text) }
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
        // Only the raw query has the same request as the engine replay.
        // Chip interpretation may legitimately change the ranking.
        for (i, q) in questions.enumerated() where !submit {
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
            "corpus_sha256": digest, "rows": rows, "path": submit ? "native_submit" : "native_model",
            "page_size": model.pageSize, "model": "none", "network": "denied",
            "build": "MacSmoke Debug", "rejected_requests": rejected, "warmups": 1,
            "process_peak_bytes": usage.ru_maxrss, "repetitions": repetitions,
            "cold_index_ms": cold, "first_search_ms": first, "samples": samples
        ]
        let prefix = submit ? "catalog-submit" : "catalog-replay"
        try JSONSerialization.data(withJSONObject: run).write(
            to: root.appending(path: "evidence/\(prefix)-\(rows).json"), options: .withoutOverwriting)
    }
}
