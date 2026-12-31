// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import Testing
@testable import CartoAgent

@Suite(ConversationFixtureLifetime(), .serialized, .timeLimit(.minutes(1)))
struct SourceCreditsTests {
    private let goal = "Which sources should I credit?"
    private let skill = "source-credits"
    private let exact = "Survey office © 2025 · Sheet 12"
    private var required: SourceNotice {
        SourceNotice(source: "Local notice", lines: [exact], required: true, courtesyLabel: "Never abbreviate")
    }

    @Test func frameReviewKeepsRequiredWordingAndNeverReplaysStaticCredits() async throws {
        let f = try PageSkillFixture()
        let layer = try f.importLayer("Boundaries")
        let notes = [layer: required]
        let early = try await f.run(goal, skill: skill, notices: notes)
        #expect(early.stage == .completed && early.message.contains("No frame yet"))
        #expect(early.message.contains(exact) && early.message.contains("Required"))
        let page = try f.page()
        let frame = try f.frame(page)
        let before = try f.engine.projectJson()
        let no = try await f.run(goal, skill: skill, replies: ["Keep page unchanged"], notices: notes)
        #expect(no.message.contains("still missing"))
        #expect(try f.engine.projectJson() == before)
        let added = try await f.run(goal, skill: skill, replies: ["Add credits"], notices: notes)
        #expect(added.stage == .completed, "\(added.message)")
        #expect(added.message.contains("redistribution rights"))
        #expect(added.toolCompletions.last?.operationID == "art.frame.get")
        #expect(added.toolCompletions.filter { $0.operationID == "page.preflight.run" }.count == 2)
        let items = try #require(JSONValue.parse(f.engine.artList(pageId: page)).arrayValue)
        #expect(items.count == 2)
        #expect(items.last?["node"]?["kind"]?["content"] == .string(exact))
        let withText = try f.engine.projectJson()
        let again = try await f.run(goal, skill: skill, notices: notes)
        #expect(again.message.contains("Reused"))
        #expect(try f.engine.projectJson() == withText)
        try f.invoke("art.frame_override.set", .object([
            "art_id": .string(frame), "layer_id": .string(layer), "visible": .bool(false)
        ]))
        let hidden = try f.engine.projectJson()
        let changed = try await f.run(goal, skill: skill, notices: notes)
        #expect(changed.stage == .failed && changed.message.contains("earlier source"))
        #expect(try f.engine.projectJson() == hidden)
    }

    @Test func unverifiedLookalikesAndMissingNoticesAreUnresolvedWithoutNetworkAccess() async throws {
        let f = try PageSkillFixture()
        let id = try f.importLayer("Towns")
        try f.frame(f.page())
        let before = try f.engine.projectJson()
        for notices in [["a-different-layer": required], [id: SourceNotice(source: "Incomplete", lines: [], required: true)]] {
            let result = try await f.run(goal, skill: skill, notices: notices)
            #expect(result.stage == .failed && result.message.contains("unknown"))
            #expect(!result.message.contains("USGS"))
            let calls = result.toolCompletions.map(\.operationID)
            #expect(calls.contains("catalog.source.list") && calls.contains("catalog.source.describe"))
            #expect(calls.allSatisfy {
                ["host.selection.get", "page.tree.list", "art.tree.list", "art.frame.get", "art.frame_override.list",
                 "layer.tree.list", "catalog.source.list", "catalog.source.describe"].contains($0)
            })
            #expect(try f.engine.projectJson() == before)
        }
        #expect(SkillDiscovery.choose("Hide the layer named ‘Credits’.") != .playbook(skill))
    }

    @Test func twoLayersShareOneCreditAndAChangedReviewCannotPublish() async throws {
        let f = try PageSkillFixture()
        let first = try f.importLayer("Lakes")
        let second = try f.importLayer("Rivers")
        let notice = SourceNotice(source: "Hydrography", lines: ["Hydro office, 2025"], required: false)
        let notes = [first: notice, second: notice]
        let page = try f.page()
        try f.frame(page)
        let stale = try await f.run(goal, skill: skill, replies: ["Add credits"], notices: notes) {
            _ = try f.engine.renameLayer(id: second, name: "Streams")
        }
        #expect(stale.stage == .failed && stale.message.contains("changed"))
        #expect(try JSONValue.parse(f.engine.artList(pageId: page)).arrayValue?.count == 1)
        let retry = try await f.run(goal, skill: skill, replies: ["Add credits"], notices: notes)
        #expect(retry.stage == .completed && retry.message.contains("Courtesy"))
        let items = try #require(JSONValue.parse(f.engine.artList(pageId: page)).arrayValue)
        #expect(items.count == 2)
        #expect(items.last?["node"]?["kind"]?["content"] == .string("Hydro office, 2025"))
    }
}
