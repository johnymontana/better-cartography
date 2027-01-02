// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import Testing

@MainActor @Suite(.serialized)
struct LayoutTerrainFrameTests {
    private let item = LayoutArtItem(id: "ridge", name: "Ridge", transform: [0, 1, -1, 0, 300, 20],
                                     boundsPt: [200, 20, 300, 220], kind: .terrainFrame)
    private let camera = SceneCamera(targetEM: 120, targetNM: 400, targetHM: 32, headingDeg: 350,
                                   depressionDeg: 35, widthM: 6000, pivotM: 32, exaggeration: 1)

    private func frame(locked: Bool = false, missing: Bool = false) -> TerrainFrameInfo {
        TerrainFrameInfo(artId: item.id, pageId: "page", sceneId: "scene", viewId: "west",
                         sceneName: "Range", viewName: missing ? nil : "West", width: 200, height: 100, revision: 1,
                         pose: missing ? nil : SavedViewPose(camera: camera, crop: nil, showColors: true),
                         problem: missing ? "Choose a replacement view." : nil, viewLocked: locked, localCamera: false,
                         requiredFeatureIds: [])
    }

    @Test func rotatedDragAndPinchOnlyProposeLocalCameras() throws {
        _ = NSApplication.shared
        let document = MapDocument()
        defer { document.close() }
        let engine = document.engine, revision = engine.revision()
        var contents = try #require(LayoutFrameContents(terrain: frame(), item: item, items: [item], epoch: "test"))
        let middle = CGPoint(x: 250, y: 120)
        #expect(contents.contains(CGPoint(x: 250, y: 30)))
        #expect(!contents.contains(CGPoint(x: 160, y: 120)))
        contents.beginPan(at: middle, thresholdPt: 3)
        contents.pan(to: CGPoint(x: 250, y: 121))
        let still = try contents.movedCamera(engine)
        #expect(still == nil)
        contents.pan(to: CGPoint(x: 250, y: 130))
        contents.draftCamera = try contents.movedCamera(engine)
        contents.pan(to: CGPoint(x: 250, y: 160))
        let orbit = try #require(try contents.movedCamera(engine))
        #expect(abs(orbit.headingDeg - 26) < 1e-7)
        #expect(orbit.targetEM == camera.targetEM)
        contents.terrainPanning = true
        let pan = try #require(try contents.movedCamera(engine))
        #expect(pan.headingDeg == camera.headingDeg)
        #expect(pan.targetEM != camera.targetEM || pan.targetNM != camera.targetNM)
        contents.end()
        #expect(contents.draftCamera == nil)
        contents.beginZoom(at: middle)
        contents.zoom(by: 0.5)
        let zoom = try #require(try contents.movedCamera(engine))
        #expect(zoom.widthM == 4000)
        #expect(contents.terrain?.pose?.camera == camera)
        #expect(engine.revision() == revision)
    }

    @Test func unavailableAndLockedFramesDoNotEnterContents() {
        for blocked in [frame(locked: true), frame(missing: true)] {
            #expect(LayoutFrameContents(terrain: blocked, item: item, items: [item], epoch: "test") == nil)
        }
        let locked = LayoutArtItem(id: item.id, name: item.name, locked: true, boundsPt: item.boundsPt, kind: .terrainFrame)
        #expect(LayoutFrameContents(terrain: frame(), item: locked, items: [locked], epoch: "test") == nil)
    }

    @Test func drawingIsDismissedBeforeSelectionAndDoesNotEdit() throws {
        _ = NSApplication.shared
        let document = MapDocument()
        defer { document.close() }
        let model = LayoutWorkspaceModel(document: document)
        _ = try #require(model.addPage(.a4, landscape: true))
        let origin = try #require(model.gestureOrigin())
        model.terrainPlacement = TerrainPlacement(origin: origin, scene: "scene", view: "west", map: nil)
        #expect(!model.canSwitchSheet)
        #expect(model.canvasEscape())
        #expect(model.terrainPlacement == nil)
        #expect(model.canSwitchSheet)
        #expect(document.engine.revision() == origin.revision)
    }
}
