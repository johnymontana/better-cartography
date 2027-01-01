// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import Testing
@testable import CartoAgent

@Suite(ConversationFixtureLifetime(), .serialized, .timeLimit(.minutes(1)))
struct PagePreflightTests {
    let skill = "page-preflight"
    let goal = "Can I send this to print?"

    @Test func reviewIsReadOnlyAndOnlyAResolvedFindingRetires() async throws {
        // Same real overset, 72 ppi artwork and stale credit as the engine
        // print suite. Its second, blank page proves the scope is applied.
        let f = try PageSkillFixture()
        let script = URL(filePath: #filePath).deletingLastPathComponent()
            .appending(path: "../../../../../testdata/preflight/fixture.py").standardized
        let package = f.directory.url.appending(path: "broken.bcarto")
        let process = Process()
        process.executableURL = URL(filePath: "/usr/bin/env")
        process.arguments = ["python3", "-I", script.path, package.path]
        try process.run()
        process.waitUntilExit()
        try #require(process.terminationStatus == 0)
        try f.engine.openPackage(path: package.path)
        let pages = try #require(f.invoke("page.tree.list").arrayValue)
        let page = try #require(pages.first?["id"]?.stringValue)
        let target = LayoutTarget(pageID: page, outputIntent: "asset:test-rgb-press.icc")
        let before = try f.engine.projectJson()
        let initial = try await f.run(goal, skill: skill, layout: target)
        #expect(initial.stage == .completed, "\(initial.message)")
        #expect(initial.toolCompletions.last?.operationID == "page.preflight.run")
        #expect(initial.message.contains("PDF/X-4") && initial.message.contains(page))
        #expect(initial.message.contains("cannot certify PDF/X"))
        for token in ["TXT-01", "IMG-02", "72 ppi", "ATTR-01", "ASSET-01", "FONT-01"] {
            #expect(initial.message.contains(token), "\(initial.message)")
        }
        #expect(try f.engine.projectJson() == before)
        let items = try #require(JSONValue.parse(f.engine.artList(pageId: page)).arrayValue)
        let id = try #require(items.first { $0["node"]?["name"] == .string("Field note") }?["node"]?["id"]?.stringValue)
        #expect(initial.message.contains(id))
        let frame = try JSONValue.parse(#"{"type":"area","w":400,"h":200,"inset":2,"valign":"top"}"#)
        try f.invoke("art.text.set_frame", .object(["art_id": .string(id), "frame": frame]))
        let after = try f.engine.projectJson()
        let next = try await f.run(goal, skill: skill, layout: target)
        #expect(next.stage == .completed && initial.finalRevision != next.finalRevision)
        #expect(next.finalRevision == f.engine.revision())
        #expect(!next.message.contains("TXT-01") && next.message.contains("IMG-02") && next.message.contains("ATTR-01"))
        let back = try #require(pages.last?["id"]?.stringValue)
        let proof = try await f.run("Check this page proof", skill: skill, layout: .init(pageID: back))
        #expect(proof.stage == .completed && proof.message.contains(back) && proof.message.contains("Proof"))
        #expect(!proof.message.contains("IMG-02") && proof.message.contains("No visible map frame"))
        #expect(try f.engine.projectJson() == after)
    }

    @Test func selectionMustAgreeAndReviewNeverAuthorizesAWrite() async throws {
        let f = try PageSkillFixture()
        let a = try f.page()
        let b = try #require(f.invoke("page.tree.add", .object(["name": .string("Back"), "size": .string("A4")]))["id"]?.stringValue)
        let frame = try f.frame(b)
        let before = try f.engine.projectJson()
        let multiple = try await f.run(goal, skill: skill)
        #expect(multiple.stage == .failed && multiple.message.contains("Select one"))
        try f.select(frame)
        let mismatch = try await f.run(goal, skill: skill, layout: .init(pageID: a))
        #expect(mismatch.stage == .failed)
        let selected = try await f.run(goal, skill: skill)
        #expect(selected.stage == .completed && selected.message.contains(b) && selected.message.contains(frame))
        #expect(try f.engine.projectJson() == before)
        let bridge = try ToolBridge(invoker: f.engine, runID: UUID())
        _ = bridge.nextTurnTools(phase: .output, request: .init(text: goal))
        for operation in ["art.text.set_frame", "page.attribution.add", "export.page.run"] {
            let row = try #require(bridge.catalog.manifest.row(id: operation))
            #expect(bridge.turn.collaborationRefusal(row: row, argumentsJSON: "{}") != nil)
        }
        #expect(SkillDiscovery.choose("Export this whole page as a PDF") != .playbook(skill))
    }

    @Test func findingsKeepClippingAndUnknownDataDistinct() throws {
        let clipped = try JSONValue.parse(#"{"code":"LABEL-01","target":{"art_id":"frame"},"evidence":{"reason":"placement","clipped":1,"unplaced":0,"examples":[{"id":"town:3"}]}}"#)
        let unavailable = try JSONValue.parse(#"{"code":"LABEL-01","evidence":{"reason":"map_data_unavailable"}}"#)
        let missing = try JSONValue.parse(#"{"code":"ATTR-01","evidence":{"reason":"uncovered_frame"}}"#)
        #expect(PagePreflight.describe(clipped).contains("1 clipped"))
        #expect(PagePreflight.describe(clipped).contains("town:3"))
        #expect(PagePreflight.describe(unavailable).contains("unverified"))
        #expect(PagePreflight.describe(missing).contains("Missing credit"))
    }
}
