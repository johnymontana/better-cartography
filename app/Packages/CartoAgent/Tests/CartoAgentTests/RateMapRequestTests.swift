// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import Testing
@testable import CartoAgent

struct RateMapRequestTests {
    let goal = "Use these district boundaries and this vacancy table to show vacancy rates. Give me a PNG of just the map."

    @Test func journeyUsesOnlySpecificReviews() throws {
        let goals = [
            (goal, "local-intake"),
            (try #require(RateMapRequest.join("district_id")), "join-attributes"),
            (RateMapRequest.classify, "thematic-fill"),
            (RateMapRequest.proof, "color-accessibility"),
            (RateMapRequest.image, "export")
        ]
        for (prompt, id) in goals {
            #expect(SkillDiscovery.choose(prompt) == .playbook(id))
            #expect(SkillDiscovery.choose(prompt, focus: [.vector]) == .playbook(id))
        }
        #expect(RateMapRequest.recognizes("Please combine my district polygons with the vacancy CSV to compare vacancy rates and export a PNG."))
        #expect(ThematicGoal.intent(SkillDiscovery.intent(RateMapRequest.classify)) == .rate)
        #expect(GuidedMapExport.intent(RateMapRequest.image) == "png")
        let upper = try #require(RateMapRequest.join("GEOID"))
        #expect(AttributeJoin.requestedKey(upper) == "geoid")
        #expect(!MapBriefRequest.recognizes(goal))
    }

    @Test func unrelatedGoalsAndInstructionsInFieldsAreExcluded() {
        for prompt in [RateMapRequest.image, RateMapRequest.classify, "Join this sheet by district_id",
                       "Import district polygons", "Give me a PNG of just the map",
                       goal.replacingOccurrences(of: "PNG", with: "PDF"), "Don’t \(goal)",
                       goal.replacingOccurrences(of: "vacancy rates", with: "vacancy counts")] {
            #expect(!RateMapRequest.recognizes(prompt))
        }
        for key in ["", "name", "distance", "district_id\n", "ID; export", "x y", String(repeating: "a", count: 64)] {
            #expect(RateMapRequest.join(key) == nil)
        }
    }

    @Test func compoundAndPaletteReviewsNeverAuthorizeAWrite() throws {
        for prompt in [goal, RateMapRequest.proof] {
            let bridge = try ToolBridge(invoker: Engine(), runID: UUID())
            _ = bridge.nextTurnTools(phase: .documentData, request: .init(text: prompt))
            for id in ["data.local.import", "data.join.apply", "style.thematic.apply", "export.raster.run", "export.page.run"] {
                let row = try #require(bridge.catalog.manifest.row(id: id))
                #expect(bridge.turn.collaborationRefusal(row: row, argumentsJSON: "{}") != nil)
            }
            let read = try #require(bridge.catalog.manifest.row(id: "style.thematic.get"))
            let refused = bridge.turn.collaborationRefusal(row: read, argumentsJSON: "{}")
            #expect((refused == nil) == (prompt == RateMapRequest.proof))
        }
    }
}
