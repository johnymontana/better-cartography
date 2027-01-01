// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import Testing
@testable import CartoAgent

struct AttributeJoinTests {
    @Test func keyMustBeNamedAndLossless() {
        #expect(AttributeJoin.requestedKey("Please join these figures by gnis_id.") == "gnis_id")
        #expect(AttributeJoin.requestedKey("Join features by location") == nil)
        #expect(AttributeJoin.requestedKey("Join the nearest school by distance") == nil)
        #expect(AttributeJoin.compatible(layer: "VARCHAR", file: "VARCHAR", key: "id", csv: "id\n001\n"))
        #expect(AttributeJoin.compatible(layer: "VARCHAR", file: "BIGINT", key: "id", csv: "id,x\r\n1,0\r\n2,\r\n"))
        for id in ["001", " 1", "1.0", "1e5", "+2", "\"01\"", "9999999999999999999999"] {
            #expect(!AttributeJoin.compatible(layer: "VARCHAR", file: "BIGINT", key: "id", csv: "id,x\n\(id),2"))
        }
        #expect(!AttributeJoin.compatible(layer: "BIGINT", file: "VARCHAR", key: "id", csv: "id\n001"))
        #expect(!AttributeJoin.compatible(layer: "VARCHAR", file: "DOUBLE", key: "id", csv: "id\n2.5"))
    }

    @Test func noFileOrWriteWithoutNativeReview() throws {
        let bridge = try ToolBridge(invoker: Engine(), runID: UUID())
        _ = bridge.nextTurnTools(phase: .documentData, request: .init(text: "Join these figures by gnis_id"))
        for id in ["data.join.apply", "data.join_file.describe", "data.file.import", "agent.changeset.begin", "layer.name.set"] {
            let row = try #require(bridge.catalog.manifest.row(id: id))
            #expect(bridge.turn.collaborationRefusal(row: row, argumentsJSON: "{}") != nil)
        }
    }
}
