// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import SwiftUI

/// What `Engine.tileTableScope` reports of a vector tile layer's cached
/// attributes (#273): the opaque snapshot id every later read takes, and
/// the coverage and read-only facts the banner shows. The engine composes
/// every count and sentence; the app only shows them.
struct TileTableScopeInfo: Codable, Equatable, Sendable {
    struct Tiles: Codable, Equatable, Sendable {
        let inScope: UInt64
        let cached: UInt64
        let empty: UInt64
        let pinned: UInt64
        let missing: UInt64
    }

    struct Column: Codable, Equatable, Sendable {
        let key: String
        let types: [String]
        let present: UInt64
    }

    struct Materialize: Codable, Equatable, Sendable {
        let available: Bool
        let reason: String
    }

    struct CachedZoom: Codable, Equatable, Sendable {
        let zoom: UInt8
        let tiles: UInt64
    }

    let snapshotId: String
    let layerId: String
    let scope: String
    let zoom: UInt8
    let tiles: Tiles
    let rows: Int64
    let sourceIds: String
    let complete: Bool
    let coverageNote: String
    let lifetimeNote: String
    let columns: [Column]
    let columnsTruncated: Bool
    let readOnly: Bool
    let readOnlyReason: String
    let materialize: Materialize
    let availableZooms: [CachedZoom]

    static func decode(_ json: String) throws -> TileTableScopeInfo {
        let decoder = JSONDecoder()
        decoder.keyDecodingStrategy = .convertFromSnakeCase
        return try decoder.decode(TileTableScopeInfo.self, from: Data(json.utf8))
    }
}

/// What `Engine.resolveTileFeatures` reports of a selection: which fids are
/// still the features they were (current) and which are not (stale).
struct TileSelectionInfo: Codable, Equatable, Sendable {
    let current: [Int64]
    let stale: [Int64]
    let action: String?
    let zoomed: Bool

    static func decode(_ json: String) throws -> TileSelectionInfo {
        let decoder = JSONDecoder()
        decoder.keyDecodingStrategy = .convertFromSnakeCase
        return try decoder.decode(TileSelectionInfo.self, from: Data(json.utf8))
    }
}

/// The engine reads behind a tile layer's table, as closures so the model's
/// snapshot, Refresh and selection rules are testable without an engine.
struct TileTableReader: Sendable {
    /// A new snapshot of the layer's cached tiles: the last canvas view's,
    /// or (`zoom`) every cached tile of that zoom.
    var scope: @Sendable (_ layerID: String, _ zoom: UInt8?) throws -> TileTableScopeInfo
    var page: @Sendable (_ layerID: String, _ snapshot: String, TableQuery) throws -> TileTablePage
    var checkFilter: @Sendable (_ layerID: String, _ snapshot: String, _ filter: String) throws -> String?
    var resolve: @Sendable (_ layerID: String, _ snapshot: String, [Int64]) throws -> TileSelectionInfo

    init(engine: Engine) {
        scope = { layer, zoom in
            let spec: TileScopeSpec = zoom.map { .zoom(zoom: $0, bbox: nil) } ?? .view
            return try TileTableScopeInfo.decode(engine.tileTableScope(layerId: layer, scope: spec))
        }
        page = { try engine.queryTileTable(layerId: $0, snapshotId: $1, query: $2) }
        checkFilter = { try engine.checkTileTableFilter(layerId: $0, snapshotId: $1, filter: $2) }
        resolve = { try TileSelectionInfo.decode(engine.resolveTileFeatures(layerId: $0, snapshotId: $1, featureIds: $2)) }
    }

    init(scope: @escaping @Sendable (String, UInt8?) throws -> TileTableScopeInfo,
         page: @escaping @Sendable (String, String, TableQuery) throws -> TileTablePage,
         checkFilter: @escaping @Sendable (String, String, String) throws -> String?,
         resolve: @escaping @Sendable (String, String, [Int64]) throws -> TileSelectionInfo) {
        self.scope = scope
        self.page = page
        self.checkFilter = checkFilter
        self.resolve = resolve
    }
}

/// Every tile cache table is `__carto_tiles_<hash>` (`TileUrl::table_name`),
/// which is how the style editor tells tile layers apart too.
func isTileCacheTable(_ table: String) -> Bool { table.hasPrefix("__carto_tiles_") }

/// The two columns a tile row has before its properties: the tile it was
/// cached from and the source's own feature id. Neither sorts: a page is
/// in (z, x, y, fid) order unless a property key sorts it.
enum TileTableColumns {
    static let tile = ColumnInfo(name: "Tile", dataType: "z/x/y")
    static let sourceID = ColumnInfo(name: "Source ID", dataType: "MVT feature id")
    static let leading = [tile, sourceID]
}

extension AttributeRow {
    /// A tile row: `Tile` and `Source ID` first, then its property cells.
    init(tile row: TileTableRow) {
        id = row.featureId
        cells = [
            .text("\(row.z)/\(row.x)/\(row.y)"),
            row.sourceId.map(CellValue.other) ?? .null,
        ] + row.cells
    }
}

/// The read-only banner above a tile layer's rows (native v0.2's
/// read-only source note, `InspectorView`): what is browsed, how much of it
/// is cached, and a Refresh when newer tiles arrived or a read of the
/// snapshot failed (it may be stale). The text is the engine's.
struct TileTableBanner: View {
    let scope: TileTableScopeInfo
    let newerTiles: UInt32
    /// `AttributeTableModel.offersTileRefresh`.
    let offersRefresh: Bool
    let refreshNote: String?
    let refresh: () -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 3) {
            HStack(alignment: .firstTextBaseline, spacing: 6) {
                Image(systemName: "lock.fill").foregroundStyle(.secondary)
                    .accessibilityHidden(true)
                Text("Read-only · cached vector tiles").font(.callout.weight(.semibold))
                    .help(scope.readOnlyReason)
                Text(scope.coverageNote).font(.callout).foregroundStyle(.secondary)
                    .lineLimit(2).help(scope.lifetimeNote)
                Spacer(minLength: 8)
                if offersRefresh {
                    Button(newerTiles > 0 ? "\(newerTiles) newer \(newerTiles == 1 ? "tile" : "tiles") — Refresh"
                                          : "Refresh",
                           action: refresh)
                        .controlSize(.small)
                        .help("Browse the cache as it is now. Rows of this snapshot do not move until you refresh.")
                }
            }
            HStack(spacing: 6) {
                Text(scope.materialize.reason).font(.caption).foregroundStyle(.secondary).lineLimit(1)
                    .help(scope.materialize.reason)
                if let refreshNote {
                    Text(refreshNote).font(.caption).foregroundStyle(.orange).lineLimit(1)
                        .help(refreshNote)
                }
            }
        }
        .accessibilityElement(children: .combine)
        .padding(.horizontal, 10).padding(.vertical, 5)
        .background(.quaternary.opacity(0.4))
    }
}
