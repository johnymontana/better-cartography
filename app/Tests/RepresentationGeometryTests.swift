// Better Cartography — proprietary, see app/LICENSE.
import Foundation
import Testing

struct RepresentationGeometryTests {
    private func decode(_ json: String) throws -> RepresentationPath {
        try JSONDecoder().decode(RepresentationPath.self, from: Data(json.utf8))
    }

    @Test func everyGeometryRetainsItsGeoJSONShape() throws {
        let examples = [
            #"{"type":"Point","coordinates":[-113.12345678901234,46.875]}"#,
            #"{"type":"MultiPoint","coordinates":[[1,2],[3,4]]}"#,
            #"{"type":"LineString","coordinates":[[1,2],[3,4]]}"#,
            #"{"type":"MultiLineString","coordinates":[[[1,2],[3,4]],[[3,5],[7,8]]]}"#,
            #"{"type":"Polygon","coordinates":[[[1,2],[3,2],[3,4],[1,2]]]}"#,
            #"{"type":"MultiPolygon","coordinates":[[[[1,2],[3,2],[3,4],[1,2]]],[[[5,6],[7,6],[7,8],[5,6]]]]}"#
        ]
        for json in examples {
            let path = try decode(json)
            let original = try #require(JSONSerialization.jsonObject(with: Data(json.utf8)) as? NSDictionary)
            let encoded = try #require(JSONSerialization.jsonObject(with: JSONEncoder().encode(path)) as? NSDictionary)
            #expect(original == encoded)
        }
        #expect(throws: DecodingError.self) { try decode(#"{"type":"Point","coordinates":[1,2,3]}"#) }
    }

    @Test func movingTheFirstNodeOfAHoleReclosesJustThatRing() throws {
        let path = try decode(#"{"type":"MultiPolygon","coordinates":[[[[0,0],[4,0],[4,4],[0,0]],[[2,1],[3,1],[3,2],[2,1]]],[[[5,5],[8,5],[8,8],[5,5]]]]}"#)
        #expect(path.vertices.count == 9)
        let holeStart = RepresentationPath.Address(part: 0, ring: 1, node: 0)
        let edited = try #require(path.moving(holeStart, to: .init(x: 2.25, y: 1)))
        let expected = try decode(#"{"type":"MultiPolygon","coordinates":[[[[0,0],[4,0],[4,4],[0,0]],[[2.25,1],[3,1],[3,2],[2.25,1]]],[[[5,5],[8,5],[8,8],[5,5]]]]}"#)
        #expect(edited == expected)
        #expect(path.moving(holeStart, to: .init(x: .infinity, y: 1)) == nil)
        #expect(path.moving(.init(part: 0, ring: 1, node: 3), to: .init(x: 0, y: 0)) == nil)
    }

    @Test func reloadAndScopeChangesCannotRetargetTheOriginalRow() throws {
        let base = #"{"document_id":"map","revision":3,"layer_id":"roads","key":"7","scope":"layer","base_hash":"hash","crs":{"kind":"epsg","code":4326},"source_path":{"type":"Point","coordinates":[1,2]},"origin":"source","warnings":[]}"#
        let row = try RepresentationInspection.decode(base)
        #expect(row.matchesSelection(nil, tableRevision: 3))
        #expect(!row.matchesSelection(nil, tableRevision: 2))
        #expect(!row.matchesSelection(row.identity, tableRevision: 2))
        let keyed = try RepresentationInspection.decode(base.replacingOccurrences(of: #""key":"7""#, with: #""key":"7","key_column":"source_id""#))
        #expect(keyed.matchesSelection(keyed.identity, tableRevision: 2))
        let changedColumn = RepresentationInspection.Identity(key: "7", column: "name")
        #expect(!keyed.matchesSelection(changedColumn, tableRevision: 2))
        #expect(!keyed.matchesSelection(row.identity, tableRevision: 3))
        #expect(!row.matchesSelection(keyed.identity, tableRevision: 3))
    }

    @Test func resetAndEditAreBoundToTheInspectedRevisionAndHash() throws {
        let json = #"{"document_id":"map","revision":17,"layer_id":"roads","key":"A","scope":"layer","base_hash":"reviewed","crs":{"kind":"epsg","code":4326},"source_path":{"type":"LineString","coordinates":[[1,2],[3,4]]},"origin":"source","warnings":[]}"#
        let info = try RepresentationInspection.decode(json)
        #expect(info.crs.name == "EPSG:4326")
        for path in [nil, Optional(info.sourcePath)] {
            let data = Data(try info.editJSON(path: path).utf8)
            let request = try #require(JSONSerialization.jsonObject(with: data) as? [String: Any])
            #expect(request["document_id"] as? String == "map")
            #expect(request["revision"] as? Int == 17)
            #expect(request["base_hash"] as? String == "reviewed")
            if path == nil { #expect(request["path"] is NSNull) }
            else { #expect(request["path"] is [String: Any]) }
        }
    }
}
