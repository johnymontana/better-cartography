// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import Testing
@testable import CartoAgent

@Suite(ConversationFixtureLifetime(), .serialized, .timeLimit(.minutes(1)))
struct PressColorReviewTests {
    let skill = "press-color-review"
    let goal = "The printer sent a different CMYK profile. Which map colors would change, and what should I check?"
    let target = "asset:printer.icc"

    @Test func distinguishComparisonFromMutation() {
        for text in [goal, "Review the press colors.", "Compare CMYK profiles.", "Check press colours"] {
            #expect(SkillDiscovery.choose(text) == .playbook(skill))
            #expect(PageComposition.request(text)?.workflow.edits.isEmpty == true)
        }
        for other in ["Convert the working CMYK profile.", "Compare CMYK profiles and export a PDF.",
                      "Which palette should encode growth and decline?", "Preflight this page."] {
            #expect(SkillDiscovery.choose(other) != .playbook(skill))
        }
    }

    @Test func stopBeforePreviewWithMissingWorkingProfile() async throws {
        let f = try PageSkillFixture()
        _ = try f.page()
        let before = try f.engine.projectJson()
        let check = try await f.run(goal, skill: skill)
        #expect(check.stage == .failed && check.message.contains("working CMYK"))
        #expect(!check.toolCompletions.contains { $0.operationID == "color.profile.preview" })
        #expect(try f.engine.projectJson() == before)
    }

    @Test func linkedImageIsNotAnAbsentPackageAsset() throws {
        let image = try JSONValue.parse(#"{"asset_present":false,"profile":"sRGB"}"#)
        let linked = try JSONValue.parse(#"{"type":"image","link":{"portability":"permitted"}}"#)
        let note = PressColorReview.imageNote(image, kind: linked)
        #expect(note.contains("linked image") && note.contains("sRGB") && note.contains("preflight"))
        #expect(!note.contains("missing"))
        #expect(PressColorReview.imageNote(image, kind: .object([:])) == "missing image asset")
    }

    @Test func verifyInkChannelsAgainstTheirActualLocation() throws {
        let settings = try JSONValue.parse(#"{"working_cmyk_values":1,"own_profile_values":0}"#)
        let a = #"{"model":"cmyk","c":10,"m":30,"y":0,"k":5}"#
        let b = #"{"model":"cmyk","c":12,"m":29,"y":0,"k":4}"#
        func report(_ id: String, _ value: String) throws -> JSONValue {
            try JSONValue.parse(#"{"values":[{"name":"Road","what":"stroke","location":{"art":"\#(id)"},"before":\#(a),"after":\#(value)}],"skipped":[]}"#)
        }
        let assign = try report("one", a)
        let summary = try PressColorReview.describe(assign, report("one", b), settings: settings).joined()
        #expect(summary.contains("10/30/0/5 → 12/29/0/4"))
        #expect(throws: PageComposition.Block.self) {
            try PressColorReview.describe(assign, report("two", b), settings: settings)
        }
    }

    @Test func inspectSwatchAndSpotSeparatelyFromAProfiledPaint() async throws {
        let f = try PageSkillFixture()
        let source = URL(filePath: "/System/Library/ColorSync/Profiles/Generic CMYK Profile.icc")
        let bytes = try Data(contentsOf: source)
        // Two package references to the same system fixture exercise both
        // engine previews without assuming a particular numeric difference.
        try f.engine.setAssets(files: [AssetFile(name: "job.icc", data: bytes), AssetFile(name: "printer.icc", data: bytes)])
        _ = try f.page()
        try f.invoke("color.profile.set_assign", .object(["to": .string("asset:job.icc")]))
        let ink = #"{"model":"cmyk","c":40,"m":60,"y":10,"k":5}"#
        for (name, value) in [
            ("Road", ink),
            ("Accent", #"{"model":"spot","name":"Red","tint":100,"alternate":\#(ink)}"#),
            ("Bound", #"{"model":"cmyk","c":2,"m":5,"y":0,"k":9,"profile":"asset:job.icc"}"#)
        ] {
            try f.invoke("color.swatch.add", .object(["name": .string(name), "value": try JSONValue.parse(value)]))
        }
        let before = try f.engine.projectJson(), revision = f.engine.revision(), undo = f.engine.canUndo()
        let cancel = try await f.run(goal, skill: skill, replies: ["Cancel"])
        #expect(cancel.stage == .cancelled)
        let review = try await f.run(goal, skill: skill, replies: [target])
        #expect(review.stage == .completed, "\(review.message)")
        for note in ["Road", "Accent", "spot alternate", "Bound", "1 exempt", "physical proof", "output intent"] {
            #expect(review.message.contains(note), "\(review.message)")
        }
        #expect(review.toolCompletions.filter { $0.operationID == "color.profile.preview" }.count == 2)
        #expect(try f.engine.projectJson() == before)
        #expect(try Data(f.engine.assetData(name: "job.icc")) == bytes)
        #expect(f.engine.canUndo() == undo && f.engine.revision() == revision)
        let stale = try await f.run(goal, skill: skill, replies: [target]) {
            _ = try f.invoke("color.swatch.add", .object(["name": .string("Lake"), "value": .string("#2277bb")]))
        }
        #expect(stale.stage == .failed && stale.message.contains("changed"))
    }
}
