// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import Testing
@testable import CartoAgent

@Suite(ConversationFixtureLifetime(), .serialized, .timeLimit(.minutes(1)))
struct IntegrityRunnerTests {
    @Test func duplicateSDKIdentityReachesActualMonitorAndCannotCommitTwice() async throws {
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
            .init(steps:[.toolCallWithID(name:"layer_name_set", argumentsJSON:second, callID:"same-sdk-id")]),
        ])
        let coordinator = ResourceCoordinator(profile:.higher, pressure:FakeMemoryPressureSource())
        await coordinator.register(provider, role:.text)
        let runner = AgentRunner(documentID:engine.documentId(), host:engine, coordinator:coordinator,
            store:store, conversationID:conversation)
        ConversationFixtureScope.current?.track(runner, coordinator:coordinator)
        let events = runner.subscribe()
        _ = try await runner.start(goal:"Use layer.name.set to rename Original to First exactly once", profile:AgentRunnerTests.profile)
        let (summary, _) = try await AgentRunnerTests.ended(events)
        #expect(summary.stage == .failed)
        #expect(summary.message.contains("A duplicate model call id was refused"), "Must reach the real monitor, not an unrelated SDK/setup refusal")
        let edits = summary.toolCompletions.filter { $0.operationID == "layer.name.set" }
        #expect(edits.count == 1 && edits.first?.outcome.tag == "success")
        #expect(summary.toolCalls == 1)
        #expect(engine.listLayers().first?.name == "First" && engine.revision() == revision + 1)
    }
}
