// Better Cartography — proprietary, see app/LICENSE.
import Foundation
#if CARTO_MAC_UI_SMOKE
import Synchronization
#else
import Security
#endif

/// A connection profile by name (#338): what the Keychain lists and the
/// engine's `catalog_connections` returns. Never a secret.
struct CatalogConnectionProfile: Codable, Equatable, Hashable, Sendable {
    var profileId: String
    var providerProfile: String
    var destinationHost: String?
}

/// `CatalogConnections` JSON (`{"profiles":[…]}`), as the engine sends it.
struct CatalogConnectionList: Codable, Equatable, Sendable {
    var profiles: [CatalogConnectionProfile]
}

/// Where provider keys are kept between launches. The Keychain in the app;
/// an in-memory store in tests, so tests never touch the user's Keychain.
protocol CatalogSecretStore: Sendable {
    func save(_ profile: CatalogConnectionProfile, secret: String) throws
    func secret(profileId: String) throws -> String?
    func remove(profileId: String) throws
    /// The stored profiles, attributes only: no secret is read.
    func profiles() throws -> [CatalogConnectionProfile]
}

#if CARTO_MAC_UI_SMOKE
/// The hosted smoke app automatically primes connections while browsing.
/// Give each store its own process-local contents and compile out Keychain access.
final class CatalogSmokeStore: CatalogSecretStore {
    private let items = Mutex<[String: (CatalogConnectionProfile, String)]>([:])

    func save(_ profile: CatalogConnectionProfile, secret: String) throws {
        items.withLock { $0[profile.profileId] = (profile, secret) }
    }

    func secret(profileId: String) throws -> String? {
        items.withLock { $0[profileId]?.1 }
    }

    func remove(profileId: String) throws {
        items.withLock { $0[profileId] = nil }
    }

    func profiles() throws -> [CatalogConnectionProfile] {
        items.withLock { $0.values.map(\.0).sorted { $0.profileId < $1.profileId } }
    }
}
#else
/// The Keychain as the store of record for provider keys (#338, CAT-05):
/// one generic password per profile, service `com.betterCartography.catalog`,
/// account the profile id, label the provider profile. The engine only ever
/// holds a key in process memory, filled from here.
struct CatalogKeychain: CatalogSecretStore {
    static let service = "com.betterCartography.catalog"
    private let namespace: String

    init(namespace: String = CatalogKeychain.service) {
        self.namespace = namespace
    }

    enum KeychainError: LocalizedError, Equatable {
        case status(OSStatus)
        case unreadable

        var errorDescription: String? {
            switch self {
            case .status(let status):
                let message = SecCopyErrorMessageString(status, nil) as String? ?? "error \(status)"
                return "The Keychain refused: \(message)"
            case .unreadable:
                return "The Keychain item could not be read."
            }
        }
    }

    private func base(profileId: String? = nil) -> [String: Any] {
        var query: [String: Any] = [kSecClass as String: kSecClassGenericPassword,
                                    kSecAttrService as String: namespace]
        if let profileId { query[kSecAttrAccount as String] = profileId }
        return query
    }

    func save(_ profile: CatalogConnectionProfile, secret: String) throws {
        let data = Data(secret.utf8)
        let attributes: [String: Any] = [kSecValueData as String: data,
                                         kSecAttrLabel as String: profile.providerProfile,
                                         kSecAttrComment as String: profile.destinationHost ?? ""]
        var add = base(profileId: profile.profileId)
        add.merge(attributes) { $1 }
        add[kSecAttrAccessible as String] = kSecAttrAccessibleWhenUnlockedThisDeviceOnly
        var status = SecItemAdd(add as CFDictionary, nil)
        if status == errSecDuplicateItem {
            status = SecItemUpdate(base(profileId: profile.profileId) as CFDictionary, attributes as CFDictionary)
        }
        guard status == errSecSuccess else { throw KeychainError.status(status) }
    }

    func secret(profileId: String) throws -> String? {
        var query = base(profileId: profileId)
        query[kSecReturnData as String] = true
        query[kSecMatchLimit as String] = kSecMatchLimitOne
        var item: CFTypeRef?
        let status = SecItemCopyMatching(query as CFDictionary, &item)
        if status == errSecItemNotFound { return nil }
        guard status == errSecSuccess else { throw KeychainError.status(status) }
        guard let data = item as? Data, let text = String(data: data, encoding: .utf8) else {
            throw KeychainError.unreadable
        }
        return text
    }

    func remove(profileId: String) throws {
        let status = SecItemDelete(base(profileId: profileId) as CFDictionary)
        guard status == errSecSuccess || status == errSecItemNotFound else { throw KeychainError.status(status) }
    }

    func profiles() throws -> [CatalogConnectionProfile] {
        var query = base()
        query[kSecReturnAttributes as String] = true
        query[kSecMatchLimit as String] = kSecMatchLimitAll
        var items: CFTypeRef?
        let status = SecItemCopyMatching(query as CFDictionary, &items)
        if status == errSecItemNotFound { return [] }
        guard status == errSecSuccess else { throw KeychainError.status(status) }
        let rows = items as? [[String: Any]] ?? []
        return rows.compactMap { row in
            guard let account = row[kSecAttrAccount as String] as? String else { return nil }
            let label = row[kSecAttrLabel as String] as? String ?? account
            let host = row[kSecAttrComment as String] as? String ?? ""
            return CatalogConnectionProfile(profileId: account, providerProfile: label,
                                            destinationHost: host.isEmpty ? nil : host)
        }
        .sorted { $0.profileId < $1.profileId }
    }
}
#endif
