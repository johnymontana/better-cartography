// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import Foundation
import Metal
import Testing

/// Frame versus contents mode (#852, board 19): a double-click on a map
/// frame enters contents mode, a drag there pans the frame's map as one
/// `art.frame.set` ("Pan Map") and a pinch zooms it as one ("Zoom Map"),
/// the frame never moves, Escape mid-gesture sends nothing and Escape when
/// idle returns to moving the frame. The project's map view never changes.
/// Synthetic documents only (D-3).
@MainActor @Suite(.serialized)
struct FrameContentsModeTests {
    private struct Fixture {
        let document: MapDocument
        let model: LayoutWorkspaceModel
        let manager: UndoManager
        let page: LayoutPageSummary
        let frame: String
        let geometry: LayoutPageGeometry
        let view: [Double]
    }

    private func extent(_ e: ViewExtent) -> [Double] { [e.minX, e.minY, e.maxX, e.maxY] }

    /// An A4 page at 100 % in a 900 × 1000 pt canvas with one 300 × 200 pt
    /// map frame at (100, 120); each edit its own undo group, as each event
    /// is.
    private func fixture(_ name: String) throws -> Fixture {
        let document = MapDocument()
        let manager = try #require(document.undoManager)
        manager.groupsByEvent = false
        let defaults = try #require(UserDefaults(suiteName: "852-\(name)-\(UUID().uuidString)"))
        let model = LayoutWorkspaceModel(document: document, defaults: defaults)
        model.canvasSize = CGSize(width: 900, height: 1000)
        manager.beginUndoGrouping()
        let page = try #require(model.addPage(.a4, landscape: false))
        manager.endUndoGrouping()
        manager.beginUndoGrouping()
        let frame = try #require(model.addMapFrame())
        manager.endUndoGrouping()
        // A 300 × 200 pt box at (100, 120), with paper all round it.
        manager.beginUndoGrouping()
        #expect(model.setFrameBox(frame, LayoutFrameBoxPatch(origin: [100, 120], size: [300, 200]),
                                  actionName: "Move Map Frame"))
        manager.endUndoGrouping()
        model.pasteboard = LayoutPasteboard(zoom: 1)
        model.deselectAll()
        let geometry = try #require(model.pageGeometry)
        return Fixture(document: document, model: model, manager: manager, page: page, frame: frame,
                       geometry: geometry, view: extent(document.engine.viewExtent()))
    }

    private func step<T>(_ f: Fixture, _ body: () throws -> T) rethrows -> T {
        f.manager.beginUndoGrouping()
        defer { f.manager.endUndoGrouping() }
        return try body()
    }

    /// `art.frame.get` straight from the engine.
    private func record(_ f: Fixture) throws -> LayoutFrameRecord {
        try #require(LayoutFrameRecord.decode(try f.document.engine.artFrameGet(artId: f.frame)))
    }

    private func close(_ v: Double, _ w: Double) -> Bool { abs(v - w) <= 1e-9 * max(1, abs(v), abs(w)) }

    /// Requests a frame through the page canvas and reads the same Metal rendering path it presents.
    /// A fixed crop around the picked road keeps UI handles and selection chrome out of the comparison.
    private func underlayReader(_ f: Fixture, around point: CGPoint) throws -> () throws -> Data {
        let device = try #require(MTLCreateSystemDefaultDevice())
        let queue = try #require(device.makeCommandQueue())
        let renderer = LayoutPageRenderer(engine: f.document.engine, queue: queue)
        let size = f.model.canvasSize
        let descriptor = MTLTextureDescriptor.texture2DDescriptor(
            pixelFormat: .bgra8Unorm, width: Int(size.width), height: Int(size.height), mipmapped: false)
        descriptor.storageMode = .shared
        descriptor.usage = [.renderTarget, .shaderRead]
        let texture = try #require(device.makeTexture(descriptor: descriptor))
        let crop = MTLRegionMake2D(Int(point.x) - 32, Int(point.y) - 24, 64, 48)
        var redraws = 0
        renderer.requestDisplay = { redraws += 1 }
        return {
            let before = redraws
            renderer.request = f.model.drawRequest
            try #require(redraws == before + 1, "The live frame must request a redraw at fixed zoom.")
            let rendered = try renderer.renderArtwork(into: texture, viewSize: size)
            try #require(rendered)
            let fence = try #require(queue.makeCommandBuffer())
            fence.commit()
            fence.waitUntilCompleted()
            try #require(fence.status == .completed)
            var bytes = Data(count: 64 * 48 * 4)
            bytes.withUnsafeMutableBytes { (buffer: UnsafeMutableRawBufferPointer) in
                if let address = buffer.baseAddress {
                    texture.getBytes(address, bytesPerRow: 64 * 4, from: crop, mipmapLevel: 0)
                }
            }
            return bytes
        }
    }

    @Test func frameAnchorsUseTrimPagePointsAndCommitOnlyTheReleasedVertex() async throws {
        let f = try fixture("frame-anchors")
        defer { f.document.close() }
        let file = FileManager.default.temporaryDirectory.appendingPathComponent("\(UUID()).geojson")
        defer { try? FileManager.default.removeItem(at: file) }
        try Data(#"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{"name":"High Route"},"geometry":{"type":"LineString","coordinates":[[-1,0],[1,0]]}}]}"#.utf8).write(to: file)
        step(f) {
            #expect(f.document.performEngineEdit("Import Route") { engine in
                _ = try engine.importVector(path: file.path, name: "High Route")
                return true
            })
            #expect(f.model.setFrame(f.frame, LayoutFramePatch(center: [0, 0], scaleDenominator: 10_000_000, clip: true),
                                     actionName: "Set Route View"))
        }
        f.model.pasteboard = LayoutPasteboard(zoom: 1.5)
        let view = try #require(f.model.pageGeometry)
        #expect(f.model.enterFrameContents(f.frame))
        f.model.beginFrameAnchorEditing()
        let editor = try #require(f.model.activeFrameAnchorEditor)
        #expect(editor.surface == .frame(pageID: f.page.id, frameID: f.frame))
        let box = try #require(f.model.activeFrameContents?.box)
        func inspected() async throws -> AnchorInspection {
            let deadline = ContinuousClock.now + .seconds(30)
            while editor.inspecting, ContinuousClock.now < deadline { try await Task.sleep(for: .milliseconds(10)) }
            return try #require(editor.inspection)
        }
        let middle = view.viewPoint(CGPoint(x: box.midX, y: box.midY))
        f.model.canvasMouseDown(at: middle, shift: false)
        f.model.canvasMouseUp(at: middle)
        let source = try await inspected()
        #expect(source.geometry.scope == "frame:\(f.frame)")
        #expect(source.geometry.representation == nil)
        #expect(editor.drawing(transform: view.viewPoint).clipPath != nil)
        let vertex = try #require(source.drawnDisplay.vertices.first).position
        let start = view.viewPoint(CGPoint(x: vertex.x, y: vertex.y))
        let readUnderlay = try underlayReader(f, around: middle)
        let originalPixels = try readUnderlay()
        let original = f.document.engine.revision()
        f.model.canvasMouseDown(at: start, shift: false)
        #expect(editor.hasDrag)
        f.model.canvasMouseDragged(to: CGPoint(x: start.x, y: start.y + 8), shift: false)
        #expect(f.model.canvasDelete() && f.model.canvasNudge(dx: 1, dy: 0))
        #expect(f.document.engine.revision() == original)
        #expect(f.model.canvasEscape() && !editor.hasDrag)
        f.model.canvasMouseUp(at: start)
        #expect(f.document.engine.revision() == original)
        f.model.canvasMouseDown(at: start, shift: false)
        f.model.canvasMouseDragged(to: CGPoint(x: start.x, y: start.y + 8), shift: false)
        let released = CGPoint(x: start.x, y: start.y + 22)
        step(f) { f.model.canvasMouseUp(at: released) }
        let edited = try await inspected()
        let point = try #require(edited.drawnDisplay.vertices.first).position
        #expect(f.document.engine.revision() == original + 1)
        #expect(abs(point.y - view.pagePoint(released).y) < 0.01)
        #expect(edited.geometry.sourcePath == source.geometry.sourcePath)
        #expect(edited.geometry.representation != nil)
        let mapOnly = try RepresentationInspection.decode(
            f.document.engine.featureGeometryGet(layerId: source.geometry.layerId, key: source.geometry.key, frameId: nil))
        #expect(mapOnly.representation == nil && mapOnly.sourcePath == source.geometry.sourcePath)
        #expect(f.model.activeFrameContents?.box == box)
        #expect(try readUnderlay() != originalPixels)
        f.manager.undo()
        f.document.consumeNativeHistory()
        #expect(try readUnderlay() == originalPixels)
        f.model.canvasMouseDown(at: middle, shift: false)
        #expect(try await inspected().geometry.representation == nil)
    }

    @Test func changingViewToolOrSelectionRetiresFrameAnchors() throws {
        let f = try fixture("retire-frame-anchors")
        defer { f.document.close() }
        #expect(f.model.enterFrameContents(f.frame))
        f.model.beginFrameAnchorEditing()
        let original = try #require(f.model.activeFrameAnchorEditor)
        let revision = f.document.engine.revision()
        f.model.pasteboard = LayoutPasteboard(zoom: 2)
        #expect(original.surface == nil && f.model.activeFrameAnchorEditor == nil)
        f.model.beginFrameAnchorEditing()
        let other = try #require(f.model.activeFrameAnchorEditor)
        f.model.deselectAll()
        f.model.canvasMouseUp(at: .zero)
        #expect(other.surface == nil && f.model.frameContents == nil)
        #expect(f.model.enterFrameContents(f.frame))
        f.model.beginFrameAnchorEditing()
        let last = try #require(f.model.activeFrameAnchorEditor)
        #expect(f.model.chooseTool(.pen))
        #expect(last.surface == nil && f.model.frameContents == nil)
        #expect(f.document.engine.revision() == revision)
    }

    private func drag(_ f: Fixture, from a: CGPoint, to b: CGPoint, steps: Int = 8) {
        f.model.pointerDown(at: f.geometry.viewPoint(a), extend: false)
        for i in 1...steps {
            let t = Double(i) / Double(steps)
            let p = CGPoint(x: Double(a.x) + (Double(b.x) - Double(a.x)) * t,
                            y: Double(a.y) + (Double(b.y) - Double(a.y)) * t)
            f.model.pointerDragged(to: f.geometry.viewPoint(p), constrained: false)
        }
    }

    // MARK: Pure

    @Test func panAndZoomArithmeticKeepsThePointerOnItsMapPoint() {
        // Dragging right and down moves the centre left and up (CRS y up).
        #expect(LayoutFrameContents.pannedCenter([1000, 2000], dxPt: 10, dyPt: 4, unitsPerPoint: 2) == [980, 2008])
        // Twice as large about (0, 0): half the scale, the centre halfway.
        let z = LayoutFrameContents.zoomed(center: [100, 50], scale: 25_000, about: [0, 0], factor: 2)
        #expect(z.center == [50, 25] && z.scale == 12_500)
        // The anchor itself stays put.
        let a = LayoutFrameContents.zoomed(center: [7, 9], scale: 1000, about: [7, 9], factor: 3)
        #expect(a.center == [7, 9])
        #expect(LayoutWorkspaceModel.frameContentsBadge("Main Map")
                == "Editing contents of Main Map — drag pans the map, Escape returns")
    }

    @Test func theLayoutMenuOffersEditMapContents() throws {
        _ = NSApplication.shared
        let menu = MainMenu.build()
        let layout = try #require(menu.items.first { $0.submenu?.title == "Layout" })
        let item = try #require(layout.submenu?.items.first { $0.title == "Edit Map Contents" })
        #expect(item.action == #selector(MapWindowController.editMapContents(_:)))
    }

    // MARK: Through the engine

    /// The issue's click path: double-click the frame ▸ drag (the map pans)
    /// ▸ Escape ▸ drag (the frame moves) ▸ ⌘Z twice.
    @Test func aDragPansTheMapThenEscapeAndTheNextDragMovesTheFrame() throws {
        let f = try fixture("pan")
        defer { f.document.close() }
        let before = try record(f)
        let m = try #require(before.unitsPerPoint)
        #expect(m > 0)
        let inside = CGPoint(x: before.x + before.width / 2, y: before.y + before.height / 2)

        // Double-click enters contents mode on the frame and selects it.
        #expect(f.model.canvasDoubleClick(at: f.geometry.viewPoint(inside)))
        #expect(f.model.activeFrameContents?.frameID == f.frame)
        #expect(f.document.state.selectedArtIDs == [f.frame])
        let idle = f.model.overlayDrawing(f.geometry)
        #expect(idle.contentsEdge == f.geometry.viewRect(CGRect(x: before.x, y: before.y,
                                                                 width: before.width, height: before.height)))
        #expect(idle.handles.isEmpty && idle.preview == nil, "no handles in contents mode")

        // Drag 40 pt right and 25 pt down: nothing reaches the engine until
        // the button comes up.
        let revision = f.document.engine.revision()
        let target = CGPoint(x: Double(inside.x) + 40, y: Double(inside.y) + 25)
        drag(f, from: inside, to: target)
        #expect(f.document.engine.revision() == revision)
        #expect(f.model.overlayDrawing(f.geometry).preview != nil, "the shifted outline")
        #expect(f.model.activeFrameContents?.readout != nil, "the live readout")
        step(f) { #expect(f.model.pointerUp()) }
        #expect(f.document.engine.revision() == revision + 1, "one art.frame.set")
        #expect(f.manager.undoActionName == "Pan Map")
        let panned = try record(f)
        #expect(close(panned.center[0], before.center[0] - 40 * m))
        #expect(close(panned.center[1], before.center[1] + 25 * m))
        #expect(panned.transform == before.transform, "the frame never moves")
        #expect(panned.scaleDenominator == before.scaleDenominator)
        #expect(f.model.activeFrameContents?.center == panned.center, "contents mode follows the new centre")

        // An unmoved press sends nothing.
        f.model.pointerDown(at: f.geometry.viewPoint(inside), extend: false)
        #expect(f.model.pointerUp())
        #expect(f.document.engine.revision() == revision + 1)

        // Escape mid-drag: the gesture goes and nothing is sent.
        drag(f, from: inside, to: target)
        #expect(f.model.escape())
        #expect(f.model.activeFrameContents != nil && f.model.activeFrameContents?.gesture == nil)
        f.model.pointerDragged(to: f.geometry.viewPoint(CGPoint(x: 10, y: 10)), constrained: false)
        #expect(f.model.pointerUp())
        #expect(f.document.engine.revision() == revision + 1 && f.manager.undoActionName == "Pan Map")
        #expect(try record(f).center == panned.center)

        // Escape when idle leaves contents mode; the frame stays selected.
        #expect(f.model.escape())
        #expect(f.model.frameContents == nil && f.document.state.selectedArtIDs == [f.frame])

        // The next drag moves the frame.
        drag(f, from: inside, to: CGPoint(x: Double(inside.x) + 30, y: Double(inside.y)))
        step(f) { #expect(f.model.pointerUp()) }
        #expect(f.manager.undoActionName == "Move Artwork")
        let moved = try record(f)
        #expect(moved.x == before.x + 30 && moved.center == panned.center)

        // ⌘Z: the frame returns to its place; again: the centre is restored
        // and the frame stays where it is.
        f.manager.undo(); f.document.consumeNativeHistory()
        let unmoved = try record(f)
        #expect(unmoved.transform == before.transform && unmoved.center == panned.center)
        f.manager.undo(); f.document.consumeNativeHistory()
        let restored = try record(f)
        #expect(restored.center == before.center && restored.transform == before.transform)

        // The Map workspace's view never moved.
        #expect(extent(f.document.engine.viewExtent()) == f.view)
    }

    @Test func aPressOutsideTheFrameLeavesContentsModeAndIsAnOrdinaryPress() throws {
        let f = try fixture("outside")
        defer { f.document.close() }
        let frame = try record(f)
        #expect(f.model.enterFrameContents(f.frame))
        let revision = f.document.engine.revision()
        // On the paper above the frame (inside the top margin).
        f.model.pointerDown(at: f.geometry.viewPoint(CGPoint(x: frame.x + 10, y: frame.y / 2)), extend: false)
        #expect(f.model.frameContents == nil)
        #expect(f.model.drag != nil, "the press goes on as a marquee")
        #expect(f.model.pointerUp())
        #expect(f.document.state.selectedArtIDs.isEmpty)
        #expect(f.document.engine.revision() == revision)
    }

    @Test func aLockedFrameRefusesContentsMode() throws {
        let f = try fixture("locked")
        defer { f.document.close() }
        let frame = try record(f)
        step(f) { #expect(f.document.performEngineEdit("Lock") { try $0.artSetLocked(artId: f.frame, locked: true) }) }
        let inside = CGPoint(x: frame.x + frame.width / 2, y: frame.y + frame.height / 2)
        #expect(!f.model.canvasDoubleClick(at: f.geometry.viewPoint(inside)))
        #expect(f.model.frameContents == nil)
        #expect(f.model.errorMessage?.contains("locked") == true)
        f.model.selectItems([f.frame])
        #expect(!f.model.canEditMapContents)
        #expect(!f.model.canvasReturn())
        #expect(!f.model.toggleFrameContents() && f.model.frameContents == nil)
    }

    /// A fitted frame (#850) is sent its shown scale with the new centre: it
    /// becomes a fixed scale where it was.
    @Test func aFittedFrameBecomesFixedAtItsShownScale() throws {
        let f = try fixture("fit")
        defer { f.document.close() }
        let start = try record(f)
        let fit = start.extent.map { String($0) }.joined(separator: ",")
        step(f) {
            #expect(f.document.performEngineEdit("Fit") {
                try $0.artFrameSet(artId: f.frame, patchJson: "{\"fit_extent\":[\(fit)]}")
            })
        }
        let fitted = try record(f)
        #expect(fitted.scalePolicy == "fit_extent")
        let m = try #require(fitted.unitsPerPoint)
        let inside = CGPoint(x: fitted.x + fitted.width / 2, y: fitted.y + fitted.height / 2)
        #expect(f.model.canvasDoubleClick(at: f.geometry.viewPoint(inside)))
        drag(f, from: inside, to: CGPoint(x: Double(inside.x) - 20, y: Double(inside.y)))
        step(f) { #expect(f.model.pointerUp()) }
        #expect(f.manager.undoActionName == "Pan Map")
        let panned = try record(f)
        #expect(panned.scalePolicy == "fixed" && panned.scaleDenominator == fitted.scaleDenominator)
        #expect(close(panned.center[0], fitted.center[0] + 20 * m) && close(panned.center[1], fitted.center[1]))
        #expect(panned.transform == fitted.transform)
    }

    @Test func aPinchIsOneZoomStepThatKeepsTheAnchorsMapPoint() throws {
        let f = try fixture("pinch")
        defer { f.document.close() }
        let before = try record(f)
        f.model.selectItems([f.frame])
        #expect(f.model.canvasReturn(), "Return on one selected frame enters contents mode")
        let session = try #require(f.model.activeFrameContents)
        let anchor = CGPoint(x: before.x + before.width / 4, y: before.y + before.height / 3)
        let anchorMap = session.mapPoint(anchor)
        let at = f.geometry.viewPoint(anchor)
        let pasteboard = f.model.pasteboard
        let revision = f.document.engine.revision()

        step(f) {
            f.model.canvasMagnify(by: 0, at: at, phase: .began)
            f.model.canvasMagnify(by: 0.5, at: at, phase: .changed)
            #expect(f.document.engine.revision() == revision, "nothing while the pinch runs")
            #expect(f.model.overlayDrawing(f.geometry).preview != nil)
            f.model.canvasMagnify(by: 0.2, at: at, phase: .changed)
            f.model.canvasMagnify(by: 0, at: at, phase: .ended)
        }
        #expect(f.document.engine.revision() == revision + 1, "one art.frame.set")
        #expect(f.manager.undoActionName == "Zoom Map")
        #expect(f.model.pasteboard == pasteboard, "the pasteboard did not zoom")
        let zoomed = try record(f)
        let factor = 1.5 * 1.2
        #expect(close(zoomed.scaleDenominator, before.scaleDenominator / factor))
        #expect(zoomed.transform == before.transform)
        let after = try #require(f.model.activeFrameContents)
        let back = after.mapPoint(anchor)
        #expect(abs(back[0] - anchorMap[0]) < 1e-6 * max(1, abs(anchorMap[0])))
        #expect(abs(back[1] - anchorMap[1]) < 1e-6 * max(1, abs(anchorMap[1])))

        // Escape mid-pinch drops it; the rest of that pinch is swallowed.
        f.model.canvasMagnify(by: 0, at: at, phase: .began)
        f.model.canvasMagnify(by: 0.3, at: at, phase: .changed)
        #expect(f.model.escape())
        f.model.canvasMagnify(by: 0.3, at: at, phase: .changed)
        f.model.canvasMagnify(by: 0, at: at, phase: .ended)
        #expect(f.document.engine.revision() == revision + 1 && f.model.pasteboard == pasteboard)

        // A pinch outside the frame zooms the pasteboard, as before.
        let paper = f.geometry.viewPoint(CGPoint(x: 5, y: 5))
        f.model.canvasMagnify(by: 0, at: paper, phase: .began)
        f.model.canvasMagnify(by: 0.25, at: paper, phase: .changed)
        f.model.canvasMagnify(by: 0, at: paper, phase: .ended)
        #expect(f.model.pasteboard != pasteboard && f.document.engine.revision() == revision + 1)

        // ⌘Z restores the scale and the centre.
        f.manager.undo(); f.document.consumeNativeHistory()
        let restored = try record(f)
        #expect(restored.scaleDenominator == before.scaleDenominator && restored.center == before.center)
        #expect(extent(f.document.engine.viewExtent()) == f.view)
    }

    @Test func arrowKeysPanTheMapOneStepEachAndNeverNudgeTheFrame() throws {
        let f = try fixture("arrows")
        defer { f.document.close() }
        let before = try record(f)
        let m = try #require(before.unitsPerPoint)
        // Outside contents mode an arrow nudges the frame.
        f.model.selectItems([f.frame])
        step(f) { #expect(f.model.canvasNudge(dx: 1, dy: 0)) }
        #expect(f.manager.undoActionName == "Move Artwork")
        #expect(try record(f).x == before.x + 1)
        f.manager.undo(); f.document.consumeNativeHistory()

        #expect(f.model.toggleFrameContents())
        let revision = f.document.engine.revision()
        step(f) { #expect(f.model.canvasNudge(dx: 1, dy: 0)) }
        step(f) { #expect(f.model.canvasNudge(dx: 0, dy: -10)) } // Shift-↑
        #expect(f.document.engine.revision() == revision + 2, "one step per press")
        #expect(f.manager.undoActionName == "Pan Map")
        let panned = try record(f)
        #expect(close(panned.center[0], before.center[0] - m) && close(panned.center[1], before.center[1] - 10 * m))
        #expect(panned.transform == before.transform)
        // Done (the inspector's button, the menu item) leaves the mode.
        #expect(f.model.toggleFrameContents() && f.model.frameContents == nil)
        #expect(extent(f.document.engine.viewExtent()) == f.view)
    }

    @Test func enteringFrameContentsRetiresThePageShapeTool() throws {
        let f = try fixture("from-ellipse")
        defer { f.document.close() }
        f.model.selectItems([f.frame])
        #expect(f.model.chooseTool(.ellipse))
        let inside = f.geometry.viewPoint(CGPoint(x: 190, y: 170))
        f.model.canvasMouseDown(at: inside, shift: false)
        #expect(f.model.shapeDraft != nil)
        let revision = f.document.engine.revision()
        #expect(f.model.toggleFrameContents())
        #expect(f.model.tool == .select && f.model.shapeDraft == nil)
        #expect(!f.model.canvasReturn())
        f.model.canvasMouseDown(at: inside, shift: false)
        #expect(f.model.activeFrameContents?.gesture != nil && f.model.shapeDraft == nil)
        f.model.canvasMouseUp(at: inside)
        f.model.beginFrameAnchorEditing()
        #expect(!f.model.canvasReturn())
        #expect(f.document.engine.revision() == revision)
    }

    @Test func anotherToolPageOrSelectionLeavesContentsMode() throws {
        let f = try fixture("leave")
        defer { f.document.close() }
        #expect(f.model.enterFrameContents(f.frame))
        f.model.tool = .pen
        #expect(f.model.frameContents == nil)
        f.model.tool = .select

        #expect(f.model.enterFrameContents(f.frame))
        f.model.deselectAll()
        #expect(f.model.activeFrameContents == nil)
        f.model.refreshFrameContents()
        #expect(f.model.frameContents == nil)

        #expect(f.model.enterFrameContents(f.frame))
        let other = try #require(step(f) { f.model.addPage(.a4, landscape: true) })
        #expect(f.model.selectedPage?.id == other.id && f.model.frameContents == nil)
        f.model.select(f.page.id)

        // Undoing the frame's creation ends contents mode on refresh.
        #expect(f.model.enterFrameContents(f.frame))
        f.manager.undo(); f.document.consumeNativeHistory() // the second page
        f.manager.undo(); f.document.consumeNativeHistory() // the frame's box
        #expect(f.model.activeFrameContents != nil)
        f.model.refreshFrameContents()
        let added = try record(f)
        #expect(f.model.activeFrameContents?.box == CGRect(x: added.x, y: added.y, width: added.width, height: added.height),
                "contents mode follows the frame's box as the engine holds it")
        f.manager.undo(); f.document.consumeNativeHistory() // the frame
        f.model.pruneSelection(); f.model.refreshFrameContents()
        #expect(f.model.frameContents == nil)
    }
}
