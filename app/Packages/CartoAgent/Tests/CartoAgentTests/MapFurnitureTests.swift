// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import Testing
@testable import CartoAgent

@Suite(ConversationFixtureLifetime(), .serialized, .timeLimit(.minutes(1)))
struct MapFurnitureTests {
    private let goal = "Add a title, legend and kilometre scale"
    private let replies = ["Study area", "Add furniture"]
    private let skill = "map-furniture"

    @Test func approvedAdditionsFollowTheSelectedFrameAndPreserveARenamedEntry() async throws {
        let f = try PageSkillFixture()
        let layer = try f.importLayer("Lakes")
        let page = try f.page()
        let other = try f.frame(page, scale: 1_000_000)
        let target = try f.frame(page)
        let otherBefore = try f.engine.artFrameGet(artId: other)
        let ambiguous = try await f.run(goal, skill: skill)
        #expect(ambiguous.stage == .failed && ambiguous.message.contains("Select one"))
        try f.select(target)
        let initial = f.engine.revision()
        let summary = try await f.run(goal, skill: skill, replies: replies)
        #expect(summary.stage == .completed, "\(summary.message)")
        #expect(summary.finalRevision == initial + 4)
        #expect(try f.engine.artFrameGet(artId: other) == otherBefore)
        let items = try #require(JSONValue.parse(f.engine.artList(pageId: page)).arrayValue)
        #expect(items.count == 5)
        func id(_ kind: String) throws -> JSONValue {
            try #require(items.first { $0["node"]?["kind"]?["type"] == .string(kind) }?["node"]?["id"])
        }
        let legendID = try id("legend")
        let legendArgs: JSONValue = .object(["art_id": legendID])
        let legend = try f.invoke("page.legend.get", legendArgs)
        #expect(legend["frame_id"] == .string(target))
        #expect(legend["overflow"] == .array([]))
        let entry = try #require(legend["entries"]?.arrayValue?.first)
        #expect(entry["label"] == .string("Lakes"))
        #expect(entry["sample_kind"] == .string("fill"))
        #expect(entry["id"]?["layer_id"] == .string(layer))
        let bar = try f.invoke("page.scale_bar.get", .object(["art_id": try id("scale_bar")]))
        #expect(bar["frame_id"] == .string(target) && bar["unit"] == .string("km"))
        let layout = try f.invoke("art.text_layout.get", .object(["art_id": try id("text")]))
        #expect(layout["overset"] == .bool(false))
        #expect(layout["lines"]?.arrayValue?.first?["text"] == .string("Study area"))

        let entryID = try #require(entry["id"])
        try f.invoke("page.legend_override.apply", .object([
            "art_id": legendID, "expected_revision": .integer(Int64(f.engine.revision())),
            "action": .object(["op": .string("set"), "entry_id": entryID, "label": .string("Mountain lakes")])
        ]))
        try f.select(target)
        let before = try f.engine.projectJson()
        let again = try await f.run(goal, skill: skill)
        #expect(again.stage == .completed && again.message.contains("Reused"))
        #expect(try f.engine.projectJson() == before)
        let renamed = try f.invoke("page.legend.get", legendArgs)
        #expect(renamed["entries"]?.arrayValue?.first?["label"] == .string("Mountain lakes"))
    }

    @Test func preserveOverflowAndCustomUnitsAndRequireATarget() async throws {
        let f = try PageSkillFixture()
        let missing = try await f.run(goal, skill: skill)
        #expect(missing.stage == .failed && missing.message.contains("Select one"))
        _ = try f.importLayer("Lakes")
        let page = try f.page()
        let target = try f.frame(page)
        let arguments: [String: JSONValue] = [
            "page_id": .string(page), "frame": .string(target), "at_pt": .array([.integer(60), .integer(110)])
        ]
        var custom = arguments
        custom["units"] = .string("imperial")
        try f.invoke("page.scale_bar.add", .object(custom))
        let before = try f.engine.projectJson()
        let preserve = try await f.run(goal, skill: skill)
        #expect(preserve.stage == .failed && preserve.message.contains("kilometres"))
        #expect(try f.engine.projectJson() == before)
        var cramped = arguments
        cramped["max_height_pt"] = .integer(1)
        try f.invoke("page.legend.add", .object(cramped))
        let crowded = try f.engine.projectJson()
        let overflow = try await f.run(goal, skill: skill)
        #expect(overflow.stage == .failed && overflow.message.contains("overflows"))
        #expect(try f.engine.projectJson() == crowded)
    }

    @Test func aTitleAloneCannotApproveAnEditAndStaleOrOverBudgetReviewsStop() async throws {
        let f = try PageSkillFixture()
        _ = try f.importLayer("Lakes")
        let target = try f.frame(f.page())
        let before = try f.engine.projectJson()
        let cancel = try await f.run(goal, skill: skill, replies: ["Study area", "Cancel"])
        #expect(cancel.stage == .cancelled)
        let limited = try await f.run(goal, skill: skill, replies: replies, calls: 13)
        #expect(limited.stage == .failed && limited.message.contains("Too many"))
        #expect(try f.engine.projectJson() == before)
        let stale = try await f.run(goal, skill: skill, replies: replies) {
            _ = try f.engine.artSetLocked(artId: target, locked: true)
        }
        #expect(stale.stage == .failed && stale.message.contains("changed"))
        let locked = try await f.run(goal, skill: skill)
        #expect(locked.stage == .failed && locked.message.contains("locked"))
        #expect(try JSONValue.parse(f.engine.artList(pageId: nil)).arrayValue?.count == 1)
        for other in ["Change the page title", "Set the frame scale", "\(goal) and export the page"] {
            #expect(SkillDiscovery.choose(other) != .playbook(skill))
        }
    }
}
