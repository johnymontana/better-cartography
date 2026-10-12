// Better Cartography — proprietary, see app/LICENSE.
import AppKit
import CartoEngine

/// Freeze the exact shown viewport at pointer-down. Navigation/layout changes
/// cancel the path rather than mixing coordinates from two views into a stroke.
@MainActor
final class CanvasTerrainBrush {
    private let model: TerrainBrushController
    private var viewport: TerrainBrushViewport?
    init(model: TerrainBrushController) { self.model = model }

    func mouseDown(at point: CGPoint, extent: ViewExtent, size: CGSize) {
        guard let viewport = TerrainBrushViewport(extent: extent, size: size),
              let mapPoint = viewport.mapPoint(point), model.begin(at: mapPoint) else { return }
        self.viewport = viewport
    }
    func mouseDragged(to point: CGPoint) {
        guard let point = viewport?.mapPoint(point) else { return }
        model.append(point)
    }
    func mouseUp(at point: CGPoint) {
        guard let point = viewport?.mapPoint(point) else { return }
        viewport = nil
        model.release(at: point)
    }
    func cancel() { viewport = nil; model.cancelStroke() }
}
