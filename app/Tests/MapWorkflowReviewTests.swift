// Better Cartography — proprietary, see app/LICENSE.
import CartoEngine
import Foundation
import Testing
@testable import CartoAgent

@MainActor
struct MapWorkflowReviewTests {
    private func suggestion(_ engine: Engine, goal: String, dataset: String) throws -> MapWorkflowReview {
        let request = JSONValue.object(["text": .string(goal), "area": .object(["kind": .string("map_extent")]),
                                        "dataset_ids": .array([.string(dataset)])])
        let json = try engine.catalogPropose(requestJson: request.jsonText)
        let answer = Outcome.success(revision: engine.revision(), result: try JSONValue.parse(json), summary: "Suggested")
        let run = UUID()
        let call = AgentToolCompletion(key: .init(runID: run, index: 1), operationID: "catalog.proposal.get",
                                       arguments: .object([:]), expectedRevision: nil, outcome: answer)
        let summary = AgentRunSummary(goal: goal, stage: .completed, toolCompletions: [call],
            message: "", finalRevision: engine.revision(), catalogPlan: .init(operationID: call.operationID,
                arguments: call.arguments, outcome: call.outcome), userEventID: 1)
        return try #require(MapWorkflowReview(summary: summary, runID: run, documentID: engine.documentId(),
                                              incarnation: UUID(), conversationID: UUID()))
    }

    @Test func revisedTerrainBudgetEndsOnlyTheMatchingSuggestion() throws {
        let engine = Engine()
        _ = try engine.setCrs(crs: "EPSG:4326")
        try engine.setViewExtent(extent: .init(minX: 7.52, minY: 46.10, maxX: 7.62, maxY: 46.22))
        let dataset = "aws.terrain-tiles"
        let original = try suggestion(engine, goal: "Get AWS terrain tiles for this map", dataset: dataset)
        let proposal = try #require(original.catalogProposalID)
        let request = try CatalogJSON.encodeText(CatalogPlanRequest(datasetId: dataset, area: .mapExtent))
        let exact = try CatalogJSON.decode(CatalogAcquisitionPlan.self, from: engine.catalogPlan(requestJson: request))
        let revised = try CatalogJSON.decode(CatalogAcquisitionPlan.self,
            from: engine.catalogTerrainPlan(requestJson: request, maxDownloadBytes: 33_554_432))
        #expect(revised.acquirable && revised.planId != exact.planId)
        let unrelated = try CatalogJSON.decode(CatalogAcquisitionPlan.self,
            from: engine.catalogTerrainPlan(requestJson: CatalogJSON.encodeText(
                CatalogPlanRequest(datasetId: "copernicus.glo-30", area: .mapExtent)), maxDownloadBytes: 33_554_432))
        #expect(unrelated.acquirable)
        var flow = original
        flow.added(proposalID: "other", plan: revised, jobID: "wrong-proposal")
        flow.added(proposalID: proposal, plan: unrelated, jobID: "other-source")
        flow.added(proposalID: proposal, plan: revised, jobID: "")
        #expect(flow == original)
        flow.added(proposalID: proposal, plan: revised, jobID: "revised")
        #expect(flow.phase == .blocked && flow.reason?.contains("Check the Add job in Catalog") == true)
        #expect(flow.acquisitionJobID == nil && flow.planID == nil && flow.layers.isEmpty)
        flow.added(proposalID: proposal, plan: exact, jobID: "late")
        #expect(flow.phase == .blocked && flow.acquisitionJobID == nil)

        var matching = original
        matching.added(proposalID: proposal, plan: exact, jobID: "exact")
        matching.added(proposalID: proposal, plan: revised, jobID: "revised")
        #expect(matching.phase == .adding && matching.acquisitionJobID == "exact")
        #expect(matching.planID == exact.planId && engine.jobList().isEmpty)
    }

    @Test func unrelatedJobAndMissingLayerCannotAdvanceACatalogPlan() throws {
        let engine = Engine()
        _ = try engine.setCrs(crs: "EPSG:4326")
        try engine.setViewExtent(extent: .init(minX: 10, minY: 50, maxX: 10.2, maxY: 50.1))
        try engine.setCatalogFixtureBaseUrl(url: "http://127.0.0.1:1")
        var flow = try suggestion(engine, goal: "Get fixture places", dataset: "fixture.places")
        let candidate = try #require(flow.candidates.first)
        let proposal = try #require(flow.catalogProposalID)
        let request = CatalogPlanRequest(datasetId: candidate.datasetID, area: .mapExtent)
        let plan = try CatalogJSON.decode(CatalogAcquisitionPlan.self,
            from: engine.catalogPlan(requestJson: CatalogJSON.encodeText(request)))
        #expect(plan.planId == candidate.planID && plan.transfer?.checkpointBudget != nil)
        var changed = plan
        changed.planId = "changed"
        changed.transfer?.checkpointBudget = nil
        flow.added(proposalID: proposal, plan: changed, jobID: "other")
        #expect(flow.phase == .suggested && flow.acquisitionTransfer == nil)
        flow.added(proposalID: proposal, plan: plan, jobID: "add")
        changed.planId = candidate.planID
        flow.added(proposalID: proposal, plan: changed, jobID: "other")
        #expect(flow.acquisitionJobID == "add" && flow.acquisitionTransfer == plan.transfer)
        func job(_ id: String) -> JobRecord {
            .init(id: id, kind: .import, operationId: "catalog.acquisition.run", idempotencyKey: candidate.planID,
                label: "Added", state: .completed, cancelRequested: false, progress: nil, outputs: [],
                resultJson: #"{"layer_id":"00000000-0000-0000-0000-000000000001"}"#, diagnostic: nil, recoveryDirectory: nil)
        }
        flow.acquired(job("other"), engine: engine)
        #expect(flow.phase == .adding && flow.layers.isEmpty)
        flow.acquired(job("add"), engine: engine)
        #expect(flow.phase == .blocked && flow.layers.isEmpty)
        #expect(engine.jobList().isEmpty)
    }

    @Test func generatedProseAndUndeliveredPreviewCannotSupplyReview() throws {
        let run = UUID()
        let key = OperationKey(runID: run, index: 1)
        let prose = AgentRunSummary(goal: "Design", stage: .completed, toolCompletions: [],
            message: "", finalRevision: 8, finishSummary: "Applied the style and approved export.", userEventID: 2)
        #expect(MapWorkflowReview(summary: prose, runID: run, documentID: "map", incarnation: UUID(),
                                  conversationID: UUID()) == nil)
        let huge = String(repeating: "x", count: ResultDelivery.resultLimit + 1)
        let answer = Outcome.success(revision: 8, result: .object([
            "operation_id": .string("p"), "title": .string("Review"), "base_revision": .integer(8),
            "document_id": .string("map"), "state": .string("previewing"), "rationale": .string("Compare."),
            "before_png_base64": .string(huge), "after_png_base64": .string(huge),
            "steps": .array([.object(["operation": .string("layer.opacity.set"), "layer_id": .string("layer"),
                                       "path": .string("/layers/layer"), "before": .integer(1), "after": .number(0.5)])])
        ]), summary: "")
        let delivery = ResultDelivery(outcome: answer)
        #expect(delivery.status == .refused)
        let call = AgentToolCompletion(key: key, operationID: "agent.proposal.begin", arguments: .object([:]),
                                       expectedRevision: 8, outcome: answer)
        let summary = AgentRunSummary(goal: "Design", stage: .completed, toolCompletions: [call],
            message: "", finalRevision: 8, resultDeliveries: [key: delivery],
            stagedProposal: .init(operationID: call.operationID, arguments: call.arguments, outcome: call.outcome),
            userEventID: 2)
        var flow = try #require(MapWorkflowReview(summary: summary, runID: run, documentID: "map",
                                                incarnation: UUID(), conversationID: UUID()))
        flow.reviewed()
        flow.begin(.png(revision: 8, path: "/no-permission.png"))
        #expect(flow.phase == .waitingForApply)
        #expect(summary.presentationObservedKeys.isEmpty && flow.exportJobID == nil)
        flow.cancel()
        flow.applied(proposalID: "p", run: run, updatedRevision: 9)
        #expect(flow.phase == .cancelled)
    }
}
