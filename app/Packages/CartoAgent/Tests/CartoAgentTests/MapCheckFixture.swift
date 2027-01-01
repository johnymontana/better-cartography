// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import Testing
@testable import CartoAgent

struct MapCheckFixture {
    let engine: Engine
    let directory: TemporaryDirectory

    init(engine: Engine = Engine()) throws {
        self.engine = engine
        directory = try TemporaryDirectory()
    }

    @discardableResult
    func invoke(_ id: String, _ args: JSONValue = .object([:])) throws -> JSONValue {
        let raw = try engine.invoke(operationId: id, argumentsJson: args.jsonText,
                                    expectedRevision: engine.revision(), idempotencyKey: nil)
        guard case .success(_, let result, _) = Outcome.decode(raw) else {
            Issue.record("\(id) failed: \(raw.prefix(240))")
            throw CocoaError(.coderInvalidValue)
        }
        return result
    }

    func layer(_ name: String, data: String = NativeStyleRoundTripTests.Fixture.squares) throws -> String {
        let file = directory.url.appending(path: "\(UUID()).geojson")
        try data.write(to: file, atomically: true, encoding: .utf8)
        return try engine.importVector(path: file.path, name: name).id
    }

    func select(_ ids: [String], width: Int = 640) throws {
        let extent = engine.viewExtent()
        let context: [String: Any] = [
            "document_id": engine.documentId(), "revision": engine.revision(),
            "selected_layer_ids": ids, "selected_feature_ids": [], "selected_label_ids": [],
            "canvas_size": [width, 480], "view_extent": [
                "min_x": extent.minX, "min_y": extent.minY, "max_x": extent.maxX, "max_y": extent.maxY
            ]
        ]
        try engine.setHostContext(json: String(decoding: try JSONSerialization.data(withJSONObject: context), as: UTF8.self))
    }

    struct Approval {
        let operation: String
        let allow: Bool
        var beforeDecision: () throws -> Void = {}
    }

    /// `approval` answers the engine's card for one staged operation: true
    /// chooses Allow and false chooses Deny.
    func run(_ goal: String, skill: String, replies: [String] = [], calls: Int = 20,
             approval: Approval? = nil,
             review: (PendingQuestion) throws -> Void = { _ in }) async throws -> AgentRunSummary {
        let history = try TemporaryDirectory()
        let (store, _) = try ConversationFixtures.open(ConversationFixtures.service(history), engine.documentId())
        let conversation = try store.createConversation(title: "Map check")
        let args = JSONValue.object(["id": .string(skill)]).jsonText
        let provider = Fixtures.textProvider([.init(steps: [.toolCall(name: "read_skill", argumentsJSON: args)])])
        let coordinator = ResourceCoordinator(profile: .higher, pressure: FakeMemoryPressureSource())
        await coordinator.register(provider, role: .text)
        let runner = AgentRunner(documentID: engine.documentId(), host: engine, coordinator: coordinator,
                                 store: store, conversationID: conversation, capabilityScope: .full,
                                 skillLibrary: try SkillTestFixtures.library())
        ConversationFixtureScope.current?.track(runner, coordinator: coordinator)
        let events = runner.subscribe()
        let questions = runner.subscribe()
        let revision = engine.revision()
        let run = try await runner.start(goal: goal, profile: AgentRunnerTests.profile, limits: .init(toolCalls: calls))
        for reply in replies {
            let event = try await AgentRunnerTests.wait(questions) { if case .question = $0.value { true } else { false } }
            guard case .question(let question) = event.value else { throw AgentRunnerError.noPendingQuestion }
            if question.field == nil { #expect(question.options.contains(reply)) }
            #expect(engine.revision() == revision)
            try review(question)
            try await runner.answer(reply)
        }
        if let approval {
            let event = try await AgentRunnerTests.wait(questions) { if case .approval = $0.value { true } else { false } }
            guard case .approval(let call) = event.value, case .needsApproval(let id, _, _) = call.outcome else {
                throw AgentRunnerError.noPendingApproval
            }
            #expect(call.operationID == approval.operation && call.expectedRevision == revision)
            #expect(engine.revision() == revision, "Nothing may change before the decision")
            try approval.beforeDecision()
            if approval.allow { try await runner.approve(approvalID: id) } else { try await runner.denyApproval() }
        }
        let summary = try await AgentRunnerTests.ended(events).0
        #expect(summary.skillReads.map(\.identity.id) == [skill])
        #expect(summary.skillReads.first?.observedByModel == true)
        #expect(summary.toolCalls <= calls)
        #expect(summary.toolCompletions.allSatisfy { $0.key.runID == run })
        return summary
    }
}
