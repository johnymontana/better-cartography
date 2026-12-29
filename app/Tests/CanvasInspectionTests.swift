// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import Testing

@MainActor
struct CanvasInspectionTests {
    private func frame(_ scale: CGFloat = 2, revision: Int = 0, width: CGFloat = 600) -> CanvasRegistration {
        CanvasRegistration(incarnation: "session", revision: revision, generation: 1,
            size: CGSize(width: width, height: 300), backing: scale,
            extent: ViewExtent(minX: -150, minY: -150, maxX: 150, maxY: 150))
    }

    @Test func backingAffectsIdentityButNotLogicalScaleOrPointer() {
        let one = frame(1), two = frame(2)
        #expect(one != two)
        #expect(one.fitted == two.fitted)
        #expect(one.step == 1)
        #expect(one.coordinate(.zero) == CGPoint(x: -300, y: 150))
        #expect(two.coordinate(CGPoint(x: 301, y: 152)) == CGPoint(x: 1, y: -2))
        #expect(two.coordinate(.zero) == one.coordinate(.zero))
        #expect(frame(width: 150).step == 2)
        #expect(frame(width: 150).coordinate(CGPoint(x: 75, y: 150)) == .zero)
    }

    @Test func boundsUseTheSettledTransformAndDisappearOffscreen() {
        let point = ViewExtent(minX: 100, minY: 90, maxX: 100, maxY: 90)
        let rect = frame().marquee(point)
        #expect(rect == CGRect(x: 392, y: 52, width: 16, height: 16))
        #expect(frame().marquee(ViewExtent(minX: 444, minY: 0, maxX: 455, maxY: 10)) == nil)
        #expect(frame().marquee(point) == frame(1).marquee(point))
    }

    @Test func mapProbeReadsRealImportedFeaturesWithoutChangingHistory() async throws {
        let url = FileManager.default.temporaryDirectory.appendingPathComponent("\(UUID()).geojson")
        try Data(#"{"type":"Feature","properties":{"town":"Center"},"geometry":{"type":"Point","coordinates":[0,0]}}"#.utf8).write(to: url)
        defer { try? FileManager.default.removeItem(at: url) }
        let engine = Engine()
        let layer = try engine.importVector(path: url.path, name: "Towns")
        let before = engine.revision()
        let current = frame(revision: Int(before))
        let probe = try #require(try CanvasProbe.query(engine, frame: current, point: CGPoint(x: 300, y: 150), layers: [layer.id]))
        #expect(probe.hit?.layerId == layer.id)
        #expect(probe.hit?.featureId == 0)
        let selection = CanvasSelection(layer: layer.id, ids: [0], snapshot: nil)
        let box = try #require(try selection.bounds(engine))
        #expect(probe.bounds == box)
        #expect(try CanvasProbe.query(engine, frame: current, point: .zero, layers: [layer.id])?.hit == nil)
        let state = CanvasInspection()
        let overlay = CanvasMarquee(frame: .zero)
        state.overlay = overlay
        state.settle(current, selected: selection, engine: engine) { true }
        state.suspend()
        await state.resolve?.value
        #expect(!state.canZoom && overlay.selection == nil)
        state.settle(current, selected: selection, engine: engine) { true }
        await state.resolve?.value
        #expect(state.canZoom && overlay.selection == current.marquee(box))
        state.inspect(CGPoint(x: 300, y: 150), engine: engine, visible: [layer]) { true }
        state.suspend()
        await state.lookup?.value
        #expect(state.probe == nil && overlay.probe == nil && overlay.selection == nil)
        #expect(engine.revision() == before)
    }

    @Test func filteringTheTableDoesNotWidenOrMoveInspectionScope() {
        let state = DocumentState()
        state.selectedLayerIDs = ["water"]
        state.selectedFeatureLayerID = "water"
        state.selectedFeatureIDs = [17, 29]
        #expect(CanvasSelection.current(state, table: nil)?.ids == [17, 29])
        state.selectedLayerIDs = ["roads"]
        #expect(CanvasSelection.current(state, table: nil) == nil)
    }
}
