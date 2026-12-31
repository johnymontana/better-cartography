// Better Cartography — proprietary, see app/LICENSE.
import Foundation
import Testing

@MainActor
struct SpatialHandoffTests {
    func review(_ operation: String) throws -> SpatialOptions? {
        let json = #"{"processing_epsg":3857,"operation":\#(operation)}"#
        return SpatialOptions(reviewing: try CatalogJSON.decode(SpatialProcessInput.self, from: json))
    }

    @Test func overlayKeepsBothKeysAndOnlyIntersectionsHaveAPrefix() throws {
        let mask = #"{"layer":"parks","key_column":"park_id"}"#
        for kind in ["clip", "difference"] {
            let op = #"{"kind":"\#(kind)","other":\#(mask)}"#
            let form = try #require(try review(op))
            #expect(form.other == "parks")
            #expect(form.otherKey == "park_id")
            #expect(form.input?.operation.prefix == nil)
        }
        let op = #"{"kind":"intersect","other":\#(mask),"prefix":"park_"}"#
        #expect(try review(op)?.prefix == "park_")
        #expect(try review(#"{"kind":"intersect","other":\#(mask)}"#) == nil)
        #expect(try review(#"{"kind":"difference"}"#) == nil)
    }
}
