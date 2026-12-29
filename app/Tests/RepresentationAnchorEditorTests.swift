// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import Testing

@MainActor @Suite(.serialized)
struct RepresentationAnchorEditorTests {
  private func road(_ document: MapDocument) throws -> String {
    let temp = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
    try FileManager.default.createDirectory(at: temp, withIntermediateDirectories: true)
    defer { try? FileManager.default.removeItem(at: temp) }
    let url = temp.appendingPathComponent("High Route.geojson")
    try Data(
      #"""
      {"type":"FeatureCollection","features":[{"type":"Feature","properties":{"name":"High Route"},
      "geometry":{"type":"LineString","coordinates":[[-114,46],[-112,46],[-110,46]]}}]}
      """#.utf8
    ).write(to: url)
    _ = try document.engine.setCrs(crs: "EPSG:4326")
    let layer = try document.engine.importVector(path: url.path, name: "High Route")
    try document.engine.setViewExtent(
      extent: ViewExtent(minX: -115, minY: 45, maxX: -109, maxY: 47))
    document.changed()
    return layer.id
  }
  private func select(_ editor: RepresentationAnchorEditor) async throws -> AnchorInspection {
    editor.retire()
    editor.activate(.map(width: 600, height: 200))
    // This endpoint remains fixed when the middle vertex moves.
    editor.down(CGPoint(x: 100, y: 100))
    await editor.pending?.value
    return try #require(editor.inspection)
  }

  @Test func anchorKeyboardNudgeMovesOnlyInkAndRejectsInvalidUnits() async throws {
    let document = MapDocument()
    defer { document.close() }
    _ = try road(document)
    let editor = RepresentationAnchorEditor(document: document)
    let initial = try await select(editor)
    let before = document.engine.revision()
    #expect(editor.scopeName.contains("All scales"))
    #expect(editor.space.contains("pt"))
    #expect(editor.space.contains(initial.geometry.crs.name))
    #expect(editor.selectVertex(1))
    #expect(!editor.selectVertex(-1))
    #expect(!editor.selectVertex(Int.max))
    editor.nudge(dx: .nan, dy: 0)
    #expect(document.engine.revision() == before)
    editor.nudge(dx: 0, dy: -1)
    await editor.pending?.value
    let moved = try #require(editor.inspection)
    #expect(document.engine.revision() == before + 1)
    #expect(moved.geometry.sourcePath == initial.geometry.sourcePath)
    let delta = moved.drawnDisplay.vertices[1].position.y - initial.drawnDisplay.vertices[1].position.y
    #expect(abs(delta + 1) < 0.00001)
    #expect(moved.drawnDisplay.vertices[0].position == initial.drawnDisplay.vertices[0].position)
    #expect(editor.selectedIndex == 1)
    editor.place(x: "NaN", y: "-")
    #expect(document.engine.revision() == before + 1)
    editor.place(x: "304.25", y: "102.5")
    await editor.pending?.value
    let positioned = try #require(editor.inspection?.drawnDisplay.vertices[1].position)
    #expect(abs(positioned.x - 304.25) < 0.00001)
    #expect(abs(positioned.y - 102.5) < 0.00001)
    #expect(try document.engine.undo() != nil)
    #expect(try document.engine.undo() != nil)
    let restored = try RepresentationInspection.decode(document.engine.featureGeometryGet(
      layerId: initial.geometry.layerId, key: initial.geometry.key, frameId: nil))
    #expect(restored.representation == nil)
  }

  @Test func dragPreviewCancelSnapResetAndUndoUseTheDrawnFeature() async throws {
    let document = MapDocument()
    defer { document.close() }
    let id = try road(document)
    let e = RepresentationAnchorEditor(document: document)
    let initial = try await select(e)
    let key = initial.geometry.key
    #expect(initial.geometry.layerId == id)
    let source = initial.geometry.sourcePath
    let from = try #require(initial.drawnDisplay.vertices.dropFirst().first?.position)
    #expect(abs(from.x - 300) < 0.01 && abs(from.y - 100) < 0.01)
    let start = CGPoint(x: from.x, y: from.y)
    let end = CGPoint(x: from.x, y: from.y - 40)
    let originalRevision = document.engine.revision()
    e.down(start)
    e.drag(to: end)
    #expect(e.hasDrag)
    #expect(e.drawing { $0 }.selected == [end])
    #expect(e.drawing { $0 }.sourceOutline != nil)
    #expect(document.engine.revision() == originalRevision)
    #expect(e.cancel())
    #expect(e.drawing { $0 }.selected == [start])
    #expect(document.engine.revision() == originalRevision)

    e.down(start)
    e.drag(to: CGPoint(x: end.x, y: end.y + 3))
    e.up(at: end)
    await e.pending?.value
    let moved = try #require(e.inspection)
    #expect(document.engine.revision() == originalRevision + 1)
    #expect(moved.geometry.sourcePath == source)
    #expect(moved.geometry.representation?.path != source)
    #expect((moved.deviationM ?? 0) > 0)
    #expect(abs(moved.drawnDisplay.vertices[1].position.y - end.y) < 0.001)
    // Snap to the source vertex from several display points away.
    e.down(end)
    e.drag(to: CGPoint(x: start.x + 4, y: start.y))
    #expect(e.drawing { $0 }.selected == [start])
    e.up()
    await e.pending?.value
    let snapped = try #require(e.inspection)
    #expect(snapped.geometry.representation?.path == source || snapped.geometry.origin == "source")
    // Undo the snap in the engine: the first displacement is still there.
    #expect(try document.engine.undo() != nil)
    let restored = try RepresentationInspection.decode(
      document.engine.featureGeometryGet(layerId: id, key: key, frameId: nil))
    #expect(
      restored.sourcePath == source
        && restored.representation?.path == moved.geometry.representation?.path)
    _ = try await select(e)
    e.reset()
    await e.pending?.value
    #expect(e.inspection?.geometry.origin == "source")
    #expect(e.inspection?.geometry.sourcePath == source)
  }

  @Test func changingModeChromeKeepsTheAnchorButReprojectsItBeforeHitTesting() async throws {
    let document = MapDocument()
    defer { document.close() }
    _ = try road(document)
    let editor = RepresentationAnchorEditor(document: document, followsCanvasFrames: true)
    let original = try await select(editor)
    let center = CGPoint(x: 300, y: 100)
    editor.down(center)
    editor.up(at: center)
    #expect(editor.selectedIndex == 1)
    for height in [158, 200] {
      let surface = RepresentationAnchorSurface.map(width: 600, height: height)
      editor.activate(surface)
      #expect(editor.drawing { $0 }.isEmpty)
      editor.down(center)
      #expect(!editor.hasDrag)
      editor.settleCanvasFrame(surface)
      await editor.pending?.value
      let current = try #require(editor.inspection)
      #expect(current.geometry.identity == original.geometry.identity)
      #expect(editor.selectedIndex == 1)
      #expect(abs(current.drawnDisplay.vertices[1].position.y - Double(height) / 2) < 0.001)
      #expect(document.engine.revision() == original.geometry.revision)
    }
  }

  @Test func asynchronousRedrawKeepsSelectionAfterTheEditorsOwnDrag() async throws {
    let document = MapDocument()
    defer { document.close() }
    _ = try road(document)
    let editor = RepresentationAnchorEditor(document: document, followsCanvasFrames: true)
    let selected = try await select(editor)
    editor.down(CGPoint(x: 300, y: 100))
    editor.up(at: CGPoint(x: 316, y: 69))
    let revision = document.engine.revision()
    #expect(revision == selected.geometry.revision + 1)
    // The transient frame still presents the old revision. Hide the handles
    // and refuse input until Metal presents the matching display list.
    editor.suspendCanvasFrame()
    #expect(editor.drawing { $0 }.isEmpty)
    editor.down(CGPoint(x: 300, y: 100))
    #expect(!editor.hasDrag && document.engine.revision() == revision)
    editor.settleCanvasFrame(.map(width: 600, height: 200))
    await editor.pending?.value
    let moved = try #require(editor.inspection)
    #expect(moved.geometry.key == selected.geometry.key && moved.geometry.revision == revision)
    #expect(moved.geometry.sourcePath == selected.geometry.sourcePath)
    #expect(abs(moved.drawnDisplay.vertices[1].position.y - 69) < 0.001)
    #expect(!editor.drawing { $0 }.isEmpty)
  }

  @Test func snappingADisplacedRoadKeepsTheHandleOnTheVisibleSource() async throws {
    let document = MapDocument()
    defer { document.close() }
    let id = try road(document)
    let editor = RepresentationAnchorEditor(document: document)
    let initial = try await select(editor)
    _ = try document.engine.featureOverrideSet(
      layerId: id, key: initial.geometry.key, frameId: nil, patchJson: #"{"offset_pt":[24,8]}"#)
    editor.retire()
    editor.activate(.map(width: 600, height: 200))
    editor.down(CGPoint(x: 224, y: 108))
    await editor.pending?.value
    let displaced = try #require(editor.inspection)
    let start = displaced.drawnDisplay.vertices[1].position
    let target = displaced.sourceDisplay.vertices[1].position
    #expect(abs(start.x - target.x - 24) < 0.01)
    let snapPoint = CGPoint(x: target.x, y: target.y)
    editor.down(CGPoint(x: start.x, y: start.y))
    editor.drag(to: CGPoint(x: target.x + 1, y: target.y))
    #expect(editor.drawing { $0 }.selected == [snapPoint])
    editor.up()
    await editor.pending?.value
    let saved = try #require(editor.inspection)
    let rendered = saved.drawnDisplay.vertices[1].position
    #expect(hypot(rendered.x - target.x, rendered.y - target.y) < 0.01)
    #expect(saved.geometry.sourcePath == initial.geometry.sourcePath)
    #expect(saved.drawnDisplay.vertices[0].position == displaced.drawnDisplay.vertices[0].position)
  }

  @Test func clipHolesAndCurvesSurvivePageZoom() throws {
    let decoder = JSONDecoder()
    decoder.keyDecodingStrategy = .convertFromSnakeCase
    // Inner and outer loops have the same direction: only even/odd leaves a hole.
    let clip = try decoder.decode(RepresentationAnchorClip.self, from: Data(#"""
      {"even_odd":true,"commands":[{"move":[0,0]},{"line":[20,0]},
        {"quad":[[32,10],[20,20]]},{"cubic":[[16,20],[4,20],[0,20]]},"close",
        {"move":[6,6]},{"line":[14,6]},{"line":[14,14]},{"line":[6,14]},"close"]}
      """#.utf8))
    #expect(clip.contains(CGPoint(x: 24, y: 10)))
    #expect(!clip.contains(CGPoint(x: 10, y: 10)))
    #expect(!clip.contains(CGPoint(x: 31, y: 10)))
    let zoomed = clip.transformed { CGPoint(x: 100 + 2 * $0.x, y: 40 + 2 * $0.y) }
    #expect(zoomed.contains(CGPoint(x: 148, y: 60)))
    #expect(!zoomed.contains(CGPoint(x: 120, y: 60)))
    // Both the frame and the ancestor must mask the overlay; test the actual
    // layer chain, including the fill rule that cuts out the inner loop.
    var drawing = LayoutNodeDrawing()
    drawing.clipPath = CGPath(rect: CGRect(x: 100, y: 40, width: 44, height: 40), transform: nil)
    drawing.ancestorClips = [zoomed]
    let view = LayoutNodeOverlayView(frame: CGRect(x: 0, y: 0, width: 200, height: 120))
    view.show(drawing)
    let frame = try #require(view.layer?.mask as? CAShapeLayer)
    let ancestor = try #require(frame.mask as? CAShapeLayer)
    #expect(frame.path == drawing.clipPath)
    #expect(ancestor.path == zoomed.path && ancestor.fillRule == .evenOdd)
  }

  @Test func lockingAfterPressRejectsTheMouseUpAndKeepsTheSource() async throws {
    let document = MapDocument()
    defer { document.close() }
    let id = try road(document)
    let e = RepresentationAnchorEditor(document: document)
    let initial = try await select(e)
    e.down(CGPoint(x: 300, y: 100))
    #expect(e.hasDrag)
    _ = try document.engine.setLayerLocked(id: id, locked: true)
    let revision = document.engine.revision()
    e.up(at: CGPoint(x: 300, y: 50))
    #expect(document.engine.revision() == revision)
    let unchanged = try RepresentationInspection.decode(
      document.engine.featureGeometryGet(layerId: id, key: initial.geometry.key, frameId: nil))
    #expect(unchanged.representation == nil)
    #expect(unchanged.sourcePath == initial.geometry.sourcePath)
    e.retire()
    let locked = try await select(e)
    #expect(locked.editBlocked != nil)
    e.down(CGPoint(x: 300, y: 100))
    #expect(!e.hasDrag)
    #expect(e.message != nil)
  }
}
