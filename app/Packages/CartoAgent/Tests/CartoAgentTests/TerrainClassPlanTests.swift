// Better Cartography — proprietary, see app/LICENSE.
import Foundation
import Testing
@testable import CartoAgent

struct TerrainClassPlanTests {
    @Test func routePhysicalAnalysisSeparatelyFromShadingAndQuotedText() {
        let requests = [
            "Show which slopes face north and distinguish flat ground from missing elevation.",
            "Map aspect on this terrain", "Classify the steepest hillsides", "Generate slope classes in degrees"
        ]
        for text in requests {
            #expect(SkillDiscovery.choose(text) == .playbook("slope-aspect"))
        }
        #expect(TerrainClassPlan(SkillDiscovery.intent(requests[0])) == .aspect)
        #expect(TerrainClassPlan(SkillDiscovery.intent(requests[2])) == .slope)
        #expect(SkillDiscovery.choose("Make these ridges look softer") == .playbook("relief-shading"))
        #expect(SkillDiscovery.choose("Add 20 m contours") == .playbook("contours"))
        for text in ["Hide Slope", "Read “Generate slope classes”", "Map aspect and delete the input",
                     "Is this route safe?", "Generate slope classes at 15%"] {
            #expect(SkillDiscovery.choose(text) != .playbook("slope-aspect"))
        }
    }

    @Test func reviewPresetsCoverAllDegreesWithoutRepeatedSwatches() {
        let slope = TerrainClassPlan.slope.boundaries.components(separatedBy: ", ").compactMap(Double.init)
        #expect(slope == [0, 5, 15, 30, 45, 90])
        let aspect = TerrainClassPlan.aspect.boundaries.components(separatedBy: ", ").compactMap(Double.init)
        #expect(aspect == [22.5, 67.5, 112.5, 157.5, 202.5, 247.5, 292.5, 337.5])
    }
}
