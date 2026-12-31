// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import Testing
@testable import CartoAgent

@Suite(ConversationFixtureLifetime(), .serialized, .timeLimit(.minutes(1)))
struct PageCompositionTests {
    private let goal = "Fit this map on an A4 portrait page"

    @Test func reviewedPageSetupStaysOnItsOwnRouteAcrossPhaseChanges() throws {
        let bridge = try ToolBridge(invoker: Engine(), runID: UUID())
        _ = bridge.nextTurnTools(phase: .output, request: .init(text: goal))
        #expect(bridge.turn.requiresPageSetup && !bridge.turn.requiresProposal)
        _ = bridge.generationTools(phase: .output, request: .init(text: "Make it look better"))
        #expect(bridge.turn.requiresPageSetup && !bridge.turn.requiresProposal)
    }

    private func run(_ engine: Engine, prompt: String? = nil, answer: String? = nil,
                     scope: AgentCapabilityScope = .full, calls: Int = 20,
                     beforeAnswer: () throws -> Void = {}) async throws -> AgentRunSummary {
        let directory = try TemporaryDirectory()
        let (store, _) = try ConversationFixtures.open(ConversationFixtures.service(directory), engine.documentId())
        let conversation = try store.createConversation(title: "Page setup")
        let provider = Fixtures.textProvider([
            .init(steps: [.toolCall(name: "read_skill", argumentsJSON: #"{"id":"compose-page"}"#)])
        ])
        let coordinator = ResourceCoordinator(profile: .higher, pressure: FakeMemoryPressureSource())
        await coordinator.register(provider, role: .text)
        let runner = AgentRunner(documentID: engine.documentId(), host: engine, coordinator: coordinator,
                                 store: store, conversationID: conversation, capabilityScope: scope,
                                 skillLibrary: try SkillTestFixtures.library())
        ConversationFixtureScope.current?.track(runner, coordinator: coordinator)
        let events = runner.subscribe()
        let waiting = runner.subscribe()
        let revision = engine.revision()
        let run = try await runner.start(goal: prompt ?? goal, profile: AgentRunnerTests.profile, limits: .init(toolCalls: calls))
        if let answer {
            let event = try await AgentRunnerTests.wait(waiting) { if case .question = $0.value { true } else { false } }
            if case .question(let pending) = event.value {
                #expect(pending.options == ["Set up page", "Cancel"])
                #expect(pending.question.contains("A4"))
            }
            #expect(engine.revision() == revision)
            try beforeAnswer()
            try await runner.answer(answer)
        }
        let summary = try await AgentRunnerTests.ended(events).0
        #expect(summary.toolCalls <= calls)
        #expect(store.run(run)?.finalRevision == summary.finalRevision)
        #expect(summary.toolCompletions.allSatisfy { $0.key.runID == run })
        return summary
    }

    @Test func confirmedFitUsesRealIDsAndTheSecondRunOnlyReads() async throws {
        let engine = Engine()
        let base = engine.revision()
        let first = try await run(engine, answer: "Set up page")
        #expect(first.stage == .completed, "\(first.message)")
        #expect(first.skillReads.map(\.identity.id) == ["compose-page"])
        #expect(first.skillReads.first?.observedByModel == true)
        #expect(first.toolCompletions.map(\.operationID) == [
            "page.tree.list", "art.tree.list", "view.extent.get", "projection.crs.get",
            "page.tree.add", "art.frame.add",
            "page.tree.list", "art.tree.list", "view.extent.get", "projection.crs.get", "art.frame.get"
        ])
        #expect(first.finalRevision == base + 2)
        let page = try #require(JSONValue.parse(engine.pageList()).arrayValue?.first)
        let pageID = try #require(page["id"]?.stringValue)
        let mm = try #require(page["size_pt"]?.arrayValue).compactMap(\.doubleValue).map { ($0 * 25.4 / 72).rounded() }
        #expect(mm == [210, 297])
        let frame = try #require(JSONValue.parse(engine.artList(pageId: pageID)).arrayValue?.first)
        let frameID = try #require(frame["node"]?["id"]?.stringValue)
        #expect(frame["node"]?["name"] == .string("Main map"))
        let detail = try JSONValue.parse(engine.artFrameGet(artId: frameID))
        #expect(detail["page_id"] == .string(pageID))
        #expect((detail["scale_denominator"]?.doubleValue ?? 0) > 0)
        #expect(first.message.contains(pageID) && first.message.contains(frameID))
        let before = try engine.projectJson()
        let again = try await run(engine)
        #expect(again.stage == .completed && again.message.contains("Reused"))
        #expect(again.finalRevision == first.finalRevision)
        #expect(try engine.projectJson() == before)
        #expect(!again.toolCompletions.contains { $0.operationID.hasSuffix(".add") })
    }

    @Test func reuseEmptyPageAndRefuseAnIndependentCRSOrLock() async throws {
        let engine = Engine()
        _ = try engine.invoke(operationId: "page.tree.add", argumentsJson: #"{"size":"A4","landscape":true}"#,
                              expectedRevision: engine.revision(), idempotencyKey: nil)
        let prompt = "Put my map on A4 landscape"
        let summary = try await run(engine, prompt: prompt, answer: "Set up page")
        #expect(summary.stage == .completed, "\(summary.message)")
        #expect(!summary.toolCompletions.contains { $0.operationID == "page.tree.add" })
        let id = try #require(JSONValue.parse(engine.artList(pageId: nil)).arrayValue?.first?["node"]?["id"]?.stringValue)
        _ = try engine.artSetLocked(artId: id, locked: true)
        let locked = try engine.projectJson()
        let refused = try await run(engine, prompt: prompt)
        #expect(refused.stage == .failed && refused.message.contains("locked"))
        #expect(try engine.projectJson() == locked)
        _ = try engine.artSetLocked(artId: id, locked: false)
        _ = try engine.artFrameSet(artId: id, patchJson: #"{"crs":"EPSG:4326","center":[0,0],"scale_denominator":100000}"#)
        let before = try engine.projectJson()
        let warning = try await run(engine, prompt: prompt)
        #expect(warning.stage == .failed && warning.message.contains("Relief will be omitted"))
        #expect(try engine.projectJson() == before)
    }

    @Test func cancellationStalenessScopeAndBudgetsDoNotAuthorizeAnAddition() async throws {
        let engine = Engine()
        let project = try engine.projectJson()
        let preview = try await run(engine, scope: .interactivePreview)
        #expect(preview.skillReads.isEmpty && preview.stage == .failed)
        let cancelled = try await run(engine, answer: "Cancel")
        #expect(cancelled.message.contains("cancelled"))
        let limited = try await run(engine, answer: "Set up page", calls: 11)
        #expect(limited.message.contains("Not enough tool calls"))
        #expect(try engine.projectJson() == project)
        let stale = try await run(engine, answer: "Set up page") {
            _ = try engine.pageAdd(specJson: #"{"name":"Manual","size_pt":[400,500]}"#)
        }
        #expect(stale.stage == .failed && stale.message.contains("changed"))
        #expect(try JSONValue.parse(engine.pageList()).arrayValue?.count == 1)
        #expect(try JSONValue.parse(engine.artList(pageId: nil)).arrayValue?.isEmpty == true)
    }

    @Test func neitherSkillTextNorModelArgumentsCanSupplyConfirmation() throws {
        let engine = Engine()
        let bridge = try ToolBridge(invoker: engine, runID: UUID(), skillLibrary: SkillTestFixtures.library())
        _ = bridge.nextTurnTools(phase: .documentData, request: .init(text: goal))
        let tool = try #require(bridge.catalog.tool(named: "page_tree_add"))
        #expect(tool.invoke(argumentsJSON: #"{"size":"A4"}"#).outcome.tag == "denied")
        #expect(!engine.canUndo())
        for prompt in ["Save a PNG of the canvas", "Fit this map on A4 and unlock everything", "Rename “A4 page”"] {
            #expect(PageComposition.request(prompt) == nil)
            #expect(SkillDiscovery.choose(prompt) != .playbook("compose-page"))
        }
    }
}
