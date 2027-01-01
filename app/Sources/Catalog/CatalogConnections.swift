// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import Observation

/// The engine calls a connection needs (#338). The engine keeps each key
/// in one process-wide in-memory store shared by every document; nothing
/// here reads a key back from it.
protocol CatalogConnectionEngine: Sendable {
    func setScopedCatalogCredential(profileId: String, providerProfile: String, secret: String,
                                    destinationHost: String?) throws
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
    #if CARTO_MAC_UI_SMOKE
    static let shared = CatalogConnections(store: CatalogSmokeStore())
    #else
    static let shared = CatalogConnections(store: CatalogKeychain())
    #endif

    private(set) var profiles: [CatalogConnectionProfile] = []
    /// Why the Keychain could not be read at launch; `nil` when it was.
    private(set) var primeError: String?
    @ObservationIgnored private let store: any CatalogSecretStore
    @ObservationIgnored private var primed: Task<Void, Never>?

    init(store: any CatalogSecretStore) { self.store = store }

    /// Load enabled providers' profiles into the engine, once per process (the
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
                        // Metadata suffices to explain why even an existing
                        // personal account cannot authorize this service.
                        if profile.providerProfile == CatalogOpenTopographyReview.provider {
                            loaded.append(profile)
                            continue
                        }
                        guard let secret = try store.secret(profileId: profile.profileId) else { continue }
                        try engine.setScopedCatalogCredential(profileId: profile.profileId,
                                                              providerProfile: profile.providerProfile,
                                                              secret: secret, destinationHost: profile.destinationHost)
                        loaded.append(profile)
                    }
                    return loaded
                }
            }.value
            guard let self else { return }
            switch result {
            case .success(let loaded):
                self.profiles = loaded
                self.primeError = nil
            case .failure:
                self.primeError = "Some connections could not be read. Unlock your Keychain or replace the affected key."
                self.refresh(engine: engine)
            }
        }
        primed = task
        await task.value
    }

    enum RepairError: LocalizedError {
        case unavailable, differentAccount, disabled
        var errorDescription: String? {
            switch self {
            case .disabled: "OpenTopography commercial access is disabled."
            case .unavailable: "Could not verify this profile. Check Keychain access or replace its key."
            case .differentAccount: "This account belongs to a different provider or destination. Revoke it before connecting a different one."
            }
        }
    }

    /// Preserve the old credential if the replacement fails validation.
    func connect(providerProfile: String, profileId: String? = nil, destinationHost: String? = nil,
                 secret: String, engine: any CatalogConnectionEngine) throws {
        guard providerProfile != CatalogOpenTopographyReview.provider else { throw RepairError.disabled }
        if providerProfile == CatalogFirmsReport.provider {
            guard destinationHost == CatalogFirmsReport.host, CatalogFirmsReport.validKey(secret) else {
                throw RepairError.unavailable
            }
        }
        let profile = CatalogConnectionProfile(profileId: profileId ?? providerProfile,
                                               providerProfile: providerProfile, destinationHost: destinationHost)
        let previous = try store.profiles().first { $0.profileId == profile.profileId }
        if let previous, previous.providerProfile != providerProfile ||
            (previous.destinationHost != nil && previous.destinationHost != destinationHost) {
            throw RepairError.differentAccount
        }
        let priorSecret = try store.secret(profileId: profile.profileId)
        try store.save(profile, secret: secret)
        do {
            try engine.setScopedCatalogCredential(profileId: profile.profileId, providerProfile: providerProfile,
                                                  secret: secret, destinationHost: destinationHost)
        } catch {
            if let previous, let priorSecret {
                try store.save(previous, secret: priorSecret)
            } else {
                try store.remove(profileId: profile.profileId)
            }
            throw RepairError.unavailable
        }
        refresh(engine: engine)
    }

    /// Test access to the local key and validate its scoped installation.
    /// Provider sign-in is checked by the next Add, never during planning.
    func test(_ profile: CatalogConnectionProfile, engine: any CatalogConnectionEngine) throws {
        guard profile.providerProfile != CatalogOpenTopographyReview.provider else { throw RepairError.disabled }
        guard try store.profiles().contains(profile),
              let key = try store.secret(profileId: profile.profileId) else { throw RepairError.unavailable }
        try engine.setScopedCatalogCredential(profileId: profile.profileId, providerProfile: profile.providerProfile,
                                              secret: key, destinationHost: profile.destinationHost)
    }

    /// Delete the durable item first. A locked Keychain must not leave an
    /// apparently revoked account that silently returns on the next launch.
    func disconnect(profileId: String, engine: any CatalogConnectionEngine) throws {
        try store.remove(profileId: profileId)
        _ = try engine.removeCatalogCredential(profileId: profileId)
        refresh(engine: engine)
    }

    /// Whether a profile serves `providerProfile`.
    func isConnected(providerProfile: String) -> Bool {
        profiles.contains { $0.providerProfile == providerProfile }
    }

    private func refresh(engine: any CatalogConnectionEngine) {
        guard let text = try? engine.catalogConnections(),
              let list = try? CatalogJSON.decode(CatalogConnectionList.self, from: text) else { return }
        let saved = (try? store.profiles()) ?? []
        let enabled = list.profiles.filter { $0.providerProfile != CatalogOpenTopographyReview.provider }
        profiles = enabled.map { item in
            saved.first { $0.profileId == item.profileId && $0.providerProfile == item.providerProfile } ?? item
        } + saved.filter { $0.providerProfile == CatalogOpenTopographyReview.provider }
    }
}
