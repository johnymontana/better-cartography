// Better Cartography — proprietary, see app/LICENSE.
import CartoAgent
import Testing

struct AgentResourcesTests {
    @Test func modelManagementCallersShareTheSameActor() throws {
        let native = try AgentResources.modelManagement()
        let tools = try AgentResources.modelManagement()
        #expect(native === tools)
    }
}
