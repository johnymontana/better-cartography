// Better Cartography — proprietary, see app/LICENSE.
#if DEBUG
import Foundation
import Testing
@testable import CartoAgent

struct DebugResourceProfileFixtureTests {
    private func file() -> URL { FileManager.default.temporaryDirectory.appending(path: UUID().uuidString + ".json") }

    @Test func launchAndBundleInputsUseTheSameStoredProfileDecoder() throws {
        let url = file()
        defer { try? FileManager.default.removeItem(at: url) }
        var profile = ResourceProfile.higher
        profile.weightsBudgetBytes = 0; profile.kvCacheBudgetBytes = 0; profile.declaredBudgetBytes = (128 << 20) - 1
        try ResourceProfileStore(url: url).save(profile)
        #expect(try DebugResourceProfileFixture.load(arguments: [], bundleValue: url.path) == profile)
        #expect(try DebugResourceProfileFixture.load(arguments: ["App", "-AgentResourceProfileFixture", url.path],
                                                    bundleValue: "/missing/ignored.json") == profile)
        #expect(try DebugResourceProfileFixture.load(arguments: [], bundleValue: nil) == nil)
    }

    @Test func missingMalformedOutsideTemporaryAndInvalidBudgetFixturesFailExplicitly() throws {
        let url = file()
        defer { try? FileManager.default.removeItem(at: url) }
        #expect(throws: DebugResourceProfileFixture.FixtureError.self) {
            try DebugResourceProfileFixture.load(arguments: ["-AgentResourceProfileFixture"], bundleValue: nil)
        }
        #expect(throws: DebugResourceProfileFixture.FixtureError.self) {
            try DebugResourceProfileFixture.load(arguments: [], bundleValue: 42)
        }
        #expect(throws: DebugResourceProfileFixture.FixtureError.self) {
            try DebugResourceProfileFixture.load(arguments: [], bundleValue: "/Users/test/Models/resource-profile.json")
        }
        #expect(throws: DebugResourceProfileFixture.FixtureError.self) {
            try DebugResourceProfileFixture.load(arguments: [], bundleValue: url.path)
        }
        try Data("{}".utf8).write(to: url)
        #expect(throws: DebugResourceProfileFixture.FixtureError.self) {
            try DebugResourceProfileFixture.load(arguments: [], bundleValue: url.path)
        }
        var profile = ResourceProfile.higher
        profile.declaredBudgetBytes = -1
        try ResourceProfileStore(url: url).save(profile)
        #expect(throws: DebugResourceProfileFixture.FixtureError.self) {
            try DebugResourceProfileFixture.load(arguments: [], bundleValue: url.path)
        }
        profile = .higher; profile.engineTerrainLedgerBytes = 1024
        try ResourceProfileStore(url: url).save(profile)
        #expect(throws: DebugResourceProfileFixture.FixtureError.self) {
            try DebugResourceProfileFixture.load(arguments: [], bundleValue: url.path)
        }
    }

    /// Explicit host export for CUA. Normal test execution writes no QA files.
    @Test func exportProfilesOnlyWhenExplicitlyRequested() throws {
        guard let path = ProcessInfo.processInfo.environment["CARTO_NATIVE_RESOURCE_PROFILE_FIXTURES"] else { return }
        let directory = URL(fileURLWithPath: path)
        var refused = ResourceProfile.higher
        refused.weightsBudgetBytes = 0; refused.kvCacheBudgetBytes = 0; refused.declaredBudgetBytes = (128 << 20) - 1
        let refusedURL = directory.appending(path: "refused.json")
        try ResourceProfileStore(url: refusedURL).save(refused)
        let recoveredURL = directory.appending(path: "recovered.json")
        try ResourceProfileStore(url: recoveredURL).save(.higher)
        #expect(try DebugResourceProfileFixture.load(arguments: [], bundleValue: refusedURL.path) == refused)
        #expect(try DebugResourceProfileFixture.load(arguments: [], bundleValue: recoveredURL.path) == .higher)
    }
}
#endif
