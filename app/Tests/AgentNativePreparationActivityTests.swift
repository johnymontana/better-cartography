// Better Cartography — proprietary, see app/LICENSE.
import Foundation
import Testing

@MainActor
struct AgentNativePreparationActivityTests {
    @Test func anIndependentLeaseCannotReleaseAnotherDocumentOrModelTransition() {
        let activity = AgentNativePreparationActivity()
        let document = UUID().uuidString; let other = UUID().uuidString
        let first = activity.beginHistoryImport(documentID: document)
        let second = activity.beginHistoryImport(documentID: document)
        let model = activity.beginModelTransition()
        activity.finishHistoryImport(documentID: document, id: first)
        activity.finishModelTransition(id: UUID())
        #expect(activity.isPreparing(documentID: document) && activity.isPreparing(documentID: other))
        activity.finishModelTransition(id: model)
        #expect(activity.isPreparing(documentID: document) && !activity.isPreparing(documentID: other))
        activity.finishHistoryImport(documentID: other, id: second)
        #expect(activity.isPreparing(documentID: document))
        activity.finishHistoryImport(documentID: document, id: second)
        #expect(!activity.isPreparing(documentID: document))
    }

    @Test func modelTransitionStopsBeforeTheOperationAndHoldsThroughItsActualCallback() async throws {
        let activity = AgentNativePreparationActivity(); let document = UUID().uuidString
        var stopped = false
        var callback: CheckedContinuation<Void, Never>?
        let task = Task {
            await activity.performModelTransition(stopChats: {
                #expect(activity.isPreparing(documentID: document)); stopped = true
            }, operation: {
                #expect(stopped)
                await withCheckedContinuation { callback = $0 }
            })
        }
        for _ in 0..<1_000 where callback == nil { await Task.yield() }
        let completion = try #require(callback)
        #expect(stopped && activity.isPreparing(documentID: document))
        completion.resume(); await task.value
        #expect(!activity.isPreparing(documentID: document))
    }

    @Test func failedModelTransitionReleasesItsUIHoldWithoutRestartingAChat() async {
        struct Failed: Error {}
        let activity = AgentNativePreparationActivity(); let document = UUID().uuidString
        var stopCount = 0
        do {
            try await activity.performModelTransition(stopChats: { stopCount += 1 }, operation: {
                #expect(activity.isPreparing(documentID: document)); throw Failed()
            })
            Issue.record("The actual transition error must propagate")
        } catch { #expect(error is Failed) }
        #expect(stopCount == 1 && !activity.isPreparing(documentID: document))
    }
}
