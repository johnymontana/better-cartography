// Better Cartography — proprietary, see app/LICENSE.
import Foundation

/// Native Albers metre cells. The same engine masks are available during
/// review and in the saved layer's Source section without a network request.
struct CatalogSeamlessTile: Codable, Equatable, Sendable {
    static let dataset = "usgs.3dep-s1m"

    struct Grid: Codable, Equatable, Sendable {
        var west: Int
        var north: Int
    }

    enum Kind: String, Codable, CaseIterable, Sendable {
        case survey, blend, interpolated, backfill, unknown
        case backfillBlend = "backfill_blend"

        var label: String {
            switch self {
            case .survey: "Lidar survey"
            case .blend: "Blend"
            case .backfillBlend: "Backfill blend"
            case .interpolated: "Interpolated fill"
            case .backfill: "Coarser backfill"
            case .unknown: "Quality unknown"
            }
        }
    }

    struct Footprint: Codable, Equatable, Sendable {
        var kind: Kind
        var workunit: String?
        var secondary: String?
        var resolutionM: Double?
        var qualityLevel: Double?
        var collectedFrom: String?
        var collectedThrough: String?
        var rectangles: [[Int]]
    }

    var grid: Grid
    var window: [Int]
    var productionDate: String
    var tileVersion: UInt32
    var spec: UInt32
    var listedBytes: UInt64
    var verifiedBytes: UInt64
    var footprintSha256: String?
    var footprints: [Footprint]

    var name: String {
        String(format: "n%04d%@%04d", grid.north / 1000, grid.west < 0 ? "w" : "e", abs(grid.west / 1000))
    }

    struct Cell: Equatable, Sendable {
        let x: Int
        let y: Int

        var centre: String { "\(Double(x) + 0.5) E · \(Double(y) + 0.5) N" }

        func isInside(_ edges: [Int]) -> Bool {
            edges.count == 4 && edges[0] <= x && x < edges[2] && edges[1] <= y && y < edges[3]
        }
    }

    /// A blank mask means unknown source quality for the whole window.
    /// Reject invalid shapes before drawing or indexing a reopened snapshot.
    var valid: Bool {
        guard window.count == 4, abs(Double(grid.west)) <= 3_000_000, (0...4_000_000).contains(grid.north),
              window[0] >= grid.west, window[2] <= grid.west + 10_000,
              window[1] >= grid.north - 10_000, window[3] <= grid.north,
              window[0] < window[2], window[1] < window[3],
              footprints.isEmpty || footprintSha256?.count == 64 else { return false }
        return footprints.allSatisfy { footprint in
            footprint.rectangles.allSatisfy { rect in
                rect.count == 4 && rect[0] < rect[2] && rect[1] < rect[3]
                    && rect[0] >= window[0] && rect[1] >= window[1]
                    && rect[2] <= window[2] && rect[3] <= window[3]
            }
        }
    }

    func footprint(at cell: Cell) -> Footprint? {
        guard cell.isInside(window) else { return nil }
        return footprints.first { $0.rectangles.contains(where: cell.isInside) }
    }

    func example(of kind: Kind) -> Cell? {
        if kind == .unknown, footprints.isEmpty, window.count == 4 {
            return Cell(x: window[0], y: window[1])
        }
        guard let rect = footprints.first(where: { $0.kind == kind })?.rectangles.first,
              rect.count == 4 else { return nil }
        return Cell(x: rect[0], y: rect[1])
    }
}
