// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine
import Foundation
import MetalKit
import Testing

/// The Layout canvas (#843): the page's artwork as the engine compiles it
/// for export, redrawn on page changes only, placed on the pasteboard by the
/// geometry the guides use, and kept by save and reopen.
@MainActor @Suite(.serialized)
struct LayoutCanvasTests {
    private let type = "com.bettercartography.bcarto.project"

    private func defaults(_ name: String) throws -> UserDefaults {
        try #require(UserDefaults(suiteName: "843-\(name)-\(UUID().uuidString)"))
    }

    private func json(_ object: [String: Any]) throws -> String {
        let data = try JSONSerialization.data(withJSONObject: object, options: [.sortedKeys])
        return try #require(String(data: data, encoding: .utf8))
    }

    /// An A4 page with #837's rectangle (50 × 30 mm at 20/20 mm) and an open
    /// path, each added as one undo step through the document.
    private func pageWithArtwork(_ model: LayoutWorkspaceModel) throws -> LayoutPageSummary {
        let page = try #require(model.addPage(.a4, landscape: false))
        let mm = LayoutUnits.pointsPerMillimetre
        let rect = try json(["at_pt": [20 * mm, 20 * mm], "size_pt": [50 * mm, 30 * mm], "fill": "#cc3333"])
        let path = try json(["svg_d": "M110 300 C140 290 160 330 190 300", "stroke": "#000000"])
        #expect(model.document.performEngineEdit("Add Rectangle") { _ = try $0.artAddRect(pageId: page.id, specJson: rect); return true })
        #expect(model.document.performEngineEdit("Add Path") { _ = try $0.artAddPath(pageId: page.id, specJson: path); return true })
        return page
    }

    @Test func unavailableReviewSurfaceReportsFailureInsteadOfBlankPaper() throws {
        let document = MapDocument()
        defer { document.close() }
        let model = LayoutWorkspaceModel(document: document, defaults: try defaults("review-failure"))
        _ = try pageWithArtwork(model)
        let renderer = LayoutPageRenderer(engine: document.engine, queue: nil)
        renderer.request = try #require(model.drawRequest)
        var failure: String?
        renderer.onRenderFailure = { failure = $0 }
        renderer.draw(in: MTKView(frame: NSRect(x: 0, y: 0, width: 320, height: 400), device: nil))
        #expect(failure?.contains("unavailable") == true)
        #expect(renderer.framesDrawn == 0)
    }

    @Test func aPageWithARectangleAndAPathProducesItsScene() throws {
        let document = MapDocument()
        defer { document.close() }
        let model = LayoutWorkspaceModel(document: document, defaults: try defaults("scene"))
        #expect(model.selectedScene == nil && model.drawRequest == nil)
        let page = try pageWithArtwork(model)
        let scene = try #require(model.selectedScene)
        let mm = LayoutUnits.pointsPerMillimetre
        #expect(scene.pageId == page.id && scene.sizePt == page.sizePt)
        #expect(scene.itemCount == 2 && scene.pathCount == 2)
        let bounds = try #require(scene.boundsPt)
        #expect(abs(bounds[0] - 20 * mm) < 1e-3 && abs(bounds[1] - 20 * mm) < 1e-3)
        // The rectangle's right edge (70 mm, 198.4 pt) is right of the
        // path's end (190 pt); the curve's control hull reaches y 330.
        #expect(abs(bounds[2] - 70 * mm) < 1e-3 && abs(bounds[3] - 330) < 1e-3)
        #expect(scene.spokenItems == "2 items")
        // The page list counts the same nodes the canvas draws.
        #expect(model.selectedPage?.itemCount == 2)
    }

    @Test func aPageChangeRefreshesTheSceneAndNothingElseDoes() throws {
        let document = MapDocument()
        defer { document.close() }
        let manager = try #require(document.undoManager)
        manager.groupsByEvent = false
        let model = LayoutWorkspaceModel(document: document, defaults: try defaults("refresh"))
        func step(_ body: () throws -> Void) rethrows { manager.beginUndoGrouping(); try body(); manager.endUndoGrouping() }
        var page: LayoutPageSummary?
        step { page = model.addPage(.a4, landscape: false) }
        let id = try #require(page?.id)
        let blank = try #require(model.selectedScene)
        #expect(blank.itemCount == 0 && blank.boundsPt == nil)
        let generation = document.state.pageGeneration
        let request = try #require(model.drawRequest)

        // Add Rectangle: one undo step at the centre of the page.
        step { #expect(model.addRectangle()) }
        #expect(manager.undoActionName == "Add Rectangle")
        #expect(document.state.pageGeneration != generation, "a page change event")
        #expect(model.drawRequest != request, "the canvas draws a frame")
        let added = try #require(model.selectedScene)
        #expect(added.itemCount == 1)
        let b = try #require(added.boundsPt), a4 = LayoutPagePreset.a4.sizePt(landscape: false)
        // The display list holds f32 coordinates: centred to well under a
        // device pixel, not to f64 precision.
        #expect(abs((b[0] + b[2]) / 2 - a4[0] / 2) < 1e-3 && abs((b[1] + b[3]) / 2 - a4[1] / 2) < 1e-3)

        // An edit of something other than a page leaves the canvas alone.
        let afterAdd = document.state.pageGeneration
        let drawn = model.drawRequest
        step { #expect(document.performEngineEdit("Change Projection") { try $0.setCrs(crs: "EPSG:8857") }) }
        #expect(document.state.pageGeneration == afterAdd && model.drawRequest == drawn)

        // Undo and redo are page changes too. Their receipts reach the
        // document from the engine's history observer, which the app drains
        // on the next main-actor turn; the test drains it at once.
        manager.undo() // the projection
        document.consumeNativeHistory()
        #expect(document.state.pageGeneration == afterAdd, "undoing the projection is no page change")
        manager.undo() // the rectangle
        document.consumeNativeHistory()
        #expect(document.state.pageGeneration != afterAdd)
        #expect(model.selectedScene?.itemCount == 0)
        manager.redo(); manager.redo()
        document.consumeNativeHistory()
        #expect(model.selectedScene?.itemCount == 1)

        // A change from outside the window (the CLI or the assistant writes
        // through the engine) arrives as a history receipt with the page facet.
        let before = document.state.pageGeneration
        let spec = try json(["at_pt": [0, 0], "size_pt": [10, 10], "fill": "#000000"])
        try step { _ = try document.engine.artAddRect(pageId: id, specJson: spec); document.consumeNativeHistory() }
        #expect(document.state.pageGeneration != before)
        #expect(model.selectedScene?.itemCount == 2)
    }

    @Test func theRendererDrawsOnRequestChangesOnly() throws {
        let document = MapDocument()
        defer { document.close() }
        let model = LayoutWorkspaceModel(document: document, defaults: try defaults("renderer"))
        let page = try #require(model.addPage(.a5, landscape: true))
        let renderer = LayoutPageRenderer(engine: document.engine)
        var asked = 0
        renderer.requestDisplay = { asked += 1 }
        renderer.request = model.drawRequest
        #expect(asked == 1)
        // The same request (the view re-laid out by SwiftUI) asks for nothing.
        renderer.request = model.drawRequest
        #expect(asked == 1, "no redraw loop while idle")
        model.zoom(in: true)
        renderer.request = model.drawRequest
        #expect(asked == 2)
        #expect(model.addRectangle())
        renderer.request = model.drawRequest
        #expect(asked == 3)
        #expect(model.apply(.rename("Inset"), to: page.id, actionName: "Rename Page"))
        renderer.request = model.drawRequest
        #expect(asked == 4, "a page summary change is a new request")
        renderer.request = nil
        #expect(asked == 5)
    }

    @Test func aGroupedMapFrameFollowsLayerEditsAndUndoWithoutChangingThePage() throws {
        let document = MapDocument()
        defer { document.close() }
        let manager = try #require(document.undoManager)
        manager.groupsByEvent = false
        func step<T>(_ action: () throws -> T) rethrows -> T {
            manager.beginUndoGrouping()
            defer { manager.endUndoGrouping() }
            return try action()
        }
        let model = LayoutWorkspaceModel(document: document, defaults: try defaults("map-inputs"))
        let file = FileManager.default.temporaryDirectory.appendingPathComponent("\(UUID().uuidString).geojson")
        defer { try? FileManager.default.removeItem(at: file) }
        try Data(#"{"type":"Point","coordinates":[0,0]}"#.utf8).write(to: file)
        let imported = step {
            document.performEngineEdit("Import") {
                _ = try $0.importVector(path: file.path, name: "Lookout")
                return true
            }
        }
        #expect(imported)
        let layer = try #require(document.state.layers.first?.id)
        let staticPage = try #require(step { model.addPage(.a4, landscape: false) })
        let mapPage = try #require(step { model.addPage(.a4, landscape: false) })
        let frame = try #require(step { model.addMapFrame() })
        #expect(step { model.group([frame]) })
        #expect(model.pageItems.first(where: { $0.id == frame })?.parentID != nil)
        let generation = document.state.pageGeneration
        let selectionKey = try #require(model.cachedItems?.key)
        let first = try #require(model.drawRequest)
        let scene = try #require(model.selectedScene)
        let renderer = LayoutPageRenderer(engine: document.engine)
        var draws = 0
        renderer.requestDisplay = { draws += 1 }
        renderer.request = first
        #expect(step { document.performEngineEdit("Opacity") { try $0.setLayerOpacity(id: layer, opacity: 0.25) } })
        renderer.request = model.drawRequest
        renderer.request = model.drawRequest
        #expect(draws == 2)
        #expect(step { document.performEngineEdit("Blend") { try $0.setLayerBlend(id: layer, blend: "multiply") } })
        renderer.request = model.drawRequest
        #expect(draws == 3)
        manager.undo()
        document.consumeNativeHistory()
        renderer.request = model.drawRequest
        #expect(draws == 4)
        #expect(document.state.pageGeneration == generation)
        #expect(model.cachedItems?.key == selectionKey)
        #expect(model.selectedScene == scene)
        #expect(model.cachedScene?.key == renderer.request?.sceneKey)
        #expect(step {
            document.performEngineEdit("Hide Lookout") {
                try $0.setLayerVisibility(id: layer, visible: false)
                return true
            }
        })
        let hidden = try #require(model.selectedScene)
        #expect(hidden.pathCount < scene.pathCount, "the accessibility summary follows the visible map")
        manager.undo()
        document.consumeNativeHistory()
        #expect(model.selectedScene == scene)

        model.select(staticPage.id)
        let plain = try #require(model.drawRequest)
        manager.undo() // Layer opacity
        document.consumeNativeHistory()
        #expect(model.drawRequest == plain)
        model.select(mapPage.id)
        #expect(model.drawRequest != first)
    }

    @Test func zoomKeepsTheArtworkOnTheGuides() throws {
        let mm = LayoutUnits.pointsPerMillimetre
        let page = LayoutPageSummary(id: "p", index: 0, name: "Poster", sizePt: LayoutPagePreset.a2.sizePt(landscape: true),
                                     marginsPt: Array(repeating: 12 * mm, count: 4), bleedPt: 3 * mm, guides: [], itemCount: 1)
        let size = CGSize(width: 1000, height: 700)
        let fit = try #require(LayoutPasteboard.fit.geometry(page, in: size))
        #expect(fit == LayoutPageGeometry.fit(page, in: size))
        var pasteboard = LayoutPasteboard.fit
        // From 25 % to 800 %: the artwork's transform is the guides' scale and
        // trim corner in pixels, so a page point lands on the same device
        // pixel as the guide through it, at 1× and 2× displays alike.
        for zoom in [0.25, 0.5, 1, 2, 4, 8] {
            pasteboard = pasteboard.zoomed(to: zoom, at: CGPoint(x: 300, y: 200), page: page, in: size)
            let g = try #require(pasteboard.geometry(page, in: size))
            #expect(abs(g.scale - zoom) < 1e-12)
            for pixels in [1.0, 2.0] {
                let (z, offset) = g.artworkTransform(pixelsPerPoint: pixels)
                let edge = 20 * mm // a rectangle's left edge, in page points
                let artwork = edge * z + Double(offset.x)
                let guide = (Double(g.trim.minX) + edge * g.scale) * pixels
                #expect(abs(artwork - guide) < 1e-6)
                #expect(abs(Double(offset.y) - Double(g.trim.minY) * pixels) < 1e-9)
            }
            #expect(pasteboard.percentText(page, in: size) == "\(Int((zoom * 100).rounded())) %")
        }

        // A zoom keeps the page point under the anchor where it is.
        let at = CGPoint(x: 420, y: 310)
        let before = try #require(LayoutPasteboard(zoom: 1, pan: CGSize(width: 30, height: -20)).geometry(page, in: size))
        let point = ((Double(at.x) - Double(before.trim.minX)) / before.scale, (Double(at.y) - Double(before.trim.minY)) / before.scale)
        let zoomed = LayoutPasteboard(zoom: 1, pan: CGSize(width: 30, height: -20)).zoomed(to: 3, at: at, page: page, in: size)
        let after = try #require(zoomed.geometry(page, in: size))
        #expect(abs(Double(after.trim.minX) + point.0 * after.scale - Double(at.x)) < 1e-9)
        #expect(abs(Double(after.trim.minY) + point.1 * after.scale - Double(at.y)) < 1e-9)

        // Steps, clamps, pan, and Fit Page again.
        let inStep = LayoutPasteboard(zoom: 1).stepped(in: true, page: page, size: size)
        #expect(inStep.zoom == 1.5)
        #expect(LayoutPasteboard(zoom: 1).stepped(in: false, page: page, size: size).zoom == 0.75)
        #expect(LayoutPasteboard(zoom: 16).stepped(in: true, page: page, size: size).zoom == 16)
        #expect(LayoutPasteboard(zoom: 0.05).stepped(in: false, page: page, size: size).zoom == 0.05)
        #expect(LayoutPasteboard(zoom: 1).zoomed(to: 1000, at: .zero, page: page, in: size).zoom == 16)
        let panned = LayoutPasteboard.fit.panned(dx: 10, dy: -5, page: page, in: size)
        #expect(panned.zoom == fit.scale && panned.pan == CGSize(width: 10, height: -5))
        #expect(LayoutPasteboard.fit.isFit && !panned.isFit)
    }

    @Test func theMenuZoomsThePageWhileTheLayoutIsShown() throws {
        _ = NSApplication.shared
        let document = MapDocument()
        defer { document.close() }
        let controller = MapWindowController(document: document, preferences: try defaults("menu"))
        document.addWindowController(controller)
        let layout = try #require(controller.layoutWorkspace)
        controller.showLayout()
        #expect(controller.isLayoutVisible)
        let page = try #require(layout.model.addPage(.a2, landscape: true))
        layout.model.canvasSize = CGSize(width: 900, height: 600)
        let revision = document.engine.revision()
        let view = document.engine.viewExtent()
        controller.zoomIn(nil)
        let zoomed = try #require(layout.model.pasteboard.zoom)
        #expect(zoomed > (LayoutPageGeometry.fit(page, in: layout.model.canvasSize)?.scale ?? 1))
        controller.zoomOut(nil)
        #expect((layout.model.pasteboard.zoom ?? 0) < zoomed)
        controller.zoomToFit(nil)
        #expect(layout.model.pasteboard.isFit)
        let after = document.engine.viewExtent()
        #expect(document.engine.revision() == revision
                && [after.minX, after.minY, after.maxX, after.maxY] == [view.minX, view.minY, view.maxX, view.maxY],
                "zooming the page edits nothing and leaves the map's view alone")
        // Another page starts fitted.
        controller.zoomIn(nil)
        let other = try #require(layout.model.addPage(.a4, landscape: false))
        #expect(layout.model.selectedPage?.id == other.id && layout.model.pasteboard.isFit)
        controller.showMap()
    }

    @Test func theArtworkSurvivesSaveAndReopenThroughTheModel() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: directory) }
        let document = MapDocument()
        defer { document.close() }
        let model = LayoutWorkspaceModel(document: document, defaults: try defaults("save"))
        _ = try pageWithArtwork(model)
        let scene = try #require(model.selectedScene)

        let package = directory.appendingPathComponent("artwork.bcarto")
        document.fileType = type
        try await withCheckedThrowingContinuation { (continuation: CheckedContinuation<Void, Error>) in
            document.save(to: package, ofType: type, for: .saveOperation) { error in
                if let error { continuation.resume(throwing: error) } else { continuation.resume() }
            }
        }
        let reopened = MapDocument()
        defer { reopened.close() }
        try reopened.read(from: package, ofType: type)
        reopened.changed()
        let back = LayoutWorkspaceModel(document: reopened, defaults: try defaults("reopen"))
        #expect(back.selectedPage == model.selectedPage)
        #expect(back.selectedScene == scene, "the same artwork at the same place")
    }
}
