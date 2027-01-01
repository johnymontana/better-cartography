// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import Testing
@testable import CartoAgent

@Suite(ConversationFixtureLifetime(), .serialized, .timeLimit(.minutes(1)))
struct RequiredNamesTests {
    let skill = "required-names"
    let goal = "Will visitors find Jackson Lake, Snake River and my pinned Colter Bay Village on this A4 sheet?"

    @Test func readerListNeedsAVisibleCurrentFrame() async throws {
        let f = try PageSkillFixture()
        let page = try f.page()
        let frame = try f.frame(page)
        _ = try f.frame(page, scale: 350_000)
        let before = try f.engine.projectJson()
        let refusal = try await f.run(goal, skill: skill)
        #expect(refusal.stage == .failed && refusal.message.contains("Select one"))
        try f.select(frame)
        let report = try await f.run(goal, skill: skill)
        #expect(report.stage == .completed, "\(report.message)")
        for fact in ["210 × 297 mm", frame, "Jackson Lake — unknown", "Snake River — unknown",
                     "Colter Bay Village — unknown", "human check"] {
            #expect(report.message.contains(fact), "\(report.message)")
        }
        #expect(!report.message.contains("0 clipped"))
        #expect(try f.engine.projectJson() == before)
        let changed = try await f.run("Review required names", skill: skill, replies: ["Moran"]) {
            try f.invoke("art.frame.set", .object(["art_id": .string(frame), "rotation_deg": .integer(15)]))
        }
        #expect(changed.stage == .failed)
        #expect(!changed.toolCompletions.contains { $0.operationID == "page.required_names.get" })
        try f.select(frame)
        let fresh = try await f.run("Review required names", skill: skill, replies: ["Moran"])
        #expect(fresh.stage == .completed && fresh.message.contains("Moran — unknown"))
        #expect(fresh.finalRevision == f.engine.revision() && fresh.finalRevision != report.finalRevision)
    }

    @Test func identicalNamesRequireStableIdentityAndKeepManualEdits() async throws {
        let f = try PageSkillFixture()
        let path = f.directory.url.appending(path: "Towns.geojson")
        let geojson = """
        {"type":"FeatureCollection","features":[
        {"type":"Feature","properties":{"name":"Lake"},"geometry":{"type":"Point","coordinates":[0,0]}},
        {"type":"Feature","properties":{"name":"Lake"},"geometry":{"type":"Point","coordinates":[0.05,0.05]}}
        ]}
        """
        try geojson.write(to: path, atomically: true, encoding: .utf8)
        let layer = try f.engine.importVector(path: path.path, name: "Towns").id
        _ = try f.engine.setStyle(layerId: layer, json: #"{"rules":[{"name":"Town","symbol":{"layers":[{"type":"label","text":{"sql":"name"},"size":9}]}}]}"#)
        try f.invoke("label.override.set", .object(["layer_id": .string(layer), "feature_id": .integer(0),
                                                  "override": .object(["position": .array([.integer(0), .integer(0)])])]))
        try f.invoke("label.override.set", .object(["layer_id": .string(layer), "feature_id": .integer(1),
                                                  "override": .object(["hidden": .bool(true)])]))
        // The lock rows are protection rows. The engine stages them for approval
        // for every capability client, so lock as the person's own controls do.
        _ = try f.engine.setLayerLocked(id: layer, locked: true)
        let page = try f.page()
        let frame = try f.frame(page)
        _ = try f.engine.artSetLocked(artId: frame, locked: true)
        let before = try f.engine.projectJson()
        let report = try await f.run("Check required names: Lake", skill: skill)
        for fact in ["Which feature?", "placed, pinned", "hidden", "id:\(layer):1:0:0"] {
            #expect(report.message.contains(fact), "\(report.message)")
        }
        let exact = try await f.run("Check required names: id:\(layer):1:0:0", skill: skill)
        #expect(exact.message.contains("hidden") && !exact.message.contains("Which feature?"))
        #expect(try f.engine.projectJson() == before)
    }

    @Test func edgeRiskAndTypographyAreIndependent() throws {
        let moran = RequiredNames.Proof.Match(id: "towns:9:0:0", layerId: "towns", state: "placed",
            reason: "automatic", featureId: 9, pinned: false, overridden: false, opacity: 1, bounds: [450, 80, 499, 96])
        #expect(moran.decision(size: [500, 700], frameOpacity: 1).contains("edge risk · right"))
        #expect(SkillDiscovery.choose("Enlarge the town names") == .playbook("map-typography"))
        #expect(SkillDiscovery.choose("Hide ‘Review required names’") != .playbook(skill))
        #expect(PageComposition.request(goal)?.workflow.edits.isEmpty == true)
    }
}
