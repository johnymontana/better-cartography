// Better Cartography — proprietary, see app/LICENSE.
import CartoResources
import Foundation

extension ResourceProfile {
    /// The profile for this process: `-AgentResourceProfile <id>` (a built-in id, to
    /// probe the 16 GB policy on a bigger machine) or the one installed memory selects;
    /// a profile stored under the same id replaces the built-in values (#509's measured
    /// budgets). An unknown override id is ignored.
    public static func forProcess(physicalMemoryBytes: Int64 = Int64(clamping: ProcessInfo.processInfo.physicalMemory),
                                  override: String? = UserDefaults.standard.string(forKey: "AgentResourceProfile"),
                                  store: ResourceProfileStore? = nil) -> ResourceProfile {
        let selected = override.flatMap { id in builtIn.first { $0.id == id } } ?? select(physicalMemoryBytes: physicalMemoryBytes)
        if let stored = try? store?.load(), stored.id == selected.id { return stored }
        return selected
    }
}

/// The stored resource profile, `<Models>/resource-profile.json` beside the model
/// profile. App-wide state, written atomically like `ProfileStore`.
public struct ResourceProfileStore: Sendable {
    public let url: URL

    public init(url: URL) {
        self.url = url
    }

    /// `resource-profile.json` in the store's root, beside `profile.json`.
    public init(store: LocalModelStore) {
        self.init(url: store.rootDirectory.appending(path: "resource-profile.json"))
    }

    /// nil when none was stored.
    public func load() throws -> ResourceProfile? {
        guard FileManager.default.fileExists(atPath: url.path) else { return nil }
        return try ModelCatalog.decoder().decode(ResourceProfile.self, from: Data(contentsOf: url))
    }

    public func save(_ profile: ResourceProfile) throws {
        try FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
        try AtomicFile.write(ModelCatalog.encoder().encode(profile), to: url)
    }
}
