// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoAgent
import CartoEngine
import Testing

/// Uses the actual shared commit guard; UI cancellation alone cannot release
/// native ordering while the original blocking preparation still owns work.
@MainActor
struct NativeMetadataAdmissionTests {
    @Test func cancelledPreparationRetainsActualNativeAdmissionUntilOriginalWorkerSettles() async throws {
        let document = MapDocument()
        defer { document.close() }
        let engine = document.engine
        let control = try engine.beginAgentRun(documentId: engine.documentId())
        let admission = try document.beginNativeEngineEdit()
        let request = MetadataRequest()
        let gate = NativeAdmissionWorkerGate()
        weak var callbackOwner: NativeAdmissionCallbackOwner?
        let original: Task<Void, Never>
        do {
            let owner = NativeAdmissionCallbackOwner()
            callbackOwner = owner
            original = request.start(nativeAdmission: admission, prepare: {
                gate.prepare()
            }, apply: { _ in
                owner.callbacks += 1
                Issue.record("Cancelled preparation cannot reach the accepted mutation callback")
            }, failure: { _ in
                owner.callbacks += 1
                Issue.record("Cancelled preparation cannot present a stale error")
            })
        }
        await gate.waitUntilEntered()
        request.cancel()
        #expect(callbackOwner == nil, "UI captures release before the native worker completes")
        #expect(!request.isLoading)
        #expect(!control.isStopped(), "the refusal must come from the retained native lease")
        let refused = try await Task.detached {
            try engine.invokeAgentControlled(control: control, operationId: "projection.crs.set",
                argumentsJson: #"{"crs":"EPSG:4326"}"#, expectedRevision: 0,
                idempotencyKey: "held-native-preparation")
        }.value
        #expect(Outcome.decode(refused).tag == "failed")
        #expect(engine.revision() == 0)
        #expect(engine.crs() == "EPSG:3857")
        #expect(!engine.canUndo())
        #expect(!document.isDocumentEdited)

        gate.release()
        await original.value
        let committed = try await Task.detached {
            try engine.invokeAgentControlled(control: control, operationId: "projection.crs.set",
                argumentsJson: #"{"crs":"EPSG:4326"}"#, expectedRevision: 0,
                idempotencyKey: "settled-native-preparation")
        }.value
        #expect(Outcome.decode(committed).tag == "success")
        #expect(engine.revision() == 1)
        #expect(engine.crs() == "EPSG:4326")
        document.consumeNativeHistory()
        #expect(engine.canUndo())
        #expect(document.undoManager?.canUndo == true)
        #expect(document.isDocumentEdited)
    }
}

@MainActor
private final class NativeAdmissionCallbackOwner {
    var callbacks = 0
}

private final class NativeAdmissionWorkerGate: @unchecked Sendable {
    private let condition = NSCondition()
    private let entered = AsyncStream<Void>.makeStream()
    private var released = false

    func prepare() -> String {
        condition.lock()
        entered.continuation.yield()
        while !released { condition.wait() }
        condition.unlock()
        return "prepared"
    }

    func waitUntilEntered() async {
        var iterator = entered.stream.makeAsyncIterator()
        _ = await iterator.next()
    }

    func release() {
        condition.lock()
        released = true
        condition.broadcast()
        condition.unlock()
    }
}
