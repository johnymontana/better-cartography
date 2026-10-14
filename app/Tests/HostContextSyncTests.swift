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

    @Test func thePayloadReachesTheEngineAndHostSelectionGet() throws {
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
        #expect(sync.push(payload))
        #expect(!sync.push(payload), "an equal payload is not pushed again")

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
        #expect(sync.lastPushed?.selectedLayerIDs == [])
        #expect(engine.hostContextJson() != nil, "pushed on start")

        state.selectedLayerIDs = [layer.id]
        for _ in 0..<100 where sync.lastPushed?.selectedLayerIDs != [layer.id] {
            try await Task.sleep(for: .milliseconds(10))
        }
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
        for _ in 0..<100 where sync.lastPushed?.revision != engine.revision() {
            try await Task.sleep(for: .milliseconds(10))
        }
        #expect(sync.lastPushed?.revision == engine.revision())
        // The engine kept what was selected as a stale reference.
        let selection = try object(try engine.invoke(operationId: "host.selection.get", argumentsJson: "{}",
                                                     expectedRevision: nil, idempotencyKey: nil))
        let result = try #require(selection["result"] as? [String: Any])
        #expect((result["stale"] as? [Any])?.isEmpty == false)
    }
}
