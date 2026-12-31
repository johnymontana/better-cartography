// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import Testing
@testable import CartoAgent

struct MapColorDiscoveryTests {
    @Test(arguments: [
        "Which colors should show deviations from the target for Districts?",
        "How should vacancy rates be shaded across both years?",
        "Which palette shows changes from zero?",
        "Choose colors for land cover, vacancy rates and changes from zero."
    ])
    func mapsMeaningRatherThanOneFill(goal: String) throws {
        #expect(SkillDiscovery.choose(goal, focus: [.vector]) == .playbook("map-color"))
        let library = try SkillTestFixtures.library()
        let bridge = try ToolBridge(invoker: Engine(), runID: UUID(), skillLibrary: library, scope: .interactivePreview)
        bridge.requestInitialSkill(for: goal, focus: [.vector])
        #expect(bridge.skillState?.pendingID == nil)
    }

    @Test func thematicPresetAndAQuotedNameStayOnTheirOriginalRoutes() {
        #expect(SkillDiscovery.choose("Which choropleth presets fit Districts?") == .playbook("style-labels"))
        #expect(SkillDiscovery.choose("Hide ‘Vacancy rate palette’") == .direct)
    }
}
