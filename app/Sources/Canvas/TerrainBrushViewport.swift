// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation

/// The canvas's existing unrotated, fitted viewport affine only. Rust performs
/// CRS conversion and fixed-grid quantization when it prepares the map path.
struct TerrainBrushViewport: Equatable {
    let extent: ViewExtent
    let size: CGSize

    init?(extent: ViewExtent, size: CGSize) {
        guard size.width.isFinite, size.height.isFinite, size.width > 0, size.height > 0 else { return nil }
        self.extent = fitViewExtent(extent: extent, width: Double(size.width), height: Double(size.height))
        self.size = size
    }

    func mapPoint(_ point: CGPoint) -> TerrainMapBrushPointSpec? {
        guard point.x.isFinite, point.y.isFinite else { return nil }
        let x = extent.minX + Double(point.x / size.width) * (extent.maxX - extent.minX)
        let y = extent.maxY - Double(point.y / size.height) * (extent.maxY - extent.minY)
        guard x.isFinite, y.isFinite else { return nil }
        return TerrainMapBrushPointSpec(x: x, y: y)
    }
}
