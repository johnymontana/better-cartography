// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import Testing
@testable import CartoAgent

@Suite(ConversationFixtureLifetime(), .serialized, .timeLimit(.minutes(2)))
struct DerivedRefreshTests {
    private let skill = "derived-refresh"
    private let goal = "Which results need updating?"

    private func staleClip(_ f: MapCheckFixture) throws -> String {
        let source = try f.layer("Parcels")
        let mask = try f.layer("Boundary mask")
        var request: [String: JSONValue] = [
            "source": .string(source), "key_column": .string("name"), "keys": .array([.string("a"), .string("b")]),
            "name": .string("Subset"), "replace": .null
        ]
        func publish(_ args: [String: JSONValue]) throws -> String {
            let preview = try f.invoke("data.derived.preview", .object(["request": .object(args)]))
            let result = try f.invoke("data.derived.apply", .object(["report": preview]))
            return try #require(result["layer"]?.stringValue)
        }
        _ = try publish(request)
        request["name"] = .string("Clipped parcels")
        request["process"] = .object([
            "processing_epsg": .integer(3857), "decimal_places": .integer(3),
            "operation": .object(["kind": .string("clip"), "other": .object([
                "layer": .string(mask), "key_column": .string("pop")
            ])])
        ])
        let id = try publish(request)
        try f.engine.setColumn(layerId: mask, name: "pop", expr: "pop + 10")
        let rows = try #require(f.invoke("data.derived.list").arrayValue)
        #expect(rows.count == 2)
        #expect(rows.filter { $0["stale"] == .bool(true) }.compactMap { $0["layer"]?.stringValue } == [id])
        let inputs = try #require(rows.first { $0["layer"] == .string(id) }?["parents"]?.arrayValue)
        #expect(inputs.filter { $0["changed"] == .bool(true) }.compactMap { $0["layer"]?.stringValue } == [mask])
        return id
    }

    private func table(_ f: MapCheckFixture, _ id: String) throws -> JSONValue {
        try f.invoke("table.page.query", .object(["layer_id": .string(id), "limit": .integer(10)]))
    }

    private func values(_ field: String, in table: JSONValue) throws -> [String] {
        let index = try #require(table["columns"]?.arrayValue?.firstIndex { $0["name"] == .string(field) })
        let rows = try #require(table["rows"]?.arrayValue)
        return try rows.map { row in try #require(row["cells"]?.arrayValue?[index].stringValue) }.sorted()
    }

    @Test func rerunKeepsSelectionAndUnrelatedResultAcrossSaveAndUndo() async throws {
        let f = try MapCheckFixture()
        let id = try staleClip(f)
        let revision = f.engine.revision()
        let before = try f.invoke("data.derived.list")
        let original = try table(f, id)
        let keys = try values("bc_id", in: original)
        #expect(keys.count == 2)
        let run = try await f.run(goal, skill: skill, replies: ["Replace result"]) { question in
            #expect(question.question.contains("Boundary mask") && question.question.contains("2 changed"))
            #expect(question.question.contains("secondary key pop") && question.question.contains("2 selected"))
            #expect(question.question.contains("label overrides 0") && question.question.contains("No download"))
        }
        #expect(run.stage == .completed && run.message.contains("verified"), "\(run.message)")
        #expect(run.toolCompletions.filter { $0.operationID == "data.derived.apply" }.count == 1)
        #expect(!run.toolCompletions.contains { $0.operationID.hasPrefix("catalog.") })
        #expect(f.engine.revision() == revision + 1)
        let after = try f.invoke("data.derived.list")
        #expect(after.arrayValue?.allSatisfy { $0["stale"] == .bool(false) } == true)
        #expect(before.arrayValue?.filter { $0["layer"] != .string(id) } == after.arrayValue?.filter { $0["layer"] != .string(id) })
        let updated = try table(f, id)
        #expect(try values("bc_id", in: updated) == keys)
        let previous = try values("bc_right_ids", in: original)
        #expect(try values("bc_right_ids", in: updated) != previous)
        let package = f.directory.url.appending(path: "Rerun.bcarto")
        try f.engine.savePackage(path: package.path)
        let reopened = try MapCheckFixture()
        try reopened.engine.openPackage(path: package.path)
        #expect(reopened.engine.revision() == revision + 1)
        #expect(try reopened.invoke("data.derived.list") == after)
        #expect(try values("bc_id", in: table(reopened, id)) == keys)
        _ = try f.engine.undo()
        #expect(try f.invoke("data.derived.list") == before)
        #expect(try table(f, id) == original)
    }

    @Test func discardAndConcurrentChangePreserveTheResult() async throws {
        let f = try MapCheckFixture()
        let id = try staleClip(f)
        let snapshot = try f.engine.projectJson()
        let before = try table(f, id)
        let declined = try await f.run(goal, skill: skill, replies: ["Keep previous"])
        #expect(try f.engine.projectJson() == snapshot)
        let changed = try await f.run(goal, skill: skill, replies: ["Replace result"]) { _ in
            try f.engine.setLayerVisibility(id: id, visible: false)
        }
        #expect(declined.stage == .completed && changed.stage == .failed)
        #expect(try table(f, id) == before)
        #expect(!(declined.toolCompletions + changed.toolCompletions).contains { $0.operationID == "data.derived.apply" })
    }

    @Test func lockAndAffectedManualLabelsBlockReplacement() async throws {
        let f = try MapCheckFixture()
        let id = try staleClip(f)
        _ = try f.engine.setLayerLocked(id: id, locked: true)
        let locked = try await f.run(goal, skill: skill)
        #expect(locked.stage == .failed && locked.message.contains("locked"))
        _ = try f.engine.setLayerLocked(id: id, locked: false)
        let row = try #require(table(f, id)["rows"]?.arrayValue?.first)
        guard case let .integer(feature) = row["feature_id"] else { Issue.record("Missing feature ID"); return }
        _ = try f.engine.setLabelOverride(layerId: id, featureId: feature,
                                          labelOverride: .init(position: nil, rotationDeg: nil, hidden: true, text: nil))
        let before = try f.engine.projectJson()
        let conflict = try await f.run(goal, skill: skill)
        #expect(conflict.stage == .failed && conflict.message.contains("label overrides 1"), "\(conflict.message)")
        #expect(conflict.message.contains("separate layer"))
        #expect(try f.engine.projectJson() == before)
        #expect(!(locked.toolCompletions + conflict.toolCompletions).contains { $0.operationID == "data.derived.apply" })
    }

    @Test func localCheckIsDistinctFromAcquisition() {
        for request in [goal, "Check saved results for changes.", "Review outdated analysis layers."] {
            #expect(SkillDiscovery.choose(request) == .playbook(skill))
        }
        for request in ["Refresh my provider data", "Download new results", "Hide the Results layer."] {
            #expect(SkillDiscovery.choose(request) != .playbook(skill))
        }
    }
}
