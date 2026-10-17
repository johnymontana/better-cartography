// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import Testing
@testable import CartoAgent

@Suite(ConversationFixtureLifetime(), .serialized, .timeLimit(.minutes(1)))
struct IntegrityRunnerTests {
    /// Two renames through the real AgentRunner; `secondID` is the literal SDK
    /// call id of the second proposal (#510, int11).
    private func run(secondID: String) async throws -> (AgentRunSummary, Engine, UInt64) {
        let directory = try TemporaryDirectory(); let engine = Engine()
        let path = directory.url.appending(path: "point.geojson")
        try Data(#"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{"name":"one"},"geometry":{"type":"Point","coordinates":[0,0]}}]}"#.utf8).write(to: path)
        let layer = try engine.importVector(path: path.path, name: "Original")
        let revision = engine.revision()
        let (store, _) = try ConversationFixtures.open(ConversationFixtures.service(directory), engine.documentId())
        let conversation = try store.createConversation(title: "Duplicate SDK identity")
        let first = JSONValue.object(["layer_id":.string(layer.id), "name":.string("First")]).jsonText
        let second = JSONValue.object(["layer_id":.string(layer.id), "name":.string("Second")]).jsonText
        let provider = Fixtures.textProvider([
            .init(steps:[.toolCallWithID(name:"layer_name_set", argumentsJSON:first, callID:"same-sdk-id")]),
            .init(steps:[.toolCallWithID(name:"layer_name_set", argumentsJSON:second, callID:secondID)]),
        ])
        let coordinator = ResourceCoordinator(profile:.higher, pressure:FakeMemoryPressureSource())
        await coordinator.register(provider, role:.text)
        let runner = AgentRunner(documentID:engine.documentId(), host:engine, coordinator:coordinator,
            store:store, conversationID:conversation)
        ConversationFixtureScope.current?.track(runner, coordinator:coordinator)
        let events = runner.subscribe()
        _ = try await runner.start(goal:"Use layer.name.set to rename Original to First exactly once", profile:AgentRunnerTests.profile)
        let (summary, _) = try await AgentRunnerTests.ended(events)
        return (summary, engine, revision)
    }

    /// The SDK reports a refusal thrown from its tool-call hook as a generic
    /// tool failure, so the monitor's text is not in the summary. The control
    /// run with a fresh id makes the second edit; only the repeated id stops it.
    @Test func duplicateSDKIdentityReachesActualMonitorAndCannotCommitTwice() async throws {
        let (control, controlEngine, controlRevision) = try await run(secondID: "fresh-sdk-id")
        #expect(control.toolCompletions.filter { $0.operationID == "layer.name.set" }.count == 2)
        #expect(controlEngine.listLayers().first?.name == "Second" && controlEngine.revision() == controlRevision + 2)

        let (summary, engine, revision) = try await run(secondID: "same-sdk-id")
        #expect(summary.stage == .failed)
        let edits = summary.toolCompletions.filter { $0.operationID == "layer.name.set" }
        #expect(edits.count == 1 && edits.first?.outcome.tag == "success")
        #expect(summary.toolCalls == 1)
        #expect(engine.listLayers().first?.name == "First" && engine.revision() == revision + 1)
    }
}
