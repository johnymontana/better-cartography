// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import FoundationModels
import Testing
@testable import CartoAgent

struct GeometryCheckTests {
    @Test func diagnosisDoesNotAuthorizeRepair() throws {
        for text in ["Why do my parcels overlap?", "Check geometry without repair", "Check polygons for gaps"] {
            let bridge = try ToolBridge(invoker: Engine(), runID: UUID())
            let request = RoutingRequest(text: text)
            let names = bridge.nextTurnTools(phase: .control, request: request).map(\.name)
            #expect(names.contains("data_geometry_check"))
            #expect(!names.contains("data_derived_preview"))
            for op in ["data.derived.preview", "data.derived.apply", "layer.tree.remove"] {
                let row = try #require(bridge.catalog.manifest.row(id: op))
                #expect(bridge.turn.collaborationRefusal(row: row, argumentsJSON: "{}")?.tag == "denied")
            }
        }
        #expect(SpatialAnalysis.match("repair the invalid geometry in a copy") == .repair)
        #expect(SpatialAnalysis.match("repair labels that overlap") == nil)
    }

    @Test func onlyCurrentObservedFindingsCanOpenAReview() throws {
        let id = UUID()
        let identity = try #require(SkillCatalog.entries.first { $0.id == "geometry-check" }).identity
        let receipt = SkillReadReceipt(key: .init(runID: id, index: 1), identity: identity,
            delivery: .init(result: .string("Check")), observedByModel: true)
        func result(_ index: Int, _ operation: String, _ json: String) throws -> AgentToolCompletion {
            .init(key: .init(runID: id, index: index), operationID: operation, arguments: .object([:]),
                  expectedRevision: nil, outcome: .success(revision: 3, result: try .parse(json), summary: ""))
        }
        let reads = [
            try result(2, "host.selection.get", #"{"selected_feature_ids":[]}"#),
            try result(3, "data.geometry.check", #"{"request":{"source":"p","key_column":"code","coverage_tolerance":0},"findings":{"invalid":0,"problem_count":1,"coverage_checked":true,"diagnostics":[{"key":"a","reason":"overlap"}]}}"#)
        ]
        func offer(_ revision: UInt64, observed: Bool) -> SpatialReview? {
            let summary = AgentRunSummary(goal: "Why do these parcels overlap?", stage: .completed,
                toolCompletions: reads, message: "", finalRevision: revision,
                presentationObservedKeys: observed ? Set(reads.map(\.key)) : [],
                resultDeliveries: Dictionary(uniqueKeysWithValues: reads.map { ($0.key, ResultDelivery(outcome: $0.outcome)) }),
                skillReads: [receipt])
            return SpatialReview(summary: summary, run: id)
        }
        #expect(offer(3, observed: true)?.detail.contains("overlap") == true)
        #expect(offer(3, observed: false) == nil)
        #expect(offer(4, observed: true) == nil)
    }
}
