// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import Testing
@testable import CartoAgent

struct ColorProofDiscoveryTests {
    @Test(arguments: [
        "Will this still work in black and white?",
        "How do the revised key and labels compare without hue?",
        "Check the trails in greyscale",
        "How does the key look for colour-blind readers?",
        "Check deutan and tritan views",
        "Inspect low contrast over relief."
    ])
    func routesInspectionToReadOnlyGuidance(goal: String) throws {
        let bridge = try ToolBridge(invoker: Engine(), runID: UUID(), skillLibrary: SkillTestFixtures.library())
        bridge.requestInitialSkill(for: goal, focus: [.vector])
        #expect(bridge.skillState?.pendingID == "color-accessibility")
        let row = try #require(SkillCatalog.entries.first { $0.id == "color-accessibility" })
        #expect(row.inspectionTools.contains("page.legend.get"))
        #expect(row.inspectionTools.contains("layer.style.get"))
    }

    @Test(arguments: [
        "Set the lake fill to black.", "Hide 'Grayscale'.", "Which layers are visible?",
        "Choose colors for land cover, vacancy rates and changes from zero.", "Make the lakes stand out."
    ])
    func avoidsIncidentalColorMentions(goal: String) {
        #expect(SkillDiscovery.choose(goal, focus: [.vector]) != .playbook("color-accessibility"))
    }
}
