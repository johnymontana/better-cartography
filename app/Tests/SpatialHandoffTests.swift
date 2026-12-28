// Better Cartography — proprietary, see app/LICENSE.
import Foundation
import Testing

@MainActor
struct SpatialHandoffTests {
    @Test func preservePairExpansionSummaryAndInclusiveZero() throws {
        let second = #"{"layer":"zones","key_column":"area_id"}"#
        let pairs = #"{"kind":"by_location","other":\#(second),"predicate":"within","output":{"mode":"one_to_many","prefix":"zone_","keep_unmatched":false}}"#
        let pairForm = try #require(try review(pairs))
        #expect(pairForm.location.predicate == "within")
        #expect(!pairForm.location.keepUnmatched)
        #expect(pairForm.location.prefix == "zone_")
        let summary = #"{"kind":"by_location","other":\#(second),"predicate":"covered_by","output":{"mode":"summary","keep_unmatched":true,"aggregates":[{"function":"sum","field":"value","output":"zone_sum"}]}}"#
        let grouped = try #require(try review(summary))
        #expect(grouped.location.aggregates.first?.output == "zone_sum")
        #expect(grouped.location.keepUnmatched)
        let nearest = #"{"kind":"nearest_join","other":\#(second),"method":"planar","unit":"metres","prefix":"zone_","maximum":0,"keep_unmatched":true}"#
        let joined = try #require(try review(nearest))
        #expect(joined.input?.operation.maximum == 0)
        #expect(joined.location.prefix == "zone_")
        #expect(try review(nearest.replacingOccurrences(of: "planar", with: "ellipsoidal")) == nil)
    }

    @Test func preserveUnitsCapsAndDistanceSources() throws {
        let options = #""unit":"feet","cap":"flat","join":"round","mitre_limit":5,"segments":16,"dissolve":true,"allow_erosion":false"#
        let fixed = #"{"kind":"buffer","settings":{"radius":{"type":"fixed","value":500},\#(options)}}"#
        let form = try #require(try review(fixed))
        #expect(form.distance.unit == "feet")
        #expect(form.distance.cap == "flat")
        #expect(form.distance.dissolve)
        #expect(Double(form.distance.radius) == 500)
        let field = #"{"kind":"buffer","settings":{"radius":{"type":"field","field":"radius_ft"},\#(options)}}"#
        #expect(try review(field)?.distance.field == "radius_ft")
        #expect(try review(fixed.replacingOccurrences(of: "false", with: "true")) == nil)
    }

    @Test func dissolvedFieldsAndSummariesSurviveTheHandoff() throws {
        let op = #"{"kind":"dissolve","group_by":["region"],"aggregates":[{"function":"sum","field":"pop","output":"residents"},{"function":"count","output":"members"}]}"#
        let form = try #require(try review(op))
        #expect(form.groups == ["region"])
        #expect(form.aggregates.map(\.output) == ["residents", "members"])
        #expect(form.aggregates.last?.field == nil)
        let merge = #"{"kind":"merge","other":{"layer":"counties","key_column":"county_id"}}"#
        #expect(try review(merge)?.otherKey == "county_id")
        #expect(try review(#"{"kind":"dissolve","aggregates":[]}"#) == nil)
    }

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
