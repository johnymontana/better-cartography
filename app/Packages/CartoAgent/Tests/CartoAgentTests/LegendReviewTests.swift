// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import Testing
@testable import CartoAgent

@Suite(ConversationFixtureLifetime(), .serialized, .timeLimit(.minutes(1)))
struct LegendReviewTests {
    private let skill = "legend-review"
    private let inspect = "I changed the vacancy breaks and edited the key by hand. Is it still accurate?"
    private let restore = "Restore the source label for legend entry 1"

    private func addLegend(_ f: PageSkillFixture, page: String, frame: String) throws -> String {
        let record = try f.invoke("page.legend.add", .object([
            "page_id": .string(page), "frame": .string(frame), "at_pt": .array([.integer(40), .integer(500)])
        ]))
        return try #require(record["node"]?["id"]?.stringValue)
    }

    private func edit(_ f: PageSkillFixture, _ id: String, _ action: [String: JSONValue]) throws {
        try f.invoke("page.legend_override.apply", .object([
            "art_id": .string(id), "expected_revision": .integer(Int64(f.engine.revision())), "action": .object(action)
        ]))
    }

    private func style(_ f: PageSkillFixture, _ layer: String, _ names: [String]) throws {
        let rules: [JSONValue] = names.map { name in
            .object(["name": .string(name), "symbol": .object(["layers": .array([
                .object(["type": .string("fill"), "color": .string("#458385")])
            ])])])
        }
        try f.invoke("layer.style.set", .object(["layer_id": .string(layer), "style": .object(["rules": .array(rules)])]))
    }

    @Test func sixDistrictsHaveInclusiveCutsAndSeparateMissingAndZeroDivisors() async throws {
        let f = try PageSkillFixture()
        let file = URL(filePath: #filePath).deletingLastPathComponent()
            .appending(path: "../../../../../evals/skills/data/legend-districts.geojson").standardized
        let layer = try f.engine.importVector(path: file.path, name: "Districts").id
        // 001 is zero, 002 and 003 land exactly at 10% and 20%, 004 is 5%.
        // 006 has no data, while A05 has a numerator and a zero denominator.
        let spec = try JSONValue.parse(##"{"value_sql":"100.0 * vacant","denominator_sql":"units","method":"manual","classes":3,"breaks":[10,20],"units":"%","low":"#e6f4f2","high":"#133d60","null_color":"#dddddd","invalid_color":"#b14e3c"}"##)
        let preview = try f.invoke("style.thematic.preview", .object(["layer_id": .string(layer), "spec": spec]))
        #expect(preview["summary"]?["counts"] == .array([.integer(2), .integer(1), .integer(1)]))
        #expect(preview["zero_values"] == .integer(1))
        let review = try #require(preview["review"])
        try f.invoke("style.thematic.apply", .object(["layer_id": .string(layer), "review": review]))
        let page = try f.page()
        let key = try addLegend(f, page: page, frame: f.frame(page))
        try f.select(key)
        let before = f.engine.revision()
        let result = try await f.run(inspect, skill: skill)
        #expect(result.stage == .completed, "\(result.message)")
        for term in ["5 printed", "6 rows", "≥ 10% and < 20%", "≥ 20%", "includes numeric zero", "missing 1", "zero denominator 1"] {
            #expect(result.message.contains(term), "\(result.message)")
        }
        #expect(f.engine.revision() == before)
        let url = f.directory.url.appending(path: "key.bcarto")
        try f.engine.savePackage(path: url.path)
        let reopened = try PageSkillFixture()
        try reopened.engine.openPackage(path: url.path)
        let second = try await reopened.run("Check this legend", skill: skill)
        #expect(second.message == result.message)
    }

    @Test func distinguishManualOrderHidingOverflowAndOrphansWhileRestoringOnlyOneLabel() async throws {
        let f = try PageSkillFixture()
        let layer = try f.importLayer("Water")
        try style(f, layer, ["Deep", "Shallow", "Ice", "Marsh"])
        let page = try f.page()
        let id = try addLegend(f, page: page, frame: f.frame(page))
        let args: JSONValue = .object(["art_id": .string(id)])
        func entries() throws -> [JSONValue] {
            try #require(f.invoke("page.legend_override.list", args)["entries"]?.arrayValue)
        }
        let ids = try entries().compactMap { $0["entry_id"] }
        try #require(ids.count == 4)
        try edit(f, id, ["op": .string("set"), "entry_id": ids[0], "label": .string("Offshore")])
        try edit(f, id, ["op": .string("set"), "entry_id": ids[1], "label": .string("Near shore")])
        try edit(f, id, ["op": .string("set"), "entry_id": ids[2], "hidden": .bool(true)])
        try edit(f, id, ["op": .string("reorder"), "entry_ids": .array([ids[1], ids[0], ids[2], ids[3]])])
        try style(f, layer, ["Deep", "Reef", "Ice", "Marsh"])
        try f.select(id)
        let before = try entries()
        let review = try await f.run(inspect, skill: skill)
        for term in ["Manual order", "Manually hidden", "Near shore", "source “Reef”", "Offshore"] {
            #expect(review.message.contains(term), "\(review.message)")
        }
        let revision = f.engine.revision()
        let cancel = try await f.run(restore, skill: skill, replies: ["Cancel"])
        #expect(cancel.stage == .cancelled)
        #expect(f.engine.revision() == revision)
        let result = try await f.run(restore, skill: skill, replies: ["Restore source label"])
        #expect(result.stage == .completed, "\(result.message)")
        #expect(f.engine.revision() == revision + 1)
        let after = try entries()
        #expect(after.first?["label"] == .string("Reef"))
        #expect(after.dropFirst() == before.dropFirst())
        _ = try f.engine.undo()
        #expect(try entries() == before)

        try style(f, layer, ["Deep", "Ice", "Marsh"])
        try f.invoke("page.legend.set", .object(["art_id": .string(id), "max_height_pt": .integer(1)]))
        try f.select(id)
        let unchanged = try f.engine.projectJson()
        let crowded = try await f.run("Does my legend still match the map?", skill: skill)
        for term in ["2 overflow", "Orphan “Near shore”", "Manually hidden", "Offshore"] {
            #expect(crowded.message.contains(term), "\(crowded.message)")
        }
        #expect(try f.engine.projectJson() == unchanged)
    }

    @Test func requireALiveTargetAndHostConfirmation() async throws {
        let f = try PageSkillFixture()
        let layer = try f.importLayer("Water")
        try style(f, layer, ["Lake"])
        let page = try f.page()
        let frame = try f.frame(page)
        let id = try addLegend(f, page: page, frame: frame)
        let other = try addLegend(f, page: page, frame: frame)
        let ambiguous = try await f.run(inspect, skill: skill)
        #expect(ambiguous.stage == .failed && ambiguous.message.contains("Select one"))
        let entry: JSONValue = .object(["layer_id": .string(layer), "rule_name": .string("Lake"), "rule_index": .integer(0)])
        try edit(f, id, ["op": .string("set"), "entry_id": entry, "label": .string("Lake shore")])
        try f.select(id)
        let revision = f.engine.revision()
        let switched = try await f.run(restore, skill: skill, replies: ["Restore source label"]) { try f.select(other) }
        #expect(switched.stage == .failed && switched.message.contains("selection"))
        #expect(f.engine.revision() == revision)
        try f.select(id)
        let stale = try await f.run(restore, skill: skill, replies: ["Restore source label"]) {
            _ = try f.engine.artSetLocked(artId: id, locked: true)
        }
        #expect(stale.stage == .failed && stale.message.contains("changed"))
        try f.select(id)
        let locked = try await f.run(inspect, skill: skill)
        #expect(locked.stage == .failed && locked.message.contains("locked"))
        #expect(f.engine.revision() == revision + 1)
        let bridge = try ToolBridge(invoker: f.engine, runID: UUID(), skillLibrary: SkillTestFixtures.library())
        _ = bridge.nextTurnTools(phase: .documentData, request: .init(text: restore))
        let tool = try #require(bridge.catalog.tool(named: "page_legend_override_apply"))
        let unconfirmed = JSONValue.object([
            "art_id": .string(id), "expected_revision": .integer(Int64(f.engine.revision())),
            "action": .object(["op": .string("set"), "entry_id": entry, "label": .null])
        ])
        #expect(tool.invoke(argumentsJSON: unconfirmed.jsonText).outcome.tag == "denied")
    }

    @Test func addingANewKeyLeavesTitleAndScaleAlone() async throws {
        for text in [inspect, "Review the linked legend", restore] {
            #expect(SkillDiscovery.choose(text) == .playbook(skill))
        }
        for text in ["Change the legend font", "Check this page proof", "Delete the key", "\(restore) and unlock it"] {
            #expect(SkillDiscovery.choose(text) != .playbook(skill))
        }
        let goal = "Add a new key"
        #expect(SkillDiscovery.choose(goal) == .playbook("map-furniture"))
        let f = try PageSkillFixture()
        _ = try f.importLayer("Water")
        _ = try f.frame(f.page())
        let summary = try await f.run(goal, skill: "map-furniture", replies: ["Add furniture"])
        #expect(summary.stage == .completed, "\(summary.message)")
        let kinds = try #require(f.invoke("art.tree.list").arrayValue).map { $0["node"]?["kind"]?["type"] }
        #expect(kinds == [.string("frame"), .string("legend")])
    }
}
