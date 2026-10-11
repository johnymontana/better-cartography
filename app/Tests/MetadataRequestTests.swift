// Better Cartography — proprietary, see app/LICENSE.
import Foundation
import Testing

@MainActor
struct MetadataRequestTests {
    @Test func nativeCancellationInterruptsWorkerAndNeverApplies() async {
        let request = MetadataRequest()
        let gate = MetadataGate(value: "canceled")
        let operation = request.start(cancelPreparation: { gate.release() }, prepare: {
            try gate.read()
        }, apply: { _ in Issue.record("Canceled native work cannot commit") }, failure: { _ in
            Issue.record("Canceled native work cannot show an error")
        })
        await gate.waitUntilStarted()
        request.cancel()
        request.cancel()
        await operation.value
        #expect(!request.isLoading)
    }

    @Test func documentCloseCancelsNativeWorkAndReleasesCallbacks() async {
        let requests = DocumentRequests()
        let request = MetadataRequest()
        #expect(requests.register(request))
        let gate = MetadataGate(value: "closed")
        weak var capturedOwner: MetadataOwner?
        let operation: Task<Void, Never>
        do {
            let owner = MetadataOwner()
            capturedOwner = owner
            operation = request.start(cancelPreparation: { gate.release() }, prepare: {
                try gate.read()
            }, apply: { _ in owner.callbacks += 1 }, failure: { _ in owner.callbacks += 1 })
        }
        await gate.waitUntilStarted()
        requests.close()
        #expect(capturedOwner == nil)
        #expect(!requests.register(MetadataRequest()))
        await operation.value
        #expect(!request.isLoading)
    }

    @Test func completedWorkDoesNotCancelThePreparedValueLater() async {
        let request = MetadataRequest()
        let count = NativeCancellationCount()
        let operation = request.start(cancelPreparation: { count.increment() }, prepare: {
            "ready"
        }, apply: { _ in }, failure: { _ in Issue.record("Unexpected error") })
        await operation.value
        request.cancel()
        #expect(count.value == 0)
    }

    @Test func cancelReleasesSheetCallbacksBeforeNativeIOCompletes() async {
        let request = MetadataRequest()
        let gate = MetadataGate(value: "raster")
        weak var capturedOwner: MetadataOwner?
        let operation: Task<Void, Never>
        do {
            let owner = MetadataOwner()
            capturedOwner = owner
            operation = request.start(prepare: { try gate.read() }, apply: { _ in
                owner.callbacks += 1
            }, failure: { _ in owner.callbacks += 1 })
        }
        await gate.waitUntilStarted()
        #expect(capturedOwner != nil)
        request.cancel()
        #expect(capturedOwner == nil)
        gate.release()
        await operation.value
    }

    @Test func canceledPreparationCannotAddLayerOrUndoWhenItFinishes() async {
        let request = MetadataRequest()
        let gate = MetadataGate(value: "raster")
        var layers: [String] = []
        var undoEntries = 0
        var errors = 0
        let operation = request.start(prepare: { try gate.read() }, apply: { layer in
            layers.append(layer)
            undoEntries += 1
        }, failure: { _ in errors += 1 })
        await gate.waitUntilStarted()
        #expect(request.isLoading)
        request.cancel()
        #expect(!request.isLoading)
        gate.release()
        await operation.value
        #expect(layers.isEmpty)
        #expect(undoEntries == 0)
        #expect(errors == 0)
    }

    @Test func failureAfterDismissalIsIgnored() async {
        let request = MetadataRequest()
        let gate = MetadataGate(value: "", fails: true)
        var errors = 0
        let operation = request.start(prepare: { try gate.read() }, apply: { _ in
            Issue.record("Canceled preparation must not apply")
        }, failure: { _ in errors += 1 })
        await gate.waitUntilStarted()
        request.cancel()
        gate.release()
        await operation.value
        #expect(errors == 0)
        #expect(!request.isLoading)
    }

    @Test func oldCompletionCannotEndOrCommitANewerRequest() async {
        let request = MetadataRequest()
        let old = MetadataGate(value: "old")
        let current = MetadataGate(value: "current")
        var layers: [String] = []
        let first = request.start(prepare: { try old.read() }, apply: { layers.append($0) }, failure: { _ in
            Issue.record("Unexpected preparation error")
        })
        await old.waitUntilStarted()
        let second = request.start(prepare: { try current.read() }, apply: { layers.append($0) }, failure: { _ in
            Issue.record("Unexpected preparation error")
        })
        await current.waitUntilStarted()
        old.release()
        await first.value
        #expect(request.isLoading)
        #expect(layers.isEmpty)
        current.release()
        await second.value
        #expect(layers == ["current"])
        #expect(!request.isLoading)
    }

    @Test func activePreparationAndApplyFailuresAreReported() async {
        let request = MetadataRequest()
        var errors = 0
        let preparation = request.start(prepare: { () throws -> String in
            throw MetadataFailure.test
        }, apply: { _ in
            Issue.record("Failed preparation must not apply")
        }, failure: { _ in errors += 1 })
        await preparation.value
        #expect(errors == 1)
        #expect(!request.isLoading)
        let apply = request.start(prepare: { "ready" }, apply: { _ in
            throw MetadataFailure.test
        }, failure: { _ in errors += 1 })
        await apply.value
        #expect(errors == 2)
        #expect(!request.isLoading)
    }
}

private enum MetadataFailure: Error { case test }

private final class NativeCancellationCount: @unchecked Sendable {
    private let lock = NSLock()
    private var count = 0
    var value: Int { lock.withLock { count } }
    func increment() { lock.withLock { count += 1 } }
}

@MainActor
private final class MetadataOwner {
    var callbacks = 0
}

/// Simulates a native blocking metadata call that does not observe Task
/// cancellation. The sheet must discard its result after the gate opens.
private final class MetadataGate: @unchecked Sendable {
    private let started = AsyncStream<Void>.makeStream()
    private let condition = NSCondition()
    private var opened = false
    private let value: String
    private let fails: Bool

    init(value: String, fails: Bool = false) {
        self.value = value
        self.fails = fails
    }

    func read() throws -> String {
        started.continuation.yield()
        condition.lock()
        while !opened { condition.wait() }
        condition.unlock()
        if fails { throw MetadataFailure.test }
        return value
    }

    func waitUntilStarted() async {
        var iterator = started.stream.makeAsyncIterator()
        _ = await iterator.next()
    }

    func release() {
        condition.lock()
        opened = true
        condition.broadcast()
        condition.unlock()
    }
}
