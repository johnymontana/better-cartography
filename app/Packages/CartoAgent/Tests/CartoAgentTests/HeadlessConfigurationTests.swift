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
    @Test func guidanceComparisonCannotChangeScopeOrInjectPlaybooks() throws {
        let baseline = try HeadlessConfiguration.decode(Data(#"{"schema_version":1,"provider":"local","profile_id":"unused"}"#.utf8))
        let control = try HeadlessConfiguration.decode(Data(#"{"schema_version":1,"provider":"local","profile_id":"unused","skill_guidance":false}"#.utf8))
        #expect(baseline.skillGuidance && !control.skillGuidance)
        #expect(baseline.capabilityScope == control.capabilityScope)
        #expect(baseline.configurationSHA256 != control.configurationSHA256)
        for field in ["null", "0", #""false""#, #"false,"mock_skill_library_directory":null"#] {
            #expect(throws: HeadlessConfigurationError.invalid) {
                try HeadlessConfiguration.decode(Data("{\"schema_version\":1,\"provider\":\"mock\",\"script\":[],\"skill_guidance\":\(field)}".utf8))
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
    @Test func mockFixtureDirectoryStaysInsideExplicitConfigurationParent() throws {
        let root = try TemporaryDirectory(); let outside = try TemporaryDirectory()
        let child = root.url.appending(path: "fixtures/skills")
        try FileManager.default.createDirectory(at: child, withIntermediateDirectories: true)
        func data(_ path: JSONValue) -> Data { Data(JSONValue.object(["schema_version":.integer(1), "provider":.string("mock"),
            "script":.array([]), "mock_skill_library_directory":path]).jsonText.utf8) }
        let decoded = try HeadlessConfiguration.decode(data(.string("fixtures/skills")), configurationDirectory: root.url)
        #expect(decoded.mockSkillLibraryDirectory == child.resolvingSymlinksInPath().standardizedFileURL)
        #expect(try HeadlessConfiguration.decode(data(.null)).mockSkillLibraryDirectory == nil)
        for path in ["", "/tmp", "../outside", "fixtures/../skills", "fixtures//skills", "fixtures/./skills", "fixtures\\skills", "missing"] {
            #expect(throws: (any Error).self) { try HeadlessConfiguration.decode(data(.string(path)), configurationDirectory: root.url) }
        }
        try FileManager.default.createSymbolicLink(at: root.url.appending(path: "escape"), withDestinationURL: outside.url)
        #expect(throws: (any Error).self) { try HeadlessConfiguration.decode(data(.string("escape")), configurationDirectory: root.url) }
        #expect(throws: HeadlessConfigurationError.invalid) { try HeadlessConfiguration.decode(data(.string("fixtures/skills"))) }
    }

    @Test func actualOrUnknownProviderRejectsFixturePresenceIncludingNullBeforeFixtureIO() {
        for provider in ["local", "unknown"] {
            for value in [JSONValue.null, .string("nonexistent/never-read")] {
                let data = Data(JSONValue.object(["schema_version":.integer(1), "provider":.string(provider),
                    "profile_id":.string("qwen3-4b-pair"), "mock_skill_library_directory":value]).jsonText.utf8)
                #expect(throws: HeadlessConfigurationError.invalid) { try HeadlessConfiguration.decode(data) }
            }
        }
    }

    @Test func onlyBoundedLiteralSDKCallIDsAreAccepted() throws {
        func config(_ id: JSONValue) -> Data { Data(JSONValue.object(["schema_version":.integer(1), "provider":.string("mock"),
            "script":.array([.array([.object(["tool":.string("layer_tree_list"), "arguments":.object([:]), "call_id":id])])])]).jsonText.utf8) }
        let decoded = try HeadlessConfiguration.decode(config(.string("same-sdk-id")))
        guard case .mock(let turns) = decoded.provider,
              case .toolCallWithID(_, _, let id) = turns[0].steps[0] else { Issue.record("literal identity lost"); return }
        #expect(id == "same-sdk-id")
        for value in [JSONValue.null, .integer(1), .string(""), .string(String(repeating:"x",count:129)), .string("a\0b")] {
            #expect(throws: HeadlessConfigurationError.invalid) { try HeadlessConfiguration.decode(config(value)) }
        }
    }

    @Test func configuredAndProgrammaticLibrariesCannotSilentlyChooseAuthority() async throws {
        let directory = try TemporaryDirectory(); let child = directory.url.appending(path:"skills")
        try FileManager.default.createDirectory(at:child, withIntermediateDirectories:false)
        let data = Data(#"{"schema_version":1,"provider":"mock","script":[],"mock_skill_library_directory":"skills"}"#.utf8)
        let config = try HeadlessConfiguration.decode(data, configurationDirectory:directory.url)
        let coordinator = ResourceCoordinator(profile:.higher, pressure:FakeMemoryPressureSource())
        let runtime = HeadlessRuntime(configuration:config, output:HeadlessOutput(file:.standardOutput),
            catalog:try ModelCatalog.shipped(), coordinator:coordinator, skillLibrary:try SkillTestFixtures.library())
        let (input, sender) = AsyncThrowingStream<HeadlessRequest, any Error>.makeStream()
        sender.yield(.start(taskID:"ambiguous-library", package:"/must-not-open.bcarto", outputDirectory:"/must-not-write",
            limits:.object(["wall_seconds":.integer(10),"tool_calls":.integer(10)])))
        sender.finish()
        await #expect(throws:HeadlessConfigurationError.invalid) { try await runtime.run(input:input) }
    }

}
