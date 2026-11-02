// Better Cartography — proprietary, see app/LICENSE.
import Foundation

/// Preserve the source's exact GeoJSON nesting. The editor enumerates parts,
/// rings and nodes, with the duplicated closing node represented just once.
struct RepresentationPath: Codable, Equatable, Sendable {
    enum Kind: String, Codable {
        case point = "Point", multiPoint = "MultiPoint", lineString = "LineString"
        case multiLineString = "MultiLineString", polygon = "Polygon", multiPolygon = "MultiPolygon"

        var hasRings: Bool { self == .polygon || self == .multiPolygon }
    }

    struct Position: Codable, Equatable, Sendable {
        let x, y: Double

        init(x: Double, y: Double) { self.x = x; self.y = y }

        init(from decoder: Decoder) throws {
            var values = try decoder.unkeyedContainer()
            x = try values.decode(Double.self)
            y = try values.decode(Double.self)
            guard values.isAtEnd, x.isFinite, y.isFinite else {
                throw DecodingError.dataCorruptedError(in: values, debugDescription: "Expected two finite coordinates.")
            }
        }

        func encode(to encoder: Encoder) throws {
            var values = encoder.unkeyedContainer()
            try values.encode(x)
            try values.encode(y)
        }
    }

    struct Address: Hashable, Sendable {
        let part, ring, node: Int
    }

    struct Vertex: Identifiable, Sendable {
        let id: Address
        let position: Position
    }

    let kind: Kind
    private var parts: [[[Position]]]
    private enum CodingKeys: String, CodingKey { case type, coordinates }

    init(from decoder: Decoder) throws {
        let data = try decoder.container(keyedBy: CodingKeys.self)
        kind = try data.decode(Kind.self, forKey: .type)
        switch kind {
        case .point: parts = [[[try data.decode(Position.self, forKey: .coordinates)]]]
        case .multiPoint, .lineString: parts = [[try data.decode([Position].self, forKey: .coordinates)]]
        case .multiLineString: parts = try data.decode([[Position]].self, forKey: .coordinates).map { [$0] }
        case .polygon: parts = [try data.decode([[Position]].self, forKey: .coordinates)]
        case .multiPolygon: parts = try data.decode([[[Position]]].self, forKey: .coordinates)
        }
    }

    func encode(to encoder: Encoder) throws {
        var data = encoder.container(keyedBy: CodingKeys.self)
        try data.encode(kind, forKey: .type)
        switch kind {
        case .point: try data.encode(parts[0][0][0], forKey: .coordinates)
        case .multiPoint, .lineString: try data.encode(parts[0][0], forKey: .coordinates)
        case .multiLineString: try data.encode(parts.map { $0[0] }, forKey: .coordinates)
        case .polygon: try data.encode(parts[0], forKey: .coordinates)
        case .multiPolygon: try data.encode(parts, forKey: .coordinates)
        }
    }

    var vertices: [Vertex] {
        var rows: [Vertex] = []
        for (part, rings) in parts.enumerated() {
            for (ring, positions) in rings.enumerated() {
                let visible = positions.dropLast(kind.hasRings ? 1 : 0)
                for (node, position) in visible.enumerated() {
                    rows.append(Vertex(id: Address(part: part, ring: ring, node: node), position: position))
                }
            }
        }
        return rows
    }

    func moving(_ address: Address, to position: Position) -> Self? {
        guard position.x.isFinite, position.y.isFinite, parts.indices.contains(address.part),
              parts[address.part].indices.contains(address.ring) else { return nil }
        let count = parts[address.part][address.ring].count
        guard address.node >= 0, address.node < count - (kind.hasRings ? 1 : 0) else { return nil }
        var updated = self
        updated.parts[address.part][address.ring][address.node] = position
        if kind.hasRings && address.node == 0 { updated.parts[address.part][address.ring][count - 1] = position }
        return updated
    }
}

struct RepresentationInspection: Decodable, Sendable {
    struct CRS: Decodable, Equatable, Sendable {
        let kind: String
        let code: UInt32?
        let definition: String?
        var name: String { code.map { "EPSG:\($0)" } ?? definition ?? kind }
    }
    struct Saved: Decodable, Sendable {
        let baseHash: String
        let crs: CRS
        let path: RepresentationPath
    }

    let documentId: String
    let revision: UInt64
    let layerId, key, scope, baseHash: String
    let keyColumn: String?
    let crs: CRS
    let sourcePath: RepresentationPath
    let representation, held: Saved?
    let heldReason: String?
    let origin: String
    let warnings: [String]

    struct Identity: Equatable, Sendable {
        let key: String
        let column: String?
    }
    var identity: Identity { Identity(key: key, column: keyColumn) }

    /// A source key survives a changed revision only within its original key
    /// column. Row IDs carry meaning only in the table revision that was read.
    func matchesSelection(_ previous: Identity?, tableRevision: UInt64) -> Bool {
        guard let previous else { return revision == tableRevision }
        return identity == previous && (previous.column != nil || revision == tableRevision)
    }

    static func decode(_ json: String) throws -> Self {
        let decoder = JSONDecoder()
        decoder.keyDecodingStrategy = .convertFromSnakeCase
        return try decoder.decode(Self.self, from: Data(json.utf8))
    }

    /// Bind the write to the source snapshot the cartographer actually saw.
    /// A nil path asks the engine to reset only the geometry in this scope.
    func editJSON(path: RepresentationPath?) throws -> String {
        struct Edit: Encodable {
            let document_id: String
            let revision: UInt64
            let base_hash: String
            let path: RepresentationPath?

            enum CodingKeys: String, CodingKey { case document_id, revision, base_hash, path }

            func encode(to encoder: Encoder) throws {
                var data = encoder.container(keyedBy: CodingKeys.self)
                try data.encode(document_id, forKey: .document_id)
                try data.encode(revision, forKey: .revision)
                try data.encode(base_hash, forKey: .base_hash)
                // Reset is an explicit null. The engine rejects an omitted edit.
                try data.encode(path, forKey: .path)
            }
        }
        let edit = Edit(document_id: documentId, revision: revision, base_hash: baseHash, path: path)
        return String(decoding: try JSONEncoder().encode(edit), as: UTF8.self)
    }
}
