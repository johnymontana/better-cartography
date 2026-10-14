// Better Cartography — proprietary, see app/LICENSE.
import Foundation

/// What the user chose at the app's first-run model question (#503): Apple's on-device
/// model, a local profile from the catalog, or no model. App-wide, never a document edit.
/// The app works without any model; the choice only decides what the model manager
/// offers next time and is recorded so the question is asked once.
public struct ModelSetupChoice: Codable, Sendable, Equatable {
    public enum Kind: Codable, Sendable, Equatable {
        case system
        case profile(id: String)
        case none
    }

    public var kind: Kind
    public var decidedAt: Date
    /// `CFBundleShortVersionString (CFBundleVersion)` of the app that recorded it.
    public var appBuild: String

    public init(kind: Kind, decidedAt: Date = InstallRecord.now(), appBuild: String) {
        self.kind = kind
        self.decidedAt = decidedAt
        self.appBuild = appBuild
    }

    enum CodingKeys: String, CodingKey {
        case kind, profileId, decidedAt, appBuild
    }

    /// `{"kind": "system" | "profile" | "none", "profile_id"?: "<id>", "decided_at", "app_build"}`.
    public init(from decoder: any Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        switch try container.decode(String.self, forKey: .kind) {
        case "system": kind = .system
        case "none": kind = .none
        case "profile": kind = .profile(id: try container.decode(String.self, forKey: .profileId))
        case let other:
            throw DecodingError.dataCorruptedError(forKey: .kind, in: container, debugDescription: "unknown setup choice \(other)")
        }
        decidedAt = try container.decode(Date.self, forKey: .decidedAt)
        appBuild = try container.decode(String.self, forKey: .appBuild)
    }

    public func encode(to encoder: any Encoder) throws {
        var container = encoder.container(keyedBy: CodingKeys.self)
        switch kind {
        case .system: try container.encode("system", forKey: .kind)
        case .none: try container.encode("none", forKey: .kind)
        case .profile(let id):
            try container.encode("profile", forKey: .kind)
            try container.encode(id, forKey: .profileId)
        }
        try container.encode(decidedAt, forKey: .decidedAt)
        try container.encode(appBuild, forKey: .appBuild)
    }
}

/// `<Models>/setup.json`, written atomically. First run is `load() == nil`.
public struct ModelSetupStore: Sendable {
    public let url: URL

    public init(url: URL) {
        self.url = url
    }

    /// nil when the first-run question was never answered. Throws when the file exists
    /// and does not decode; the app then asks the question again (visibly) rather than
    /// treating the damaged record as an answer.
    public func load() throws -> ModelSetupChoice? {
        guard FileManager.default.fileExists(atPath: url.path) else { return nil }
        return try LocalModelStore.recordDecoder.decode(ModelSetupChoice.self, from: Data(contentsOf: url))
    }

    public func save(_ choice: ModelSetupChoice) throws {
        try FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
        try AtomicFile.write(LocalModelStore.recordEncoder.encode(choice), to: url)
    }
}

extension LocalModelStore {
    /// `<Models>/setup.json`: the first-run model choice.
    public var setupURL: URL {
        rootDirectory.appending(path: "setup.json")
    }
}
