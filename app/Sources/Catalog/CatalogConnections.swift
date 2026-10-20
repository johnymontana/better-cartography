// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import Observation

/// The engine calls a connection needs (#338). The engine keeps each key
/// in one process-wide in-memory store shared by every document; nothing
/// here reads a key back from it.
protocol CatalogConnectionEngine: Sendable {
    func setCatalogCredential(profileId: String, providerProfile: String, secret: String) throws
    func removeCatalogCredential(profileId: String) throws -> Bool
    func catalogConnections() throws -> String
}

extension Engine: CatalogConnectionEngine {}

/// The app's provider connections (#338, board 15): the Keychain is the
/// store of record, the engine's process-wide store what acquisitions read.
/// `primeOnce` loads the Keychain's profiles into the engine once per
/// process; `connect` and `disconnect` change both. `profiles` lists names
/// only, never a key, and no key is kept in this object.
@MainActor @Observable
final class CatalogConnections {
    static let shared = CatalogConnections(store: CatalogKeychain())

    private(set) var profiles: [CatalogConnectionProfile] = []
    /// Why the Keychain could not be read at launch; `nil` when it was.
    private(set) var primeError: String?
    @ObservationIgnored private let store: any CatalogSecretStore
    @ObservationIgnored private var primed: Task<Void, Never>?

    init(store: any CatalogSecretStore) { self.store = store }

    /// Load every Keychain profile into the engine, once per process (the
    /// engine's store is process-wide, so one engine is enough). Reading a
    /// key may show the Keychain's own prompt, so it runs off the main
    /// actor. Later calls wait for the first.
    func primeOnce(engine: any CatalogConnectionEngine) async {
        if let primed { return await primed.value }
        let store = store
        let task = Task { @MainActor [weak self] in
            let result = await Task.detached { () -> Result<[CatalogConnectionProfile], any Error> in
                Result {
                    var loaded: [CatalogConnectionProfile] = []
                    for profile in try store.profiles() {
                        guard let secret = try store.secret(profileId: profile.profileId) else { continue }
                        try engine.setCatalogCredential(profileId: profile.profileId,
                                                        providerProfile: profile.providerProfile, secret: secret)
                        loaded.append(profile)
                    }
                    return loaded
                }
            }.value
            guard let self else { return }
            switch result {
            case .success: self.primeError = nil
            case .failure(let error): self.primeError = CatalogText.message(error)
            }
            self.refresh(engine: engine)
        }
        primed = task
        await task.value
    }

    /// Save `secret` in the Keychain as profile `profileId` (default the
    /// provider profile's name), then hand it to the engine. The engine
    /// refuses an empty key or one with a line break; the Keychain item is
    /// removed again then, so the two never disagree.
    func connect(providerProfile: String, profileId: String? = nil, secret: String,
                 engine: any CatalogConnectionEngine) throws {
        let profile = CatalogConnectionProfile(profileId: profileId ?? providerProfile, providerProfile: providerProfile)
        try store.save(profile, secret: secret)
        do {
            try engine.setCatalogCredential(profileId: profile.profileId, providerProfile: providerProfile, secret: secret)
        } catch {
            try? store.remove(profileId: profile.profileId)
            throw error
        }
        refresh(engine: engine)
    }

    /// Forget `profileId` in the engine and delete its Keychain item.
    /// Layers already added stay as they are.
    func disconnect(profileId: String, engine: any CatalogConnectionEngine) throws {
        _ = try engine.removeCatalogCredential(profileId: profileId)
        try store.remove(profileId: profileId)
        refresh(engine: engine)
    }

    /// Whether a profile serves `providerProfile`.
    func isConnected(providerProfile: String) -> Bool {
        profiles.contains { $0.providerProfile == providerProfile }
    }

    private func refresh(engine: any CatalogConnectionEngine) {
        guard let text = try? engine.catalogConnections(),
              let list = try? CatalogJSON.decode(CatalogConnectionList.self, from: text) else { return }
        profiles = list.profiles
    }
}
