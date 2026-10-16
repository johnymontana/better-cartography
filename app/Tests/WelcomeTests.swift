// Better Cartography — proprietary, see app/LICENSE.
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
        model.cancelSampleOpening()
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
