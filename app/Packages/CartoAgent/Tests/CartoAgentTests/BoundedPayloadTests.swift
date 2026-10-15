// Better Cartography — proprietary, see app/LICENSE.
import Foundation
import Testing
@testable import CartoAgent

@Suite(ConversationFixtureLifetime())
struct BoundedPayloadTests {
    @Test func aSmallPayloadIsKeptWhole() {
        let json = #"{"layer_id":"l1","opacity":0.5}"#
        let bounded = BoundedJSON.bounded(json, limit: BoundedJSON.argumentLimit)
        #expect(bounded.json == json)
        #expect(!bounded.truncated)
        #expect(bounded.bytes == json.utf8.count)
        #expect(bounded.sha256.count == 64)
        #expect(bounded.sha256 == BoundedJSON.bounded(json, limit: 1).sha256)
    }

    @Test func aLargePayloadKeepsAPrefixAndTheOriginalsSizeAndHash() {
        // Multi-byte characters straddle the limit; the prefix must not split one.
        let json = "[" + String(repeating: "\"é—🗺\",", count: 2000) + "0]"
        let data = Data(json.utf8)
        let bounded = BoundedJSON.bounded(data, limit: BoundedJSON.argumentLimit)
        #expect(bounded.truncated)
        #expect(bounded.bytes == data.count)
        #expect(bounded.json.utf8.count <= BoundedJSON.argumentLimit)
        #expect(bounded.json.utf8.count > BoundedJSON.argumentLimit - 4)
        #expect(!bounded.json.contains("\u{FFFD}"))
        #expect(json.hasPrefix(bounded.json))
        #expect(bounded.sha256 == BoundedJSON.bounded(data, limit: .max).sha256)
    }

    @Test func theStoreCapsPayloadsAtTheResultLimit() throws {
        let directory = try TemporaryDirectory()
        let (store, _) = try ConversationFixtures.open(ConversationFixtures.service(directory),
                                                       ConversationFixtures.documentID())
        let seeded = try ConversationFixtures.seed(store)
        let huge = String(repeating: "x", count: 100_000)
        let unbounded = BoundedJSON(json: huge, truncated: false, bytes: huge.utf8.count,
                                    sha256: BoundedJSON.sha256(Data(huge.utf8)))
        try store.record(ConversationEvent(conversationID: seeded.conversation, runID: seeded.run, kind: .toolResult,
                                           payload: unbounded))
        let stored = try #require(store.events(conversationID: seeded.conversation).last?.payload)
        #expect(stored.truncated)
        #expect(stored.json.utf8.count <= BoundedJSON.resultLimit)
        #expect(stored.bytes == 100_000)
        #expect(stored.sha256 == unbounded.sha256)
    }

    @Test func operationKeysRoundTripTheirStringForm() throws {
        let run = UUID()
        let key = OperationKey(runID: run, index: 3)
        #expect(key.description == "op:\(run.uuidString.lowercased()):3")
        #expect(OperationKey(string: key.description) == key)
        #expect(OperationKey(string: "op:not-a-uuid:1") == nil)
        #expect(OperationKey(string: "op:\(run.uuidString):0") == nil)
    }

    @Test func approvalBindingsDependOnEveryInput() {
        let base = ApprovalRecord.binding(operationID: "layer.tree.remove", canonicalArguments: #"{"layer_id":"a"}"#,
                                          targetIDs: ["a", "b"], expectedRevision: 4)
        #expect(base == ApprovalRecord.binding(operationID: "layer.tree.remove", canonicalArguments: #"{"layer_id":"a"}"#,
                                               targetIDs: ["b", "a"], expectedRevision: 4))
        #expect(base != ApprovalRecord.binding(operationID: "layer.tree.remove", canonicalArguments: #"{"layer_id":"a"}"#,
                                               targetIDs: ["a", "b"], expectedRevision: 5))
        #expect(base != ApprovalRecord.binding(operationID: "layer.tree.remove", canonicalArguments: #"{"layer_id":"c"}"#,
                                               targetIDs: ["a", "b"], expectedRevision: 4))
    }
}
