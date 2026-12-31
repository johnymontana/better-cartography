// Better Cartography — proprietary, see app/LICENSE.
import Foundation
import Testing
@testable import CartoAgent

struct SpatialProcessReviewTests {
    @Test func aStrictRequestCannotOfferABoundaryInclusiveReview() throws {
        let operation = try JSONValue.parse(#"{"kind":"by_location","predicate":"covered_by","other":{"key_column":"area_id"}}"#)
        let process = try JSONValue.parse(#"{"location":{"pairs":6,"multiple":2,"unmatched":1,"selected_keys":["corner","edge","inside","tie"]}}"#)
        #expect(SpatialReview.relationshipDetails(goal: "sites strictly inside zones", operation: operation, process: process) == nil)
        let lines = try #require(SpatialReview.relationshipDetails(goal: "sites covered by zones", operation: operation, process: process))
        #expect(lines.contains { $0.contains("corner") })
    }

    @Test func wholeFeaturesAndDistancesKeepDistinctOutputs() {
        #expect(SpatialAnalysis.match("keep whole trails that touch a park") == .byLocation)
        #expect(SpatialAnalysis.match("keep trail segments in parks") == .clip)
        #expect(SpatialAnalysis.match("select sites covered by zones") == .byLocation)
        #expect(SpatialAnalysis.match("distance to the nearest park") == .nearest)
        #expect(SpatialAnalysis.match("join the nearest park name to each site") == .nearestJoin)
        #expect(SpatialAnalysis.match("zoom to the nearest park") == nil)
        #expect(SpatialAnalysis.match("download data for points inside parks") == nil)
    }

    @Test func buffersNeedObservedStableKeysForTheSelectedFeatures() throws {
        #expect(SpatialAnalysis.match("show the land within 500 metres of this trail") == .buffer)
        #expect(SpatialAnalysis.match("find data within 500 metres of this trail") != .buffer)
        let page = try JSONValue.parse(#"{"columns":[{"name":"id"}],"rows":[{"feature_id":2,"cells":[7]},{"feature_id":8,"cells":["A"]}]}"#)
        let keys = try JSONValue.parse(#"["A","7"]"#)
        #expect(SpatialReview.matchesSelection([2, 8], key: "id", keys: keys, page: page))
        #expect(!SpatialReview.matchesSelection([2, 9], key: "id", keys: keys, page: page))
        #expect(!SpatialReview.matchesSelection([2, 8], key: "id", keys: nil, page: page))
        #expect(!SpatialReview.matchesSelection([2, 8], key: "id", keys: keys, page: nil))
    }

    @Test func groupChoiceAndRatesRequireAnExplicitDecision() throws {
        #expect(SpatialAnalysis.match("combine counties into regions") == .dissolve)
        #expect(SpatialAnalysis.match("append the county layers") == .merge)
        #expect(SpatialAnalysis.match("merge two district layers") == .merge)
        #expect(SpatialAnalysis.match("merge counties by district") == .dissolve)
        #expect(SpatialAnalysis.match("join the population table to counties") == nil)
        let whole = try JSONValue.parse(#"{"group_by":[],"aggregates":[]}"#)
        #expect(SpatialAnalysis.canDissolve(whole, goal: "dissolve all counties as one"))
        #expect(!SpatialAnalysis.canDissolve(whole, goal: "combine counties into regions"))
        #expect(!SpatialAnalysis.canDissolve(whole, goal: "show population rate for one region"))
        let rates = try JSONValue.parse(#"{"group_by":["state"],"aggregates":[{"function":"sum","field":"birth_rate"}]}"#)
        #expect(!SpatialAnalysis.canDissolve(rates, goal: "combine counties by state"))
    }

    @Test func maskIntentDependsOnTheRequestedOutput() {
        #expect(SpatialAnalysis.match("keep trail segments in parks") == .clip)
        #expect(SpatialAnalysis.match("also keep each park’s name") == .intersect)
        #expect(SpatialAnalysis.match("subtract the mask") == .difference)
        #expect(SpatialAnalysis.match("keep whole trails that touch a park") != .clip)
        #expect(SpatialAnalysis.match("zoom to the park") == nil)
    }

    @Test func secondarySchemaAndRevisionMustBeCurrent() throws {
        let id = UUID()
        let identity = try #require(SkillCatalog.entries.first { $0.id == "study-area-overlay" }).identity
        let receipt = SkillReadReceipt(key: .init(runID: id, index: 1), identity: identity,
            delivery: .init(result: .string("Overlay")), observedByModel: true)
        func read(_ index: Int, _ op: String, _ args: String, _ result: String, revision: UInt64 = 3) throws -> AgentToolCompletion {
            .init(key: .init(runID: id, index: index), operationID: op, arguments: try .parse(args),
                  expectedRevision: nil, outcome: .success(revision: revision, result: try .parse(result), summary: ""))
        }
        let request = #"{"request":{"source":"t","key_column":"trail","name":"Segments","process":{"processing_epsg":3857,"operation":{"kind":"clip","other":{"layer":"p","key_column":"park"}}}}}"#
        func offer(key: String, revision: UInt64, count: Int = 1) throws -> SpatialReview? {
            let reads = [
                try read(2, "host.selection.get", "{}", #"{"selected_feature_ids":[]}"#),
                try read(3, "data.layer.describe", #"{"layer_id":"t"}"#, #"{"columns":[{"name":"trail"}]}"#),
                try read(4, "data.layer.describe", #"{"layer_id":"p"}"#, #"{"columns":[{"name":"\#(key)"}]}"#, revision: revision),
                try read(5, "data.derived.describe", request, "{}"),
                try read(6, "data.derived.preview", request, #"{"rows":\#(count),"conflicts":[],"process":{"fields":[{"name":"trail"}]}}"#)
            ]
            let summary = AgentRunSummary(goal: "Keep trail segments in parks", stage: .completed,
                toolCompletions: reads, message: "", finalRevision: 3,
                presentationObservedKeys: Set(reads.map(\.key)),
                resultDeliveries: Dictionary(uniqueKeysWithValues: reads.map { ($0.key, ResultDelivery(outcome: $0.outcome)) }),
                skillReads: [receipt])
            return SpatialReview(summary: summary, run: id)
        }
        #expect(try offer(key: "park", revision: 3) != nil)
        #expect(try offer(key: "park", revision: 2) == nil)
        #expect(try offer(key: "county", revision: 3) == nil)
        #expect(try offer(key: "park", revision: 3, count: 0) == nil)
    }
}
