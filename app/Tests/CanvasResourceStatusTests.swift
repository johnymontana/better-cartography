// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import Testing

@MainActor
struct CanvasResourceStatusTests {
    @Test func nativeScratchCleanupDoesNotQueryOrRedrawAnUnblockedCanvas() {
        var recovery = CanvasResourceRecovery()
        var queries = 0
        for _ in 0..<16_384 {
            let retry = recovery.shouldRetry(currentReceipt: { queries += 1; return nil },
                                             capacityEpoch: { _ in queries += 1; return 1 })
            #expect(!retry)
        }
        #expect(queries == 0)
        let receipt = NativeResourceRefusalReceipt(reason: "Shared resources are in use", frameRequest: 5,
                                                   scopeId: 7, capacityEpoch: 3)
        recovery.record(receipt)
        let ownCleanup = recovery.shouldRetry(currentReceipt: { receipt }, capacityEpoch: { _ in 3 })
        let externalRecovery = recovery.shouldRetry(currentReceipt: { receipt }, capacityEpoch: { _ in 4 })
        let superseded = recovery.shouldRetry(currentReceipt: { nil }, capacityEpoch: { _ in Issue.record("superseded receipt queried capacity"); return 5 })
        #expect(!ownCleanup && externalRecovery && !superseded)
        #expect(recovery.refusal == nil)
        let retired = recovery.shouldRetry(currentReceipt: { queries += 1; return receipt }, capacityEpoch: { _ in 6 })
        #expect(!retired)
        #expect(queries == 0)
    }

    @Test func friendlyTypedRefusalIsVisibleWithOneExplicitRetry() {
        let status = CanvasResourceStatusView()
        var retries = 0
        status.onRetry = { retries += 1 }
        #expect(status.isHidden)
        let refusal = NativeResourceRefusalReceipt(reason: "Shared resources are in use; unload a local model or retry when running work finishes",
                                                   frameRequest: 5, scopeId: 7, capacityEpoch: 3)
        status.update(refusal)
        #expect(!status.isHidden && status.retryButton.isEnabled)
        #expect(status.message == "Preview paused. " + refusal.reason)
        #expect(!status.message.contains("EngineError") && !status.message.contains("scopeId"))
        status.retryButton.performClick(nil)
        #expect(retries == 1)
        status.update(nil) // successful frame or replaced/superseded session
        #expect(status.isHidden && status.message.isEmpty && !status.retryButton.isEnabled)
    }

    @Test func newerLocalRecoveryTextReplacesThePreviousFrameReason() {
        let status = CanvasResourceStatusView()
        status.update(NativeResourceRefusalReceipt(reason: "The device is hot. Allow it to cool and retry.",
                     frameRequest: 1, scopeId: 2, capacityEpoch: 3))
        status.update(NativeResourceRefusalReceipt(reason: "Memory pressure is elevated; close other work or retry when it eases",
                     frameRequest: 2, scopeId: 3, capacityEpoch: 4))
        #expect(status.message.contains("Memory pressure"))
        #expect(!status.message.contains("device is hot"))
    }
}
