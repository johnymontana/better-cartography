// Better Cartography — proprietary, see app/LICENSE.
import Foundation
import CryptoKit

/// Explicit host configuration, read before IPC or model execution. The model
/// cannot change providers, executable locations, or the local model directory.
public struct HeadlessConfiguration: Sendable {
    public enum Provider: Sendable {
        case local(profileID: String, modelsDirectory: URL)
        case mock([FakeTurn])
    }
    public let provider: Provider
    public let resourceProfile: ResourceProfile
    public let capabilityScope: AgentCapabilityScope
    public let configurationSHA256: String
    public let mockSkillLibraryDirectory: URL?
    /// Host-only evaluation control. Does not change the capability scope.
    let skillGuidance: Bool

    public static func decode(_ data: Data, physicalMemoryBytes: Int64 = Int64(clamping: ProcessInfo.processInfo.physicalMemory), configurationDirectory: URL? = nil) throws -> Self {
        guard data.count <= HeadlessRequest.maxLineBytes,
              let text = String(data: data, encoding: .utf8),
              let object = try JSONValue.parse(text).objectValue else { throw HeadlessConfigurationError.invalid }
        guard object["schema_version"] == .integer(1),
              Set(object.keys).isSubset(of: ["schema_version", "provider", "profile_id", "models_directory", "resource_profile", "capability_scope", "script", "mock_skill_library_directory", "skill_guidance"]) else {
            throw HeadlessConfigurationError.invalid
        }
        guard case .bool(let guidance) = object["skill_guidance"] ?? .bool(true),
              guidance || object["mock_skill_library_directory"] == nil else {
            throw HeadlessConfigurationError.invalid
        }
        // Presence (including null) is forbidden for every actual/unknown provider,
        // before any fixture stat, canonicalization or library/provider preparation.
        if object["mock_skill_library_directory"] != nil && object["provider"] != .string("mock") {
            throw HeadlessConfigurationError.invalid
        }
        let mockDirectory = try resolveMockSkillDirectory(object["mock_skill_library_directory"], base: configurationDirectory)
        let scope: AgentCapabilityScope
        switch object["capability_scope"]?.stringValue {
        case nil where object["capability_scope"] == nil: scope = .interactivePreview
        case "interactive-preview": scope = .interactivePreview
        case "full": scope = .full
        default: throw HeadlessConfigurationError.invalid
        }
        let resources: ResourceProfile
        if let requested = object["resource_profile"] {
            guard let id = requested.stringValue,
                  let profile = ResourceProfile.builtIn.first(where: { $0.id == id }) else { throw HeadlessConfigurationError.invalid }
            resources = profile
        } else { resources = .select(physicalMemoryBytes: physicalMemoryBytes) }
        let provider: Provider
        switch object["provider"]?.stringValue {
        case "local":
            guard object["script"] == nil, let id = object["profile_id"]?.stringValue,
                  !id.isEmpty, id.utf8.count <= 128 else { throw HeadlessConfigurationError.invalid }
            let directory: URL
            if let path = object["models_directory"] {
                guard let value = path.stringValue, value.hasPrefix("/"), value.utf8.count <= 4_096,
                      !value.utf8.contains(0) else { throw HeadlessConfigurationError.invalid }
                directory = URL(fileURLWithPath: value, isDirectory: true)
            } else { directory = LocalModelStore.defaultRoot }
            provider = .local(profileID: id, modelsDirectory: directory)
        case "mock":
            guard object["profile_id"] == nil, object["models_directory"] == nil,
                  let turns = object["script"]?.arrayValue, turns.count <= 128 else { throw HeadlessConfigurationError.invalid }
            var count = 0
            provider = .mock(try turns.map { turn in
                guard let steps = turn.arrayValue else { throw HeadlessConfigurationError.invalid }
                return FakeTurn(steps: try steps.map { step in
                    count += 1
                    guard count <= 1_024, let fields = step.objectValue else { throw HeadlessConfigurationError.invalid }
                    if Set(fields.keys) == ["text"], let value = fields["text"]?.stringValue {
                        return .text(value)
                    }
                    if Set(fields.keys) == ["tool", "arguments"] || Set(fields.keys) == ["tool", "arguments", "call_id"] {
                        guard let tool = fields["tool"]?.stringValue, !tool.isEmpty, tool.utf8.count <= 128,
                              let arguments = fields["arguments"], arguments.objectValue != nil else { throw HeadlessConfigurationError.invalid }
                        if let raw = fields["call_id"] {
                            guard let id = raw.stringValue, !id.isEmpty, id.utf8.count <= 128, !id.utf8.contains(0) else { throw HeadlessConfigurationError.invalid }
                            return .toolCallWithID(name: tool, argumentsJSON: arguments.jsonText, callID: id)
                        }
                        return .toolCall(name: tool, argumentsJSON: arguments.jsonText)
                    }
                    if Set(fields.keys) == ["delay_ms"], case .integer(let milliseconds) = fields["delay_ms"],
                       milliseconds >= 0, milliseconds <= 120_000 {
                        return .delay(.milliseconds(milliseconds))
                    }
                    throw HeadlessConfigurationError.invalid
                })
            })
        default: throw HeadlessConfigurationError.invalid
        }
        return Self(provider: provider, resourceProfile: resources, capabilityScope: scope,
            configurationSHA256: SHA256.hash(data: data).map { String(format: "%02x", $0) }.joined(),
            mockSkillLibraryDirectory: mockDirectory, skillGuidance: guidance)
    }

    private static func resolveMockSkillDirectory(_ raw: JSONValue?, base: URL?) throws -> URL? {
        guard let raw, raw != .null else { return nil }
        guard let path = raw.stringValue, !path.isEmpty, path.utf8.count <= 4096,
              !path.hasPrefix("/"), !path.contains("\\"), !path.utf8.contains(0),
              path.split(separator: "/", omittingEmptySubsequences: false).allSatisfy({ !$0.isEmpty && $0 != "." && $0 != ".." }),
              let base else { throw HeadlessConfigurationError.invalid }
        let parent = base.resolvingSymlinksInPath().standardizedFileURL
        let directory = parent.appending(path: path).resolvingSymlinksInPath().standardizedFileURL
        guard directory.path.hasPrefix(parent.path.hasSuffix("/") ? parent.path : parent.path + "/"),
              directory != parent,
              (try directory.resourceValues(forKeys: [.isDirectoryKey])).isDirectory == true else {
            throw HeadlessConfigurationError.invalid
        }
        return directory
    }

    public var providerKind: String {
        switch provider { case .local: "local"; case .mock: "mock" }
    }

    /// Register the same production providers the native app uses. Local MLX
    /// snapshots must have the shipped catalog's verified install record. This
    /// path never creates an installer, downloads weights, or changes selection.
    public func prepare(on coordinator: ResourceCoordinator, catalog: ModelCatalog, mockToolArguments: FakeToolArgumentsResolver? = nil) async throws -> ModelProfile {
        switch provider {
        case .mock(let script):
            let reference = ModelReference(kind: .mlx, repo: "headless/mock")
            let identity = ModelIdentity(reference: reference, runtime: "explicit-headless-mock")
            let provider = FakeModelProvider(model: FakeLanguageModel(script: script, capabilities: [.toolCalling, .guidedGeneration], resolveToolArguments: mockToolArguments), identity: identity)
            await coordinator.register(provider, role: .text)
            return ModelProfile(id: "headless-mock", name: "Explicit test script", text: reference, vision: nil)
        case .local(let id, let directory):
            guard catalog.validate().isEmpty, let profile = catalog.profile(id: id) else {
                throw HeadlessConfigurationError.unknownProfile
            }
            let store = LocalModelStore(rootDirectory: directory)
            // Validate the entire pairing before registering either role.
            for (_, reference) in profile.references where reference.kind == .mlx {
                guard let entry = catalog.entry(repo: reference.repo), entry.reference == reference,
                      case .verified = store.installState(for: entry) else {
                    throw HeadlessConfigurationError.modelNotVerified
                }
                _ = try store.installedSnapshot(for: reference)
            }
            for (role, reference) in profile.references {
                if reference.kind == .system { await coordinator.register(SystemModelProvider(), role: role) }
                else { await coordinator.register(MLXModelProvider(reference: reference, role: role, store: store), role: role) }
            }
            return profile
        }
    }
}

public enum HeadlessConfigurationError: Error, Sendable, Equatable {
    case invalid, unknownProfile, modelNotVerified
}
