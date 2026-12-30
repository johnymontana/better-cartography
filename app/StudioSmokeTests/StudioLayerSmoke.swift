// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import XCTest
@testable import BetterCartography

extension StudioSmokeTests {
    @MainActor
    func testStudioLayers() async throws {
        let sample = try await StudioSample.open()
        let doc = sample.document
        defer { doc.close() }
        let id = sample.rivers
        let original = doc.engine.listLayers()
        try await sample.resize(1280, 800)
        let match = LayerNode.matching(LayerNode.tree(original), query: "riv")
        XCTAssertEqual(match.flatMap(\.flattened).map(\.id), [id])
        let history = try XCTUnwrap(doc.undoManager)
        let above = try XCTUnwrap(LayerNode.neighbor(of: id, in: original, offset: -1))
        doc.dropLayer(id, on: above, placement: .before)
        try await sample.settle()
        XCTAssertEqual(history.undoActionName, "Move Layer")
        XCTAssertEqual(doc.state.selectedLayerID, id)
        XCTAssertEqual(LayerNode.neighbor(of: id, in: doc.engine.listLayers(), offset: 1), above)
        XCTAssertTrue(doc.performEngineEdit("Protect Layer from Assistant") {
            try $0.setLayerAssistantProtected(id: id, protected: true)
        })
        try await sample.settle()
        XCTAssertTrue(doc.performEngineEdit("Rename Layer") {
            try $0.renameLayer(id: id, name: "Headwaters")
        })
        try await sample.settle()
        XCTAssertTrue(doc.state.isProtectedFromAssistant(id))
        XCTAssertFalse(doc.state.isLocked(id))
        XCTAssertEqual(doc.state.layers.first(where: { $0.id == id })?.name, "Headwaters")
        try await sample.capture("layers")
        try await sample.resize(800, 500)
        if !sample.controller.isLayersVisible { sample.controller.toggleLayersSidebar(nil) }
        try await sample.settle()
        XCTAssertTrue(sample.controller.isLayersVisible)
        XCTAssertEqual(doc.state.selectedLayerID, id)
        try await sample.capture("layers-compact")
        history.undo()
        try await sample.settle()
        XCTAssertEqual(doc.state.layers.first(where: { $0.id == id })?.name, "Rivers")
        history.undo()
        try await sample.settle()
        history.undo()
        try await sample.settle()
        XCTAssertEqual(doc.engine.listLayers(), original)
    }
}
