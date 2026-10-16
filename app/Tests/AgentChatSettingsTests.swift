// Better Cartography — proprietary, see app/LICENSE.
import CartoAgent
import Foundation
import Testing

@MainActor @Suite
struct AgentChatSettingsTests {
    @Test func betaDefaultAndPersistedPreviewAreHostChoices() throws {
        let name = "ChatSettings-\(UUID())"
        let defaults = try #require(UserDefaults(suiteName: name))
        defer { defaults.removePersistentDomain(forName: name) }
        let settings = AgentChatSettings(defaults: defaults)
        #expect(settings.capabilityScope == .full)
        settings.mode = .interactivePreview
        #expect(AgentChatSettings(defaults: defaults).capabilityScope == .interactivePreview)
        settings.mode = .full
        #expect(AgentChatSettings(defaults: defaults).capabilityScope == .full)
        defaults.set("a-model-supplied-scope-is-not-a-mode", forKey: AgentChatSettings.modeDefaultsKey)
        #expect(AgentChatSettings(defaults: defaults).capabilityScope == .full)
    }
}
