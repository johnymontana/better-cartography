// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import Testing

/// The app's selection reaches the engine as host context (#323): the
/// payload has the engine's field names, and the sync pushes each change.
@MainActor
struct HostContextSyncTests {
    private func squareEngine() throws -> (Engine, LayerSummary, URL) {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        let data = directory.appendingPathComponent("square.geojson")
        try Data(#"""
        {"type":"FeatureCollection","features":[{"type":"Feature","properties":{"name":"a"},
        "geometry":{"type":"Polygon","coordinates":[[[0,0],[1,0],[1,1],[0,1],[0,0]]]}}]}
        """#.utf8).write(to: data)
        let engine = Engine()
        let layer = try engine.importVector(path: data.path, name: "Square")
        return (engine, layer, directory)
    }

    private func object(_ json: String) throws -> [String: Any] {
        try #require(JSONSerialization.jsonObject(with: Data(json.utf8)) as? [String: Any])
    }

    @Test func thePayloadReachesTheEngineAndHostSelectionGet() async throws {
        let (engine, layer, directory) = try squareEngine()
        defer { try? FileManager.default.removeItem(at: directory) }
        let state = DocumentState()
        state.refresh(from: engine)
        state.selectedLayerIDs = [layer.id]
        state.selectedFeatureLayerID = layer.id
        state.selectedFeatureIDs = [3, 1]
        state.selectedLabel = SelectedLabel(layerID: layer.id, featureID: 1)

        let payload = HostContextSync.payload(state: state, engine: engine)
        #expect(payload.documentID == engine.documentId())
        #expect(payload.revision == engine.revision())
        #expect(payload.selectedFeatureIDs.map(\.featureID) == [1, 3], "sorted")
        let sync = HostContextSync(state: state, engine: engine)
        let pushed = try await sync.push(payload)
        let repeated = try await sync.push(payload)
        #expect(pushed)
        #expect(!repeated, "an equal payload is not pushed again")

        let stored = try #require(engine.hostContextJson())
        let decoded = try JSONDecoder().decode(HostContextPayload.self, from: Data(stored.utf8))
        #expect(decoded == payload)
        let json = try object(stored)
        let pairs = try #require(json["selected_feature_ids"] as? [[Any]])
        #expect(pairs.first?.first as? String == layer.id)
        #expect((json["canvas_size"] as? [Int])?.count == 2)
        #expect((json["view_extent"] as? [String: Double])?["min_x"] != nil)

        let outcome = try object(try engine.invoke(operationId: "host.selection.get", argumentsJson: "{}",
                                                   expectedRevision: nil, idempotencyKey: nil))
        #expect(outcome["outcome"] as? String == "success")
        let result = try #require(outcome["result"] as? [String: Any])
        #expect(result["selected_layer_ids"] as? [String] == [layer.id])
        #expect((result["selected_label_ids"] as? [[Any]])?.count == 1)
    }

    @Test func theSyncPushesEachChangeAndRefreshDropsRemovedLayers() async throws {
        let (engine, layer, directory) = try squareEngine()
        defer { try? FileManager.default.removeItem(at: directory) }
        let state = DocumentState()
        state.refresh(from: engine)
        let sync = HostContextSync(state: state, engine: engine)
        sync.start()
        defer { sync.stop() }
        try await sync.flush()
        #expect(sync.lastPushed?.selectedLayerIDs == [])
        #expect(engine.hostContextJson() != nil, "pushed on start")

        state.selectedLayerIDs = [layer.id]
        try await sync.flush()
        #expect(sync.lastPushed?.selectedLayerIDs == [layer.id])
        let stored = try object(try #require(engine.hostContextJson()))
        #expect(stored["selected_layer_ids"] as? [String] == [layer.id])

        // Removing the layer: the refresh clears every selection of it.
        state.selectedFeatureLayerID = layer.id
        state.selectedFeatureIDs = [1]
        state.selectedLabel = SelectedLabel(layerID: layer.id, featureID: 1)
        try engine.removeLayer(id: layer.id)
        state.refresh(from: engine)
        #expect(state.selectedLayerIDs.isEmpty)
        #expect(state.selectedFeatureLayerID == nil && state.selectedFeatureIDs.isEmpty)
        #expect(state.selectedLabel == nil)
        try await sync.flush()
        #expect(sync.lastPushed?.revision == engine.revision())
        // The engine kept what was selected as a stale reference.
        let selection = try object(try engine.invoke(operationId: "host.selection.get", argumentsJson: "{}",
                                                     expectedRevision: nil, idempotencyKey: nil))
        let result = try #require(selection["result"] as? [String: Any])
        #expect((result["stale"] as? [Any])?.isEmpty == false)
    }

    @Test func flushIncludesCoalescedObservationWorkAndLeavesLatestSelectionPublished() async throws {
        let (engine, layer, directory) = try squareEngine()
        defer { try? FileManager.default.removeItem(at: directory) }
        let state = DocumentState()
        state.refresh(from: engine)
        let sync = HostContextSync(state: state, engine: engine)
        sync.start()
        defer { sync.stop() }
        // An initial observation is queued, but an explicit turn preparation
        // captures the newer selection before that task gets the main actor.
        state.selectedLayerIDs = [layer.id]
        state.selectedFeatureLayerID = layer.id
        state.selectedFeatureIDs = [1]
        try await sync.flush()
        let current = HostContextSync.payload(state: state, engine: engine)
        let stored = try JSONDecoder().decode(HostContextPayload.self,
                                             from: Data(try #require(engine.hostContextJson()).utf8))
        #expect(stored == current)
        #expect(sync.lastPushed == current)
    }

    @Test func queuedContextCannotFollowSameUUIDReopen() async throws {
        let (engine, layer, directory) = try squareEngine()
        defer { try? FileManager.default.removeItem(at: directory) }
        let state = DocumentState()
        state.refresh(from: engine)
        state.selectedLayerIDs = [layer.id]
        let oldControl = engine.documentLifecycleControl()
        let source = try engine.projectJson()
        let gate = HostContextWorkerGate()
        let sync = HostContextSync(state: state, engine: engine, publish: gate.publish)
        let payload = HostContextSync.payload(state: state, lifecycle: oldControl)
        let old = Task { try await sync.push(payload) }
        await gate.waitUntilEntered()
        // The worker has entered, while MainActor can still perform a real
        // replacement before that worker reaches the actual Session setter.
        try engine.loadProjectJson(json: source)
        #expect(engine.documentId() == payload.documentID)
        #expect(engine.revision() == payload.revision + 1, "reopen advances the document revision")
        gate.release()
        do { _ = try await old.value; Issue.record("A queued old incarnation must refuse") }
        catch { }
        #expect(sync.lastPushed == nil)
        #expect(engine.hostContextJson() == nil)
        state.refresh(from: engine)
        try await sync.flush()
        #expect(engine.hostContextJson() != nil)
        #expect(gate.allCallsOffMain)
    }

    @Test func stopRevokesQueuedPushesWithoutWaitingForTheEnteredWorker() async throws {
        let (engine, layer, directory) = try squareEngine()
        defer { try? FileManager.default.removeItem(at: directory) }
        let state = DocumentState()
        state.refresh(from: engine)
        let gate = HostContextWorkerGate()
        let sync = HostContextSync(state: state, engine: engine, publish: gate.publish)
        let firstPayload = HostContextSync.payload(state: state, engine: engine)
        let first = Task { try await sync.push(firstPayload) }
        await gate.waitUntilEntered()
        state.selectedLayerIDs = [layer.id]
        let nextPayload = HostContextSync.payload(state: state, engine: engine)
        let queued = AsyncStream<Void>.makeStream()
        let second = Task {
            queued.continuation.yield()
            return try await sync.push(nextPayload)
        }
        var iterator = queued.stream.makeAsyncIterator()
        _ = await iterator.next()
        sync.stop()
        // Stop acknowledges while the real first worker is still gated. It
        // revokes future pushes, without claiming an entered write rolled back.
        #expect(gate.calls == 1)
        gate.release()
        for task in [first, second] {
            do { _ = try await task.value; Issue.record("Stopped acknowledgements must refuse") }
            catch is CancellationError { }
            catch { Issue.record("Unexpected error: \(error)") }
        }
        #expect(gate.calls == 1, "the queued second push never entered the publisher")
        #expect(sync.lastPushed == nil)
        let stored = try JSONDecoder().decode(HostContextPayload.self,
                                             from: Data(try #require(engine.hostContextJson()).utf8))
        #expect(stored == firstPayload, "the already entered worker reports its actual publication")
    }

    @Test func flushWaitsForLatestSelectionAndClosedLifecycleRefuses() async throws {
        let (engine, layer, directory) = try squareEngine()
        defer { try? FileManager.default.removeItem(at: directory) }
        let state = DocumentState()
        state.refresh(from: engine)
        let gate = HostContextWorkerGate()
        let sync = HostContextSync(state: state, engine: engine, publish: gate.publish)
        let pending = Task { try await sync.flush() }
        await gate.waitUntilEntered()
        state.selectedLayerIDs = [layer.id]
        gate.release()
        try await pending.value
        #expect(gate.calls == 2, "flush publishes the latest UI capture after its first wait")
        #expect(sync.lastPushed?.selectedLayerIDs == [layer.id])
        let control = engine.documentLifecycleControl()
        control.invalidate()
        do { try await sync.flush(); Issue.record("Closed context must refuse") }
        catch is CancellationError { }
        #expect(gate.calls == 2)
    }

    @Test func submissionOptOutMasksAllSelectionAndKeepsLiveDocumentFacts() async throws {
        let (engine, layer, directory) = try squareEngine()
        defer { try? FileManager.default.removeItem(at: directory) }
        let state = DocumentState(); state.refresh(from: engine)
        state.selectedLayerIDs = [layer.id]
        state.selectedFeatureLayerID = layer.id; state.selectedFeatureIDs = [0]
        state.selectedLabel = SelectedLabel(layerID: layer.id, featureID: 0)
        let context = try AgentChatSubmissionContext.capture(source: .noSelection, state: state,
                                                            lifecycle: engine.documentLifecycleControl())
        let originalProject = try engine.projectJson()
        let sync = HostContextSync(state: state, engine: engine)
        try sync.bindSelection(context)
        sync.start(); defer { sync.stop() }
        try await sync.flush()
        let stored = try JSONDecoder().decode(HostContextPayload.self,
                                             from: Data(try #require(engine.hostContextJson()).utf8))
        #expect(stored.selectedLayerIDs.isEmpty && stored.selectedFeatureIDs.isEmpty && stored.selectedLabelIDs.isEmpty)
        #expect(state.selectedLayerIDs == [layer.id] && state.selectedFeatureIDs == [0])
        #expect(state.selectedLabel?.layerID == layer.id)
        #expect(stored.revision == engine.revision())
        #expect(try engine.projectJson() == originalProject, "selection input changes no project or engine history")

        let next = try engine.importVector(path: directory.appendingPathComponent("square.geojson").path, name: "Later")
        state.refresh(from: engine); state.selectedLayerIDs = [next.id]
        try await sync.flush()
        #expect(sync.lastPushed?.selectedLayerIDs == [])
        #expect(sync.lastPushed?.revision == engine.revision())
        #expect(sync.lastPushed?.viewExtent == HostContextSync.payload(state: state, engine: engine).viewExtent)
        #expect(state.selectedLayerIDs == [next.id], "the native selection is independent of opt-out")
    }

    @Test func heldOldPushCannotOverwriteACompletedSubmissionBoundary() async throws {
        let (engine, layer, directory) = try squareEngine()
        defer { try? FileManager.default.removeItem(at: directory) }
        let state = DocumentState(); state.refresh(from: engine)
        state.selectedLayerIDs = [layer.id]
        let gate = HostContextWorkerGate()
        defer { gate.release() }
        let sync = HostContextSync(state: state, engine: engine, publish: gate.publish)
        let old = Task { try await sync.push(HostContextSync.payload(state: state, engine: engine)) }
        await gate.waitUntilEntered()
        let context = try AgentChatSubmissionContext.capture(source: .noSelection, state: state,
                                                            lifecycle: engine.documentLifecycleControl())
        try sync.bindSelection(context)
        let entered = AsyncStream<Void>.makeStream()
        let completed = SubmissionPublicationProbe()
        let fresh = Task {
            entered.continuation.yield()
            try await sync.flush()
            completed.finished = true
        }
        var iterator = entered.stream.makeAsyncIterator(); _ = await iterator.next()
        #expect(!completed.finished, "a forced submission flush waits for the old serial publisher")
        gate.release()
        do { _ = try await old.value; Issue.record("The old-generation acknowledgement must refuse") }
        catch is CancellationError { }
        try await fresh.value
        #expect(completed.finished && gate.allCallsOffMain)
        #expect(gate.calls == 2)
        let stored = try object(try #require(engine.hostContextJson()))
        #expect(stored["selected_layer_ids"] as? [String] == [])
        #expect(sync.lastPushed?.selectedLayerIDs == [])
        // Further actual producer work still applies the request's empty arrays.
        sync.start(); defer { sync.stop() }
        state.selectedFeatureLayerID = layer.id; state.selectedFeatureIDs = [0]
        try await sync.flush()
        #expect(sync.lastPushed?.selectedFeatureIDs == [])
    }

    @Test func releaseRevokesAHeldBindingAndCannotRetireItsReplacement() async throws {
        let (engine, layer, directory) = try squareEngine()
        defer { try? FileManager.default.removeItem(at: directory) }
        let state = DocumentState(); state.refresh(from: engine)
        state.selectedLayerIDs = [layer.id]
        let gate = HostContextWorkerGate()
        defer { gate.release() }
        let sync = HostContextSync(state: state, engine: engine, publish: gate.publish)
        let first = try AgentChatSubmissionContext.capture(source: .noSelection, state: state,
                                                          lifecycle: engine.documentLifecycleControl())
        try sync.bindSelection(first)
        let held = Task { try await sync.flush() }
        await gate.waitUntilEntered()
        #expect(sync.releaseSelection(requestID: first.requestID, incarnation: first.incarnation))
        let second = try AgentChatSubmissionContext.capture(source: .currentSelection, state: state,
                                                           lifecycle: engine.documentLifecycleControl())
        try sync.bindSelection(second)
        #expect(!sync.releaseSelection(requestID: first.requestID, incarnation: first.incarnation))
        let entered = AsyncStream<Void>.makeStream()
        let fresh = Task { entered.continuation.yield(); try await sync.flush() }
        var iterator = entered.stream.makeAsyncIterator(); _ = await iterator.next()
        gate.release()
        do { try await held.value; Issue.record("Retired preparation must not accept a newer request's context") }
        catch is CancellationError { }
        try await fresh.value
        #expect(sync.lastPushed?.selectedLayerIDs == [layer.id])
        #expect(sync.releaseSelection(requestID: second.requestID, incarnation: second.incarnation))
        #expect(!sync.releaseSelection(requestID: second.requestID, incarnation: second.incarnation))
        state.selectedLayerIDs = []
        try await sync.flush()
        #expect(sync.lastPushed?.selectedLayerIDs == [], "release restores the actual current producer")
        #expect(gate.allCallsOffMain)
    }

    @Test func capturedLayerDoesNotRetargetAfterDeletionAndAnotherSelection() async throws {
        let (engine, layer, directory) = try squareEngine()
        defer { try? FileManager.default.removeItem(at: directory) }
        let other = try engine.importVector(path: directory.appendingPathComponent("square.geojson").path, name: "Other")
        let state = DocumentState(); state.refresh(from: engine)
        state.selectedLayerIDs = [layer.id]
        let context = try AgentChatSubmissionContext.capture(source: .currentSelection, state: state,
                                                            lifecycle: engine.documentLifecycleControl())
        let sync = HostContextSync(state: state, engine: engine)
        try sync.bindSelection(context)
        try engine.removeLayer(id: layer.id)
        state.refresh(from: engine); state.selectedLayerIDs = [other.id]
        let revision = engine.revision()
        try await sync.flush()
        let outcome = try object(try engine.invoke(operationId: "host.selection.get", argumentsJson: "{}",
                                                   expectedRevision: nil, idempotencyKey: nil))
        let result = try #require(outcome["result"] as? [String: Any])
        #expect(result["selected_layer_ids"] as? [String] == [])
        let stale = try #require(result["stale"] as? [[String: Any]])
        #expect(stale.contains { $0["layer_id"] as? String == layer.id })
        #expect(state.selectedLayerIDs == [other.id] && engine.revision() == revision)
        #expect(sync.lastPushed?.selectedLayerIDs == [layer.id], "the producer did not relabel another target as the capture")
    }

    @Test func capturedIncarnationCannotBindOrReleaseAfterSameUUIDReopen() async throws {
        let (engine, layer, directory) = try squareEngine()
        defer { try? FileManager.default.removeItem(at: directory) }
        let state = DocumentState(); state.refresh(from: engine); state.selectedLayerIDs = [layer.id]
        let sync = HostContextSync(state: state, engine: engine)
        let old = try AgentChatSubmissionContext.capture(source: .currentSelection, state: state,
                                                        lifecycle: engine.documentLifecycleControl())
        try sync.bindSelection(old)
        try engine.loadProjectJson(json: engine.projectJson())
        state.refresh(from: engine)
        let current = try AgentChatSubmissionContext.capture(source: .noSelection, state: state,
                                                            lifecycle: engine.documentLifecycleControl())
        #expect(current.documentID == old.documentID && current.incarnation != old.incarnation)
        try sync.bindSelection(current)
        #expect(!sync.releaseSelection(requestID: old.requestID, incarnation: old.incarnation))
        do { try sync.bindSelection(old); Issue.record("Old native incarnation must refuse") }
        catch is CancellationError { }
        try await sync.flush()
        #expect(sync.lastPushed?.selectedLayerIDs == [])
        engine.documentLifecycleControl().invalidate()
        do { try await sync.flush(); Issue.record("Close must retire publication") }
        catch is CancellationError { }
    }

}

@MainActor
private final class SubmissionPublicationProbe { var finished = false }


/// The first real publisher waits before entering Engine.session. Tests can
/// replace/close/Stop from MainActor while the original worker retains its token.
private final class HostContextWorkerGate: @unchecked Sendable {
    private let condition = NSCondition()
    private let entered = AsyncStream<Void>.makeStream()
    private var released = false
    private var callCount = 0
    private var offMain = true

    var calls: Int { condition.withLock { callCount } }
    var allCallsOffMain: Bool { condition.withLock { offMain } }

    func publish(_ engine: Engine, _ control: DocumentLifecycleControl,
                 _ json: String, _ revision: UInt64) throws {
        condition.lock()
        callCount += 1
        offMain = offMain && !Thread.isMainThread
        if callCount == 1 {
            entered.continuation.yield()
            while !released { condition.wait() }
        }
        condition.unlock()
        try engine.setNativeHostContextForLifecycle(control: control, json: json,
                                                    expectedRevision: revision)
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

extension HostContextSyncTests {
    @Test func exactReadOnlyMatchCannotAcceptAnotherRequestOrRetiredAcknowledgement() async throws {
        let (engine, layer, directory) = try squareEngine()
        defer { try? FileManager.default.removeItem(at: directory) }
        let state = DocumentState(); state.refresh(from: engine); state.selectedLayerIDs = [layer.id]
        let sync = HostContextSync(state: state, engine: engine)
        let original = try AgentChatSubmissionContext.capture(source: .currentSelection, state: state,
            lifecycle: engine.documentLifecycleControl())
        #expect(!sync.matchesSelection(original))
        try sync.bindSelection(original); try await sync.flush()
        #expect(sync.matchesSelection(original))
        let newer = try AgentChatSubmissionContext.capture(source: .currentSelection, state: state,
            lifecycle: engine.documentLifecycleControl())
        #expect(!sync.matchesSelection(newer), "Equal IDs are not the same request owner")
        try sync.bindSelection(newer)
        #expect(!sync.matchesSelection(original) && sync.matchesSelection(newer))
        #expect(!sync.releaseSelection(requestID: original.requestID, incarnation: original.incarnation))
        #expect(sync.matchesSelection(newer))
        try await sync.flush()
        #expect(sync.lastPushed?.selectedLayerIDs == [layer.id])
        let before = try engine.projectJson()
        #expect(sync.matchesSelection(newer) && !sync.matchesSelection(original))
        #expect(try engine.projectJson() == before)
        sync.stop(); #expect(!sync.matchesSelection(newer))
    }
}
