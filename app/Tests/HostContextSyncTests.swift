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

    /// #507: the composer's removed chip publishes no selection for that
    /// request, while live facts and the map's own selection stay intact.
    @Test func flushWithoutSelectionPublishesEmptySelectionAndKeepsLiveFacts() async throws {
        let (engine, layer, directory) = try squareEngine()
        defer { try? FileManager.default.removeItem(at: directory) }
        let state = DocumentState(); state.refresh(from: engine)
        state.selectedLayerIDs = [layer.id]
        state.selectedFeatureLayerID = layer.id; state.selectedFeatureIDs = [0]
        state.selectedLabel = SelectedLabel(layerID: layer.id, featureID: 0)
        let originalProject = try engine.projectJson()
        let sync = HostContextSync(state: state, engine: engine)
        sync.start(); defer { sync.stop() }

        try await sync.flush(attachSelection: false)
        let masked = try JSONDecoder().decode(HostContextPayload.self,
                                             from: Data(try #require(engine.hostContextJson()).utf8))
        let live = HostContextSync.payload(state: state, engine: engine)
        #expect(masked.selectedLayerIDs.isEmpty && masked.selectedFeatureIDs.isEmpty && masked.selectedLabelIDs.isEmpty)
        #expect(masked.revision == live.revision && masked.viewExtent == live.viewExtent && masked.canvasSize == live.canvasSize)
        #expect(state.selectedLayerIDs == [layer.id] && state.selectedFeatureIDs == [0])
        #expect(state.selectedLabel?.layerID == layer.id)
        #expect(try engine.projectJson() == originalProject, "opting out changes no project state")

        try await sync.flush()
        let restored = try JSONDecoder().decode(HostContextPayload.self,
                                               from: Data(try #require(engine.hostContextJson()).utf8))
        #expect(restored.selectedLayerIDs == [layer.id])
        #expect(restored.selectedFeatureIDs == [HostContextPayload.FeatureRef(layerID: layer.id, featureID: 0)])
    }

    /// #507 review: a removed chip keeps the selection out of the whole request,
    /// not only the request-start snapshot. A later tracked push (a pan, the
    /// run's own edit) stays masked until the agent sets a selection itself or
    /// a later request attaches it.
    @Test func removedChipStaysMaskedAcrossTrackedPushesUntilReattached() async throws {
        let (engine, layer, directory) = try squareEngine()
        defer { try? FileManager.default.removeItem(at: directory) }
        let state = DocumentState(); state.refresh(from: engine)
        state.selectedLayerIDs = [layer.id]
        let sync = HostContextSync(state: state, engine: engine)
        sync.start(); defer { sync.stop() }
        func stored() throws -> HostContextPayload {
            try JSONDecoder().decode(HostContextPayload.self, from: Data(try #require(engine.hostContextJson()).utf8))
        }
        func pan(to minX: Double) async {
            state.extent = ViewExtent(minX: minX, minY: 0, maxX: minX + 10, maxY: 10)
            for _ in 0..<1_000 where sync.lastPushed?.viewExtent.minX != minX { await Task.yield() }
        }

        try await sync.flush(attachSelection: false)
        #expect(try stored().selectedLayerIDs.isEmpty)
        await pan(to: 1)
        #expect(sync.lastPushed?.viewExtent.minX == 1, "the tracked producer published the pan")
        let panned = try stored()
        #expect(panned.selectedLayerIDs.isEmpty && panned.viewExtent.minX == 1)

        sync.agentSetSelection()
        await pan(to: 2)
        #expect(try stored().selectedLayerIDs == [layer.id], "an agent-set selection is published again")

        try await sync.flush(attachSelection: false)
        await pan(to: 3)
        #expect(try stored().selectedLayerIDs.isEmpty)
        try await sync.flush()
        await pan(to: 4)
        #expect(try stored().selectedLayerIDs == [layer.id], "the next attached request restores tracking")
        #expect(state.selectedLayerIDs == [layer.id], "the map's own selection never changed")
    }

}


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
