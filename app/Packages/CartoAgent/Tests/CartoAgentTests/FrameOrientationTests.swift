// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import Testing
@testable import CartoAgent

@Suite(ConversationFixtureLifetime(), .serialized, .timeLimit(.minutes(1)))
struct FrameOrientationTests {
    let skill = "frame-orientation"
    let request = "Put a one-kilometre grid on this rotated hiking sheet. Which way is north?"

    @Test func onlyGridOrOrientationRequests() {
        for goal in [request, "Draw a graticule", "Compare a graticule and a projected grid",
                     "Add a true north arrow", "Which way is north?", "Check grid spacing"] {
            #expect(SkillDiscovery.choose(goal) == .playbook(skill))
        }
        for other in ["Add a magnetic north arrow", "Draw a one-kilometre buffer around the trail.",
                      "Add a 1 km grid but do not change the frame", "Remove all grids", "Label the road named 'Add a grid'"] {
            #expect(SkillDiscovery.choose(other) != .playbook(skill))
        }
    }

    @Test func keepTheGraticuleAndUndoTheApprovedAdditionOnly() async throws {
        let f = try PageSkillFixture()
        _ = try f.engine.setCrs(crs: "EPSG:32632")
        let page = try f.page()
        let made = try f.invoke("art.frame.add", .object([
            "page_id": .string(page), "center": .array([.integer(652049), .integer(5207105)]),
            "rotation_deg": .integer(30), "scale_denominator": .integer(25000)
        ]))
        let id = try #require(made["node"]?["id"])
        let args: JSONValue = .object(["art_id": id])
        try f.invoke("page.frame_grid.set", .object(["art_id": id, "grids": .array([
            .object(["kind": .object(["type": .string("graticule")])])
        ])]))
        try f.invoke("page.scale_bar.add", .object(["page_id": .string(page), "frame": id,
            "at_pt": .array([.integer(36), .integer(798)]), "units": .string("metric")]))
        let before = try f.invoke("page.frame_grid.list", args)
        #expect(before["grid_north_deg"]?.doubleValue == 30)
        let gamma = try #require(before["centre_convergence_deg"]?.doubleValue)
        #expect(abs(gamma - 1.46) < 0.02)
        let revision = f.engine.revision()
        let cancel = try await f.run(request, skill: skill, replies: ["Cancel"])
        #expect(cancel.stage == .cancelled)
        #expect(f.engine.revision() == revision)
        let summary = try await f.run(request, skill: skill, replies: ["Add grid"])
        #expect(summary.stage == .completed, "\(summary.message)")
        #expect(summary.toolCompletions.contains { $0.operationID == "page.scale_bar.get" })
        #expect(f.engine.revision() == revision + 1)
        let rows = try #require(f.invoke("page.frame_grid.list", args)["grids"]?.arrayValue)
        #expect(rows.count == 2)
        #expect(rows.first == before["grids"]?.arrayValue?.first)
        #expect(rows.last?["resolved_interval"]?.doubleValue == 1000)
        #expect(rows.last?["unit"] == .string("metre"))
        let duplicate = try await f.run(request, skill: skill)
        #expect(duplicate.stage == .completed && f.engine.revision() == revision + 1)
        _ = try f.engine.undo()
        #expect(try f.invoke("page.frame_grid.list", args) == before)
        let added = try await f.run("Add a true north arrow", skill: skill, replies: ["Add arrow"])
        #expect(added.stage == .completed, "\(added.message)")
        let arrow = try #require(f.invoke("art.tree.list").arrayValue?.last?["node"]?["id"])
        let linked: JSONValue = .object(["art_id": arrow])
        let degrees = try #require(f.invoke("page.north_arrow.get", linked)["true_north_deg"]?.doubleValue)
        #expect(abs(degrees - (30 - gamma)) < 0.001)
        try f.invoke("art.frame.set", .object(["art_id": id, "rotation_deg": .integer(45)]))
        let rotated = try #require(f.invoke("page.north_arrow.get", linked)["true_north_deg"]?.doubleValue)
        #expect(abs(rotated - degrees - 15) < 0.001)
    }

    @Test func clearingTheSelectedFrameInvalidatesTheGridReview() async throws {
        let f = try PageSkillFixture()
        let page = try f.page()
        let frame = try f.frame(page)
        try f.frame(page, scale: 350_000)
        try f.select(frame)
        let revision = f.engine.revision()
        let before = try f.engine.projectJson()
        let result = try await f.run("Add a graticule", skill: skill, replies: ["Add grid"]) {
            try f.select(nil)
        }
        #expect(result.stage == .failed && result.message.contains("selected page or frame"))
        #expect(f.engine.revision() == revision)
        #expect(try f.engine.projectJson() == before)
    }

    @Test func guardUnitsLockedAndStaleTargets() async throws {
        let f = try PageSkillFixture()
        _ = try f.engine.setCrs(crs: "EPSG:4326")
        let page = try f.page()
        let frame = try f.frame(page)
        let revision = f.engine.revision()
        let angular = try await f.run(request, skill: skill)
        #expect(angular.stage == .failed && angular.message.contains("projected"))
        #expect(f.engine.revision() == revision)
        let stale = try await f.run("Add a graticule", skill: skill, replies: ["Add grid"]) {
            // art.lock.set is a protection row. The engine stages it for approval
            // for every capability client, so lock as the person's own control does.
            _ = try f.engine.artSetLocked(artId: frame, locked: true)
        }
        #expect(stale.stage == .failed && stale.message.contains("changed"))
        let locked = try await f.run("Add a graticule", skill: skill)
        #expect(locked.stage == .failed && locked.message.contains("locked"))
        #expect(f.engine.revision() == revision + 1)
    }
}
