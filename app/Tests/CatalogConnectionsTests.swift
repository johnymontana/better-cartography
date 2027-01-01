// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import Testing

/// Provider connections (#338) against the real engine and an in-memory
/// secret store: the user's Keychain is never touched by a test.
@MainActor
struct CatalogConnectionsTests {
    /// Stands in for the Keychain.
    final class MemoryStore: CatalogSecretStore, @unchecked Sendable {
        private let lock = NSLock()
        private var items: [String: (CatalogConnectionProfile, String)] = [:]

        func save(_ profile: CatalogConnectionProfile, secret: String) throws {
            lock.withLock { items[profile.profileId] = (profile, secret) }
        }
        private var reads = 0
        var secretReads: Int { lock.withLock { reads } }
        func secret(profileId: String) throws -> String? {
            lock.withLock { reads += 1; return items[profileId]?.1 }
        }
        func remove(profileId: String) throws { _ = lock.withLock { items.removeValue(forKey: profileId) } }
        func profiles() throws -> [CatalogConnectionProfile] {
            lock.withLock { items.values.map(\.0).sorted { $0.profileId < $1.profileId } }
        }
    }

    @Test func firmsCredentialsRequireTheExactHostBeforeStorage() throws {
        let engine = Engine()
        let store = MemoryStore()
        let accounts = CatalogConnections(store: store)
        let key = String(repeating: "a1", count: 16)
        #expect(CatalogFirmsReport.validKey(key))
        #expect(!CatalogFirmsReport.validKey(key.uppercased()))
        #expect(!CatalogFirmsReport.validKey(key + "/"))
        let host = CatalogFirmsReport.host
        let invalid: [String?] = [nil, host + ".invalid", host + ":443", host + "/api/area/"]
        for target in invalid {
            #expect(throws: (any Error).self) {
                try accounts.connect(providerProfile: "firms", destinationHost: target, secret: key, engine: engine)
            }
        }
        #expect(try store.profiles().isEmpty)
        #expect(store.secretReads == 0)
        for provider in ["firms", "landsat-aws", "naip-aws", "census-acs", "opentopography"] {
            let profile = CatalogConnectionProfile(profileId: "test", providerProfile: provider, destinationHost: host)
            #expect(!CatalogConnectionsSheet.canTestAccess(profile))
        }
        let fixture = CatalogConnectionProfile(profileId: "fixture", providerProfile: "fixture", destinationHost: "127.0.0.1:9")
        #expect(CatalogConnectionsSheet.canTestAccess(fixture))
    }

    @Test func openTopographyChecksOnlyProfileMetadata() async throws {
        let engine = Engine()
        let store = MemoryStore()
        let provider = CatalogOpenTopographyReview.provider
        let expired = CatalogConnectionProfile(profileId: "swift-expired-356", providerProfile: provider)
        try store.save(expired, secret: "expired-private-test-key")
        let accounts = CatalogConnections(store: store)
        await accounts.primeOnce(engine: engine)
        #expect(accounts.isConnected(providerProfile: provider))
        #expect(!(try engine.catalogConnections()).contains(expired.profileId))
        #expect(throws: (any Error).self) { try accounts.test(expired, engine: engine) }
        #expect(throws: (any Error).self) {
            try accounts.connect(providerProfile: provider, secret: "ineligible", engine: engine)
        }
        #expect(store.secretReads == 0)
        try accounts.disconnect(profileId: expired.profileId, engine: engine)
        #expect(!accounts.isConnected(providerProfile: provider))
    }

    @Test func connectPrimesEngineAndListsNamesOnly() async throws {
        let secret = "swift-key-338-a41f"
        let profile = "swift-test-338"
        let engine = Engine()
        let store = MemoryStore()
        try store.save(CatalogConnectionProfile(profileId: profile, providerProfile: profile), secret: secret)
        let connections = CatalogConnections(store: store)
        await connections.primeOnce(engine: engine)
        #expect(connections.primeError == nil)
        #expect(connections.isConnected(providerProfile: profile))
        let listed = try engine.catalogConnections()
        #expect(listed.contains(profile) && !listed.contains(secret))

        // A key with a line break is refused by the engine and not kept.
        #expect(throws: (any Error).self) {
            try connections.connect(providerProfile: "swift-bad-338", secret: "a\nb", engine: engine)
        }
        #expect(try store.secret(profileId: "swift-bad-338") == nil)

        try connections.disconnect(profileId: profile, engine: engine)
        #expect(!connections.isConnected(providerProfile: profile))
        #expect(try store.secret(profileId: profile) == nil)
        #expect(!(try engine.catalogConnections()).contains(profile))
    }

    /// The keyed fixture: blocked until connected, then the plan names the
    /// profile with the key hidden (nothing is sent while planning).
    @Test func keyedPlanNamesTheProfileOnceConnected() throws {
        let engine = Engine()
        try engine.setCatalogFixtureBaseUrl(url: "http://127.0.0.1:9")
        let request = try CatalogJSON.encodeText(CatalogPlanRequest(datasetId: "fixture.places_keyed", area: .mapExtent))
        _ = try? engine.removeCatalogCredential(profileId: "fixture")
        let blocked = try CatalogJSON.decode(CatalogAcquisitionPlan.self, from: try engine.catalogPlan(requestJson: request))
        #expect(blocked.blockers.contains(.credentialMissing(providerProfile: "fixture")))
        #expect(CatalogText.credential(blocked.credential) == "Requires a fixture connection profile · not connected")

        let connections = CatalogConnections(store: MemoryStore())
        try connections.connect(providerProfile: "fixture", secret: "fixture-key", engine: engine)
        defer { _ = try? engine.removeCatalogCredential(profileId: "fixture") }
        let text = try engine.catalogPlan(requestJson: request)
        #expect(!text.contains("fixture-key"))
        let plan = try CatalogJSON.decode(CatalogAcquisitionPlan.self, from: text)
        #expect(plan.credential == .profile(profileId: "fixture"))
        #expect(plan.rights?.printing == .allowed)
        #expect(plan.connectionScope?.cost == "no_charge")
        #expect(plan.connectionScope?.destinationHost == "127.0.0.1:9")
        let transfer = try #require(plan.transfer)
        #expect(transfer.checkpointBudget == nil)
        #expect(CatalogText.credential(plan.credential) == "Profile “fixture” · key hidden")
        #expect(!plan.blockers.contains(.credentialMissing(providerProfile: "fixture")))
    }

    @Test func rotationKeepsTheAccountAndFailedReplacementPreservesTheOldKey() throws {
        let engine = Engine()
        let store = MemoryStore()
        let connections = CatalogConnections(store: store)
        let profile = "rotation-1144"
        let host = "127.0.0.1:8765"
        let revision = engine.revision()
        try connections.connect(providerProfile: "fixture-stac", profileId: profile, destinationHost: host,
                                secret: "first-key", engine: engine)
        defer { _ = try? engine.removeCatalogCredential(profileId: profile) }
        let account = try #require(connections.profiles.first { $0.profileId == profile })
        #expect(account.destinationHost == host)
        try connections.test(account, engine: engine)
        #expect(throws: (any Error).self) {
            try connections.connect(providerProfile: "fixture-stac", profileId: profile, destinationHost: host,
                                    secret: "invalid\nkey", engine: engine)
        }
        #expect(try store.secret(profileId: profile) == "first-key")
        #expect(throws: (any Error).self) {
            try connections.connect(providerProfile: "fixture-stac", profileId: profile, destinationHost: "127.0.0.1:9",
                                    secret: "second-key", engine: engine)
        }
        try connections.connect(providerProfile: "fixture-stac", profileId: profile, destinationHost: host,
                                secret: "second-key", engine: engine)
        #expect(try store.secret(profileId: profile) == "second-key")
        #expect(!(try engine.catalogConnections()).contains("second-key"))
        try connections.disconnect(profileId: profile, engine: engine)
        #expect(throws: (any Error).self) { try connections.test(account, engine: engine) }
        #expect(engine.revision() == revision)
    }

    @Test func sheetTextsFollowTheBoard() {
        #expect(CatalogConnectSheet.savedAs("opentopography") == "Profile “opentopography” in your Keychain")
        #expect(CatalogConnectSheet.sentTo("portal.opentopography.org") == "portal.opentopography.org only")
        #expect(CatalogConnectSheet.note.contains("never shown in the acquisition plan"))
    }
}
