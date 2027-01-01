// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import Testing
@testable import CartoAgent

/// The provider supplies just the playbook read. All page actions must come
/// through the real runner's human replies and session capabilities.
struct PageSkillFixture {
    let engine = Engine()
    let directory: TemporaryDirectory

    init() throws { directory = try TemporaryDirectory() }

    @discardableResult
    func invoke(_ id: String, _ arguments: JSONValue = .object([:])) throws -> JSONValue {
        let raw = try engine.invoke(operationId: id, argumentsJson: arguments.jsonText,
                                    expectedRevision: engine.revision(), idempotencyKey: nil)
        guard case .success(_, let result, _) = Outcome.decode(raw) else {
            Issue.record("\(id) failed: \(raw)")
            throw CocoaError(.coderInvalidValue)
        }
        return result
    }

    func importLayer(_ name: String) throws -> String {
        let path = directory.url.appending(path: "\(name).geojson")
        try NativeStyleRoundTripTests.Fixture.squares.write(to: path, atomically: true, encoding: .utf8)
        return try engine.importVector(path: path.path, name: name).id
    }

    func page() throws -> String {
        let result = try invoke("page.tree.add", .object([
            "name": .string("Front"), "size": .string("A4"), "margins_pt": .array(Array(repeating: .integer(36), count: 4))
        ]))
        return try #require(result["id"]?.stringValue)
    }

    @discardableResult
    func frame(_ page: String, scale: Int64 = 250_000) throws -> String {
        let result = try invoke("art.frame.add", .object([
            "page_id": .string(page), "center": .array([.integer(0), .integer(0)]), "scale_denominator": .integer(scale)
        ]))
        return try #require(result["node"]?["id"]?.stringValue)
    }

    func select(_ frame: String?) throws {
        let extent = engine.viewExtent()
        let context: [String: Any] = [
            "document_id": engine.documentId(), "revision": engine.revision(),
            "selected_layer_ids": [], "selected_feature_ids": [], "selected_label_ids": [],
            "selected_art_ids": frame.map { [$0] } ?? [], "canvas_size": [1200, 800],
            "view_extent": ["min_x": extent.minX, "min_y": extent.minY, "max_x": extent.maxX, "max_y": extent.maxY]
        ]
        try engine.setHostContext(json: String(decoding: try JSONSerialization.data(withJSONObject: context), as: UTF8.self))
    }

    func run(_ goal: String, skill: String, replies: [String] = [], calls: Int = 20,
             notices: [String: SourceNotice] = [:], layout: LayoutTarget = .init(),
             export: (destination: URL, allow: Bool)? = nil, beforeLastReply: () throws -> Void = {}) async throws -> AgentRunSummary {
        let history = try TemporaryDirectory()
        let (store, _) = try ConversationFixtures.open(ConversationFixtures.service(history), engine.documentId())
        let conversation = try store.createConversation(title: "Page skill")
        let args = JSONValue.object(["id": .string(skill)]).jsonText
        let provider = Fixtures.textProvider([.init(steps: [.toolCall(name: "read_skill", argumentsJSON: args)])])
        let coordinator = ResourceCoordinator(profile: .higher, pressure: FakeMemoryPressureSource())
        await coordinator.register(provider, role: .text)
        let bridge = export.map { _ in coordinator.attach(to: engine) }
        defer { bridge?.detach() }
        let runner = AgentRunner(documentID: engine.documentId(), host: engine, coordinator: coordinator,
                                 store: store, conversationID: conversation, jobBridge: bridge, capabilityScope: .full,
                                 skillLibrary: try SkillTestFixtures.library(), sourceNotices: notices, layoutTarget: layout)
        ConversationFixtureScope.current?.track(runner, coordinator: coordinator)
        let events = runner.subscribe()
        let waiting = runner.subscribe()
        let revision = engine.revision()
        let run = try await runner.start(goal: goal, profile: AgentRunnerTests.profile, limits: .init(toolCalls: calls))
        for (index, reply) in replies.enumerated() {
            let event = try await AgentRunnerTests.wait(waiting) { if case .question = $0.value { true } else { false } }
            if case .question(let question) = event.value {
                #expect(question.options.contains("Cancel"))
                if question.options.count > 1 { #expect(question.options.contains(reply)) }
            }
            #expect(engine.revision() == revision)
            if index == replies.count - 1 { try beforeLastReply() }
            try await runner.answer(reply)
        }
        if let export {
            let question = try await AgentRunnerTests.wait(waiting) { if case .question = $0.value { true } else { false } }
            guard case .question(let request) = question.value, let picker = request.pageDestination else {
                throw AgentRunnerError.noPendingQuestion
            }
            #expect(picker.runID == run && picker.revision == revision)
            #expect(request.question.contains(picker.pageID))
            let before = try? Data(contentsOf: export.destination)
            try await runner.selectPageDestination(export.destination, for: picker)
            let proposal = try await AgentRunnerTests.wait(waiting) { if case .approval = $0.value { true } else { false } }
            guard case .approval(let pending) = proposal.value, case .needsApproval(let id, _, _) = pending.outcome else {
                throw AgentRunnerError.noPendingApproval
            }
            #expect(pending.operationID == "export.page.run")
            #expect(pending.expectedRevision == revision && pending.arguments["path"] == .string(export.destination.path))
            #expect(pending.arguments["page_id"] == .string(picker.pageID))
            #expect((try? Data(contentsOf: export.destination)) == before)
            try beforeLastReply()
            if export.allow { try await runner.approve(approvalID: id) }
            else { try await runner.denyApproval() }
            do {
                try await runner.approve(approvalID: id)
                Issue.record("Repeated page approval started another export")
            } catch AgentRunnerError.noPendingApproval {}
        }
        let summary = try await AgentRunnerTests.ended(events).0
        #expect(summary.skillReads.map(\.identity.id) == [skill])
        #expect(summary.skillReads.first?.observedByModel == true)
        #expect(summary.toolCalls <= calls)
        #expect(summary.toolCompletions.allSatisfy { $0.key.runID == run })
        return summary
    }
}
