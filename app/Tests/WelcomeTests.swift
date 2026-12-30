// Better Cartography — proprietary, see app/LICENSE.
import CartoAgent
import Foundation
import Testing

@MainActor
struct WelcomeTests {
    @Test func automaticWelcomePreservesExplicitLaunchSuppression() throws {
        let suite = "WelcomeTests.\(UUID().uuidString)"
        let defaults = try #require(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        #expect(WelcomeLaunchPolicy.shouldPresentAutomatically(defaults: defaults))
        defaults.set(false, forKey: "ModelSetupPrompt")
        #expect(!WelcomeLaunchPolicy.shouldPresentAutomatically(defaults: defaults))
        defaults.set(true, forKey: "ModelSetupPrompt")
        #expect(WelcomeLaunchPolicy.shouldPresentAutomatically(defaults: defaults))
        defaults.set("fixture", forKey: "AgentProbe")
        #expect(!WelcomeLaunchPolicy.shouldPresentAutomatically(defaults: defaults))
    }

    @Test func sampleFailureRemainsVisibleAndRetryClosesOnlyAfterSuccess() async throws {
        var loads = 0
        var completed = 0
        var otherActions = 0
        let model = WelcomeModel(loadSample: {
            loads += 1
            if loads == 1 {
                throw NSError(domain: "WelcomeTests", code: 1,
                              userInfo: [NSLocalizedDescriptionKey: "The bundled sample is missing.",
                                         NSLocalizedRecoverySuggestionErrorKey: "Reinstall the complete app, or choose New Map or Open Map."])
            }
            if loads == 2 {
                throw NSError(domain: "WelcomeTests", code: 2,
                              userInfo: [NSLocalizedDescriptionKey: "The bundled sample is missing. Choose New Map or Open Map.",
                                         NSLocalizedRecoverySuggestionErrorKey: "Choose New Map or Open Map."])
            }
        }, sampleOpened: { completed += 1 }, createMap: { otherActions += 1 },
        chooseMap: { otherActions += 1 }, chooseModels: { otherActions += 1 })
        #expect(loads == 0 && completed == 0 && otherActions == 0)
        let failed = try #require(model.openSample())
        await failed.value
        #expect(model.problem == "The bundled sample is missing.\nReinstall the complete app, or choose New Map or Open Map.")
        #expect(!model.isOpeningSample && completed == 0 && otherActions == 0)
        let retry = try #require(model.openSample())
        await retry.value
        #expect(model.problem == "The bundled sample is missing. Choose New Map or Open Map.")
        #expect(!model.isOpeningSample && completed == 0 && otherActions == 0)
        let successful = try #require(model.openSample())
        await successful.value
        #expect(loads == 3 && completed == 1 && otherActions == 0)
        #expect(model.problem == nil && !model.isOpeningSample)
    }

    @Test func sampleOpeningRejectsDuplicateActionsAndClosingWithdrawsLateSuccess() async throws {
        let gate = SampleGate()
        var loads = 0
        var completed = 0
        var otherActions = 0
        let model = WelcomeModel(loadSample: {
            loads += 1
            await gate.hold()
        }, sampleOpened: { completed += 1 }, createMap: { otherActions += 1 },
        chooseMap: { otherActions += 1 }, chooseModels: { otherActions += 1 })
        let opening = try #require(model.openSample())
        await gate.waitUntilEntered()
        #expect(model.isOpeningSample)
        #expect(model.openSample() == nil)
        model.newMap()
        model.openMap()
        model.models()
        #expect(loads == 1 && otherActions == 0)
        model.cancelOpening()
        gate.release()
        await opening.value
        #expect(completed == 0 && model.problem == nil && !model.isOpeningSample)
        model.models()
        #expect(otherActions == 1)
    }

    @MainActor private final class SampleGate {
        private var entered = false
        private var entryWaiter: CheckedContinuation<Void, Never>?
        private var releaseWaiter: CheckedContinuation<Void, Never>?

        func hold() async {
            await withCheckedContinuation { continuation in
                releaseWaiter = continuation
                entered = true
                entryWaiter?.resume()
                entryWaiter = nil
            }
        }

        func waitUntilEntered() async {
            if entered { return }
            await withCheckedContinuation { entryWaiter = $0 }
        }

        func release() {
            releaseWaiter?.resume()
            releaseWaiter = nil
        }
    }
}

extension WelcomeTests {
    @Test func recentFailureKeepsManualActionsAndRetryUsesTheChosenFile() async throws {
        let wanted = URL(fileURLWithPath: "/Volumes/Missing/Map.bcarto")
        let other = URL(fileURLWithPath: "/Volumes/Other/Map.bcarto")
        var requested: [URL] = []
        var manual = 0
        var opened = 0
        let model = WelcomeModel(loadSample: {}, sampleOpened: { opened += 1 },
                                 createMap: { manual += 1 }, chooseMap: { manual += 1 }, chooseModels: {},
                                 recentURLs: { [wanted, other, wanted] }, openRecent: { url in
            requested.append(url)
            if requested.count == 1 { throw CocoaError(.fileReadNoSuchFile) }
        })
        model.refreshRecents()
        var announcement: String?
        model.announce = { announcement = $0 }
        #expect(model.recentMaps == [wanted, other])
        let first = try #require(model.openRecent(wanted))
        #expect(model.openRecent(other) == nil && model.openSample() == nil)
        await first.value
        #expect(model.failedRecent == wanted && model.problem?.contains("Map.bcarto") == true)
        #expect(announcement == model.problem && model.failureCount == 1)
        #expect(opened == 0 && requested == [wanted])
        model.openMap()
        model.newMap()
        #expect(manual == 2)
        let retry = try #require(model.openRecent(wanted))
        await retry.value
        #expect(model.failedRecent == nil && model.problem == nil)
        #expect(opened == 1 && requested == [wanted, wanted])
    }

    @Test func closingWelcomeWithdrawsTheResponseToAnInFlightRecent() async throws {
        let gate = SampleGate()
        let file = URL(fileURLWithPath: "/tmp/Recent.bcarto")
        var completed = 0
        let model = WelcomeModel(loadSample: {}, sampleOpened: { completed += 1 },
                                 createMap: {}, chooseMap: {}, chooseModels: {},
                                 recentURLs: { [file] }, openRecent: { _ in await gate.hold() })
        model.refreshRecents()
        let task = try #require(model.openRecent(file))
        await gate.waitUntilEntered()
        model.cancelOpening()
        gate.release()
        await task.value
        #expect(completed == 0 && !model.isOpening && model.problem == nil)
    }

    @Test func recentListAcceptsOnlyLocalMapPackages() {
        let file = URL(fileURLWithPath: "/tmp/My Map.bcarto")
        let model = WelcomeModel(loadSample: {}, sampleOpened: {}, createMap: {}, chooseMap: {}, chooseModels: {},
                                 recentURLs: { [file, URL(fileURLWithPath: "/tmp/file.csv")] })
        model.refreshRecents()
        #expect(model.recentMaps == [file])
        #expect(model.openRecent(URL(fileURLWithPath: "/tmp/unlisted.bcarto")) == nil)
    }
}

extension WelcomeTests {
    @Test func welcomePrefersCurrentProfileOverTheFirstRunChoice() throws {
        let root = FileManager.default.temporaryDirectory.appending(path: UUID().uuidString)
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: root) }
        let url = root.appending(path: "setup.json")
        let store = ModelSetupStore(url: url)
        #expect(WelcomeSetup.summary(at: url) == "No model choice recorded")
        #expect(!FileManager.default.fileExists(atPath: url.path))
        try store.save(.init(kind: .none, appBuild: "test"))
        #expect(WelcomeSetup.summary(at: url) == "Manual editing selected")
        let profileURL = root.appending(path: "profile.json")
        let profile = ModelProfile(id: "second", name: "Updated profile", text: ModelProfile.system, vision: nil)
        try ProfileStore(url: profileURL).save(profile)
        #expect(WelcomeSetup.summary(at: url, profileURL: profileURL) == "Selected profile · Updated profile")
        try store.save(.init(kind: .profile(id: "example"), appBuild: "test"))
        #expect(WelcomeSetup.summary(at: url) == "Setup choice · example")
        try "invalid".write(to: url, atomically: true, encoding: .utf8)
        #expect(WelcomeSetup.summary(at: url) == "Model choice unavailable")
    }
}
