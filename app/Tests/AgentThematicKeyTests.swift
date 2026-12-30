// Better Cartography — proprietary, see app/LICENSE.
import CartoAgent
import CartoEngine
import Foundation
import Testing

@MainActor struct AgentThematicKeyTests {
    @Test func onlyCompletePreviewResultsSupplyAKey() throws {
        let source = URL(filePath: #filePath).deletingLastPathComponent().appending(path: "../../evals/skills").standardized
        let engine = Engine()
        let layer = try engine.importVector(path: source.appending(path: "data/districts.geojson").path, name: "Districts")
        let before = try engine.projectJson(), revision = engine.revision()
        let config = try JSONValue.parse(String(contentsOf: source.appending(path: "mocks/sk11-fixed-rates.mock.json"), encoding: .utf8))
        let calls = try #require(config["script"]?.arrayValue?.compactMap { $0.arrayValue?.first })
        let call = try #require(calls.first { $0["tool"] == .string("style_thematic_preview") })
        let spec = try #require(call["arguments"]?["spec"])
        let operation = "style.thematic.preview"
        let result = Outcome.decode(try engine.invoke(operationId: operation,
            argumentsJson: JSONValue.object(["layer_id": .string(layer.id), "spec": spec]).jsonText,
            expectedRevision: nil, idempotencyKey: nil))
        guard case .success(_, let payload, _) = result else {
            Issue.record("Expected a portable thematic preview from the engine")
            return
        }
        let portable = try CatalogJSON.decode(ThematicReport.self, from: payload.jsonText)
        #expect(!portable.reconciles)
        let key = try #require(AgentThematicKey(operation: operation, outcome: result))
        #expect(key.revision == revision && key.palette == "Tidewater")
        #expect(key.classes.map(\.count) == [3, 0, 0, 0, 2])
        #expect(key.missing.count == 1 && key.invalid.count == 1)
        #expect(key.missing.color != key.invalid.color)
        #expect(try engine.projectJson() == before && engine.revision() == revision)
        #expect(AgentThematicKey(operation: "style.thematic.apply", outcome: result) == nil)
        #expect(AgentThematicKey(operation: operation, outcome: .failed(message: "Preview complete")) == nil)
        let run = UUID(), conversation = UUID()
        func event(_ limit: Int) -> ConversationEvent {
            ConversationEvent(conversationID: conversation, runID: run, kind: .toolResult,
                              operationKey: OperationKey(runID: run, index: 1), capabilityID: operation,
                              payload: .bounded(result.jsonText, limit: limit))
        }
        #expect(AgentChatModel.historyRow(event(BoundedJSON.resultLimit))?.thematicKey == key)
        #expect(AgentChatModel.historyRow(event(8))?.thematicKey == nil)
    }
}
