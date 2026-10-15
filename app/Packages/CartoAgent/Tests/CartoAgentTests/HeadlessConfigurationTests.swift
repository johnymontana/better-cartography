// Better Cartography — proprietary, see app/LICENSE.
import Foundation
import Testing
@testable import CartoAgent

@Suite struct HeadlessConfigurationTests {
    @Test func explicitMockIsNeverReportedAsLocalInference() throws {
        let config = try HeadlessConfiguration.decode(Data(#"{"schema_version":1,"provider":"mock","script":[[{"tool":"get_layers","arguments":{}},{"text":"A test answer"}]]}"#.utf8))
        #expect(config.providerKind == "mock")
        guard case .mock(let turns) = config.provider else { Issue.record("wrong provider"); return }
        #expect(turns.count == 1)
        #expect(turns[0].steps.count == 2)
        #expect(config.capabilityScope == .interactivePreview)
    }
    @Test func onlyTrustedBootstrapSelectsFullScope() throws {
        let config = try HeadlessConfiguration.decode(Data(#"{"schema_version":1,"provider":"mock","capability_scope":"full","script":[]}"#.utf8))
        #expect(config.capabilityScope == .full)
        for field in [#""all""#, "null", "{}"] {
            #expect(throws: HeadlessConfigurationError.invalid) {
                try HeadlessConfiguration.decode(Data("{\"schema_version\":1,\"provider\":\"mock\",\"capability_scope\":\(field),\"script\":[]}".utf8))
            }
        }
    }
    @Test func ipcCannotSupplyExecutableOrMixedProviderAuthority() {
        for text in [
            #"{"schema_version":1,"provider":"mock","script":[],"executable":"/bin/sh"}"#,
            #"{"schema_version":1,"provider":"mock","script":[],"profile_id":"qwen3-4b-pair"}"#,
            #"{"schema_version":1,"provider":"local","profile_id":"qwen3-4b-pair","script":[]}"#,
            #"{"schema_version":1,"provider":"local","profile_id":"qwen3-4b-pair","models_directory":"relative"}"#,
            #"{"schema_version":1,"provider":"mock","script":[[{"delay_ms":120001}]]}"#
        ] { #expect(throws: HeadlessConfigurationError.invalid) { try HeadlessConfiguration.decode(Data(text.utf8)) } }
    }
    @Test func scriptAndInputHaveHardBounds() {
        let tooMany = JSONValue.object(["schema_version":.integer(1), "provider":.string("mock"), "script":.array(Array(repeating: .array([]), count: 129))])
        #expect(throws: HeadlessConfigurationError.invalid) { try HeadlessConfiguration.decode(Data(tooMany.jsonText.utf8)) }
        #expect(throws: HeadlessConfigurationError.invalid) { try HeadlessConfiguration.decode(Data(repeating: 32, count: HeadlessRequest.maxLineBytes + 1)) }
    }
    @Test func forcingSmallResourcePolicyDoesNotClaimSmallHardware() throws {
        let config = try HeadlessConfiguration.decode(Data(#"{"schema_version":1,"provider":"mock","script":[],"resource_profile":"memory-16gb"}"#.utf8), physicalMemoryBytes: 64 << 30)
        #expect(config.resourceProfile.id == "memory-16gb")
        #expect(config.providerKind == "mock")
    }

    @Test func actualShippedProfileCannotUseMissingOrUnverifiedModels() async throws {
        let directory = try TemporaryDirectory()
        let config = try HeadlessConfiguration.decode(Data(JSONValue.object([
            "schema_version":.integer(1), "provider":.string("local"), "profile_id":.string(ModelProfile.defaultID),
            "models_directory":.string(directory.url.path)
        ]).jsonText.utf8))
        let coordinator = ResourceCoordinator(profile: .higher, pressure: FakeMemoryPressureSource())
        do {
            _ = try await config.prepare(on: coordinator, catalog: ModelCatalog.shipped())
            Issue.record("missing weights cannot become local inference")
        } catch { #expect(error as? HeadlessConfigurationError == .modelNotVerified) }
        #expect((try FileManager.default.contentsOfDirectory(atPath: directory.url.path)).isEmpty)
    }

    @Test func arbitraryProfileCannotCreateAnUnpinnedModel() async throws {
        let config = try HeadlessConfiguration.decode(Data(#"{"schema_version":1,"provider":"local","profile_id":"unknown-profile"}"#.utf8))
        let coordinator = ResourceCoordinator(profile: .higher, pressure: FakeMemoryPressureSource())
        do {
            _ = try await config.prepare(on: coordinator, catalog: ModelCatalog.shipped())
            Issue.record("unknown profile must be refused")
        } catch { #expect(error as? HeadlessConfigurationError == .unknownProfile) }
    }
}
