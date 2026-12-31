// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import CoreGraphics
import Foundation

/// The Layout canvas's side of the workspace model (#843): what the canvas
/// draws, the pasteboard's zoom and pan, and adding a rectangle. The page
/// scene is read from the engine when its artwork or live map inputs change.
/// Zoom and pan are presentation only and never reach the document.
extension LayoutWorkspaceModel {
    /// The draw request of the selected page: the canvas draws a frame when
    /// it changes, and only then.
    var drawRequest: LayoutPageDrawRequest? {
        guard var request = unmaskedRequest else { return nil }
        request.plates = document.proof.plates.display(plateRequest)
        return request
    }

    /// A proof can follow another sheet without changing the editor’s
    /// selected page. Its map dependencies are conservatively invalidated.
    func proofRequest(page: LayoutPageSummary, camera: LayoutPasteboard, plates: LayoutSeparations) -> LayoutPageDrawRequest {
        var request = LayoutPageDrawRequest(page: page, pasteboard: camera, generation: document.state.pageGeneration,
            mapGeneration: document.state.refreshGeneration, proof: document.proof.cube,
            terrainGeneration: terrainKey?.page == page.id ? pageTerrain.generation : 0)
        request.plates = plates.display(plates.request(request))
        return request
    }

    var plateRequest: LayoutPlateRequest? {
        guard let page = unmaskedRequest else { return nil }
        return document.proof.plates.request(page)
    }

    private var unmaskedRequest: LayoutPageDrawRequest? {
        guard let page = selectedPage else { return nil }
        // artList includes children of every group. A locked frame still
        // draws map layers, and a legend resolves the current layer styles.
        let usesMap = pageItems.contains { $0.kind == .frame || $0.kind == .terrainFrame || $0.kind == .legend }
        return LayoutPageDrawRequest(page: page, pasteboard: pasteboard, generation: document.state.pageGeneration,
                                     mapGeneration: usesMap ? document.state.refreshGeneration : nil,
                                     proof: document.proof.cube, terrainGeneration: pageTerrain.generation)
    }

    /// What the canvas draws of the selected page. The accessibility summary
    /// and the Metal draw use the same inputs; moving the pasteboard can
    /// reuse the summary.
    var selectedScene: LayoutPageScene? {
        guard let request = drawRequest else { return nil }
        let key = request.sceneKey
        if let cached = cachedScene, cached.key == key { return cached.scene }
        let scene = (try? document.engine.pageScene(pageId: request.page.id)).flatMap(LayoutPageScene.decode)
        cachedScene = (key, scene)
        return scene
    }

    // MARK: Zoom and pan (presentation only)

    /// ⌘0: the page fitted to the canvas.
    func fitPage() { pasteboard = .fit }

    /// ⌘+ / ⌘−: the next zoom stop about the canvas's centre.
    func zoom(in zoomIn: Bool) {
        guard let page = selectedPage else { return }
        pasteboard = pasteboard.stepped(in: zoomIn, page: page, size: canvasSize)
    }

    /// A pinch at `anchor` (canvas points from the top left).
    func magnify(by magnification: Double, at anchor: CGPoint) {
        guard let page = selectedPage else { return }
        pasteboard = pasteboard.magnified(by: magnification, at: anchor, page: page, in: canvasSize)
    }

    /// A two-finger scroll or a mouse wheel.
    func pan(dx: Double, dy: Double) {
        guard let page = selectedPage else { return }
        pasteboard = pasteboard.panned(dx: dx, dy: dy, page: page, in: canvasSize)
    }

    // MARK: Artwork

    /// Add Rectangle: a 50 × 30 mm rectangle filled grey, centred on the
    /// selected page, as one undo step (`Engine.art_add_rect`). `false` when
    /// there is no page or the engine refused it (`errorMessage` says why).
    @discardableResult
    func addRectangle() -> Bool {
        guard let page = selectedPage else { return false }
        let mm = LayoutUnits.pointsPerMillimetre
        let size = [min(50 * mm, page.width), min(30 * mm, page.height)]
        let spec: [String: Any] = [
            "at_pt": [(page.width - size[0]) / 2, (page.height - size[1]) / 2],
            "size_pt": size,
            "fill": "#8e8e93",
        ]
        guard let data = try? JSONSerialization.data(withJSONObject: spec, options: [.sortedKeys]),
              let json = String(data: data, encoding: .utf8) else { return false }
        let changed = document.performEngineEdit("Add Rectangle", onError: { [weak self] in self?.fail($0) }) { engine in
            _ = try engine.artAddRect(pageId: page.id, specJson: json)
            return true
        }
        if changed { clearError() }
        return changed
    }
}
