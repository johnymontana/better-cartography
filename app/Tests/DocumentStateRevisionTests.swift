// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import Testing

/// `DocumentState.revision` is the engine's project revision (#496), not a
/// counter of refreshes.
@MainActor
struct DocumentStateRevisionTests {
    @Test func refreshReportsTheEngineRevision() throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: directory) }
        let data = directory.appendingPathComponent("square.geojson")
        try Data(#"""
        {"type":"FeatureCollection","features":[{"type":"Feature","properties":{},
        "geometry":{"type":"Polygon","coordinates":[[[0,0],[1,0],[1,1],[0,1],[0,0]]]}}]}
        """#.utf8).write(to: data)

        let engine = Engine()
        let state = DocumentState()
        state.refresh(from: engine)
        #expect(state.revision == 0)
        let layer = try engine.importVector(path: data.path, name: "Square")
        state.refresh(from: engine)
        #expect(state.revision == 1)
        try engine.setLayerVisibility(id: layer.id, visible: false)
        state.refresh(from: engine)
        #expect(state.revision == Int(engine.revision()))
        #expect(state.revision == 2)

        // A refresh that commits nothing keeps the revision but still bumps
        // the refresh generation the canvas and terrain views follow.
        let generation = state.refreshGeneration
        state.refresh(from: engine)
        #expect(state.revision == 2)
        #expect(state.refreshGeneration == generation &+ 1)

        _ = try engine.undo()
        state.refresh(from: engine)
        #expect(state.revision == 3, "an undo is a new revision")
    }

    @Test func forkingTheIdentityKeepsTheOriginalAsParent() throws {
        let engine = Engine()
        let original = engine.documentId()
        #expect(engine.parentDocumentId() == nil)
        let copy = try engine.forkDocumentIdentity()
        #expect(copy != original)
        #expect(engine.documentId() == copy)
        #expect(engine.parentDocumentId() == original)
        #expect(!engine.canUndo())
    }
}
